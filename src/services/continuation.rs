//! A public task ID locates a live record. It confers no rights. The
//! original service call supplies the caller, endpoint and operation group.
//! Terminal records keep no capability to send another business request.
mod ownership;
use super::*;
use ownership::{Holder, Offer, State};
use rmt_service_contract::{TaskRole, task_role};

const INVALID: &str = "任务关联已失效，或当前调用方无权处理。";

pub(crate) trait TaskReader: Send + Sync {
    fn task_origin(&self, id: &str) -> Option<TaskOrigin>;
}

#[derive(Debug)]
struct Origin {
    call: u64,
    admission: u64,
    title: String,
    caller: Activation,
    provider: Activation,
    service: String,
    major: u64,
    monitor: std::sync::Weak<health::Monitor>,
    group: String,
    state: Mutex<State>,
    directory: std::sync::Weak<Directory>,
    request: std::sync::Weak<Cancellation>,
    generation: crate::plugins::AdmissionWindow,
    until: Instant,
}

#[derive(Debug, Clone)]
pub(crate) struct TaskOrigin(Arc<Origin>);

impl TaskOrigin {
    pub(super) fn opened(
        provider: &Provider,
        monitor: &Arc<health::Monitor>,
        page: &worker::Page,
        registration: &Value,
        directory: &Arc<Directory>,
        until: Instant,
    ) -> Option<Self> {
        let TaskRole::Opens(group) = task_role(&provider.contract["operations"][&page.operation])?
        else {
            return None;
        };
        Some(Self(Arc::new(Origin {
            call: registration["fromCall"].as_u64()?,
            admission: registration["id"].as_u64()?,
            title: registration["name"].as_str()?.chars().take(128).collect(),
            caller: page.caller.clone(),
            provider: provider.activation.clone(),
            service: provider.id.clone(),
            major: provider.version,
            monitor: Arc::downgrade(monitor),
            group: group.to_owned(),
            state: Mutex::new(State::new(
                &page.caller,
                rmt_service_contract::supports_handover(&provider.contract),
            )?),
            directory: Arc::downgrade(directory),
            request: Arc::downgrade(&page.cancel),
            generation: page.generation.clone(),
            until,
        })))
    }
    // A report may be queued between the transport reader and the ledger.
    // Only the first admission needs its original pending request. Subsequent
    // queries and follow-ups belong to the accepted job, not to that request.
    pub(super) fn can_admit(&self) -> bool {
        let source = &self.0;
        let (Some(directory), Some(request)) =
            (source.directory.upgrade(), source.request.upgrade())
        else {
            return false;
        };
        let catalog = directory.snapshot();
        if !catalog.active(&source.caller) || !catalog.active(&source.provider) {
            return false;
        }
        let mut allowed = false;
        catalog.if_current(|| {
            source.provider.accept(&source.generation, || {
                allowed = !request.cancelled() && Instant::now() < source.until;
            });
        });
        allowed
    }
    pub(crate) fn initiator(&self) -> &str {
        self.0.caller.id()
    }
    pub(crate) fn call(&self) -> u64 {
        self.0.call
    }

    pub(super) fn revoke(&self) {
        self.0.state.lock().unwrap().live = false;
    }
    fn matches(&self, provider: &Provider, group: &str) -> bool {
        let record = &self.0;
        record.provider == provider.activation
            && record.service == provider.id
            && record.major == provider.version
            && record.group == group
    }
}

#[derive(Debug)]
pub(super) struct Continuation {
    task_id: String,
    origin: TaskOrigin,
    holder: Arc<Holder>,
    offer: Option<Offer>,
    dispatched: AtomicBool,
}

struct Target<'a> {
    group: &'a str,
    id: &'a str,
    takeover: bool,
}

fn destination<'a>(provider: &'a Provider, req: &'a Request) -> Result<Option<Target<'a>>, String> {
    let operation = req.params["operation"].as_str().ok_or(INVALID)?;
    let (group, field, takeover) = match task_role(&provider.contract["operations"][operation]) {
        Some(TaskRole::Continues { group, field }) => (group, field, false),
        Some(TaskRole::TakesOver { group, field }) => (group, field, true),
        _ => return Ok(None),
    };
    let id = req.params["params"][field]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or(INVALID)?;
    Ok(Some(Target {
        group,
        id,
        takeover,
    }))
}

impl Continuation {
    pub(super) fn capture(
        reader: Option<&dyn TaskReader>,
        catalog: &Publication,
        provider: &Provider,
        caller: &Activation,
        req: &Request,
    ) -> Result<Option<Box<Self>>, String> {
        let Some(target) = destination(provider, req)? else {
            return Ok(None);
        };
        let origin = reader
            .and_then(|r| r.task_origin(target.id))
            .ok_or(INVALID)?;
        let holder = {
            let state = origin.0.state.lock().unwrap();
            let same_workspace = state.holder.caller == *caller;
            if !state.available(target.takeover)
                || !origin.matches(provider, target.group)
                || (target.takeover && same_workspace)
                || (!target.takeover && !same_workspace)
            {
                return Err(INVALID.into());
            }
            state.holder.clone()
        };
        // Check permissions and real registration before presenting any
        // native decision. Routing and the writer verify them again.
        let monitor = origin.0.monitor.upgrade().ok_or(INVALID)?;
        let registered = monitor.registered().ok_or(INVALID)?;
        let operation = req.params["operation"].as_str().ok_or(INVALID)?;
        let mut scope = Self {
            task_id: target.id.into(),
            origin,
            holder,
            offer: None,
            dispatched: AtomicBool::new(false),
        };
        scope.offer = catalog
            .with_frontend(
                &caller.name,
                &caller.stamp,
                |manifest| -> Result<_, String> {
                    let access = Access::new(manifest, provider, Some(registered));
                    access.required()?;
                    access.authorize(operation)?;
                    rmt_service_contract::check(
                        &provider.contract["operations"][operation]["params"],
                        &req.params["params"],
                    )
                    .map_err(|reason| format!("任务跟进参数不符合契约，{reason}。"))?;
                    target
                        .takeover
                        .then(|| Offer::prepare(&scope, caller, provider, req, catalog, &access))
                        .transpose()
                },
            )
            .ok_or(INVALID)??;
        Ok(Some(Box::new(scope)))
    }

    pub(super) fn current(
        &self,
        catalog: &Publication,
        provider: &Provider,
        caller: &Activation,
        req: &Request,
    ) -> bool {
        let Ok(Some(target)) = destination(provider, req) else {
            return false;
        };
        if !self.same_participants(catalog)
            || self.task_id != target.id
            || !self.origin.matches(provider, target.group)
            || target.takeover != self.offer.is_some()
        {
            return false;
        }
        match &self.offer {
            Some(offer) if !offer.matches(req) || offer.target.caller != *caller => return false,
            None if self.holder.caller != *caller => return false,
            _ => {}
        }
        let state = self.origin.0.state.lock().unwrap();
        state.available(target.takeover) && Arc::ptr_eq(&state.holder, &self.holder)
    }

    pub(super) fn original(&self, worker: &Worker) -> bool {
        worker.online()
            && self
                .origin
                .0
                .monitor
                .upgrade()
                .is_some_and(|m| m.instance == worker.instance())
    }

    pub(super) fn frame(&self) -> Value {
        let mut frame = json!({"taskId":self.task_id,"admission":self.origin.0.admission});
        if let Some(id) = &self.holder.interaction {
            frame["interaction"] = json!(id);
        }
        frame
    }
}
