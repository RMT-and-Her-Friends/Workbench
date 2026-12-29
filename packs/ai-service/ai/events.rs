//! A turn is observable only after the durable admission receipt. A stop
//! closes an admitted stream independently of network shutdown. The worker
//! may still be unwinding a blocked read or an in-flight tool request.
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(PartialEq)]
enum Phase {
    Queued,
    Active,
    Closed,
}

pub(crate) struct GenerationEvents {
    pub cancelled: Arc<AtomicBool>,
    phase: Mutex<Phase>,
    epoch: String,
    id: String,
    emit: Box<dyn Fn(Value) -> bool + Send + Sync>,
}

impl GenerationEvents {
    pub fn new(
        epoch: &str,
        id: &str,
        emit: impl Fn(Value) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            cancelled: Arc::default(),
            phase: Mutex::new(Phase::Queued),
            epoch: epoch.into(),
            id: id.into(),
            emit: Box::new(emit),
        }
    }

    // Called only after the stream snapshot exists AND the receipt was sent.
    // A stop racing the disk commit must publish after those two steps.
    pub fn admit(&self) {
        let mut phase = self.phase.lock().unwrap();
        if *phase != Phase::Queued {
            return;
        }
        if self.cancelled.load(Ordering::Acquire) {
            *phase = Phase::Closed;
            self.send("ai.done", json!({"stopped":true}));
        } else {
            *phase = Phase::Active;
        }
    }

    // Return whether the generation had already been stopped or settled.
    pub fn stop(&self) -> bool {
        let mut phase = self.phase.lock().unwrap();
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return true;
        }
        if *phase == Phase::Active {
            *phase = Phase::Closed;
            self.send("ai.done", json!({"stopped":true}));
        }
        false
    }

    // The completion proof can bind a retry to its recipient. Never install
    // it for a response that lost the race against Stop or reconfiguration.
    pub fn finish(&self, data: Value, commit: impl FnOnce()) -> bool {
        let mut phase = self.phase.lock().unwrap();
        if *phase != Phase::Active {
            return false;
        }
        *phase = Phase::Closed;
        self.cancelled.store(true, Ordering::Release);
        commit();
        self.send("ai.done", data)
    }

    pub fn publish(&self, name: &str, data: Value) -> bool {
        // Include emission in the critical section so the terminal frame
        // cannot overtake a delta that has already passed its check.
        let phase = self.phase.lock().unwrap();
        *phase == Phase::Active && self.send(name, data)
    }

    fn send(&self, name: &str, mut data: Value) -> bool {
        data["id"] = json!(self.id);
        (self.emit)(json!({"epoch":self.epoch,"event":name,"data":data}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_model_completion_publish_one_ordered_terminal_event() {
        let interrupted = json!({"stopped":true,"error":"settings changed"});
        let completed = json!({"error":null});
        for (first, second) in [(&interrupted, &completed), (&completed, &interrupted)] {
            let (tx, rx) = std::sync::mpsc::channel();
            let events = GenerationEvents::new("page", "job", move |v| tx.send(v).is_ok());
            events.admit();
            assert!(events.publish("ai.delta", json!({"text":"partial"})));
            assert!(events.finish(first.clone(), || {}));
            assert!(events.cancelled.load(Ordering::Acquire));
            assert!(!events.finish(second.clone(), || panic!("late completion")));
            assert!(!events.publish("ai.delta", json!({"text":"late"})));
            assert!(!events.publish("ai.tool", json!({})));
            assert!(events.stop());
            let mut expected = first.clone();
            expected["id"] = json!("job");
            assert_eq!(rx.try_recv().unwrap()["event"], "ai.delta");
            assert_eq!(
                rx.try_recv().unwrap(),
                json!({"epoch":"page","event":"ai.done","data":expected})
            );
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn stop_before_or_after_admission_closes_once_without_a_network_response() {
        for during_commit in [false, true] {
            let (tx, rx) = std::sync::mpsc::channel();
            let events = GenerationEvents::new("page", "job", move |v| tx.send(v).is_ok());
            assert!(!events.publish("ai.delta", json!({"text":"early"})));
            if !during_commit {
                events.admit();
            }
            assert!(!events.stop());
            if during_commit {
                assert!(rx.try_recv().is_err());
                events.admit();
            }
            assert_eq!(
                rx.try_recv().unwrap()["data"],
                json!({"id":"job","stopped":true})
            );
            assert!(events.stop());
            assert!(!events.publish("ai.delta", json!({"text":"late"})));
            assert!(!events.finish(json!({"error":null}), || panic!("late recipient proof")));
            assert!(rx.try_recv().is_err());
        }
    }
}
