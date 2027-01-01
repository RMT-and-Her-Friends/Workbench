//! Log the host's own execution events. Never persist the worker's arguments,
//! screenshots, control tree, approval tickets or arbitrary tool output.
use super::{End, Review};
use crate::{journal, macro_engine::macro_location};
use serde_json::{Value, json};
use std::cell::RefCell;

#[derive(Clone)]
pub(super) struct RunLog {
    pub job: String,
    pub trace: String,
    meta: Value,
    name: String,
    failure: RefCell<Option<Value>>,
}

impl RunLog {
    pub fn new(job: &str, macro_id: &str, name: &str, mode: &str, parent: Option<&str>) -> Self {
        let root = crate::trace::current();
        let (macro_id, expanded) = macro_location(macro_id);
        let mut meta = json!({"itemId":macro_id,"mode":mode,"runId":job});
        if let Some(id) = expanded {
            meta["nodeId"] = json!(id);
        }
        if let Some(id) = parent {
            meta["parentId"] = json!(id);
        }
        Self {
            job: job.to_owned(),
            trace: if root.is_empty() {
                job.to_owned()
            } else {
                root
            },
            meta,
            name: name.to_owned(),
            failure: RefCell::default(),
        }
    }

    pub fn start(&self) {
        let mode = match self.meta["mode"].as_str() {
            Some("debug") => "开始调试",
            Some("trigger") => "自动触发",
            Some("task") => "启动异步子宏",
            Some("preview") => return,
            _ => "开始运行",
        };
        journal::record(
            "macro",
            "info",
            &self.trace,
            &format!("{mode}「{}」", self.name),
            self.meta.clone(),
        );
    }

    pub fn enter(&self) -> crate::trace::Scope {
        crate::trace::enter_scope(self.meta["itemId"].as_str().unwrap_or_default())
    }

    pub fn step(&self, event: &Value) {
        if self.meta["mode"] == "preview" {
            return;
        }
        let step = &event["step"];
        let state = step["state"].as_str().unwrap_or("");
        let failed = matches!(state, "error" | "denied");
        let repairing = event["repair"] == true;
        if state == "success"
            && self
                .failure
                .borrow()
                .as_ref()
                .is_some_and(|f| f["nodeId"] == event["nodeId"] || step["name"] == "catch")
        {
            self.failure.take();
        }
        // A later stop must not erase evidence of an already dispatched
        // archive. Keep the step and receipt fields, never its paths or output.
        let archived = step["name"] == "archive_files" && state == "success";
        if !failed
            && !repairing
            && !archived
            && (state == "running" || !journal::enabled("macro", "debug"))
        {
            return;
        }
        let mut detail = self.meta.clone();
        let child = event["stack"].as_array().and_then(|s| s.last());
        if let Some(id) = child.and_then(|v| v["macroId"].as_str()) {
            let (owner, expanded) = macro_location(id);
            detail["itemId"] = json!(owner);
            detail["nodeId"] = json!(expanded);
        }
        // The implicit action return has no row of its own in the editor.
        if event["nodeId"] != "$output" || detail["nodeId"].is_null() {
            detail["nodeId"] = event["nodeId"].clone();
        }
        let owner = child.and_then(|v| v["name"].as_str()).unwrap_or(&self.name);
        if repairing {
            journal::record(
                "macro",
                "warn",
                &self.trace,
                &format!("{owner} · 步骤暂停，等待纠错"),
                detail,
            );
            return;
        }
        for key in ["seq", "name", "state", "elapsedMs"] {
            if let Some(val) = step.get(key) {
                detail[key] = val.clone();
            }
        }
        for key in ["operation", "effect", "evidence"] {
            if let Some(value) = event.get(key) {
                detail[key] = value.clone();
            }
        }
        let name = step["name"].as_str().unwrap_or("步骤");
        let level = if failed {
            "warn"
        } else if archived {
            "info"
        } else {
            "debug"
        };
        let label = match state {
            "approval" => "等待授权",
            "denied" => "已拒绝",
            "error" => "执行失败",
            "ignored" => "已忽略普通失败",
            "unresolved" => "已继续，效果待核对",
            "success" => "执行完成",
            _ => return,
        };
        if failed {
            detail["reason"] = json!(reason(step["output"].as_str().unwrap_or_default()));
            // Unwinding also emits an error for each enclosing call. Keep
            // the failing step as the destination of the run's final error.
            if name != "call" || self.failure.borrow().is_none() {
                self.failure.replace(Some(detail.clone()));
            }
        }
        if !journal::enabled("macro", level) {
            return;
        }
        if state == "success" {
            match name {
                "variable" => {
                    detail["variable"] = step["output"].clone();
                    detail["value"] = safe_scalar(&event["result"]);
                }
                "if" | "while" => detail["matched"] = json!(event["result"] == "true"),
                _ => {}
            }
        }
        let title = match name {
            "variable" => "变量操作",
            "calculate" => "计算",
            "if" => "条件判断",
            "while" => "变量条件循环",
            "locate" => "定位点击",
            "call" => "调用宏",
            "spawn" => "异步子宏",
            "return" => "结束宏",
            "retry" => "重试",
            "catch" => "捕获异常",
            "finally" => "最终执行",
            "try" => "尝试",
            "ignore" => "忽略失败",
            "continueOnUnknown" => "结果未知时继续",
            _ => name,
        };
        journal::record(
            "macro",
            level,
            &self.trace,
            &format!("{owner} · {title} · {label}"),
            detail,
        );
    }

