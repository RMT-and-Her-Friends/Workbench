//! Cancellation does not enter the host FIFO. The only work under this lock
//! is registering controls or signalling them, never I/O, UI calls or joins.
use super::{RunControl, tasks::Pool};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

const STALE: &str = "运行请求已取消或过期。";

#[derive(Debug)]
pub(crate) struct PendingStart {
    id: String,
    cancelled: Arc<AtomicBool>,
}

impl PendingStart {
    pub(super) fn check(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        Ok(())
    }
}

struct Reservation {
    cancelled: Weak<AtomicBool>,
    // A picker has no macro owner and blocks every automatic launch.
    owner: Option<String>,
}

// While the host catches up, a sequence of dialogs can protect more than
// one owner. Only the latest validated message may lift those restrictions.
#[derive(Default)]
pub(super) struct Gate {
    revision: String,
    all: bool,
    owners: HashSet<String>,
}

impl Gate {
    pub(super) fn blocks(&self, owner: &str) -> bool {
        self.all || self.owners.contains(owner)
    }
}

#[derive(Default)]
struct State {
    epoch: String,
    switching: bool,
    pending: HashMap<String, Reservation>,
    live: HashMap<String, Weak<RunControl>>,
    pool: Weak<Pool>,
    recording: Weak<AtomicBool>,
    // Some(false) is an ordinary stop-all. Only an emergency pauses triggers.
    interrupt: Option<bool>,
    // Unlike the pending interrupt, this survives consumption by the host.
    emergency_version: u64,
    gate_version: u64,
    gate: Gate,
}

impl State {
    fn reserved(&self, id: &str, owner: &str, acquired: bool) -> bool {
        let mut waiting = 0;
        for (other, r) in &self.pending {
            if other == id || r.cancelled.strong_count() == 0 {
                continue;
            }
            match r.owner.as_deref() {
                None => return true,
                Some(name) if name == owner => waiting += 1,
                _ => {}
            }
        }
        if waiting == 0 {
            return false;
        }
        self.pool
            .upgrade()
            .is_none_or(|pool| waiting + usize::from(!acquired) > pool.instances.available(owner))
    }

    fn reserve(&mut self, id: &str, owner: Option<&str>) -> Result<PendingStart, String> {
        self.pending.retain(|_, p| p.cancelled.strong_count() != 0);
        self.live.retain(|_, p| p.strong_count() != 0);
        if id.is_empty() || self.pending.contains_key(id) || self.live.contains_key(id) {
            return Err("运行编号已被占用。".into());
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        self.pending.insert(
            id.to_owned(),
            Reservation {
                cancelled: Arc::downgrade(&cancelled),
                owner: owner.map(str::to_owned),
            },
        );
        Ok(PendingStart {
            id: id.to_owned(),
            cancelled,
        })
    }

    fn request_pause(&mut self) {
        self.emergency_version = self.emergency_version.wrapping_add(1);
        self.interrupt = Some(true);
    }

    fn interrupt(&mut self, emergency: bool) {
        for pending in self.pending.values().filter_map(|r| r.cancelled.upgrade()) {
            pending.store(true, Ordering::Release);
        }
        for control in self.live.values().filter_map(Weak::upgrade) {
            control.stop();
        }
        if let Some(pool) = self.pool.upgrade() {
            pool.stop_all();
        }
        let recording = self.recording.upgrade();
        if emergency || recording.is_some() {
            self.request_pause();
        } else {
            self.interrupt.get_or_insert(false);
        }
        if let Some(stop) = recording {
            stop.store(true, Ordering::Release);
        }
    }

    fn begin_page(&mut self, epoch: &str) {
        if self.epoch == epoch {
            return;
        }
        let interrupt = self.interrupt;
        self.interrupt(false);
        *self = State {
            epoch: epoch.into(),
            switching: true,
            interrupt,
            // A queued resume from an earlier page cannot clear a pause.
            emergency_version: self.emergency_version.wrapping_add(1),
            ..State::default()
        };
    }
}

#[derive(Clone, Default)]
pub(crate) struct Stops {
    state: Arc<Mutex<State>>,
    // 仅串行发布暂停文件，绝不让停止信号、任务登记或标准输入等待磁盘。
    // 记住最近一次已落盘的急停序号，迟到的急停写入不能覆盖之后的明确恢复。
    published: Arc<Mutex<Option<u64>>>,
}

impl Stops {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn current(&self, epoch: &str) -> Result<MutexGuard<'_, State>, String> {
        let state = self.lock();
        if epoch != state.epoch {
            return Err(STALE.into());
        }
        Ok(state)
    }

