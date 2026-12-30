//! Action and flow adapters live with the engine. Both editor hints and
//! execution bindings come from host-issued tools, never caller-supplied data.
pub(crate) mod definition;
mod history;
pub use crate::native::mcp::Monitor;
use crate::{domain::Entry, native::mcp::Registry as Host};
pub(crate) use definition::current_definition;
use history::History;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

pub struct Registry {
    root: PathBuf,
    history: Mutex<History>,
}
impl Registry {
    pub fn open(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            history: Mutex::new(History::open(root)),
        }
    }

    // Only the provider reads and publishes alias history. No caller can
    // submit fingerprints. Projection refreshes do not grant tool access.
    pub fn catalog(&self) -> Result<Value, String> {
        let snapshot = Host.snapshot();
        let tools = snapshot["tools"].as_array().ok_or("工具目录不可用。")?;
        let mut history = self.history.lock().unwrap();
        let mut bindings = tools
            .iter()
            .filter_map(definition::project)
            .collect::<Vec<_>>();
        let mut changed = false;
        for binding in &mut bindings {
            changed |= history.remember(binding);
            history.decorate(binding);
        }
        if changed && history.save(&self.root).is_err() {
            crate::journal::record(
                "mcp",
                "warn",
                "",
                "无法保存工具历史，旧步骤可能需要重新核对。",
                Value::Null,
            );
        }
        Ok(Value::Array(bindings))
    }
    fn adapt(&self, mut entries: Vec<Entry>) -> Vec<Entry> {
        let history = self.history.lock().unwrap();
        entries.retain_mut(|entry| {
            let Some(mut projection) = definition::project(&entry.spec) else {
                return false;
            };
            history.decorate(&mut projection);
            entry
                .spec
                .as_object_mut()
                .unwrap()
                .extend(std::mem::take(projection.as_object_mut().unwrap()));
            true
        });
        entries
    }
    pub fn macro_entries(&self) -> Vec<Entry> {
        self.adapt(Host.tools("macro"))
    }
    /// Capture definitions without acquiring any execution leases.
    pub fn action_specs(&self) -> Result<Vec<Value>, String> {
        let mut snapshot = Host.snapshot();
        let mut specs = std::mem::take(
            snapshot
                .get_mut("tools")
                .and_then(Value::as_array_mut)
                .ok_or("工具目录不可用。")?,
        );
        let history = self.history.lock().unwrap();
        specs.retain_mut(|spec| {
            let Some(mut projection) = definition::project(spec) else {
                return false;
            };
            history.decorate(&mut projection);
            spec.as_object_mut()
                .unwrap()
                .extend(std::mem::take(projection.as_object_mut().unwrap()));
            true
        });
        Ok(specs)
    }
    pub fn recording_entries(&self) -> Vec<Entry> {
        self.adapt(Host.tools("recording"))
    }
    pub fn assistants(&self) -> Vec<Entry> {
        Host.tools("assistance")
    }
    pub fn monitor_entries(&self, node: &Value, monitor: &mut Monitor) -> Vec<Entry> {
        self.adapt(Host.monitored_tools("monitor", node, monitor))
    }
}

#[test]
fn failed_window_recheck_can_retry_but_a_disconnected_write_cannot() {
    use crate::domain::CallError;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    let steps = serde_json::json!([{"kind":"try","id":"guard","body":[{
        "id":"write","kind":"tool","plugin":"demo","server":"demo","rawName":"write",
        "definition":"v2:write","args":{},"failure":{"retries":2,"delayMs":0}
    }],"catch":[{"kind":"return","id":"error","value":{"$var":"错误"}}],"finally":[]}]);
    let attempts = std::sync::Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let entry = Entry {
        spec: serde_json::json!({"name":"write","plugin":"demo","server":"demo","rawName":"write",
            "group":"external","readOnly":false,"approval":false,"macroDefinition":"v2:write",
            "definition":"approval","parameters":{"type":"object"}}),
        remember: None,
        invoke: std::sync::Arc::new(move |_, _| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(CallError::from("窗口条件未唯一匹配").before_dispatch());
            }
            Err(CallError::from("服务断线"))
        }),
    };
    let error = crate::Engine::new(&steps, vec![entry])
        .unwrap()
        .run(|_| true)
        .unwrap()
        .unwrap();
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(error["effect"], "unknown");
    assert_eq!(error["attempts"], 2);
    assert_eq!(error["message"], "服务断线");
}
