//! Read notifications in wire order. rmcp schedules client callbacks separately,
//! so an immediately following tool reply can otherwise clear the call's trace.
#![allow(deprecated)] // rmcp still supports notifications/message on stdio.
use crate::journal;
use rmcp::{
    RoleClient,
    model::{JsonRpcMessage, LoggingLevel, LoggingMessageNotificationParam, ServerNotification},
    service::RxJsonRpcMessage,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub(super) fn label(text: &str, limit: usize) -> String {
    text.chars()
        .take(limit)
        .map(|c| match c {
            '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            _ if c.is_control() => ' ',
            _ => c,
        })
        .collect()
}

pub(super) struct SessionLog {
    identity: Value,
    calls: Mutex<Vec<CallTrace>>,
}

pub(super) type CallTrace = Arc<(String, String)>;
pub(super) struct Call(Arc<SessionLog>, CallTrace);

impl Drop for Call {
    fn drop(&mut self) {
        let mut calls = self.0.calls.lock().unwrap();
        if let Some(index) = calls.iter().position(|call| Arc::ptr_eq(call, &self.1)) {
            calls.swap_remove(index);
        }
    }
}

impl SessionLog {
    pub fn new(plugin: &str, server: &str, pid: u32) -> Self {
        Self {
            identity: json!({"plugin":plugin,"server":label(server, 160),"pid":pid}),
            calls: Mutex::default(),
        }
    }

    pub fn calling(self: &Arc<Self>, trace: &CallTrace) -> Call {
        self.calls.lock().unwrap().push(trace.clone());
        Call(self.clone(), trace.clone())
    }

    pub(super) fn trace(&self) -> (String, String) {
        // Notifications have no request ID. Never accept a plugin-supplied
        // trace or guess between concurrent callers of a shared service.
        match self.calls.lock().unwrap().as_slice() {
            [trace] => trace.as_ref().clone(),
            _ => Default::default(),
        }
    }

    pub fn event(&self, level: &str, message: &str) {
        let (id, owner) = self.trace();
        let _scope = crate::trace::enter_macro(&owner);
        journal::record("mcp", level, &id, message, self.identity.clone());
    }

    pub fn observe(&self, message: &RxJsonRpcMessage<RoleClient>) {
        if let JsonRpcMessage::Notification(n) = message
            && let ServerNotification::LoggingMessageNotification(log) = &n.notification
        {
            let (level, text, detail) = self.custom(&log.params);
            let (id, owner) = self.trace();
            let _scope = crate::trace::enter_macro(&owner);
            journal::record("plugin", level, &id, &text, detail);
        }
    }

    fn custom(&self, params: &LoggingMessageNotificationParam) -> (&'static str, String, Value) {
        use LoggingLevel::*;
        let level = match params.level {
            Debug => "debug",
            Info | Notice => "info",
            Warning => "warn",
            Error | Critical | Alert | Emergency => "error",
        };
        let mut detail = self.identity.clone();
        detail["event"] = json!("notifications/message");
        if let Some(logger) = &params.logger {
            detail["logger"] = json!(label(logger, 64));
        }
        let data = &params.data;
        let message = data.as_str().or_else(|| data["message"].as_str());
        let text = label(message.unwrap_or_default(), 320);
        // Do not merge arbitrary payloads, request arguments or nested data
        // into the host's record. The journal also redacts free-form text.
        for key in ["count", "total", "elapsedMs", "durationMs", "attempt"] {
            if data[key].is_number() {
                detail["data"][key] = data[key].clone();
            }
        }
        let text = if text.trim().is_empty() {
            "插件日志".to_owned()
        } else {
            text
        };
        (level, text, detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_payload_cannot_replace_identity_or_forward_raw_objects() {
        let log = SessionLog::new("probe", "probe/worker", 42);
        let notification: RxJsonRpcMessage<RoleClient> = serde_json::from_value(json!({
            "jsonrpc":"2.0","method":"notifications/message",
            "params":{"level":"warning","logger":"task",
            "data":{"plugin":"fake","server":"fake","pid":0,"trace":"fake","source":"ai",
                "message":"一次\n重试","token":"private","count":2,"total":"private",
                "arguments":{"password":"private"},"response":"private"}}
        }))
        .unwrap();
        let JsonRpcMessage::Notification(n) = notification else {
            panic!()
        };
        let ServerNotification::LoggingMessageNotification(message) = n.notification else {
            panic!()
        };
        let (level, text, detail) = log.custom(&message.params);
        assert_eq!((level, text.as_str()), ("warn", "一次 重试"));
        assert_eq!(
            detail,
            json!({"plugin":"probe","server":"probe/worker","pid":42,
            "event":"notifications/message","logger":"task","data":{"count":2}})
        );
        let long =
            LoggingMessageNotificationParam::new(LoggingLevel::Emergency, json!("文".repeat(500)))
                .with_logger("x".repeat(100));
        let (level, text, detail) = log.custom(&long);
        assert_eq!(level, "error");
        assert_eq!(text.chars().count(), 320);
        assert_eq!(detail["logger"].as_str().unwrap().len(), 64);
    }

    #[test]
    fn notifications_only_link_to_an_unambiguous_active_call() {
        let log = Arc::new(SessionLog::new("probe", "probe/worker", 42));
        assert_eq!(log.trace().0, "");
        let first = log.calling(&Arc::new(("one".into(), "macro-a".into())));
        assert_eq!(log.trace(), ("one".into(), "macro-a".into()));
        let second = log.calling(&Arc::new(("two".into(), "macro-b".into())));
        assert_eq!(log.trace().0, "");
        drop(first);
        assert_eq!(log.trace(), ("two".into(), "macro-b".into()));
        drop(second);
        assert_eq!(log.trace().0, "");
    }
}
