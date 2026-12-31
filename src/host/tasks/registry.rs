//! One ledger per host session. A window is a subscriber and a control
//! client. Producers never need a window event to register or finish.
use super::{Change, Service};
use crate::host::Request;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub(crate) struct Registry {
    state: Arc<Mutex<State>>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
struct State {
    tasks: Service,
    pending: Option<Notice>,
    watching: bool,
}

pub(crate) struct Notice {
    pub epoch: String,
    pub change: Change,
    pub counts_changed: bool,
}

impl Registry {
    pub fn open(root: &Path, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let mut state = State::default();
        state.tasks.restore(root);
        Self {
            state: Arc::new(Mutex::new(state)),
            wake: Some(Arc::new(wake)),
        }
    }

    // The display event loop itself may freeze. Keep one watchdog only
    // while this ledger has work requiring a visible indicator. Starting
    // and retiring it use the same lock as the first and last admission.
    fn watch(&self, state: &mut State) {
        if state.watching || !state.tasks.admissions.indicators.watching() {
            return;
        }
        let weak = Arc::downgrade(&self.state);
        let wake = self.wake.as_ref().map(Arc::downgrade);
        let worker = std::thread::Builder::new()
            .name("task-indicators".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(125));
                    let Some(state) = weak.upgrade() else {
                        break;
                    };
                    let registry = Self {
                        state,
                        wake: wake.as_ref().and_then(|w| w.upgrade()),
                    };
                    registry.change(|tasks| tasks.check_indicators(Instant::now()));
                    let mut state = registry.state.lock().unwrap();
                    if !state.tasks.admissions.indicators.watching() {
                        state.watching = false;
                        break;
                    }
                }
            });
        state.watching = worker.is_ok();
        if !state.watching {
            // No receipt may be issued if we cannot supervise the entry.
            state.tasks.unmonitored();
        }
    }

    fn change<T>(&self, apply: impl FnOnce(&mut Service) -> T) -> T {
        let mut state = self.state.lock().unwrap();
        let tasks = &mut state.tasks;
        let revision = tasks.revision();
        let counts = tasks.counts();
        let result = apply(tasks);
        self.watch(&mut state);
        let tasks = &mut state.tasks;
        let Some(mut change) = tasks.changes_since(revision) else {
            return result;
        };
        tasks.persist();
        let Some(wake) = &self.wake else {
            return result;
        };
        let epoch = tasks.epoch().to_owned();
        let mut counts_changed = counts != (change.waiting, change.errors);
        let prior = state.pending.take();
        let notify = prior.is_none();
        if let Some(mut prior) = prior {
            counts_changed |= prior.counts_changed;
            if prior.epoch == epoch {
                prior.change.interrupted.append(&mut change.interrupted);
                change.interrupted = prior.change.interrupted;
            }
        }
        state.pending = Some(Notice {
            epoch,
            change,
            counts_changed,
        });
        drop(state);
        // Never call a client or post a window event while holding the ledger.
        if notify {
            wake()
        }
        result
    }
    pub fn take_notice(&self) -> Option<Notice> {
        self.state.lock().unwrap().pending.take()
    }
    pub fn native(&self, report: crate::services::Report) {
        self.change(|tasks| tasks.native(report));
    }
    pub fn plugin(&self, report: crate::mcp::tasks::Report) {
        self.change(|tasks| tasks.plugin(report));
    }
    pub fn begin(&self, epoch: &str) {
        self.change(|tasks| tasks.begin(epoch));
    }
    pub fn can_switch(&self, epoch: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.tasks.epoch() == epoch
            && state
                .tasks
                .active
                .iter()
                .all(|task| task.external || task.native)
    }
    pub fn in_epoch(&self, epoch: &str) -> bool {
        self.state.lock().unwrap().tasks.epoch() == epoch
    }
    pub fn handle(&self, req: Request) -> Result<Value, String> {
        self.change(|tasks| tasks.handle(req))
    }
    pub(crate) fn client(
        &self,
        mut req: Request,
        catalog: &crate::plugins::Publication,
    ) -> Result<Value, String> {
        let denied = "任务权限或工作区已变化。";
        let access =
            super::access::Access::resolve(catalog, &req.params["client"]).ok_or(denied)?;
        req.method = format!("tasks.{}", req.params["op"].as_str().ok_or(denied)?);
        req.params = req.params["params"].take();
        self.change(|tasks| {
            let mut response = Err(denied.to_owned());
            catalog.if_current(|| response = tasks.handle_as(req, &access));
            response
        })
    }
    #[cfg(windows)]
    pub fn shown(&self, surface: &str, ids: &[&str]) {
        self.change(|tasks| tasks.shown(surface, ids, Instant::now()));
    }
    #[cfg(windows)]
    pub fn summary(&self, known: Option<u64>, control: bool) -> Option<Value> {
        let state = self.state.lock().unwrap();
        let tasks = &state.tasks;
        (known != Some(tasks.revision())).then(|| tasks.summary(control))
    }
    #[cfg(windows)]
    pub fn control(&self, params: Value) -> bool {
        self.change(|tasks| {
            tasks.handle(Request {
                epoch: tasks.epoch().into(),
                id: 0,
                method: "tasks.control".into(),
                params,
            })
        })
        .is_ok_and(|result| result["dispatched"] == true)
    }
}

impl crate::services::TaskReader for Registry {
    fn task_origin(&self, id: &str) -> Option<crate::services::TaskOrigin> {
        self.state.lock().unwrap().tasks.admissions.origin(id)
    }
}
