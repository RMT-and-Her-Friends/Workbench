//! The WebView owns only weak cancellation handles. The queued message and
//! then the running agent own the same flag, including during startup.
use crate::host;
use serde::Deserialize;
use serde_json::json;
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError},
    },
};

#[derive(Debug)]
pub(crate) struct Message {
    pub raw: String,
    pub stop: Option<Arc<AtomicBool>>,
}

impl From<&str> for Message {
    fn from(raw: &str) -> Self {
        Self {
            raw: raw.into(),
            stop: None,
        }
    }
}

#[derive(Deserialize)]
struct Command<'a> {
    epoch: &'a str,
    id: u64,
    method: &'a str,
    #[serde(borrow)]
    params: Job<'a>,
}

#[derive(Deserialize)]
struct Job<'a> {
    id: &'a str,
}

#[derive(Default)]
pub(crate) struct ChatStops(RefCell<HashMap<(String, String), Weak<AtomicBool>>>);

impl ChatStops {
    // Only cancellation can bypass the FIFO. Never run an operation, send
    // model data or wait for a worker on the UI thread.
    pub fn dispatch(&self, tx: &SyncSender<Message>, raw: &str) -> Option<String> {
        let mut stop = None;
        if (raw.contains(r#""ai.generate""#) || raw.contains(r#""ai.stop""#))
            && let Ok(cmd) = serde_json::from_str::<Command>(raw)
            && super::valid_id(cmd.params.id)
        {
            let key = (cmd.epoch.to_owned(), cmd.params.id.to_owned());
            let mut live = self.0.borrow_mut();
            live.retain(|_, weak| weak.strong_count() > 0);
            let existing = live.get(&key).and_then(Weak::upgrade);
            match (cmd.method, existing) {
                ("ai.generate", existing) => {
                    if existing.is_some_and(|flag| !flag.load(Ordering::Acquire)) {
                        return Some(host::failure(raw, "stateBusy"));
                    }
                    let flag = Arc::new(AtomicBool::new(false));
                    live.insert(key, Arc::downgrade(&flag));
                    stop = Some(flag);
                }
                ("ai.stop", Some(flag)) => {
                    flag.store(true, Ordering::Release);
                    return Some(json!({"epoch":cmd.epoch,"id":cmd.id,"value":null}).to_string());
                }
                _ => {}
            }
        }
        match tx.try_send(Message {
            raw: raw.into(),
            stop,
        }) {
            Ok(()) => None,
            Err(TrySendError::Full(_)) => Some(host::failure(raw, "stateBusy")),
            Err(TrySendError::Disconnected(_)) => Some(host::failure(raw, "disconnected")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    fn stop_reaches_only_the_selected_generation_even_when_full() {
        let stops = ChatStops::default();
        let (tx, rx) = sync_channel(1);
        let command = |epoch: &str, method: &str| {
            json!({
                "epoch":epoch,"id":7,"method":method,
                "params":{"id":"10000000-0000-4000-8000-000000000001"}
            })
            .to_string()
        };
        assert!(stops.dispatch(&tx, &command("a", "ai.generate")).is_none());
        let active = rx.recv().unwrap().stop.unwrap();
        assert!(stops.dispatch(&tx, &command("b", "ai.generate")).is_none());
        for epoch in ["b", "a"] {
            let reply = stops.dispatch(&tx, &command(epoch, "ai.stop")).unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&reply).unwrap(),
                json!({"epoch":epoch,"id":7,"value":null})
            );
            assert_eq!(active.load(Ordering::Acquire), epoch == "a");
        }
        assert!(rx.recv().unwrap().stop.unwrap().load(Ordering::Acquire));
    }
}
