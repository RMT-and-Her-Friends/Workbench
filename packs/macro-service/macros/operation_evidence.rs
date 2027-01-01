//! Task state and write effects are independent. Only the original host
//! receipt can substantiate a write. Today's catalog is for comparison.
use super::{Manager, Registry, access::Ledger, key, library::Book, operation_history};
use crate::{domain::Entry, native::mcp::Registry as Host};
use serde_json::{Value, json};
use std::path::Path;

fn compare(row: &Value, lib: Option<&Value>, entries: &[Entry]) -> String {
    let Some(node) = lib
        .and_then(|lib| Ledger::saved_step(lib, row["ownerId"].as_str()?, row["nodeId"].as_str()?))
    else {
        return "当前已保存的步骤不可用，仍可核对当次记录。".into();
    };
    let same_tool = |spec: &Value| {
        ["plugin", "server", "rawName"]
            .iter()
            .all(|k| spec[*k] == row[*k])
    };
    if !same_tool(node) {
        return "当前步骤的执行工具已变化。".into();
    }
    let args = if !row["snapshotDigest"]
        .as_str()
        .is_some_and(|d| !d.is_empty())
    {
        "原步骤配置不可用"
    } else if row["snapshotDigest"] == operation_history::digest(&node["args"]) {
        "已保存的参数设置未变化"
    } else {
        "已保存的参数设置已修改"
    };
    let provider = match entries.iter().find(|e| same_tool(&e.spec)) {
        None => "当前工具不可用或已撤权",
        Some(e)
            if e.spec["sourceStamp"] != row["sourceStamp"]
                || e.spec["definition"] != row["definition"]
                || node["definition"] != row["macroDefinition"] =>
        {
            "提供方或工具定义已变化"
        }
        _ => "提供方和工具定义未变化",
    };
    format!("{args}，{provider}。")
}

fn conclusion(row: &Value, result: &Value) -> (&'static str, &'static str) {
    let local = &row["evidence"];
    let Some(attempts) = result["receipt"]["attempts"].as_array() else {
        return match local["delivery"].as_str() {
            Some("notSent") => ("notSent", "宏服务的当次投递记录表明请求在发出前被拦截。"),
            _ => (
                "unknown",
                "原操作回执不可用、已过期或不在可查范围内。保留当次运行记录。",
            ),
        };
    };
    let Some(attempt) = attempts.iter().find(|a| a["number"] == row["attempt"]) else {
        return ("unknown", "宿主回执中没有本次尝试的记录。");
    };
    let observed = &attempt["evidence"];
    if result["receipt"]["id"] != row["operationId"]
        || (row["state"] != "running"
            && local["delivery"].is_string()
            && (local["delivery"] == "notSent") != (observed["delivery"] == "notSent"))
    {
        return ("unknown", "当次运行与宿主记录不一致，无法确认实际效果。");
    }
    if observed["delivery"] == "notSent" {
        return ("notSent", "宿主投递记录表明本次尝试未发出。");
    }
    // The host verdict belongs only to the final attempt. Earlier
    // attempts can have independently verified non-delivery.
    if attempts.last() != Some(attempt)
        || (observed["reported"] == "none" && !result["verified"].is_null())
    {
        return ("unknown", "提供方报告与原操作回执不一致，请核对原目标。");
    }
    match result["verified"].as_str() {
        Some("applied") => (
            "applied",
            "宿主在本次调用结束时核对了原文件和新增的完整记录，操作号、尝试号、单次标识和内容均相符。",
        ),
        Some("partial") => (
            "partial",
            "宿主在本次调用结束时只核实了带原操作标识的部分新增内容，完整记录未能确认。",
        ),
        _ if observed["reported"] == "none" => (
            "unknown",
            "提供方自报未生效，宿主没有可独立核实的写入结果。",
        ),
        _ if observed["reported"] == "applied" => (
            "unknown",
            "提供方自报已生效，宿主没有可独立核实的写入结果。",
        ),
        _ if observed["delivery"] == "responded" => {
            ("unknown", "宿主收到了工具响应，实际写入效果未经独立核实。")
        }
        _ => (
            "unknown",
            "宿主未收到可核实的原操作结果，写入可能已经发生。",
        ),
    }
}

