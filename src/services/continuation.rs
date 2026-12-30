//! A public task ID locates a live record. It confers no rights. The
//! original service call supplies the caller, endpoint and operation group.
//! Terminal records keep no capability to send another business request.
use super::*;
use rmt_service_contract::{TaskRole, task_role};

const INVALID: &str = "任务关联已失效，或当前调用方无权处理。";

pub(crate) trait TaskReader: Send + Sync {
    fn task_origin(&self, id: &str) -> Option<TaskOrigin>;
}

#[derive(Debug)]
struct Origin {
    call: u64,
    admission: u64,
    caller: Activation,
    provider: Activation,
    service: String,
    major: u64,
    monitor: std::sync::Weak<health::Monitor>,
    group: String,
    live: Mutex<bool>,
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
        call: u64,
        admission: u64,
        directory: &Arc<Directory>,
        until: Instant,
    ) -> Option<Self> {
        let TaskRole::Opens(group) = task_role(&provider.contract["operations"][&page.operation])?
        else {
            return None;
        };
        Some(Self(Arc::new(Origin {
            call,
            admission,
            caller: page.caller.clone(),
            provider: provider.activation.clone(),
            service: provider.id.clone(),
            major: provider.version,
            monitor: Arc::downgrade(monitor),
            group: group.to_owned(),
            live: Mutex::new(true),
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
    pub(crate) fn call(&self) -> u64 {
        self.0.call
    }

    pub(super) fn revoke(&self) {
        *self.0.live.lock().unwrap() = false;
    }
}

#[derive(Clone, Debug)]
pub(super) struct Continuation {
    task_id: String,
    origin: TaskOrigin,
}

fn destination<'a>(
    provider: &'a Provider,
    req: &'a Request,
) -> Result<Option<(&'a str, &'a str)>, String> {
    let operation = req.params["operation"].as_str().ok_or(INVALID)?;
    let Some(TaskRole::Continues { group, field }) =
        task_role(&provider.contract["operations"][operation])
    else {
        return Ok(None);
    };
    let id = req.params["params"][field]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or(INVALID)?;
    Ok(Some((group, id)))
}

impl Continuation {
    pub(super) fn capture(
        reader: Option<&dyn TaskReader>,
        catalog: &Publication,
        provider: &Provider,
        caller: &Activation,
        req: &Request,
    ) -> Result<Option<Box<Self>>, String> {
        let Some((_, task_id)) = destination(provider, req)? else {
            return Ok(None);
        };
        let origin = reader.and_then(|r| r.task_origin(task_id)).ok_or(INVALID)?;
        let scope = Self {
            task_id: task_id.to_owned(),
            origin,
        };
        if !scope.current(provider, caller, req) {
            return Err(INVALID.into());
        }
        // Check permissions and real registration before presenting any
        // native decision. Routing and the writer verify them again.
        let monitor = scope.origin.0.monitor.upgrade().ok_or(INVALID)?;
        let registered = monitor.registered().ok_or(INVALID)?;
        let operation = req.params["operation"].as_str().ok_or(INVALID)?;
        catalog
            .with_frontend(&caller.name, &caller.stamp, |manifest| {
                let access = Access::new(manifest, provider, Some(registered));
                access.required().and_then(|_| access.authorize(operation))
            })
            .ok_or(INVALID)??;
        rmt_service_contract::check(
            &provider.contract["operations"][operation]["params"],
            &req.params["params"],
        )
        .map_err(|reason| format!("任务跟进参数不符合契约，{reason}。"))?;
        Ok(Some(Box::new(scope)))
    }

    pub(super) fn current(&self, provider: &Provider, caller: &Activation, req: &Request) -> bool {
        let record = &self.origin.0;
        record.provider == provider.activation
            && record.service == provider.id
            && record.major == provider.version
            && record.caller == *caller
            && destination(provider, req)
                .is_ok_and(|target| target == Some((record.group.as_str(), self.task_id.as_str())))
            && *record.live.lock().unwrap()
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
        json!({"taskId":self.task_id,"admission":self.origin.0.admission})
    }

    // Never look up a task or lock the host ledger from a pipe writer.
    // Only the terminal transition and the dispatch decision share this guard.
    pub(super) fn dispatch(&self, commit: impl FnOnce() -> bool) -> bool {
        let live = self.origin.0.live.lock().unwrap();
        *live && commit()
    }
}
