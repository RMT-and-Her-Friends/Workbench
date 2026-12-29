//! The WebView owns only weak cancellation handles. The queued message and
//! then the running agent own the same flag, including during startup.
use crate::{
    host,
    macros::{PendingStart, Stops},
};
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
    pub start: Option<PendingStart>,
    gate: Option<u64>,
    emergency_version: Option<u64>,
    pub stop: Option<Arc<AtomicBool>>,
}

impl From<&str> for Message {
    fn from(raw: &str) -> Self {
        Self {
            raw: raw.into(),
            stop: None,
            start: None,
            gate: None,
            emergency_version: None,
        }
    }
}

impl Message {
    pub(crate) fn request(&self) -> serde_json::Result<host::Request> {
        let mut request: host::Request = serde_json::from_str(&self.raw)?;
        // Only stamps taken by the inbox can authorize queued state changes.
        let (field, stamp) = match request.method.as_str() {
            "macro.triggerGate" | "macro.ready" => ("gateVersion", self.gate),
            "macro.pauseTriggers" => ("emergencyVersion", self.emergency_version),
            _ => return Ok(request),
        };
        if let Some(params) = request.params.as_object_mut() {
            params.remove(field);
            if let Some(version) = stamp {
                params.insert(field.into(), json!(version));
            }
        }
        Ok(request)
    }
}

#[derive(Deserialize)]
struct Command<'a> {
    epoch: &'a str,
    id: u64,
    method: &'a str,
    #[serde(borrow)]
    params: Option<Job<'a>>,
}

#[derive(Deserialize, Default)]
struct Job<'a> {
    #[serde(default)]
    id: &'a str,
    #[serde(default)]
    blocked: Option<bool>,
    #[serde(default)]
    revision: Option<&'a str>,
    #[serde(default, rename = "macroId")]
    macro_id: Option<&'a str>,
}

#[derive(Default)]
pub(crate) struct Inbox {
    chats: RefCell<HashMap<(String, String), Weak<AtomicBool>>>,
    macros: Stops,
}
impl Inbox {
    pub fn new(macros: Stops) -> Self {
        Self {
            macros,
            ..Self::default()
        }
    }
    // Lifecycle bookkeeping and cancellation bypass the FIFO. Never run an operation, send
    // model data or wait for a worker on the UI thread.
    pub fn dispatch(&self, tx: &SyncSender<Message>, raw: &str) -> Option<String> {
        let mut stop = None;
        let mut start = None;
        let mut gate = None;
        let mut emergency_version = None;
        if (raw.contains(r#""macro."#)
            || raw.contains(r#""ai.open""#)
            || raw.contains(r#""ai.history""#)
            || raw.contains(r#""tools.catalog""#))
            && let Ok(cmd) = serde_json::from_str::<Command>(raw)
        {
            let job = cmd.params.unwrap_or_default();
            let answer = |result| Some(host::response(cmd.epoch, cmd.id, result).to_string());
            match cmd.method {
                "macro.open" | "ai.open" | "ai.history" | "tools.catalog" => {
                    self.macros.begin_page(cmd.epoch);
                    self.chats.borrow_mut().retain(|(epoch, _), flag| {
                        if epoch == cmd.epoch {
                            return true;
                        }
                        if let Some(flag) = flag.upgrade() {
                            flag.store(true, Ordering::Release);
                        }
                        false
                    });
                }
                "macro.stop" => return answer(self.macros.stop(cmd.epoch, job.id)),
                "macro.stopAll" => return answer(self.macros.stop_all(cmd.epoch)),
                "macro.pauseTriggers" => {
                    emergency_version = self.macros.emergency_version(cmd.epoch);
                }
                "macro.run" | "macro.windows" | "macro.controls" | "macro.locate" => {
                    match self.macros.reserve(
                        cmd.epoch,
                        job.id,
                        if cmd.method == "macro.run" {
                            job.macro_id
                        } else {
                            None
                        },
                    ) {
                        Ok(pending) => start = Some(pending),
                        Err(e) => return answer(Err(e)),
                    }
                }
                "macro.triggerGate" | "macro.ready" => {
                    gate = job.blocked.map(|blocked| {
                        self.macros
                            .gate(cmd.epoch, job.revision, blocked, job.macro_id)
                    });
                }
                _ => {}
            }
        }
        if (raw.contains(r#""ai.generate""#) || raw.contains(r#""ai.stop""#))
            && let Ok(cmd) = serde_json::from_str::<Command>(raw)
            && let Some(job) = cmd.params
            && crate::domain::valid_id(job.id)
        {
            let key = (cmd.epoch.to_owned(), job.id.to_owned());
            let mut live = self.chats.borrow_mut();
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
                    // A completed generation already owns its ai.done event.
                    // A late stop must not replace it with a synthetic stop.
                    if flag.swap(true, Ordering::AcqRel) {
                        return Some(
                            host::response(cmd.epoch, cmd.id, Ok(json!({"settled":true})))
                                .to_string(),
                        );
                    }
                    return Some(json!({"epoch":cmd.epoch,"id":cmd.id,"value":null}).to_string());
                }
                _ => {}
            }
        }
        match tx.try_send(Message {
            raw: raw.into(),
            stop,
            start,
            gate,
            emergency_version,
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
    fn queued_macro_can_be_cancelled_even_with_a_full_inbox() {
        let inbox = Inbox::default();
        let (tx, rx) = sync_channel(1);
        let send = |method: &str, id: &str| {
            inbox.dispatch(
                &tx,
                &json!({"epoch":"","id":2,"method":method,"params":{"id":id}}).to_string(),
            )
        };
        assert!(send("macro.run", "first").is_none());
        assert!(send("macro.run", "second").unwrap().contains("stateBusy"));
        assert!(send("macro.stop", "first").unwrap().contains("value"));
        assert!(send("macro.stopAll", "").unwrap().contains("value"));
        drop(rx.recv().unwrap());
        assert!(send("macro.run", "second").is_none());
        assert!(rx.recv().unwrap().start.is_some());
    }

    #[test]
    fn stop_does_not_override_an_already_settled_generation() {
        let inbox = Inbox::default();
        let (tx, rx) = sync_channel(1);
        let send = |method: &str| {
            inbox.dispatch(
                &tx,
                &json!({
                    "epoch":"page","id":2,"method":method,
                    "params":{"id":"10000000-0000-4000-8000-000000000001"}
                })
                .to_string(),
            )
        };
        assert!(send("ai.generate").is_none());
        let flag = rx.recv().unwrap().stop.unwrap();
        assert!(!flag.swap(true, Ordering::AcqRel));
        let reply = send("ai.stop").unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&reply).unwrap()["value"]["settled"],
            true
        );
    }

    #[test]
    fn stop_reaches_only_the_selected_generation_even_when_full() {
        let stops = Inbox::default();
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