    // Freeze the old page before the host pumps the queue again. A full
    // queue can delay reload, but cannot leave the old scheduler running.
    pub(crate) fn begin_page(&self, epoch: &str) {
        self.lock().begin_page(epoch);
    }

    pub(super) fn bind(&self, epoch: &str, pool: &Arc<Pool>) {
        let mut state = self.lock();
        if state.switching && state.epoch != epoch {
            // A newer page has already queued its open behind this one.
            return;
        }
        state.begin_page(epoch);
        state.pool = Arc::downgrade(pool);
        state.switching = false;
    }

    #[cfg(windows)]
    pub(super) fn recording(&self, flag: Option<&Arc<AtomicBool>>) {
        let mut state = self.lock();
        state.recording = flag.map(Arc::downgrade).unwrap_or_default();
        if let Some(flag) = flag
            && (state.switching || state.interrupt.is_some())
        {
            flag.store(true, Ordering::Release);
            if !state.switching {
                state.request_pause();
            }
        }
    }

    pub(crate) fn reserve(
        &self,
        epoch: &str,
        id: &str,
        owner: Option<&str>,
    ) -> Result<PendingStart, String> {
        self.current(epoch)?.reserve(id, owner)
    }

    pub(super) fn automatic(&self, id: &str, owner: &str) -> Result<PendingStart, &'static str> {
        let mut state = self.lock();
        if state.switching {
            return Err("工作台正在重新加载");
        }
        if state.interrupt.is_some() {
            return Err("已收到全部停止请求");
        }
        if state.gate.blocks(owner) {
            return Err("编辑器暂不允许自动运行");
        }
        if state.reserved(id, owner, false) {
            return Err("同一宏或窗口选择正在等待启动");
        }
        state
            .reserve(id, Some(owner))
            .map_err(|_| "运行编号已被占用")
    }

    // The queued request owns the cancellation flag until we atomically
    // replace it with the actual worker control. A rejected send drops the
    // only strong handle, and a reused ID cannot consume an older reservation.
    pub(super) fn activate(
        &self,
        pending: PendingStart,
        id: &str,
        control: &Arc<RunControl>,
        automatic: bool,
    ) -> Result<(), String> {
        let mut state = self.lock();
        let reservation = state.pending.get(id).ok_or(STALE)?;
        if state.switching
            || pending.id != id
            || pending.cancelled.load(Ordering::Acquire)
            || !reservation
                .cancelled
                .ptr_eq(&Arc::downgrade(&pending.cancelled))
            || (automatic
                && (state.interrupt.is_some()
                    || reservation.owner.as_deref().is_none_or(|owner| {
                        state.gate.blocks(owner) || state.reserved(id, owner, true)
                    })))
        {
            return Err(STALE.into());
        }
        state.pending.remove(id);
        state.live.insert(id.into(), Arc::downgrade(control));
        Ok(())
    }

    pub(crate) fn stop(&self, epoch: &str, id: &str) -> Result<Value, String> {
        let state = self.current(epoch)?;
        if let Some(flag) = state.pending.get(id).and_then(|r| r.cancelled.upgrade()) {
            flag.store(true, Ordering::Release);
        } else if let Some(control) = state.live.get(id).and_then(Weak::upgrade) {
            if control.stop()
                && let Some(pool) = state.pool.upgrade()
            {
                pool.stop_descendants(id);
            }
        } else {
            state.pool.upgrade().ok_or(STALE)?.stop(id)?;
        }
        Ok(Value::Null)
    }

    pub(crate) fn stop_all(&self, epoch: &str) -> Result<Value, String> {
        self.current(epoch)?.interrupt(false);
        Ok(Value::Null)
    }

    pub(crate) fn emergency(&self) -> u64 {
        let mut state = self.lock();
        state.interrupt(true);
        state.emergency_version
    }

    pub(super) fn publish_pause(
        &self,
        file: &std::path::Path,
        paused: bool,
        emergency: Option<u64>,
    ) -> rmt_runtime::Result<bool> {
        let mut published = self.published.lock().unwrap_or_else(|e| e.into_inner());
        let version = {
            let state = self.lock();
            if let Some(request) = emergency {
                if *published == Some(request) {
                    return Ok(true);
                }
                if request != state.emergency_version {
                    return Ok(false);
                }
            }
            // 调度器核对恢复序号之后，急停仍可能先取得发布锁。
            if !paused && state.interrupt == Some(true) {
                return Ok(false);
            }
            state.emergency_version
        };
        rmt_runtime::storage::write(file, if paused { b"true" } else { b"false" })?;
        *published = Some(version);
        Ok(true)
    }

    pub(super) fn take_interrupt(&self) -> Option<bool> {
        self.lock().interrupt.take()
    }

    pub(crate) fn emergency_version(&self, epoch: &str) -> Option<u64> {
        Some(self.current(epoch).ok()?.emergency_version)
    }

    pub(super) fn can_resume(&self, version: Option<u64>) -> bool {
        let state = self.lock();
        !state.switching && Some(state.emergency_version) == version
    }

    // A new blocking condition takes effect on the WebView thread. Only
    // the host, after checking the saved revision, may lift it. An older
    // unblock waiting in a congested FIFO cannot reopen a newer dialog.
    pub(crate) fn gate(
        &self,
        epoch: &str,
        revision: Option<&str>,
        blocked: bool,
        owner: Option<&str>,
    ) -> u64 {
        let Ok(mut state) = self.current(epoch) else {
            return 0;
        };
        // A timer can expire before this very message is dequeued. Keep
        // unrelated owners live only on an already verified revision.
        if state.gate_version == 0 || revision != Some(state.gate.revision.as_str()) {
            state.gate.all = true;
        } else if blocked && !state.gate.all {
            match owner {
                Some(id) if !id.is_empty() => {
                    state.gate.owners.insert(id.to_owned());
                }
                _ => state.gate.all = true,
            }
        }
        state.gate_version += 1;
        state.gate_version
    }

    pub(super) fn apply_gate(
        &self,
        version: u64,
        revision: &str,
        block_all: bool,
        owner: Option<&str>,
    ) -> Option<Gate> {
        let mut state = self.lock();
        if state.switching || version == 0 || state.gate_version != version {
            return None;
        }
        let next = Gate {
            revision: revision.to_owned(),
            all: block_all,
            owners: owner.map(str::to_owned).into_iter().collect(),
        };
        // The previous gate already includes any newly opened dialog. Clear
        // only the affected owners' pending gestures and samples on release.
        let mut affected = std::mem::replace(&mut state.gate, next);
        affected.all |= block_all;
        Some(affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::{
        End,
        tasks::{Emit, tests::register},
    };

    fn control(id: &str) -> Arc<RunControl> {
        let emit: Emit = Arc::new(|_, _| true);
        RunControl::new(id, &Arc::new(AtomicBool::new(false)), 0, &emit)
    }

    fn active(stops: &Stops, id: &str) -> Arc<RunControl> {
        let pending = stops.reserve("page", id, Some(id)).unwrap();
        let control = control(id);
        stops.activate(pending, id, &control, false).unwrap();
        control
    }

    #[test]
    fn immediate_stop_is_scoped_to_the_page_and_the_live_cancellation_tree() {
        let pool = Arc::new(Pool::default());
        let stops = Stops::default();
        stops.bind("page", &pool);
        let root = active(&stops, "root");
        let other = active(&stops, "other");
        let child = register(&pool, "child", &["root"]);
        let detached = register(&pool, "detached", &[]);
        assert!(stops.stop("old", "root").is_err());
        assert!(stops.stop_all("old").is_err());
        assert!(!root.cancelled());
        stops.stop("page", "root").unwrap();
        assert!(root.cancelled());
        assert!(child.load(Ordering::Acquire));
        assert!(!detached.load(Ordering::Acquire));
        assert!(!other.cancelled());
        let survivor = register(&pool, "survivor", &["other"]);
        assert_eq!(other.finish(&mut Ok(None)), End::Exited);
        stops.stop("page", "other").unwrap();
        assert!(!survivor.load(Ordering::Acquire));
        stops.stop("page", "detached").unwrap();
        assert!(detached.load(Ordering::Acquire));
        stops.stop_all("page").unwrap();
        assert!(survivor.load(Ordering::Acquire));
        assert_eq!(stops.take_interrupt(), Some(false));
    }

    #[test]
    fn cancellation_covers_the_queue_preflight_and_live_workers_without_an_ipc_tick() {
        let pool = Arc::new(Pool::default());
        let stops = Stops::default();
        stops.bind("page", &pool);
        let live = active(&stops, "live");
        let detached = register(&pool, "detached", &[]);
        let pending = stops.reserve("page", "cancel", Some("cancel")).unwrap();
        stops.stop("page", "cancel").unwrap();
        assert!(
            stops
                .activate(pending, "cancel", &control("cancel"), false)
                .is_err()
        );
        assert!(!live.cancelled());
        let queued = stops.reserve("page", "waiting", Some("waiting")).unwrap();
        let automatic = stops.automatic("trigger", "m").unwrap();
        let interrupt = stops.clone();
        std::thread::spawn(move || interrupt.emergency())
            .join()
            .unwrap();
        assert!(live.cancelled());
        assert!(detached.load(Ordering::Acquire));
        assert!(stops.automatic("late", "m").is_err());
        assert_eq!(stops.take_interrupt(), Some(true));
        assert!(
            stops
                .activate(queued, "waiting", &control("waiting"), false)
                .is_err()
        );
        assert!(
            stops
                .activate(automatic, "trigger", &control("trigger"), true)
                .is_err()
        );
        // A new explicit start after cancellation is valid, as is reuse of
        // the ID of a request that was never enqueued.
        drop(stops.reserve("page", "rejected", None).unwrap());
        let next = active(&stops, "rejected");
        let old = stops.reserve("page", "reload", None).unwrap();
        stops.bind("next", &pool);
        assert!(next.cancelled());
        assert!(
            stops
                .activate(old, "reload", &control("reload"), false)
                .is_err()
        );
    }

    #[test]
    fn a_queued_unblock_cannot_override_a_later_dialog_or_dirty_edit() {
        let stops = Stops::default();
        let pending = stops.automatic("earlier", "m").unwrap();
        let stale = stops.gate("", Some("r"), false, None);
        let block = stops.gate("", Some("r"), true, None);
        assert!(stops.apply_gate(stale, "r", false, None).is_none());
        assert!(stops.automatic("blocked", "m").is_err());
        assert!(
            stops
                .activate(pending, "earlier", &control("earlier"), true)
                .is_err()
        );
        assert!(stops.apply_gate(block, "r", true, None).is_some());
        assert!(stops.reserve("", "manual", Some("m")).is_ok());
        let next = stops.gate("", Some("r"), false, None);
        assert!(stops.automatic("wait", "m").is_err());
        assert!(stops.apply_gate(next, "r", false, None).is_some());
        assert!(stops.automatic("new", "m").is_ok());
    }

    #[test]
    fn editing_a_trigger_only_blocks_its_owner_even_before_the_host_dequeues_the_gate() {
        let stops = Stops::default();
        let ready = stops.gate("", Some("r"), false, None);
        stops.apply_gate(ready, "r", false, None).unwrap();
        let a = stops.automatic("timer-a", "a").unwrap();
        let b = stops.automatic("timer-b", "b").unwrap();
        let editing = stops.gate("", Some("r"), true, Some("b"));
        // Both runs were already in preflight when the dialog opened.
        stops
            .activate(a, "timer-a", &control("timer-a"), true)
            .unwrap();
        assert!(
            stops
                .activate(b, "timer-b", &control("timer-b"), true)
                .is_err()
        );
        assert!(stops.automatic("next-a", "a").is_ok());
        assert!(stops.automatic("next-b", "b").is_err());
        let affected = stops.apply_gate(editing, "r", false, Some("b")).unwrap();
        assert!(!affected.blocks("a") && affected.blocks("b"));
        assert!(stops.automatic("next-a", "a").is_ok());
        assert!(stops.automatic("next-b", "b").is_err());

        // A queued close must not unblock a later dialog. Retain the old
        // restriction too until the host validates the newest transition.
        let close = stops.gate("", Some("r"), false, None);
        let switch = stops.gate("", Some("r"), true, Some("c"));
        assert!(stops.apply_gate(close, "r", false, None).is_none());
        assert!(stops.automatic("next-a", "a").is_ok());
        assert!(stops.automatic("next-b", "b").is_err());
        assert!(stops.automatic("next-c", "c").is_err());
        let affected = stops.apply_gate(switch, "r", false, Some("c")).unwrap();
        assert!(!affected.blocks("a") && affected.blocks("b") && affected.blocks("c"));
        assert!(stops.automatic("next-b", "b").is_ok());
        assert!(stops.automatic("next-c", "c").is_err());

        // Global locks and unverified revisions take priority over a draft.
        stops.gate("", Some("r"), true, None);
        let retry = stops.gate("", Some("r"), true, Some("c"));
        assert!(stops.automatic("held", "a").is_err());
        stops.apply_gate(retry, "r", false, Some("c")).unwrap();
        assert!(stops.automatic("next-a", "a").is_ok());
        stops.gate("", Some("changed"), true, Some("c"));
        assert!(stops.automatic("held", "a").is_err());
    }

    #[test]
    fn reload_freezes_old_runs_and_keeps_the_new_gate_and_pending_requests() {
        let pool = Arc::new(Pool::default());
        let stops = Stops::default();
        stops.bind("page", &pool);
        let live = active(&stops, "live");
        let child = register(&pool, "child", &["live"]);
        stops.begin_page("page");
        assert!(!live.cancelled());
        stops.begin_page("next");
        assert!(live.cancelled() && child.load(Ordering::Acquire));
        assert!(stops.automatic("stale", "m").is_err());
        assert!(stops.reserve("page", "old", None).is_err());
        let version = stops.gate("next", Some("r"), true, None);
        let pending = stops.reserve("next", "queued", Some("m")).unwrap();
        // Simulate a retried open and an older page still in the queue.
        stops.begin_page("next");
        stops.bind("page", &pool);
        assert!(stops.automatic("stale", "m").is_err());
        stops.bind("next", &pool);
        assert!(stops.apply_gate(version, "r", true, None).is_some());
        assert!(stops.automatic("blocked", "other").is_err());
        assert!(
            stops
                .activate(pending, "queued", &control("queued"), false)
                .is_ok()
        );
    }

    #[test]
    fn pending_manual_runs_and_pickers_preempt_automatic_starts_in_preflight() {
        let stops = Stops::default();
        let ticket = stops.automatic("auto", "m").unwrap();
        let manual = stops.reserve("", "manual", Some("m")).unwrap();
        assert!(
            stops
                .activate(ticket, "auto", &control("auto"), true)
                .is_err()
        );
        assert!(stops.automatic("same", "m").is_err());
        assert!(stops.automatic("other", "other").is_ok());
        drop(manual);
        let picker = stops.reserve("", "picker", None).unwrap();
        assert!(stops.automatic("any", "other").is_err());
        drop(picker);
        assert!(stops.automatic("later", "m").is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn stop_all_signals_the_recorder_and_keeps_triggers_paused() {
        let stops = Stops::default();
        let flag = Arc::new(AtomicBool::new(false));
        stops.recording(Some(&flag));
        stops.stop_all("").unwrap();
        assert!(flag.load(Ordering::Acquire));
        assert_eq!(stops.take_interrupt(), Some(true));
        stops.recording(None);
        stops.stop_all("").unwrap();
        assert_eq!(stops.take_interrupt(), Some(false));
    }
}
