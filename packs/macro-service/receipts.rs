//! Keep write results in the same FIFO as macro commands. A status lookup
//! observes the completed operation even when its initial reply was lost.
//! The ledger is per executor connection and never replays writes or persists drafts.
use serde_json::{Value, json};
use std::collections::VecDeque;

pub(super) fn service_error_code(detail: &str) -> &'static str {
    if detail == crate::macros::CONFLICT {
        "macroConflict"
    } else {
        "requestFailed"
    }
}

const COUNT: usize = 16;
const BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Receipts {
    results: VecDeque<(String, Vec<u8>)>,
    bytes: usize,
}

impl Receipts {
    fn find(&self, id: &str) -> Option<&[u8]> {
        self.results
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, value)| value.as_slice())
    }

    pub fn status(&self, params: &Value) -> Value {
        params["operationId"]
            .as_str()
            .and_then(|id| self.find(id))
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_else(|| json!({"state":"unknown"}))
    }

    pub fn apply(
        &mut self,
        method: &str,
        params: &Value,
        commit: impl FnOnce() -> Result<Value, String>,
    ) -> Result<Value, String> {
        if !matches!(
            method,
            "macro.put" | "macro.importPackage" | "macro.restore"
        ) || params.get("operationId").is_none()
        {
            return commit();
        }
        let id = params["operationId"]
            .as_str()
            .filter(|s| crate::domain::valid_id(s))
            .ok_or("保存操作编号无效。")?;
        if self.find(id).is_some() {
            return Err("保存操作编号已使用，请查询原操作结果。".into());
        }
        let result = commit();
        // Keep the newest reply even when restoring an unusually large library.
        // Do not retain the original request or borrow the mutable book.
        #[derive(serde::Serialize)]
        #[serde(tag = "state", rename_all = "lowercase")]
        enum Receipt<'a> {
            Committed {
                value: &'a Value,
            },
            Failed {
                error: &'a str,
                #[serde(skip_serializing_if = "Option::is_none")]
                code: Option<&'static str>,
            },
        }
        let receipt = match &result {
            Ok(value) => Receipt::Committed { value },
            Err(error) => Receipt::Failed {
                error,
                code: (error == crate::macros::CONFLICT).then_some("macroConflict"),
            },
        };
        if let Ok(bytes) = serde_json::to_vec(&receipt) {
            self.bytes += bytes.len();
            self.results.push_back((id.to_owned(), bytes));
            while self.results.len() > COUNT || self.bytes > BYTES && self.results.len() > 1 {
                if let Some((_, old)) = self.results.pop_front() {
                    self.bytes -= old.len();
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(n: usize) -> Value {
        json!({"operationId":format!("00000000-0000-4000-8000-{n:012x}")})
    }

    #[test]
    fn conflict_code_survives_a_lost_reply() {
        let mut writes = Receipts::default();
        let failed = writes.apply("macro.put", &params(0), || {
            Err(crate::macros::CONFLICT.into())
        });
        assert_eq!(service_error_code(&failed.unwrap_err()), "macroConflict");
        assert_eq!(writes.status(&params(0))["code"], "macroConflict");
    }

    #[test]
    fn lost_replies_are_queryable_without_repeating_a_commit() {
        let mut writes = Receipts::default();
        let reply = json!({"revision":"updated","triggers":{"paused":true}});
        assert_eq!(writes.status(&params(0))["state"], "unknown");
        writes
            .apply("macro.put", &params(0), || Ok(reply.clone()))
            .unwrap();
        assert!(
            writes
                .apply("macro.restore", &params(0), || panic!("duplicate commit"))
                .is_err()
        );
        assert_eq!(
            writes.status(&params(0)),
            json!({"state":"committed","value":reply})
        );
        assert!(
            writes
                .apply("macro.importPackage", &params(1), || Err("conflict".into()))
                .is_err()
        );
        assert_eq!(
            writes.status(&params(1)),
            json!({"state":"failed","error":"conflict"})
        );
        for i in 2..=COUNT {
            writes
                .apply("macro.restore", &params(i), || Ok(Value::Null))
                .unwrap();
        }
        assert_eq!(writes.status(&params(0))["state"], "unknown");
        assert_eq!(writes.status(&params(COUNT))["state"], "committed");
    }
}
