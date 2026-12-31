//! Stop and trigger-gate updates bypass the bounded macro work queue.
use crate::{
    host,
    macros::{PendingStart, Stops},
};
use serde::Deserialize;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, TrySendError},
};

#[derive(Debug)]
pub(crate) struct Message {
    pub raw: String,
    pub scope: Option<String>,
    pub services: Option<crate::native::services::Services>,
    pub start: Option<PendingStart>,
    pub(crate) cancelled: Arc<AtomicBool>,
    gate: Option<u64>,
    emergency_version: Option<u64>,
}

impl From<&str> for Message {
    fn from(raw: &str) -> Self {
        Self {
            raw: raw.into(),
            scope: None,
            services: None,
            start: None,
            cancelled: Default::default(),
            gate: None,
            emergency_version: None,
        }
    }
}

impl Message {
    pub(crate) fn cancelled(&self, request: &host::Request) -> bool {
        // These commands have already changed the safety gate or control a
        // previously accepted task. Never undo them on a page disconnect.
        self.cancelled.load(Ordering::Acquire)
            && match request.method.as_str() {
                "macro.ready"
                | "macro.triggerGate"
                | "macro.pauseTriggers"
                | "macro.stop"
                | "macro.stopAll" => false,
                "macro.record" => {
                    !matches!(request.params["op"].as_str(), Some("stop" | "discard"))
                }
                _ => true,
            }
    }
    pub(crate) fn request(&self) -> serde_json::Result<host::Request> {
        let mut request: host::Request = serde_json::from_str(&self.raw)?;
        // Only stamps taken by the inbox can authorize queued state changes.
        let (field, stamp) = match request.method.as_str() {
            "macro.triggerGate" | "macro.ready" => ("gateVersion", self.gate),
            "macro.pauseTriggers" | "macro.record" => ("emergencyVersion", self.emergency_version),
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
    #[serde(default, rename = "revisionOnly")]
    revision_only: bool,
}

#[derive(Default)]
pub(crate) struct Inbox {
    macros: Stops,
}
impl Inbox {
    pub fn new(macros: Stops) -> Self {
        Self { macros }
    }
    pub fn dispatch(
        &self,
        tx: &SyncSender<Message>,
        frame: &serde_json::Value,
        cancelled: Arc<AtomicBool>,
    ) -> Option<String> {
        let mut start = None;
        let mut gate = None;
        let mut emergency_version = None;
        if let Ok(cmd) = Command::deserialize(frame) {
            let job = cmd.params.unwrap_or_default();
            let answer = |result| Some(host::response(cmd.epoch, cmd.id, result).to_string());
            match cmd.method {
                "macro.open" if !job.revision_only => self.macros.begin_page(cmd.epoch),
                "macro.stop" => return answer(self.macros.stop(cmd.epoch, job.id)),
                "macro.stopAll" => return answer(self.macros.stop_all(cmd.epoch)),
                "macro.pauseTriggers" | "macro.record" => {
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
        match tx.try_send(Message {
            raw: frame.to_string(),
            scope: crate::native::caller_scope(frame).map(str::to_owned),
            services: crate::native::services::Services::from_frame(frame),
            cancelled,
            start,
            gate,
            emergency_version,
        }) {
            Ok(()) => None,
            Err(TrySendError::Full(msg)) => Some(host::failure(&msg.raw, "stateBusy")),
            Err(TrySendError::Disconnected(msg)) => Some(host::failure(&msg.raw, "disconnected")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    fn abandoned_work_releases_reservations_but_stop_and_gates_survive() {
        let inbox = Inbox::default();
        let (tx, rx) = sync_channel(1);
        for (method, op, skip) in [
            ("macro.run", "", true),
            ("macro.run", "", true),
            ("macro.put", "", true),
            ("macro.record", "start", true),
            ("macro.record", "stop", false),
            ("macro.record", "discard", false),
            ("macro.triggerGate", "", false),
            ("macro.pauseTriggers", "", false),
        ] {
            let flag = Arc::new(AtomicBool::new(false));
            let raw = json!({"epoch":"","id":2,"method":method,"params":{"id":"job","op":op,"blocked":true}});
            assert!(inbox.dispatch(&tx, &raw, flag.clone()).is_none());
            let message = rx.recv().unwrap();
            let request = message.request().unwrap();
            assert!(!message.cancelled(&request));
            flag.store(true, Ordering::Release);
            assert_eq!(message.cancelled(&request), skip, "{method}/{op}");
        }
    }

    #[test]
    fn queued_macro_can_be_cancelled_even_with_a_full_inbox() {
        let inbox = Inbox::default();
        let (tx, rx) = sync_channel(1);
        let send = |method: &str, id: &str| {
            inbox.dispatch(
                &tx,
                &json!({"epoch":"","id":2,"method":method,"params":{"id":id}}),
                Default::default(),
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
}
