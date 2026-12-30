//! Flow control and external effects have independent outcomes. A catch,
//! a successful cleanup, or a subsequent manual action cannot settle an
//! earlier write whose result was not verified.
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Review {
    pub ignored: usize,
    pub unresolved: usize,
}

impl Review {
    pub fn observe(&mut self, event: &Value) {
        match event["step"]["state"].as_str() {
            Some("ignored") => self.ignored += 1,
            Some("error" | "denied")
                if matches!(event["effect"].as_str(), Some("unknown" | "applied")) =>
            {
                self.unresolved += 1;
            }
            _ => {}
        }
    }

    pub fn fields(self) -> Value {
        json!({"ignoredFailures":self.ignored,"unresolvedEffects":self.unresolved})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuing_or_catching_an_unconfirmed_operation_does_not_settle_or_recount_it() {
        let mut review = Review::default();
        for (state, effect) in [
            ("error", "none"),
            ("ignored", "none"),
            ("error", "unknown"),
            ("unresolved", "unknown"),
            ("error", "applied"),
            ("success", "none"),
        ] {
            review.observe(&json!({"step":{"state":state},"effect":effect}));
        }
        assert_eq!(
            review.fields(),
            json!({"ignoredFailures":1,"unresolvedEffects":2})
        );
    }
}
