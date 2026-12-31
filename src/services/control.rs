//! One priority mailbox per stdio connection. The ordinary queue carries
//! only a nonblocking wakeup, never the control itself. Only the pipe writer
//! serializes frames, so control cannot split an in-progress JSON line.
use super::*;
use rmt_protocol::tasks::TaskHandle;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// Each logical connection keeps its own bounded queue. The one pipe writer
// waits on a coalescing wakeup shared by all queues, including control traffic.
#[derive(Debug, Clone)]
pub(super) struct Mailbox {
    frames: Sender,
    ready: mpsc::SyncSender<()>,
}

impl Mailbox {
    pub(super) fn new(frames: Sender, ready: mpsc::SyncSender<()>) -> Self {
        Self { frames, ready }
    }

    pub(super) fn wake(&self) {
        let _ = self.ready.try_send(());
    }

    pub(super) fn send(&self, frame: Value) -> Result<(), mpsc::SendError<Value>> {
        self.frames.send(frame)?;
        self.wake();
        Ok(())
    }
    pub(super) fn try_send(&self, frame: Value) -> Result<(), mpsc::TrySendError<Value>> {
        let result = self.frames.try_send(frame);
        self.wake();
        result
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TaskChannel {
    Process(Sender, Option<String>),
    Service(Arc<Controls>, Option<TaskOrigin>),
}

impl From<Sender> for TaskChannel {
    fn from(tx: Sender) -> Self {
        Self::Process(tx, None)
    }
}

impl TaskChannel {
    // Receipts are ordinary bounded replies. Emergency and stop always
    // overtake them. A lost receipt is resolved by querying the same key.
    pub(crate) fn reply(&self, frame: Value) {
        let _ = match self {
            Self::Process(tx, _) => tx.try_send(frame),
            Self::Service(c, _) => c.wake.try_send(frame),
        };
    }

    pub(crate) fn open(&self) -> bool {
        match self {
            Self::Process(..) => true,
            Self::Service(c, _) => !c.closed.load(Ordering::Acquire),
        }
    }
    // A delayed receipt is a second point where work could begin.
    pub(crate) fn can_admit(&self) -> bool {
        match self {
            Self::Process(..) => true,
            Self::Service(c, origin) => {
                let runs = c.runs.lock().unwrap();
                self.open() && !runs.reserved && origin.as_ref().is_none_or(TaskOrigin::can_admit)
            }
        }
    }
    // Only the host ledger can publish an admission. The same lock binds
    // the review of affected public IDs to closing dispatch on confirmation.
    pub(crate) fn admit(
        &self,
        id: &str,
        name: &str,
        register: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let Self::Service(c, _) = self else {
            return register();
        };
        let mut runs = c.runs.lock().unwrap();
        if !self.open()
            || runs.reserved
            || runs.active.contains_key(id)
            || self.origin().is_some_and(|o| !o.can_admit())
        {
            return Err("任务登记入口已关闭、正在停用或编号重复。".into());
        }
        register()?;
        runs.active
            .insert(id.to_owned(), name.chars().take(512).collect());
        Ok(())
    }

    pub(crate) fn initiator(&self) -> Option<&str> {
        match self {
            Self::Process(_, owner) => owner.as_deref(),
            Self::Service(_, origin) => origin.as_ref().map(TaskOrigin::initiator),
        }
    }

    pub(crate) fn producer(&self) -> Option<&TaskProducer> {
        match self {
            Self::Service(c, _) => c.producer.as_ref(),
            Self::Process(..) => None,
        }
    }

    pub(crate) fn origin(&self) -> Option<&TaskOrigin> {
        match self {
            Self::Service(_, origin) => origin.as_ref(),
            Self::Process(..) => None,
        }
    }
    pub(crate) fn release(&self, id: &str) {
        if let Self::Service(c, origin) = self {
            if let Some(right) = origin {
                right.revoke();
            }
            c.runs.lock().unwrap().active.remove(id);
        }
    }

    pub(crate) fn dispatch(&self, run: &TaskHandle, action: &str) -> Result<(), ()> {
        match self {
            // Each local process already owns a dedicated stop channel.
            Self::Process(tx, _) => tx
                .try_send(json!({"control":action,"run":run}))
                .map_err(|_| ()),
            Self::Service(controls, _) => controls.task(run, action),
        }
    }
}

#[derive(Default, Debug)]
struct Pending {
    stops: BTreeSet<TaskHandle>,
    cancels: VecDeque<u64>,
    changes: BTreeMap<TaskHandle, &'static str>,
}

impl Pending {
    fn empty(&self) -> bool {
        self.stops.is_empty() && self.cancels.is_empty() && self.changes.is_empty()
    }
}

/// Installed endpoint identity. A channel and its sibling on the same
/// process have different task scopes even if their display labels match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskProducer {
    pub activation: String,
    pub service: String,
}

impl From<&Provider> for TaskProducer {
    fn from(provider: &Provider) -> Self {
        Self {
            activation: provider.activation.id().into(),
            service: provider.id.clone(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Controls {
    producer: Option<TaskProducer>,
    wake: Mailbox,
    priority: Mutex<Priority>,
    closed: AtomicBool,
    pending: Mutex<Pending>,
    pub(super) runs: Mutex<Runs>,
}

// 每个连接只保留最近一轮，不等待普通请求或其他服务。
#[derive(Default, Debug)]
struct Priority {
    supported: bool,
    queued: bool,
    serial: u64,
    pending: Option<Instant>,
    state: Option<&'static str>,
    changed: bool,
}

#[derive(Default, Debug)]
pub(super) struct Runs {
    pub active: BTreeMap<String, String>,
    // Locally assigned, never reused when the service reuses a wire RPC id.
    pub tools: BTreeSet<u64>,
    serial: u64,
    reserved: bool,
}

impl Runs {
    pub(super) fn empty(&self) -> bool {
        self.active.is_empty() && self.tools.is_empty()
    }
}

pub(super) struct ToolWork(Arc<Controls>, u64);
impl Drop for ToolWork {
    fn drop(&mut self) {
        self.0.runs.lock().unwrap().tools.remove(&self.1);
    }
}

// A short idle check requires an empty ledger. A negotiated drain can
// pause intake while live tasks still need control and terminal reports.
// Neither hold ever reopens a closed transport.
pub(super) struct Hold(Arc<Controls>);
impl Drop for Hold {
    fn drop(&mut self) {
        self.0.runs.lock().unwrap().reserved = false;
    }
}

impl Controls {
    pub(super) fn tool_work(self: &Arc<Self>) -> Result<ToolWork, String> {
        let mut runs = self.runs.lock().unwrap();
        if self.closed.load(Ordering::Acquire) || runs.reserved {
            return Err("服务正在停用，不能发起新的工具调用。".into());
        }
        let id = runs.serial.checked_add(1).ok_or("工具调用计数已满。")?;
        runs.serial = id;
        runs.tools.insert(id);
        Ok(ToolWork(self.clone(), id))
    }
    pub(super) fn reserve(self: &Arc<Self>) -> Option<Hold> {
        self.reserve_intake(true)
    }
    pub(super) fn begin_drain(self: &Arc<Self>) -> Option<Hold> {
        self.reserve_intake(false)
    }
    fn reserve_intake(self: &Arc<Self>, require_idle: bool) -> Option<Hold> {
        let mut runs = self.runs.lock().unwrap();
        if self.closed.load(Ordering::Acquire) || runs.reserved || (require_idle && !runs.empty()) {
            return None;
        }
        runs.reserved = true;
        Some(Hold(self.clone()))
    }
    pub(super) fn for_provider(wake: Mailbox, provider: &Provider) -> Self {
        Self {
            producer: Some(provider.into()),
            ..Self::new(wake)
        }
    }

    pub(super) fn new(wake: Mailbox) -> Self {
        Self {
            producer: None,
            wake,
            priority: Mutex::default(),
            closed: AtomicBool::new(false),
            pending: Mutex::default(),
            runs: Default::default(),
        }
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn notify(&self) -> Result<(), ()> {
        match self.wake.try_send(Value::Null) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(()),
        }
    }

    pub(super) fn emergency(&self) {
        let mut p = self.priority.lock().unwrap();
        if p.queued {
            return;
        }
        p.queued = true;
        p.serial = p.serial.wrapping_add(1);
        p.pending = Some(Instant::now());
        p.state = Some("pending");
        p.changed = false;
        drop(p);
        let _ = self.notify();
    }

    pub(super) fn receipts(&self, enabled: bool) {
        self.priority.lock().unwrap().supported = enabled;
    }
    pub(super) fn acknowledge(&self, id: &str, accepted: bool) {
        let mut p = self.priority.lock().unwrap();
        if p.supported && !p.queued && p.pending.is_some() && p.serial.to_string() == id {
            p.pending = None;
            p.state = Some(if accepted { "received" } else { "failed" });
            p.changed = true;
        }
    }
    pub(super) fn priority_state(&self) -> Option<&'static str> {
        self.priority.lock().unwrap().state
    }
    pub(super) fn report_priority(&self, closed: bool) -> Option<&'static str> {
        let mut p = self.priority.lock().unwrap();
        if p.state == Some("pending")
            && (closed
                || p.pending
                    .is_some_and(|at| at.elapsed() >= Duration::from_secs(3)))
        {
            p.state = Some(if p.supported { "unconfirmed" } else { "legacy" });
            p.changed = true;
        }
        if std::mem::take(&mut p.changed) {
            p.state
        } else {
            None
        }
    }

    pub(super) fn cancel(&self, id: u64) {
        let mut pending = self.pending.lock().unwrap();
        let wake = pending.empty();
        pending.cancels.push_back(id);
        drop(pending);
        if wake {
            let _ = self.notify();
        }
    }

    fn task(&self, run: &TaskHandle, action: &str) -> Result<(), ()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(());
        }
        let mut pending = self.pending.lock().unwrap();
        let wake = pending.empty();
        match action {
            "stop" => {
                pending.changes.remove(run);
                pending.stops.insert(run.clone());
            }
            "pause" | "resume" if !pending.stops.contains(run) => {
                pending.changes.insert(
                    run.clone(),
                    if action == "pause" { "pause" } else { "resume" },
                );
            }
            _ => return Err(()),
        }
        drop(pending);
        if wake {
            self.notify()?;
        }
        Ok(())
    }

