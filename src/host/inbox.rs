use crate::host;
use serde_json::json;
use std::{
    cell::RefCell,
    sync::mpsc::{SyncSender, TrySendError},
};
#[derive(Debug)]
pub(crate) struct Message {
    pub raw: String,
}
impl From<&str> for Message {
    fn from(raw: &str) -> Self {
        Self { raw: raw.into() }
    }
}
impl Message {
    pub(crate) fn request(&self) -> serde_json::Result<host::Request> {
        serde_json::from_str(&self.raw)
    }
}

#[derive(Default)]
pub(crate) struct Inbox {
    tasks: RefCell<super::tasks::Service>,
    events: Option<super::Proxy>,
    ui: Option<std::sync::Arc<std::sync::Mutex<crate::updates::Interface>>>,
}

impl Inbox {
    pub fn with_events(
        mut self,
        proxy: super::Proxy,
        root: &std::path::Path,
        ui: std::sync::Arc<std::sync::Mutex<crate::updates::Interface>>,
    ) -> Self {
        self.ui = Some(ui);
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
        if old != tasks.revision()
            && let Some(proxy) = &self.events
        {
            tasks.persist();
            let (waiting, errors) = tasks.counts();
            #[cfg(windows)]
            if counts != (waiting, errors) {
                let _ = proxy.send_event(host::Event::Tray(crate::tray::Action::Status(
                    crate::tray::Status::new(waiting, errors),
                )));
            }
            if !tasks.epoch().is_empty() {
                host::send(
                    proxy,
                    json!({"epoch":tasks.epoch(),"event":"tasks.changed",
                "data":{"revision":tasks.revision(),"waiting":waiting,"errors":errors}}),
                );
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
    pub fn reviewed(&self, tx: &SyncSender<Message>, raw: &str, approved: bool) -> Option<String> {
        let req = serde_json::from_str::<host::Request>(raw).ok()?;
        if approved && self.tasks.borrow().epoch() == req.epoch {
            self.forward(tx, raw)
        } else {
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
            let bound;
            let mut raw = raw;
            if req.method == "plugins.setEnabled" && req.params["enabled"] == true {
                // Obtain requested runtime capabilities from the installed package.
                // The calling page cannot supply or hide the list in the prompt.
                let registry = self.ui.as_ref()?.lock().ok()?.modules.upgrade();
                if let Some(spec) = registry.and_then(|r| {
                    r.runtime_spec(req.params["name"].as_str()?, req.params["stamp"].as_str()?)
                }) {
                    contract = spec;
                }
            }
            if req.method == "services.call" {
                let registry = self.ui.as_ref()?.lock().ok()?.modules.upgrade();
                let provider = registry.and_then(|registry| {
                    registry.runtimes().into_iter().find(|p| {
                        req.params["service"] == p.id && req.params["version"] == p.version
                    })
                });
                if let Some(p) = provider {
                    contract = p.contract;
                    req.params["providerStamp"] = json!(p.stamp);
                } else if let Some(params) = req.params.as_object_mut() {
                    params.remove("providerStamp");
                }
                bound = serde_json::to_string(&req).ok()?;
                raw = &bound;
            }
            if let Some(events) = &self.events
                && let Some(plan) = crate::review::plan(&req, &contract)
            {
                if events
                    .send_event(host::Event::Review(raw.into(), plan))
                    .is_err()
                {
                    return Some(host::failure(raw, "disconnected"));
                }
                return None;
            }
            if req.method.starts_with("tasks.") {
                return Some(self.task_request(req));
            }
            if matches!(req.method.as_str(), "tools.catalog" | "updates.handshake") {
                self.tasks.borrow_mut().begin(&req.epoch)
            }
            return self.forward(tx, raw);
        }
        self.forward(tx, raw)
    }
    fn forward(&self, tx: &SyncSender<Message>, raw: &str) -> Option<String> {
        match tx.try_send(raw.into()) {
            Ok(()) => None,
            Err(TrySendError::Full(_)) => Some(host::failure(raw, "stateBusy")),
            Err(TrySendError::Disconnected(_)) => Some(host::failure(raw, "disconnected")),
        }
    }
}
