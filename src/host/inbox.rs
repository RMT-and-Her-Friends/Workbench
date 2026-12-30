use crate::{
    host,
    services::{
        Admission, Cancellation,
        delegation::{Offer, ReviewSource},
    },
};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::{
        Arc, Weak,
        mpsc::{SyncSender, TrySendError},
    },
};
#[derive(Debug)]
pub(crate) struct Message {
    pub raw: String,
    pub service: Option<Admission>,
}
impl From<&str> for Message {
    fn from(raw: &str) -> Self {
        Self {
            raw: raw.into(),
            service: None,
        }
    }
}
impl Message {
    pub(crate) fn request(&self) -> serde_json::Result<host::Request> {
        serde_json::from_str(&self.raw)
    }
}

struct Review {
    offer: Option<Box<Offer>>,
    serial: u64,
    epoch: String,
    service_call: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Inbox {
    next_review: Cell<u64>,
    calls: RefCell<HashMap<(String, u64), Weak<Cancellation>>>,
    review: RefCell<Option<Review>>,
    tasks: RefCell<super::tasks::Service>,
    events: Option<super::Proxy>,
    runtime: Runtime,
}

pub(crate) type Runtime = Arc<std::sync::OnceLock<ReviewSource>>;

impl Inbox {
    pub fn with_events(
        mut self,
        proxy: super::Proxy,
        root: &std::path::Path,
        runtime: Runtime,
    ) -> Self {
        self.runtime = runtime;
        self.tasks.get_mut().restore(root);
        self.events = Some(proxy);
        self
    }

    // Preserve WebView ordering even while
    // the work queue is saturated; never send a second copy of tool inputs.
    fn task_request(&self, req: host::Request) -> String {
        let epoch = req.epoch.clone();
        let id = req.id;
        let result = self.change_tasks(|tasks| tasks.handle(req));
        host::response(&epoch, id, result).to_string()
    }

    pub fn service_task(&self, report: crate::services::Report) {
        self.change_tasks(|tasks| tasks.native(report));
    }
    pub fn plugin_task(&self, report: crate::mcp::tasks::Report) {
        self.change_tasks(|tasks| tasks.plugin(report));
    }

