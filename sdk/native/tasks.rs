//! Confirmed task registration on the service's existing stdio connection.
//! Only the SDK reader delivers receipts. The caller waits on a worker.
mod handover;
mod report;
use super::{CLOSED, ServiceContext, emit};
pub use handover::{Handover, Workspace};
pub use report::{Control, Description, Progress, State};
pub use rmt_protocol::tasks::{AdmissionReceipt, AdmissionState, TaskHandle};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const UNCONFIRMED: &str = "未确认任务登记或已收到停止请求，没有开始执行。";

type Handler = Arc<dyn Fn(Control) + Send + Sync>;

struct Slot {
    control: Option<Handler>,
    run: String,
    receipt: Option<mpsc::SyncSender<AdmissionState>>,
    stop: Arc<AtomicBool>,
}

// One connection per service process. Serialize only the first publication
// of each number. Receipts and stops must not wait for stdout or a worker.
#[derive(Default)]
struct Routes {
    issued: u64,
    live: HashMap<u64, Slot>,
}
static PUBLISH: Mutex<()> = Mutex::new(());
static ROUTES: LazyLock<Mutex<Routes>> = LazyLock::new(Default::default);

pub(super) fn receive(frame: &Value) -> bool {
    let receipt = frame.get("taskAdmission");
    let request = match receipt {
        Some(raw) => raw["request"].as_u64(),
        None if frame.get("control").is_some() => frame["run"].as_u64(),
        None => return false,
    };
    let Some(n) = request else { return false };
    let mut routes = ROUTES.lock().unwrap();
    if n == 0 || n > routes.issued {
        return false;
    }
    // A delayed receipt or control still belongs to this transport, even
    // after its job is gone. Never turn it into a business invocation.
    let Some(slot) = routes.live.get_mut(&n) else {
        return true;
    };
    if let Some(raw) = receipt {
        if let Some(tx) = slot.receipt.take() {
            let result = serde_json::from_value::<AdmissionReceipt>(raw.clone())
                .map_or(AdmissionState::Unknown, |receipt| receipt.status);
            let _ = tx.try_send(result);
        }
    } else {
        let action = match frame["control"].as_str() {
            Some("stop") => {
                if slot.stop.swap(true, Ordering::AcqRel) {
                    return true;
                }
                slot.receipt.take();
                Control::Stop
            }
            Some("pause") if slot.receipt.is_none() => Control::Pause,
            Some("resume") if slot.receipt.is_none() => Control::Resume,
            _ => return true,
        };
        let handler = slot.control.clone();
        drop(routes);
        if let Some(handler) = handler {
            handler(action);
        }
    }
    true
}

pub(super) fn disconnect() {
    for (_, slot) in ROUTES.lock().unwrap().live.drain() {
        slot.stop.store(true, Ordering::Release);
    }
}

pub enum Outcome {
    Success,
    Stopped,
    Error,
}

#[must_use = "Keep the task alive until the executor confirms a terminal outcome."]
pub struct Task {
    request: u64,
    run: String,
    id: String,
    stop: Arc<AtomicBool>,
    finished: bool,
    linked: bool,
    can_handover: bool,
}

impl Task {
    pub fn run_id(&self) -> &str {
        &self.run
    }
    pub fn task_id(&self) -> &str {
        &self.id
    }
    /// Only the host envelope can identify this admission. Callers must
    /// still validate business state and any user decision in the payload.
    pub fn matches_continuation(&self, frame: &Value) -> bool {
        let link = &frame["continuation"];
        self.linked
            && !self.finished
            && !self.id.is_empty()
            && link["admission"] == self.request
            && link["taskId"] == self.id
    }
    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Acquire) || CLOSED.load(Ordering::Acquire)
    }
    fn send(&self, mut data: Value) -> bool {
        data["op"] = json!("task");
        data["id"] = json!(self.request);
        data["runId"] = json!(self.run);
        emit(data)
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        ROUTES.lock().unwrap().live.remove(&self.request);
        if !self.finished {
            if self.id.is_empty() {
                self.send(json!({"state":"stopped","result":"任务未开始"}));
            } else {
                self.send(json!({"state":"error","result":"执行器未确认任务结果。"}));
            }
        }
    }
}

/// A copy of the negotiated task capabilities without the other services,
/// permissions, window or data directory from the handshake.
#[derive(Clone, Copy)]
pub struct Client {
    enabled: bool,
    indicator: Option<bool>,
    continuation: bool,
    handover: bool,
    from_call: Option<u64>,
}

