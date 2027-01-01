use crate::{
    host,
    plugins::{
        Change, erasure::Erasure, execution, service::selection::Proposal, workspace_data::Transfer,
    },
    review::Choice,
    services::{Admission, Cancellation, Gateway},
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
    pub management: Option<Management>,
    pub storage: Option<StorageChange>,
}
impl From<&str> for Message {
    fn from(raw: &str) -> Self {
        Self {
            raw: raw.into(),
            service: None,
            management: None,
            storage: None,
        }
    }
}
impl Message {
    pub(crate) fn request(&self) -> serde_json::Result<host::Request> {
        serde_json::from_str(&self.raw)
    }
}

// No deserialization path. The worker accepts a privilege increase only
// from the in-memory decision kept while the native prompt was open.
#[derive(Debug)]
pub(crate) enum Management {
    Selection(Box<Proposal>),
    Enabled(Change),
    Pending(Box<execution::Proposal>),
}
impl Management {
    fn method(&self) -> &'static str {
        match self {
            Self::Selection(_) => "services.bind",
            Self::Enabled(_) => "plugins.setEnabled",
            Self::Pending(_) => "plugins.approvePending",
        }
    }
}

#[derive(Debug)]
pub(crate) enum StorageChange {
    Import(Box<Transfer>),
    Clear(Box<Erasure>),
}
impl StorageChange {
    fn method(&self) -> &'static str {
        match self {
            Self::Import(_) => "plugins.storage.transfer",
            Self::Clear(_) => "plugins.storage.erase",
        }
    }
    fn plan(&self) -> crate::review::Plan {
        match self {
            Self::Import(transfer) => crate::review::Plan::storage(transfer.text()),
            Self::Clear(erase) => crate::review::Plan::erase(erase.text()),
        }
    }
}

enum ReviewTarget {
    Prepared(Admission),
    Request(Option<Admission>),
    Handover(Admission),
    Skills(Admission),
    Management(Management),
    Storage(StorageChange),
}

struct Review {
    target: ReviewTarget,
    serial: u64,
    epoch: String,
    service_call: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Inbox {
    next_review: Cell<u64>,
    calls: RefCell<HashMap<(String, u64), Weak<Cancellation>>>,
    review: RefCell<Option<Review>>,
    events: Option<super::Proxy>,
    runtime: host::Runtime,
}

impl Inbox {
    pub fn new(proxy: super::Proxy, runtime: host::Runtime) -> Self {
        Self {
            runtime,
            events: Some(proxy),
            ..Self::default()
        }
    }

    fn task_request(&self, req: host::Request) -> String {
        let epoch = req.epoch.clone();
        let id = req.id;
        let result = if req.method == "tasks.client" {
            self.runtime
                .gateway
                .get()
                .and_then(Gateway::snapshot)
                .ok_or_else(|| "任务目录不可用。".to_owned())
                .and_then(|catalog| self.runtime.tasks.client(req, &catalog))
        } else {
            self.runtime.tasks.handle(req)
        };
        host::response(&epoch, id, result).to_string()
    }

