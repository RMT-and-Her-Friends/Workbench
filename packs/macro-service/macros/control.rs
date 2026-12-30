//! Cooperative run control. Only the executing thread can acknowledge a
//! pause. The worker monitor remains live while the host is waiting for UI
//! or a plugin, and cancellation still uses the plugin's original flag.
use super::tasks::Emit;
use crate::tool_executor::{Cancelled, Checkpoint};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) fn limit(library: &Value, owner: &str, override_seconds: Option<u64>) -> u64 {
    override_seconds
        .or_else(|| {
            library["items"]
                .as_array()?
                .iter()
                .find(|item| item["id"] == owner)?["maxRunSeconds"]
                .as_u64()
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Exited,
    Stopped,
    TimedOut,
}

#[derive(Clone, Copy)]
enum Phase {
    Running,
    Pausing,
    Paused,
    Ending(End),
}

impl Phase {
    fn label(self) -> &'static str {
        match self {
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            _ => "running",
        }
    }
}

struct State {
    phase: Phase,
    individual: bool,
    global: bool,
    revision: u64,
}

pub(crate) struct RunControl {
    id: String,
    emit: Emit,
    cancelled: Arc<AtomicBool>,
    start: Instant,
    limit: Duration,
    state: Mutex<State>,
    wake: Condvar,
}

impl RunControl {
    pub(super) fn new(
        id: &str,
        cancelled: &Arc<AtomicBool>,
        seconds: u64,
        emit: &Emit,
    ) -> Arc<Self> {
        Arc::new(Self {
            id: id.into(),
            emit: emit.clone(),
            cancelled: cancelled.clone(),
            start: Instant::now(),
            limit: Duration::from_secs(seconds),
            state: Mutex::new(State {
                phase: Phase::Running,
                individual: false,
                global: false,
                revision: 0,
            }),
            wake: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn cancellation(&self) -> &AtomicBool {
        &self.cancelled
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn terminate(&self, reason: End) -> bool {
        let mut state = self.lock();
        if matches!(state.phase, Phase::Ending(_)) {
            return false;
        }
        state.phase = Phase::Ending(reason);
        self.cancelled.store(true, Ordering::Release);
        self.wake.notify_all();
        true
    }

    pub(super) fn stop(&self) -> bool {
        self.terminate(End::Stopped)
    }

    pub(crate) fn expire(&self) -> bool {
        !self.limit.is_zero() && self.start.elapsed() >= self.limit && self.terminate(End::TimedOut)
    }

    // A crash also sets cancelled. Only an explicit stop should suppress
    // errors, and a late stop must never hide a deadline that already fired.
    pub(super) fn finish(&self, result: &mut Result<Option<Value>, String>) -> End {
        self.expire();
        let mut state = self.lock();
        let end = match state.phase {
            Phase::Ending(reason) => reason,
            _ => End::Exited,
        };
        state.phase = Phase::Ending(end);
        if end == End::TimedOut {
            *result = Err(format!(
                "宏运行超时（最长 {} 秒），已停止。",
                self.limit.as_secs()
            ));
        }
        end
    }

    pub(super) fn status(&self) -> &'static str {
        self.lock().phase.label()
    }

    fn publish(&self, mut state: MutexGuard<'_, State>, phase: Phase) {
        state.phase = phase;
        state.revision += 1;
        let revision = state.revision;
        // A resume can race the worker reaching its checkpoint. Never call
        // the UI under the mutex and let it discard out-of-order events.
        drop(state);
        self.wake.notify_all();
        if !(self.emit)(
            "macro.pauseState",
            json!({"id":self.id,"state":phase.label(),"revision":revision}),
        ) {
            self.stop();
        }
    }

    pub(super) fn pause(&self, paused: bool) -> bool {
        self.set_pause(false, paused)
    }

    pub(super) fn pause_global(&self, paused: bool) -> bool {
        self.set_pause(true, paused)
    }

    fn set_pause(&self, global: bool, paused: bool) -> bool {
        let mut state = self.lock();
        if self.cancelled() || matches!(state.phase, Phase::Ending(_)) {
            return false;
        }
        let before = state.global || state.individual;
        let flag = if global {
            &mut state.global
        } else {
            &mut state.individual
        };
        if *flag == paused {
            return false;
        }
        *flag = paused;
        let paused = state.global || state.individual;
        if before == paused {
            return true;
        }
        match (state.phase, paused) {
            (Phase::Running, true) => self.publish(state, Phase::Pausing),
            (Phase::Pausing | Phase::Paused, false) => self.publish(state, Phase::Running),
            _ => return false,
        }
        true
    }

    pub(crate) fn checkpoint(&self) -> Checkpoint {
        self.expire();
        let mut paused = None;
        let mut state = self.lock();
        loop {
            if self.cancelled() {
                return Err(Cancelled);
            }
            match state.phase {
                Phase::Running => {
                    return Ok(paused.map(|start| start..Instant::now()));
                }
                Phase::Pausing => {
                    paused.get_or_insert_with(Instant::now);
                    self.publish(state, Phase::Paused);
                    state = self.lock();
                }
                Phase::Paused => {
                    // A worker crash sets the cancellation flag directly.
                    (state, _) = self
                        .wake
                        .wait_timeout(state, Duration::from_millis(30))
                        .unwrap_or_else(|e| e.into_inner());
                }
                _ => return Err(Cancelled),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::Entry,
        tool_executor::{Approval, Grants, Options, Step, ToolSession},
    };
    use std::{sync::mpsc, thread};

    fn fixture(seconds: u64) -> (Arc<RunControl>, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::channel();
        let emit: Emit = Arc::new(move |name, event| {
            assert_eq!(name, "macro.pauseState");
            crate::contract_tests::event(name, &event);
            tx.send(event).is_ok()
        });
        (RunControl::new("job", &Arc::default(), seconds, &emit), rx)
    }

    fn event(rx: &mpsc::Receiver<Value>, revision: u64, state: &str) {
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            json!({"id":"job","revision":revision,"state":state})
        );
    }

    #[test]
    fn releasing_one_pause_cannot_clear_the_other() {
        let (c, rx) = fixture(0);
        assert!(c.pause(true));
        assert!(c.pause_global(true));
        assert!(c.pause_global(false));
        event(&rx, 1, "pausing");
        assert!(rx.try_recv().is_err());
        assert_eq!(c.status(), "pausing");
        assert!(c.pause_global(true));
        assert!(c.pause(false));
        assert_eq!(c.status(), "pausing");
        assert!(c.pause_global(false));
        event(&rx, 2, "running");
    }

    #[test]
    fn only_the_worker_acknowledges_pause_and_stop_interrupts_it() {
        let (control, rx) = fixture(0);
        assert!(control.pause(true));
        assert!(!control.pause(true));
        event(&rx, 1, "pausing");
        assert!(control.pause(false));
        event(&rx, 2, "running");
        control.checkpoint().unwrap();
        assert!(control.pause(true));
        event(&rx, 3, "pausing");
        let worker = control.clone();
        let join = thread::spawn(move || worker.checkpoint());
        event(&rx, 4, "paused");
        assert!(!join.is_finished());
        assert!(control.stop());
        assert!(!control.pause(false));
        assert_eq!(join.join().unwrap().unwrap_err(), Cancelled);
        assert_eq!(control.finish(&mut Ok(None)), End::Stopped);
        assert!(!control.stop());
    }

    #[test]
    fn pausing_during_consent_blocks_the_approved_call_until_resumed() {
        let (control, rx) = fixture(0);
        let called = Arc::new(AtomicBool::default());
        let invoked = called.clone();
        let worker = control.clone();
        let join = thread::spawn(move || {
            let entry = Entry {
                spec: json!({"name":"demo","rawName":"demo","plugin":"demo","server":"demo",
                    "definition":"v1","group":"external","approval":true,"parameters":{"type":"object"}}),
                invoke: Arc::new(move |_, _| {
                    assert!(!invoked.swap(true, Ordering::AcqRel));
                    Ok(json!(42))
                }),
                remember: None,
            };
            let approval = Approval::default();
            let grants = Grants::default();
            let check = || worker.checkpoint();
            let mut session =
                ToolSession::new(&approval, &worker.cancelled, &grants, Options::default());
            session.set_checkpoint(&check);
            let report = |event: Value| {
                if let Some(ticket) = event["ticket"].as_str() {
                    assert!(worker.pause(true));
                    approval.decide(ticket, "once").unwrap();
                    assert!(approval.decide(ticket, "once").is_err());
                }
                true
            };
            session.execute(&entry, "{}", Step::new(1, 1, "demo", &report))
        });
        event(&rx, 1, "pausing");
        event(&rx, 2, "paused");
        assert!(!called.load(Ordering::Acquire));
        assert!(control.pause(false));
        event(&rx, 3, "running");
        assert_eq!(join.join().unwrap().unwrap()["result"], 42);
        assert!(called.load(Ordering::Acquire));
    }

    #[test]
    fn a_cooperative_wait_keeps_its_remaining_time_across_a_longer_pause() {
        let (control, rx) = fixture(0);
        assert!(control.pause(true));
        let worker = control.clone();
        let join = thread::spawn(move || {
            let approval = Approval::default();
            let grants = Grants::default();
            let check = || worker.checkpoint();
            let mut session =
                ToolSession::new(&approval, &worker.cancelled, &grants, Options::default());
            session.set_checkpoint(&check);
            let start = session.now();
            session.delay(Duration::from_millis(20)).unwrap();
            (session.now().duration_since(start), session.paused())
        });
        event(&rx, 1, "pausing");
        event(&rx, 2, "paused");
        thread::sleep(Duration::from_millis(45));
        assert!(control.pause(false));
        let (active, paused) = join.join().unwrap();
        assert!(active >= Duration::from_millis(20));
        assert!(paused >= Duration::from_millis(40));
    }

    #[test]
    fn deadlines_use_saved_limits_and_preserve_the_first_stop_reason() {
        let library = json!({"items":[{"id":"a","maxRunSeconds":30},{"id":"b"}]});
        assert_eq!(limit(&library, "a", None), 30);
        assert_eq!(limit(&library, "a", Some(5)), 5);
        assert_eq!(limit(&library, "a", Some(0)), 0);
        assert_eq!(limit(&library, "b", None), 0);
        let (mut control, _rx) = fixture(5);
        Arc::get_mut(&mut control).unwrap().start -= Duration::from_secs(6);
        assert!(control.expire());
        assert!(!control.expire());
        assert!(!control.stop());
        assert!(control.cancelled());
        let mut late_result = Ok(Some(json!(42)));
        assert_eq!(control.finish(&mut late_result), End::TimedOut);
        assert!(late_result.unwrap_err().contains("最长 5 秒"));
        let (mut stopped, _rx) = fixture(5);
        assert!(stopped.stop());
        Arc::get_mut(&mut stopped).unwrap().start -= Duration::from_secs(6);
        assert!(!stopped.expire());
        assert_eq!(stopped.finish(&mut Ok(None)), End::Stopped);
    }
}
