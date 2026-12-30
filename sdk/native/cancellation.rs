//! One transport request has one cooperative cancellation flag. It may be
//! dropped when a command commits, or retained by a request-scoped worker.
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
struct Calls(HashMap<u64, Weak<AtomicBool>>);

impl Calls {
    fn frame(&mut self, v: &Value) -> Option<Arc<AtomicBool>> {
        if let Some(id) = v["cancel"].as_u64() {
            if let Some(flag) = self.0.remove(&id).and_then(|flag| flag.upgrade()) {
                flag.store(true, Ordering::Release);
            }
            return None;
        }
        let flag = Arc::new(AtomicBool::new(false));
        if let Some(id) = v["id"].as_u64().filter(|id| *id != 0) {
            self.0.retain(|_, v| v.strong_count() > 0);
            self.0.insert(id, Arc::downgrade(&flag));
        }
        Some(flag)
    }
}
impl Drop for Calls {
    fn drop(&mut self) {
        for flag in self.0.values().filter_map(Weak::upgrade) {
            flag.store(true, Ordering::Release);
        }
    }
}

/// Use this flag while waiting in a queue and for work whose lifetime is
/// exactly this RPC. Long-lived jobs need their own explicit stop controls.
pub fn listen_cancellable(mut dispatch: impl FnMut(Value, Arc<AtomicBool>) + Send + 'static) {
    let mut calls = Calls::default();
    super::listen_frames(move |v| {
        if let Some(flag) = calls.frame(&v) {
            dispatch(v, flag)
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn correlation_uses_only_the_envelope_and_requires_a_full_scope() {
        use super::super::caller_scope;
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let mut frame = json!({"params":{"callerScope":a}});
        assert_eq!(caller_scope(&frame), None);
        frame["callerScope"] = json!("truncated");
        assert_eq!(caller_scope(&frame), None);
        frame["callerScope"] = json!(b);
        assert_eq!(caller_scope(&frame), Some(b.as_str()));
    }
    #[test]
    fn cancel_is_scoped_to_one_call_and_disconnect_releases_other_waiters() {
        let mut calls = Calls::default();
        let a = calls.frame(&json!({"id":1})).unwrap();
        let b = calls.frame(&json!({"id":2})).unwrap();
        let control = calls.frame(&json!({"control":"stop","run":"1"})).unwrap();
        assert!(calls.frame(&json!({"cancel":1})).is_none());
        assert!(a.load(Ordering::Acquire));
        assert!(!b.load(Ordering::Acquire));
        assert!(calls.frame(&json!({"cancel":1})).is_none());
        drop(calls);
        assert!(b.load(Ordering::Acquire));
        assert!(!control.load(Ordering::Acquire));
    }
    #[test]
    fn completed_requests_do_not_accumulate_or_cancel_new_calls() {
        let mut calls = Calls::default();
        for id in 1..1000 {
            drop(calls.frame(&json!({"id":id})))
        }
        let current = calls.frame(&json!({"id":1000})).unwrap();
        assert_eq!(calls.0.len(), 1);
        calls.frame(&json!({"cancel":999}));
        assert!(!current.load(Ordering::Acquire));
    }
}
