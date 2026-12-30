//! One priority mailbox per stdio connection. The ordinary queue carries
//! only a nonblocking wakeup, never the control itself. Only the pipe writer
//! serializes frames, so control cannot split an in-progress JSON line.
use super::*;
use rmt_protocol::tasks::TaskHandle;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug)]
pub(crate) enum TaskChannel {
    Process(Sender),
    Service(Arc<Controls>),
}

impl From<Sender> for TaskChannel {
    fn from(tx: Sender) -> Self {
        Self::Process(tx)
    }
}

impl TaskChannel {
    // Receipts are ordinary bounded replies. Emergency and stop always
    // overtake them. A lost receipt is resolved by querying the same key.
    pub(crate) fn reply(&self, frame: Value) {
        let tx = match self {
            Self::Process(tx) => tx,
            Self::Service(c) => &c.wake,
        };
        let _ = tx.try_send(frame);
    }

    pub(crate) fn open(&self) -> bool {
        match self {
            Self::Process(_) => true,
            Self::Service(c) => !c.closed.load(Ordering::Acquire),
        }
    }
    // The task ledger acknowledges accepted routes. Do not count raw,
    // duplicated, late or malformed task frames as running work.
    pub(crate) fn accepted(&self, started: bool) {
        if let Self::Service(c) = self {
            if started {
                c.runs.fetch_add(1, Ordering::AcqRel);
            } else {
                c.runs.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }

    pub(crate) fn dispatch(&self, run: &TaskHandle, action: &str) -> Result<(), ()> {
        match self {
            // Each local process already owns a dedicated stop channel.
            Self::Process(tx) => tx
                .try_send(json!({"control":action,"run":run}))
                .map_err(|_| ()),
            Self::Service(controls) => controls.task(run, action),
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

#[derive(Debug)]
pub(crate) struct Controls {
    wake: Sender,
    emergency: AtomicBool,
    closed: AtomicBool,
    pending: Mutex<Pending>,
    pub(super) runs: std::sync::atomic::AtomicUsize,
}

impl Controls {
    pub(super) fn new(wake: Sender) -> Self {
        Self {
            wake,
            emergency: AtomicBool::new(false),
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
        if !self.emergency.swap(true, Ordering::AcqRel) {
            let _ = self.notify();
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
        if self.emergency.swap(false, Ordering::AcqRel) {
            return Some(json!({"emergency":true}));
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
    fn a_full_work_queue_never_owns_a_control_frame() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(json!({"id":3})).unwrap();
        let controls = Arc::new(Controls::new(tx));
        let channel = TaskChannel::Service(controls.clone());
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