    pub fn finish(&self, end: End, error: Option<&str>, review: Review, ms: u128) {
        if self.meta["mode"] == "preview" {
            return;
        }
        let mut detail = self.meta.clone();
        let (level, label) = if end == End::Stopped {
            ("info", "运行已停止")
        } else if end == End::TimedOut {
            detail["timedOut"] = json!(true);
            ("error", "宏运行超时，已停止")
        } else if let Some(err) = error {
            detail = self.failure.take().unwrap_or_else(|| self.meta.clone());
            if detail["reason"].is_null() {
                detail["reason"] = json!(reason(err));
            }
            ("error", "运行失败")
        } else if review.unresolved > 0 {
            ("warn", "流程结束，操作效果待核对")
        } else if review.ignored > 0 {
            ("warn", "流程结束，包含已忽略的失败")
        } else {
            ("info", "运行完成")
        };
        detail["elapsedMs"] = json!(ms);
        detail["outcome"] = review.fields();
        let reason = detail["reason"]
            .as_str()
            .map(|r| format!(" · {r}"))
            .unwrap_or_default();
        journal::record(
            "macro",
            level,
            &self.trace,
            &format!("{label}「{}」{reason}", self.name),
            detail,
        );
    }
}

// Categorize rather than copying messages containing private paths, window
// titles, plugin output, or interpolated variables.
fn reason(text: &str) -> &'static str {
    for (pattern, label) in [
        ("除数不能为零", "除数不能为零"),
        ("超出可计算范围", "数值超出可计算范围"),
        ("表达式", "请检查表达式"),
        ("已拒绝", "未获授权"),
        ("超时", "操作超时"),
        ("多个", "匹配到多个目标"),
        ("未找到", "未找到目标"),
        ("找不到", "未找到目标"),
        ("没有找到", "未找到目标"),
        ("未命中", "未命中目标"),
        ("请先切换到要操作的窗口", "请先切换到可操作的前台窗口"),
        ("无法确认目标窗口仍在前台", "前台窗口已变化"),
        ("目标窗口已失去焦点", "目标窗口失去焦点或捕获已变化"),
        ("窗口已变化或编号无效", "目标窗口已变化或编号无效"),
        ("窗口", "窗口不可用"),
        ("权限", "权限不足"),
        ("变量", "变量不可用"),
        ("定义已变", "工具定义已变更"),
        ("参数", "参数无效"),
        ("中断", "执行中断"),
        ("禁用", "目标已禁用"),
    ] {
        if text.contains(pattern) {
            return label;
        }
    }
    "步骤执行异常"
}

fn safe_scalar(value: &Value) -> Value {
    let text = value.as_str().unwrap_or_default();
    if text.len() <= 32
        && let Ok(v @ (Value::Number(_) | Value::Bool(_) | Value::Null)) =
            serde_json::from_str(text)
    {
        return v;
    }
    json!("已隐藏")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_and_failure_locations_use_saved_macro_and_step_ids() {
        let log = RunLog::new("job", "parent:task", "任务", "task", Some("origin"));
        assert_eq!(log.meta["itemId"], "parent");
        assert_eq!(log.meta["nodeId"], "task");
        let _scope = log.enter();
        assert_eq!(crate::trace::scope(), "parent");
        let event = json!({"stack":[{"macroId":"other:copy"}],"nodeId":"leaf",
                           "step":{"name":"tool","state":"error"}});
        log.step(&event);
        log.step(&json!({"nodeId":"copy","step":{"name":"call","state":"error"}}));
        let failure = log.failure.take().unwrap();
        assert_eq!(failure["itemId"], "other");
        assert_eq!(failure["nodeId"], "leaf");
        assert_eq!(event["stack"][0]["macroId"], "other:copy");
        log.step(&json!({"nodeId":"$output","step":{"name":"return","state":"error"}}));
        assert_eq!(log.failure.take().unwrap()["nodeId"], "task");
    }

    #[test]
    fn messages_and_values_exclude_arbitrary_output() {
        assert_eq!(reason("未找到控件 private"), "未找到目标");
        assert_eq!(
            reason("请先切换到要操作的窗口，或在动作中指定目标窗口。"),
            "请先切换到可操作的前台窗口"
        );
        assert_eq!(
            reason("无法确认目标窗口仍在前台，未发送输入。"),
            "前台窗口已变化"
        );
        assert_eq!(safe_scalar(&json!("42")), json!(42));
        for input in [r#""password""#, r#"{"token":"abc"}"#, r#""12345""#] {
            assert_eq!(safe_scalar(&json!(input)), json!("已隐藏"));
        }
    }
}