    pub fn task_notice(&self) {
        let (Some(proxy), Some(notice)) = (&self.events, self.runtime.tasks.take_notice()) else {
            return;
        };
        let change = notice.change;
        #[cfg(windows)]
        if notice.counts_changed {
            let _ = proxy.send_event(host::Event::Tray(crate::tray::Action::Status(
                crate::tray::Status::new(change.waiting, change.errors),
            )));
        }
        if !notice.epoch.is_empty() && self.runtime.tasks.in_epoch(&notice.epoch) {
            host::send(
                proxy,
                json!({"epoch":notice.epoch,"event":"tasks.changed","data":change}),
            );
        }
    }
    #[cfg(windows)]
    pub fn task_window_active(&self, id: &str) -> bool {
        self.runtime
            .gateway
            .get()
            .and_then(Gateway::snapshot)
            .is_some_and(|catalog| catalog.task_window_active(id))
    }
    #[cfg(windows)]
    pub fn shown(&self, surface: &str, ids: &[&str]) {
        self.runtime.tasks.shown(surface, ids)
    }
    #[cfg(windows)]
    pub fn summary(&self, known: Option<u64>, control: bool) -> Option<serde_json::Value> {
        self.runtime.tasks.summary(known, control)
    }
    #[cfg(windows)]
    pub fn control(&self, params: serde_json::Value) -> bool {
        self.runtime.tasks.control(params)
    }
    // A service call can spend its whole budget in the native prompt. Mark
    // cancellation here, before forwarding work to a provider or a host queue.
    fn start_review(&self, req: &host::Request, target: ReviewTarget) -> Option<u64> {
        let mut current = self.review.borrow_mut();
        if current.is_some() {
            return None;
        }
        let serial = self.next_review.get() + 1;
        self.next_review.set(serial);
        *current = Some(Review {
            target,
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
            let _ = events.send_event(host::Event::Reviewed(review.serial, Choice::Deny));
        }
        true
    }
    pub fn reviewed(
        &self,
        serial: u64,
        tx: &SyncSender<Message>,
        raw: &str,
        choice: Choice,
    ) -> Option<String> {
        let review = self.review.borrow_mut().take_if(|r| r.serial == serial)?;
        let mut req = serde_json::from_str::<host::Request>(raw).ok()?;
        if choice != Choice::Deny
            && review.epoch == req.epoch
            && self.runtime.tasks.in_epoch(&req.epoch)
        {
            let mut target = review.target;
            let offer = match &mut target {
                ReviewTarget::Request(Some(call)) => call.reviewed.as_mut(),
                _ => None,
            };
            if choice == Choice::Remember {
                if !offer.is_some_and(|o| o.request_save()) {
                    return Some(host::failure(raw, "notDispatched"));
                }
            } else if let Some(offer) = offer {
                offer.approve_once();
            }
            match target {
                ReviewTarget::Prepared(mut admission) => {
                    admission.approve_prepared();
                    self.forward(tx, raw, Some((&req, admission)))
                }
                ReviewTarget::Request(admission) => {
                    self.forward(tx, raw, admission.map(|a| (&req, a)))
                }
                ReviewTarget::Handover(mut admission) => {
                    admission.approve_handover();
                    self.forward(tx, raw, Some((&req, admission)))
                }
                ReviewTarget::Skills(mut admission) => {
                    admission.approve_skills();
                    self.forward(tx, raw, Some((&req, admission)))
                }
                ReviewTarget::Storage(proposal) => {
                    if req.method != proposal.method() {
                        return Some(host::failure(raw, "invalid"));
                    }
                    let mut message = Message::from(raw);
                    message.storage = Some(proposal);
                    Self::send(tx, raw, message)
                }
                ReviewTarget::Management(decision) => {
                    if req.method != decision.method() {
                        return Some(host::failure(raw, "invalid"));
                    }
                    let mut message = Message::from(raw);
                    message.management = Some(decision);
                    Self::send(tx, raw, message)
                }
            }
        } else {
            if matches!(req.method.as_str(), "services.recover" | "services.drain")
                && req.params["action"] == "confirm"
            {
                // Release immediately even if the user closed the originating
                // page. A zero id cannot resolve the original UI request.
                req.params["action"] = if req.method == "services.drain" {
                    json!("cancelForce")
                } else {
                    json!("cancel")
                };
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
            let mut admission = None;
            let mut recovery = None;
            let bound;
            let mut raw = raw;
            let storage = if matches!(
                req.method.as_str(),
                "plugins.storage.transfer" | "plugins.storage.erase"
            ) {
                if self.events.is_none() {
                    return Some(host::failure(raw, "notDispatched"));
                }
                let Some(catalog) = self.runtime.gateway.get().and_then(Gateway::snapshot) else {
                    return Some(host::failure(raw, "disconnected"));
                };
                let change = if req.method == "plugins.storage.transfer" {
                    Transfer::review(&catalog, &req.params).map(StorageChange::Import)
                } else {
                    Erasure::review(&catalog, &req.params).map(StorageChange::Clear)
                };
                match change {
                    Ok(change) => Some(change),
                    Err(detail) => {
                        return Some(host::response(&req.epoch, req.id, Err(detail)).to_string());
                    }
                }
            } else {
                None
            };
            let mut management = None;
            let mut approval = None;
            if matches!(
                req.method.as_str(),
                "services.bind" | "plugins.approvePending"
            ) || (req.method == "plugins.setEnabled" && req.params["enabled"] != false)
            {
                if self.events.is_none() {
                    return Some(host::failure(raw, "notDispatched"));
                }
                let Some(catalog) = self.runtime.gateway.get().and_then(Gateway::snapshot) else {
                    return Some(host::failure(raw, "disconnected"));
                };
                let prepare = || -> Result<_, String> {
                    match req.method.as_str() {
                        "services.bind" => {
                            let item = Proposal::prepare(&catalog, &req.params)?;
                            let decision = crate::review::Plan::selection(&item.text);
                            Ok((Management::Selection(item), decision))
                        }
                        "plugins.approvePending" => {
                            let item = execution::Proposal::review(&catalog, &req.params)?;
                            let decision =
                                crate::review::Plan::execution(&item.members(&catalog)?)?;
                            Ok((Management::Pending(item), decision))
                        }
                        _ => {
                            let permissions = catalog.review_change(&req.params)?;
                            let change = serde_json::from_value(req.params.clone())
                                .map_err(|_| "插件操作无效。")?;
                            let decision = crate::review::plan(&req, &permissions)
                                .ok_or("无法核对此插件的执行权限。")?;
                            Ok((Management::Enabled(change), decision))
                        }
                    }
                };
                match prepare() {
                    Ok((action, plan)) => {
                        management = Some(action);
                        approval = Some(plan);
                    }
                    Err(detail) => {
                        return Some(host::response(&req.epoch, req.id, Err(detail)).to_string());
                    }
                }
            } else if req.method == "plugins.setEnabled" {
                let Some(catalog) = self.runtime.gateway.get().and_then(Gateway::snapshot) else {
                    return Some(host::failure(raw, "disconnected"));
                };
                if let Err(reason) = catalog.review_change(&req.params) {
                    return Some(host::response(&req.epoch, req.id, Err(reason)).to_string());
                }
            }
            if matches!(req.method.as_str(), "services.recover" | "services.drain")
                && req.params["action"] == "confirm"
            {
                let Some(summary) = self.runtime.recovery_reviews.lookup(&req) else {
                    return Some(
                        host::response(
                            &req.epoch,
                            req.id,
                            Err("恢复确认已失效，请重新检查。".into()),
                        )
                        .to_string(),
                    );
                };
                if self.events.is_none() {
                    return Some(host::failure(raw, "notDispatched"));
                }
                recovery = Some(crate::review::Plan::recovery(&summary));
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
                let result = self
                    .runtime
                    .gateway
                    .get()
                    .ok_or_else(|| "服务目录尚未就绪。".to_owned())
                    .and_then(|gateway| gateway.admit(&mut req));
                match result {
                    Ok((call, _))
                        if (call.reviewed.is_some()
                            || call.handover_text().is_some()
                            || call.skill_text().is_some())
                            && self.events.is_none() =>
                    {
                        return Some(host::failure(raw, "notDispatched"));
                    }
                    Ok((mut call, spec)) => {
                        match call.prepare_review(&self.runtime.prepared_reviews, &req, &spec) {
                            Ok(Some(text)) if self.events.is_some() => {
                                approval = Some(crate::review::Plan::prepared(text))
                            }
                            Ok(None) => {}
                            _ => return Some(host::failure(raw, "notDispatched")),
                        }
                        admission = Some(call);
                        contract = spec;
                    }
                    Err(detail) => {
                        return Some(
                            json!({"epoch":req.epoch,"id":req.id,
                        "error":{"code":"notDispatched","detail":detail}})
                            .to_string(),
                        );
                    }
                }
                bound = serde_json::to_string(&req).ok()?;
                raw = &bound;
            } else if matches!(
                req.method.as_str(),
                "process.run" | "process.output" | "process.projects"
            ) || (req.method == "services.list" && req.params.get("caller").is_some())
            {
                let result = self
                    .runtime
                    .gateway
                    .get()
                    .ok_or_else(|| "服务目录尚未就绪。".to_owned())
                    .and_then(|gateway| gateway.pin(&mut req));
                if let Err(error) = result {
                    return Some(host::response(&req.epoch, req.id, Err(error)).to_string());
                }
                bound = serde_json::to_string(&req).ok()?;
                raw = &bound;
            }
            if let Some(events) = &self.events
                && let Some(plan) = recovery
                    .or_else(|| storage.as_ref().map(StorageChange::plan))
                    .or(approval)
                    .or_else(|| {
                        admission
                            .as_ref()
                            .and_then(Admission::skill_text)
                            .map(crate::review::Plan::skills)
                    })
                    .or_else(|| {
                        admission
                            .as_ref()
                            .and_then(|call| call.reviewed.as_ref())
                            .filter(|o| !o.matched())
                            .map(|o| {
                                if o.can_remember() {
                                    crate::review::Plan::capability(o.text())
                                } else {
                                    crate::review::Plan::delegation(o.text())
                                }
                            })
                    })
                    .or_else(|| {
                        admission
                            .as_ref()
                            .and_then(Admission::handover_text)
                            .map(crate::review::Plan::handover)
                    })
                    .or_else(|| crate::review::plan(&req, &contract))
            {
                let target = if let Some(change) = storage {
                    ReviewTarget::Storage(change)
                } else {
                    match (management, admission) {
                        (Some(p), _) => ReviewTarget::Management(p),
                        (None, Some(call)) if call.has_prepared() => ReviewTarget::Prepared(call),
                        (None, Some(call)) if call.skill_text().is_some() => {
                            ReviewTarget::Skills(call)
                        }
                        (None, Some(call)) if call.handover_text().is_some() => {
                            ReviewTarget::Handover(call)
                        }
                        (None, call) => ReviewTarget::Request(call),
                    }
                };
                let Some(serial) = self.start_review(&req, target) else {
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
                self.runtime.tasks.begin(&req.epoch)
            }
            return self.forward(tx, raw, admission.map(|a| (&req, a)));
        }
        self.forward(tx, raw, None)
    }
    fn forward(
        &self,
        tx: &SyncSender<Message>,
        raw: &str,
        service: Option<(&host::Request, Admission)>,
    ) -> Option<String> {
        let mut message = Message::from(raw);
        if let Some((req, admission)) = service {
            let mut calls = self.calls.borrow_mut();
            calls.retain(|_, weak| weak.strong_count() > 0);
            let key = (req.epoch.clone(), req.id);
            if calls.contains_key(&key) {
                return Some(host::failure(raw, "notDispatched"));
            }
            calls.insert(key, Arc::downgrade(&admission.cancel));
            message.service = Some(admission);
        }
        Self::send(tx, raw, message)
    }
    fn send(tx: &SyncSender<Message>, raw: &str, message: Message) -> Option<String> {
        let is_call = message.service.is_some() || message.management.is_some();
        match tx.try_send(message) {
            Ok(()) => None,
            Err(_) if is_call => Some(host::failure(raw, "notDispatched")),
            Err(TrySendError::Full(_)) => Some(host::failure(raw, "stateBusy")),
            Err(TrySendError::Disconnected(_)) => Some(host::failure(raw, "disconnected")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_cannot_issue_its_own_execution_receipt() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        for (method, params) in [
            ("plugins.approvePending", r#"{"items":[],"approved":true}"#),
            ("plugins.setEnabled", r#"{"enabled":true,"approved":true}"#),
            ("plugins.setEnabled", r#"{"enabled":1}"#),
        ] {
            let raw = format!(r#"{{"epoch":"page","id":7,"method":"{method}","params":{params}}}"#);
            assert!(inbox.dispatch(&tx, &raw).unwrap().contains("notDispatched"));
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_browser_cannot_clear_private_data_without_a_native_review() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let raw = r#"{"epoch":"page","id":9,"method":"plugins.storage.erase","params":{"approved":true}}"#;
        assert!(inbox.dispatch(&tx, raw).unwrap().contains("notDispatched"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_browser_cannot_confirm_its_own_transfer_when_native_review_is_unavailable() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let raw = r#"{"epoch":"page","id":8,"method":"plugins.storage.transfer","params":{"confirmed":true}}"#;
        let error = inbox.dispatch(&tx, raw).unwrap();
        assert!(error.contains("notDispatched"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn cancelled_prompt_cannot_forward_a_late_approval_or_steal_the_next_prompt() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        inbox.runtime.tasks.begin("page");
        let raw = r#"{"epoch":"page","id":7,"method":"services.call"}"#;
        let req: host::Request = serde_json::from_str(raw).unwrap();
        let first = inbox
            .start_review(&req, ReviewTarget::Request(Some(Admission::sample())))
            .unwrap();
        assert!(
            inbox
                .start_review(&req, ReviewTarget::Request(Some(Admission::sample())))
                .is_none()
        );
        assert!(
            inbox
                .dispatch(
                    &tx,
                    r#"{"epoch":"page","id":0,"method":"services.cancel","params":{"id":7}}"#
                )
                .is_none()
        );
        assert!(!inbox.reviewing(first));
        let second = inbox
            .start_review(&req, ReviewTarget::Request(Some(Admission::sample())))
            .unwrap();
        assert!(inbox.reviewed(first, &tx, raw, Choice::Once).is_none());
        assert!(rx.try_recv().is_err());
        assert!(inbox.reviewing(second));
        assert!(inbox.reviewed(second, &tx, raw, Choice::Once).is_none());
        assert_eq!(rx.try_recv().unwrap().raw, raw);
        assert!(!inbox.reviewing(second));
    }

    #[test]
    fn cancel_and_page_change_reach_queued_calls_without_a_free_slot() {
        let inbox = Inbox::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let raw = r#"{"epoch":"page","id":7,"method":"services.call"}"#;
        let req = serde_json::from_str(raw).unwrap();
        assert!(
            inbox
                .forward(&tx, raw, Some((&req, Admission::sample())))
                .is_none()
        );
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
        assert!(
            inbox
                .forward(&tx, raw, Some((&req, Admission::sample())))
                .is_none()
        );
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
            .start_review(
                &serde_json::from_str(raw).unwrap(),
                ReviewTarget::Request(Some(Admission::sample())),
            )
            .unwrap();
        inbox.dispatch(&tx, r#"{"epoch":"new","id":1,"method":"tools.catalog"}"#);
        assert!(!inbox.reviewing(serial));
        assert!(inbox.reviewed(serial, &tx, raw, Choice::Once).is_none());
        assert!(
            inbox
                .forward(
                    &tx,
                    raw,
                    Some((&serde_json::from_str(raw).unwrap(), Admission::sample()))
                )
                .unwrap()
                .contains("notDispatched")
        );
        assert_eq!(rx.try_recv().unwrap().request().unwrap().epoch, "new");
        assert!(rx.try_recv().is_err());
    }
}
