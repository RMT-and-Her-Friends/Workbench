//! Test-only substitute for the native warning dialog. The test driver sends
//! a single explicit decision through this process's own stdin pipe.
use serde::Deserialize;
use serde_json::json;
use std::io::{self, BufRead, Read, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    id: u64,
    approved: bool,
}

fn accepted(id: u64, line: &str) -> bool {
    serde_json::from_str::<Decision>(line).is_ok_and(|d| d.id == id && d.approved)
}

pub(super) fn review(
    id: u64,
    kind: &'static str,
    text: String,
    reply: impl FnOnce(bool) + Send + 'static,
) -> Option<crate::prompt::Dismiss> {
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = cancelled.clone();
    std::thread::Builder::new()
        .name("review-fixture".into())
        .spawn(move || {
            let mut line = String::new();
            let mut input = io::stdin().lock();
            if done.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            let message = json!({"id":id,"kind":kind,"text":text});
            let sent = {
                let mut out = io::stdout().lock();
                writeln!(out, "RMT_TEST_REVIEW {message}")
                    .and_then(|_| out.flush())
                    .is_ok()
            };
            let yes = sent
                && input.by_ref().take(256).read_line(&mut line).is_ok()
                && line.ends_with('\n')
                && accepted(id, &line);
            if !done.load(std::sync::atomic::Ordering::Acquire) {
                reply(yes);
            }
        })
        .ok()?;
    Some(Box::new(move || {
        cancelled.store(true, std::sync::atomic::Ordering::Release)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replies_cannot_change_requests_or_approve_another_review() {
        assert!(accepted(7, r#"{"id":7,"approved":true}"#));
        for invalid in [
            "",
            r#"{"id":8,"approved":true}"#,
            r#"{"id":7,"approved":false}"#,
            r#"{"id":7,"approved":true,"params":{}}"#,
            r#"{"id":7,"approved":"yes"}"#,
        ] {
            assert!(!accepted(7, invalid));
        }
    }
}
