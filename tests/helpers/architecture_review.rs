//! Test-only substitute for the native warning dialog. The test driver sends
//! a single explicit decision through this process's own stdin pipe.
use super::{Choice, Kind};
use serde::Deserialize;
use serde_json::json;
use std::io::{self, BufRead, Read, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    id: u64,
    approved: bool,
    #[serde(default)]
    remember: bool,
}

fn decision(id: u64, kind: Kind, line: &str) -> Choice {
    match serde_json::from_str::<Decision>(line) {
        Ok(d) if d.id == id && d.approved => match (kind, d.remember) {
            (Kind::Capability, true) => Choice::Remember,
            (_, false) => Choice::Once,
            _ => Choice::Deny,
        },
        _ => Choice::Deny,
    }
}

pub(super) fn review(
    id: u64,
    kind: Kind,
    text: String,
    reply: impl FnOnce(Choice) + Send + 'static,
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
            let choice = if sent
                && input.by_ref().take(256).read_line(&mut line).is_ok()
                && line.ends_with('\n')
            {
                decision(id, kind, &line)
            } else {
                Choice::Deny
            };
            if !done.load(std::sync::atomic::Ordering::Acquire) {
                reply(choice);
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
        let once = r#"{"id":7,"approved":true}"#;
        let remember = r#"{"id":7,"approved":true,"remember":true}"#;
        assert_eq!(decision(7, Kind::Enable, once), Choice::Once);
        assert_eq!(decision(7, Kind::Capability, once), Choice::Once);
        assert_eq!(decision(7, Kind::Capability, remember), Choice::Remember);
        assert_eq!(decision(7, Kind::Delegation, remember), Choice::Deny);
        for invalid in [
            "",
            r#"{"id":7,"approved":false,"remember":true}"#,
            r#"{"id":8,"approved":true,"remember":true}"#,
            r#"{"id":7,"approved":true,"remember":1}"#,
            r#"{"id":8,"approved":true}"#,
            r#"{"id":7,"approved":false}"#,
            r#"{"id":7,"approved":true,"params":{}}"#,
            r#"{"id":7,"approved":"yes"}"#,
        ] {
            assert_eq!(decision(7, Kind::Capability, invalid), Choice::Deny);
        }
    }
}