    fn change_tasks<T>(&self, f: impl FnOnce(&mut super::tasks::Service) -> T) -> T {
        let mut tasks = self.tasks.borrow_mut();
        let old = tasks.revision();
        #[cfg(windows)]
        let counts = tasks.counts();
        let result = f(&mut tasks);
        if let Some(change) = tasks.changes_since(old) {
            tasks.persist();
            if let Some(proxy) = &self.events {
                #[cfg(windows)]
                if counts != (change.waiting, change.errors) {
                    let _ = proxy.send_event(host::Event::Tray(crate::tray::Action::Status(
                        crate::tray::Status::new(change.waiting, change.errors),
                    )));
                }
                if !tasks.epoch().is_empty() {
                    host::send(
                        proxy,
                        json!({"epoch":tasks.epoch(),"event":"tasks.changed","data":change}),
                    );
                }
            }
        }
        result
    }
    #[cfg(windows)]
    pub fn summary(&self, known: Option<u64>, control: bool) -> Option<serde_json::Value> {
        let tasks = self.tasks.borrow();
        (known != Some(tasks.revision())).then(|| tasks.summary(control))
    }
    #[cfg(windows)]
    pub fn control(&self, params: serde_json::Value) -> bool {
        self.change_tasks(|tasks| {
            tasks.handle(host::Request {
                epoch: tasks.epoch().into(),
                id: 0,
                method: "tasks.control".into(),
                params,
            })
        })
        .is_ok_and(|result| result["dispatched"] == true)
    }
    // A service call can spend its whole budget in the native prompt. Mark
    // cancellation here, before forwarding work to a provider or a host queue.
    fn start_review(&self, req: &host::Request, offer: Option<Box<Offer>>) -> Option<u64> {
        let mut current = self.review.borrow_mut();
        if current.is_some() {
            return None;
        }
        let serial = self.next_review.get() + 1;
        self.next_review.set(serial);
        *current = Some(Review {
            offer,
            serial,
            epoch: req.epoch.clone(),
            service_call: (req.method == "services.call").then_some(req.id),
        });
        Some(serial)
    }
    pub fn reviewing(&self, serial: u64) -> bool {
        self.review
            .borrow()
            .as_ref()
            .is_some_and(|r| r.serial == serial)
    }
    pub fn finish_review(&self, serial: u64) -> bool {
        self.review
            .borrow_mut()
            .take_if(|r| r.serial == serial)
            .is_some()
    }
    fn cancel_review(&self, when: impl FnOnce(&Review) -> bool) -> bool {
        let cancelled = self.review.borrow_mut().take_if(|r| when(r));
        let Some(review) = cancelled else {
            return false;
        };
        if let Some(events) = &self.events {
            let _ = events.send_event(host::Event::Reviewed(review.serial, false));
        }
        true
    }
    pub fn reviewed(
        &self,
        serial: u64,
        tx: &SyncSender<Message>,
        raw: &str,
        approved: bool,
    ) -> Option<String> {
        let review = self.review.borrow_mut().take_if(|r| r.serial == serial)?;
        let mut req = serde_json::from_str::<host::Request>(raw).ok()?;
        if approved && self.tasks.borrow().epoch() == req.epoch {
            self.forward_reviewed(
                tx,
                raw,
                (req.method == "services.call").then_some(&req),
                review.offer,
            )
        } else {
            if req.method == "services.recover" && req.params["action"] == "confirm" {
                // Release immediately even if the user closed the originating
                // page. A zero id cannot resolve the original UI request.
                req.params["action"] = json!("cancel");
                let mut cancel = req.clone();
                cancel.id = 0;
                let _ = self.forward(tx, &json!(cancel).to_string(), None);
            }
            Some(
                host::response(
                    &req.epoch,
                    req.id,
                    Err("宿主未批准此授权，操作已取消。".into()),
                )
                .to_string(),
            )
        }
    }
    pub fn dispatch(&self, tx: &SyncSender<Message>, raw: &str) -> Option<String> {
        if let Ok(mut req) = serde_json::from_str::<host::Request>(raw) {
            let mut contract = serde_json::Value::Null;
            let mut offer = None;
            let bound;
            let mut raw = raw;
            if req.method == "plugins.setEnabled" && req.params["enabled"] == true {
                // Obtain requested runtime capabilities from the installed package.
                // The calling page cannot supply or hide the list in the prompt.
                let catalog = self.runtime.get().and_then(ReviewSource::snapshot);
                if let Some(spec) = catalog.and_then(|r| {
                    r.runtime_spec(req.params["name"].as_str()?, req.params["stamp"].as_str()?)
                }) {
                    contract = spec;
                }
            }
            if req.method == "services.cancel"
                && let Some(id) = req.params["id"].as_u64()
            {
                // The work queue may be full. Mark the original message in
                // place, including while it is waiting for an owner probe.
                self.cancel_review(|r| r.epoch == req.epoch && r.service_call == Some(id));
                if let Some(call) = self
                    .calls
                    .borrow_mut()
                    .remove(&(req.epoch, id))
                    .and_then(|weak| weak.upgrade())
                {
                    call.cancel();
                }
                return None;
            }
            if req.method == "services.call" {
                let admitted = crate::services::tick();
                let catalog = self.runtime.get().and_then(ReviewSource::snapshot);
                let provider = catalog.as_ref().and_then(|r| {
                    r.runtime(req.params["service"].as_str()?)
                        .filter(|p| req.params["version"] == p.version)
                });
                if let Some(p) = provider {
                    if req
                        .params
                        .get("expectedProvider")
                        .is_some_and(|s| s != &p.stamp)
                    {
                        return Some(
                            json!({"epoch":req.epoch,"id":req.id,"error":{
                                "code":"notDispatched","detail":"服务已更换，请重新发现。"
                            }})
                            .to_string(),
                        );
                    }
                    req.params["providerStamp"] = json!(p.stamp);
                    req.params["admittedAt"] = json!(admitted);
                    if crate::plugins::service::delegation::enabled(&p.contract) {
                        let prepared = self.runtime.get()?.prepare(catalog.as_ref()?, &p, &req);
                        match prepared {
                            Ok(proposal) if self.events.is_some() => offer = Some(proposal),
                            Ok(_) => return Some(host::failure(raw, "notDispatched")),
                            Err(detail) => {
                                return Some(
                                    json!({"epoch":req.epoch,"id":req.id,
                                "error":{"code":"notDispatched","detail":detail}})
                                    .to_string(),
                                );
                            }
                        }
                    }
                    contract = p.contract;
                } else if let Some(params) = req.params.as_object_mut() {
                    params.remove("providerStamp");
                }
                bound = serde_json::to_string(&req).ok()?;
                raw = &bound;
            }
            if let Some(events) = &self.events
                && let Some(plan) = offer
                    .as_ref()
                    .map(|o| crate::review::Plan::delegation(o.text()))
                    .or_else(|| crate::review::plan(&req, &contract))
            {
                let Some(serial) = self.start_review(&req, offer) else {
                    return Some(host::failure(raw, "stateBusy"));
                };
                if events
                    .send_event(host::Event::Review(serial, raw.into(), plan))
                    .is_err()
                {
                    self.finish_review(serial);
                    return Some(host::failure(
                        raw,
                        if req.method == "services.call" {
                            "notDispatched"
                        } else {
                            "disconnected"
                        },
                    ));
                }
                return None;
            }
            if req.method.starts_with("tasks.") {
                return Some(self.task_request(req));
            }
            if matches!(
                req.method.as_str(),
                "tools.catalog" | "updates.handshake" | "services.list"
            ) {
                self.cancel_review(|r| r.epoch != req.epoch);
                self.calls.borrow_mut().retain(|(epoch, _), weak| {
                    let Some(call) = weak.upgrade() else {
                        return false;
                    };
                    if epoch == &req.epoch {
                        return true;
                    }
                    call.cancel();
                    false
                });
                self.change_tasks(|tasks| tasks.begin(&req.epoch))
            }
            return self.forward(tx, raw, (req.method == "services.call").then_some(&req));
        }
        self.forward(tx, raw, None)
    }
    fn forward(
        &self,
        tx: &SyncSender<Message>,
        raw: &str,
        service: Option<&host::Request>,
    ) -> Option<String> {
        self.forward_reviewed(tx, raw, service, None)
    }
    fn forward_reviewed(
        &self,
        tx: &SyncSender<Message>,
        raw: &str,
        service: Option<&host::Request>,
        reviewed: Option<Box<Offer>>,
    ) -> Option<String> {
        let mut message = Message::from(raw);
        if let Some(req) = service {
            let mut calls = self.calls.borrow_mut();
            calls.retain(|_, weak| weak.strong_count() > 0);
            let key = (req.epoch.clone(), req.id);
            if calls.contains_key(&key) {
                return Some(host::failure(raw, "notDispatched"));
            }
            let cancel = Arc::new(Cancellation::default());
            calls.insert(key, Arc::downgrade(&cancel));
            message.service = Some(Admission { cancel, reviewed });
        }
        match tx.try_send(message) {
            Ok(()) => None,
            Err(_) if service.is_some() => Some(host::failure(raw, "notDispatched")),
            Err(TrySendError::Full(_)) => Some(host::failure(raw, "stateBusy")),
            Err(TrySendError::Disconnected(_)) => Some(host::failure(raw, "disconnected")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_prompt_cannot_forward_a_late_approval_or_steal_the_next_prompt() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        inbox.tasks.borrow_mut().begin("page");
        let raw = r#"{"epoch":"page","id":7,"method":"services.call"}"#;
        let req: host::Request = serde_json::from_str(raw).unwrap();
        let first = inbox.start_review(&req, None).unwrap();
        assert!(inbox.start_review(&req, None).is_none());
        assert!(
            inbox
                .dispatch(
                    &tx,
                    r#"{"epoch":"page","id":0,"method":"services.cancel","params":{"id":7}}"#
                )
                .is_none()
        );
        assert!(!inbox.reviewing(first));
        let second = inbox.start_review(&req, None).unwrap();
        assert!(inbox.reviewed(first, &tx, raw, true).is_none());
        assert!(rx.try_recv().is_err());
        assert!(inbox.reviewing(second));
        assert!(inbox.reviewed(second, &tx, raw, true).is_none());
        assert_eq!(rx.try_recv().unwrap().raw, raw);
        assert!(!inbox.reviewing(second));
    }

    #[test]
    fn cancel_and_page_change_reach_queued_calls_without_a_free_slot() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let raw = r#"{"epoch":"page","id":7,"method":"services.call"}"#;
        let req = serde_json::from_str(raw).unwrap();
        assert!(inbox.forward(&tx, raw, Some(&req)).is_none());
        let cancel = r#"{"epoch":"page","id":0,"method":"services.cancel","params":{"id":7}}"#;
        assert!(
            inbox
                .dispatch(&tx, &cancel.replace("page", "unrelated"))
                .is_none()
        );
        let first = rx.recv().unwrap();
        assert!(!first.service.as_ref().unwrap().cancel.cancelled());
        tx.try_send(first).unwrap();
        assert!(inbox.dispatch(&tx, cancel).is_none());
        assert!(rx.recv().unwrap().service.unwrap().cancel.cancelled());
        assert!(inbox.forward(&tx, raw, Some(&req)).is_none());
        inbox.dispatch(&tx, r#"{"epoch":"next","id":1,"method":"tools.catalog"}"#);
        assert!(rx.recv().unwrap().service.unwrap().cancel.cancelled());
        assert!(inbox.calls.borrow().is_empty());
    }

    #[test]
    fn replacing_the_page_cancels_reviews_and_a_full_queue_never_reports_an_uncertain_write() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let raw = r#"{"epoch":"old","id":6,"method":"services.call"}"#;
        let serial = inbox
            .start_review(&serde_json::from_str(raw).unwrap(), None)
            .unwrap();
        inbox.dispatch(&tx, r#"{"epoch":"new","id":1,"method":"tools.catalog"}"#);
        assert!(!inbox.reviewing(serial));
        assert!(inbox.reviewed(serial, &tx, raw, true).is_none());
        assert!(
            inbox
                .forward(&tx, raw, Some(&serde_json::from_str(raw).unwrap()))
                .unwrap()
                .contains("notDispatched")
        );
        assert_eq!(rx.try_recv().unwrap().request().unwrap().epoch, "new");
        assert!(rx.try_recv().is_err());
    }
}