// A run ID can be reused after expiry, or after a run without any writes.
// A task center entry must also match the host's original admission.
fn matches_task(row: &Value, params: &Value) -> bool {
    params.get("taskId").is_none()
        || params["taskId"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && row["taskId"] == id)
}

impl Manager {
    pub(super) fn operation_evidence(
        &self,
        root: &Path,
        registry: &Registry,
        params: &Value,
    ) -> Result<Value, String> {
        let run = key(&params["runId"])?;
        let (stamp, storage) = self.access.history_identity();
        let history = operation_history::read(root, run, stamp, storage)?;
        let lib = Book::latest(root).ok();
        let entries = registry.macro_entries();
        let mut rows = vec![];
        for row in history.iter().filter(|row| matches_task(row, params)) {
            let mut binding = json!({});
            for k in [
                "plugin",
                "server",
                "rawName",
                "sourceStamp",
                "definition",
                "argumentsDigest",
            ] {
                binding[k] = row[k].clone();
            }
            let result = row["operationId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .and_then(|id| Host.operation_evidence("macro", id, &binding).ok())
                .unwrap_or_default();
            let (effect, evidence) = conclusion(row, &result);
            let mut item = binding;
            for k in [
                "ownerId",
                "nodeId",
                "operationId",
                "attempt",
                "parameters",
                "target",
            ] {
                item[k] = row[k].clone();
            }
            item["effect"] = json!(effect);
            item["evidence"] = json!(evidence);
            item["current"] = json!(compare(row, lib.as_deref(), &entries));
            rows.push(item);
        }
        Ok(json!({"rows":rows}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_history_never_borrows_a_later_runs_receipts() {
        let row = json!({"taskId":"new"});
        let original = json!({"runId":"same","taskId":"old"});
        assert!(!matches_task(&row, &original));
        assert!(!matches_task(&json!({}), &original));
        assert!(matches_task(&row, &json!({"runId":"same","taskId":"new"})));
        assert!(matches_task(&row, &json!({"runId":"same"})));
    }

    #[test]
    fn a_later_verified_append_does_not_replace_the_first_attempts_evidence() {
        let host = json!({"receipt":{"id":"original","attempts":[
            {"number":1,"evidence":{"delivery":"notSent"}},
            {"number":2,"evidence":{"delivery":"unconfirmed"}}
        ]},"verified":"applied"});
        assert_eq!(
            conclusion(&json!({"operationId":"original","attempt":1}), &host).0,
            "notSent"
        );
        assert_eq!(
            conclusion(&json!({"operationId":"original","attempt":2}), &host).0,
            "applied"
        );
    }

    #[test]
    fn only_the_bound_attempt_can_confirm_a_complete_or_partial_effect() {
        let row =
            json!({"operationId":"original","attempt":1,"evidence":{"delivery":"unconfirmed"}});
        let mut host = json!({"receipt":{"id":"original","attempts":[{"number":1,"evidence":{"delivery":"unconfirmed"}}]}});
        for effect in ["applied", "partial"] {
            host["verified"] = json!(effect);
            assert_eq!(conclusion(&row, &host).0, effect);
        }
        host["receipt"]["attempts"][0]["number"] = json!(2);
        assert_eq!(conclusion(&row, &host).0, "unknown");
        host["receipt"]["attempts"][0]["number"] = json!(1);
        host["receipt"]["id"] = json!("other");
        assert_eq!(conclusion(&row, &host).0, "unknown");
        host["receipt"]["id"] = json!("original");
        host["verified"] = Value::Null;
        for report in ["none", "applied", "unknown"] {
            host["receipt"]["attempts"][0]["evidence"] =
                json!({"delivery":"responded","reported":report});
            assert_eq!(conclusion(&row, &host).0, "unknown");
        }
        let stopped = json!({"evidence":{"delivery":"notSent"}});
        assert_eq!(conclusion(&stopped, &Value::Null).0, "notSent");
        assert_eq!(conclusion(&row, &Value::Null).0, "unknown");
    }
}