    pub(super) fn next(&self) -> Option<Value> {
        {
            let mut p = self.priority.lock().unwrap();
            if std::mem::take(&mut p.queued) {
                let mut frame = json!({"emergency":true});
                if p.supported {
                    frame["emergencyReceipt"] = json!(p.serial.to_string());
                }
                return Some(frame);
            }
        }
        let mut pending = self.pending.lock().unwrap();
        if let Some(run) = pending.stops.pop_first() {
            return Some(json!({"control":"stop","run":run}));
        }
        if let Some(id) = pending.cancels.pop_front() {
            return Some(json!({"cancel":id}));
        }
        pending
            .changes
            .pop_first()
            .map(|(run, action)| json!({"control":action,"run":run}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_empty_ledger_can_close_new_admissions_until_commit_or_abort() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let c = Arc::new(Controls::new(Mailbox::new(tx, mpsc::sync_channel(1).0)));
        let channel = TaskChannel::Service(c.clone(), None);
        channel.admit("first", "test", || Ok(())).unwrap();
        assert!(c.reserve().is_none());
        let wait = c.begin_drain().unwrap();
        assert!(
            channel
                .admit("other", "test", || panic!("late task"))
                .is_err()
        );
        assert!(c.begin_drain().is_none());
        channel.release("first");
        assert!(c.reserve().is_none());
        drop(wait);
        let held = c.reserve().unwrap();
        assert!(c.reserve().is_none());
        assert!(
            channel
                .admit("second", "test", || panic!("reservation bypassed"))
                .is_err()
        );
        drop(held);
        channel.admit("second", "test", || Ok(())).unwrap();
        channel.release("second");
        let held = c.reserve().unwrap();
        c.close();
        drop(held);
        assert!(
            channel
                .admit("third", "test", || panic!("closed channel reused"))
                .is_err()
        );
    }

    #[test]
    fn a_full_work_queue_never_owns_a_control_frame() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(json!({"id":3})).unwrap();
        let controls = Arc::new(Controls::new(Mailbox::new(tx, mpsc::sync_channel(1).0)));
        let channel = TaskChannel::Service(controls.clone(), None);
        controls.cancel(1);
        controls.cancel(2);
        channel
            .dispatch(&TaskHandle::Report("a".into()), "pause")
            .unwrap();
        channel
            .dispatch(&TaskHandle::Report("b".into()), "pause")
            .unwrap();
        channel
            .dispatch(&TaskHandle::Report("b".into()), "resume")
            .unwrap();
        channel
            .dispatch(&TaskHandle::Report("a".into()), "stop")
            .unwrap();
        assert!(
            channel
                .dispatch(&TaskHandle::Report("a".into()), "resume")
                .is_err()
        );
        controls.emergency();
        controls.emergency();
        assert_eq!(controls.next(), Some(json!({"emergency":true})));
        assert_eq!(controls.next(), Some(json!({"control":"stop","run":"a"})));
        assert_eq!(controls.next(), Some(json!({"cancel":1})));
        assert_eq!(controls.next(), Some(json!({"cancel":2})));
        assert_eq!(controls.next(), Some(json!({"control":"resume","run":"b"})));
        assert!(controls.next().is_none());
        assert_eq!(rx.try_recv().unwrap()["id"], 3);
        controls.cancel(3);
        assert!(rx.try_recv().unwrap().is_null());
        assert_eq!(controls.next(), Some(json!({"cancel":3})));
        assert!(rx.try_recv().is_err());
        controls.close();
        assert!(
            channel
                .dispatch(&TaskHandle::Report("b".into()), "stop")
                .is_err()
        );
    }
}