impl ServiceContext {
    pub fn task_client(&self) -> Client {
        Client {
            enabled: self.task_source.is_some()
                && self.task_identity == Some(1)
                && self.task_admission == Some(1),
            indicator: (self.task_indicator == Some(1)).then_some(false),
            continuation: self.task_continuation == Some(1),
            handover: self.task_handover == Some(1),
            from_call: None,
        }
    }
    /// Call from a worker while listen_cancellable (or listen) owns stdin.
    /// On timeout, query the original registration once. Never resubmit it.
    pub fn admit_task(
        &self,
        run: &str,
        name: &str,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<Task, String> {
        self.task_client().register(
            run,
            Description::new(name, "服务任务"),
            cancel,
            timeout,
            None,
        )
    }

    /// Attach this job to the current originating service request. Never
    /// fall back to an unowned registration when the feature is unavailable.
    pub fn admit_task_for(
        &self,
        frame: &Value,
        run: &str,
        name: &str,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<Task, String> {
        self.task_client().for_request(frame)?.register(
            run,
            Description::new(name, "服务任务"),
            cancel,
            timeout,
            None,
        )
    }
}

impl Client {
    /// Require a continuous visible indication for jobs registered by this
    /// client. A legacy host cannot silently drop the requirement.
    pub fn require_indicator(mut self) -> Result<Self, String> {
        *self
            .indicator
            .as_mut()
            .ok_or("持续提示需要 tasks.indicator.v1。")? = true;
        Ok(self)
    }

    pub fn for_request(mut self, frame: &Value) -> Result<Self, String> {
        let call = frame["id"]
            .as_u64()
            .filter(|id| {
                *id != 0
                    && self.continuation
                    && frame["taskOrigin"] == true
                    && frame.get("continuation").is_none()
            })
            .ok_or("需要 tasks.continuation.v1 和有效的原始服务调用。")?;
        self.from_call = Some(call);
        Ok(self)
    }

    /// The callback runs on the connection reader. Only signal the original
    /// worker here. Do not wait for the host, another frame or a worker.
    pub fn admit(
        &self,
        run: &str,
        description: Description<'_>,
        cancel: &AtomicBool,
        timeout: Duration,
        control: impl Fn(Control) + Send + Sync + 'static,
    ) -> Result<Task, String> {
        self.register(run, description, cancel, timeout, Some(Arc::new(control)))
    }

    fn register(
        &self,
        run: &str,
        description: Description<'_>,
        cancel: &AtomicBool,
        timeout: Duration,
        control: Option<Handler>,
    ) -> Result<Task, String> {
        let from_call = self.from_call;
        if !self.enabled {
            return Err("需要 tasks.admission.v1 和 taskSource。".into());
        }
        if !(Duration::from_millis(20)..=Duration::from_secs(30)).contains(&timeout)
            || !(1..=256).contains(&run.len())
            || run.starts_with("ext:")
            || description.name.trim().is_empty()
            || description.kind.trim().is_empty()
        {
            return Err("任务登记参数无效。".into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let mut task = {
            let _publish = PUBLISH.lock().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let mut routes = ROUTES.lock().unwrap();
            if CLOSED.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                return Err(UNCONFIRMED.into());
            }
            if routes.issued >= 9_007_199_254_740_991 || routes.live.values().any(|s| s.run == run)
            {
                return Err("任务登记序号不可用或本地编号仍在使用。".into());
            }
            routes.issued += 1;
            let request = routes.issued;
            routes.live.insert(
                request,
                Slot {
                    run: run.into(),
                    control,
                    receipt: Some(tx),
                    stop: stop.clone(),
                },
            );
            drop(routes);
            let task = Task {
                request,
                run: run.into(),
                id: String::new(),
                stop,
                finished: false,
                linked: from_call.is_some(),
                can_handover: self.handover,
            };
            let mut record = description.queued();
            if self.indicator == Some(true) {
                record["indicator"] = json!(true);
            }
            if let Some(call) = from_call {
                record["fromCall"] = json!(call)
            }
            if !task.send(record) {
                return Err(UNCONFIRMED.into());
            }
            task
        };
        let mut deadline = Instant::now() + timeout;
        let mut queried = false;
        while !cancel.load(Ordering::Acquire) && !task.stop_requested() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                if queried || !task.send(json!({"query":true})) {
                    break;
                }
                queried = true;
                deadline = Instant::now() + timeout;
                continue;
            }
            match rx.recv_timeout(left.min(Duration::from_millis(25))) {
                Ok(AdmissionState::Active { task_id })
                    if (1..=256).contains(&task_id.len())
                        && !task.stop_requested()
                        && !cancel.load(Ordering::Acquire) =>
                {
                    if !task.send(json!({"state":"running","canStop":true})) {
                        break;
                    }
                    task.id = task_id;
                    return Ok(task);
                }
                Ok(AdmissionState::Rejected | AdmissionState::Terminal { .. }) => {
                    task.finished = true;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        Err(UNCONFIRMED.into())
    }
}
