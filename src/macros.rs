//! Local macro library and one cancellable run, independent of model settings.
mod hotkeys;
mod triggers;
use crate::{macro_engine::Engine, mcp::Registry, plugins::digest, tool_executor::Approval};
use rmt_workbench::storage;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const DAMAGED: &str = "宏库文件损坏或格式不受支持。请检查 macros/library.json，原文件已保留。";
const CONFLICT: &str = "磁盘上的宏库已变更。已保留当前草稿，请先核对 macros/library.json。";

fn key(v: &Value) -> Result<&str, String> {
    v.as_str()
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        })
        .ok_or(DAMAGED.into())
}
fn steps_valid(steps: &Value, ids: &mut std::collections::HashSet<String>) -> Result<(), String> {
    for node in steps.as_array().ok_or(DAMAGED)? {
        if !ids.insert(key(&node["id"])?.into())
            || node.get("disabled").is_some_and(|v| !v.is_boolean())
        {
            return Err(DAMAGED.into());
        }
        match node["kind"].as_str() {
            Some("tool")
                if node["args"].is_object()
                    && ["plugin", "server", "rawName"]
                        .iter()
                        .all(|k| node[*k].is_string()) => {}
            Some("if") => {
                steps_valid(&node["then"], ids)?;
                steps_valid(&node["else"], ids)?;
            }
            _ => return Err(DAMAGED.into()),
        }
    }
    Ok(())
}
fn validate(lib: &Value) -> Result<(), String> {
    if lib["version"] != 1 {
        return Err(DAMAGED.into());
    }
    let mut items = HashMap::new();
    for item in lib["items"].as_array().ok_or(DAMAGED)? {
        let id = key(&item["id"])?;
        if items.insert(id, item).is_some()
            || item["name"].as_str().is_none_or(|s| s.trim().is_empty())
        {
            return Err(DAMAGED.into());
        }
        match item["kind"].as_str() {
            Some("macro") => steps_valid(&item["steps"], &mut Default::default())?,
            Some("folder") => (),
            _ => return Err(DAMAGED.into()),
        }
    }
    let mut verified = std::collections::HashSet::new();
    for id in items.keys() {
        let mut node = *id;
        let mut seen = std::collections::HashSet::new();
        while !verified.contains(node) {
            if !seen.insert(node) {
                return Err(DAMAGED.into());
            }
            let parent = &items[node]["parent"];
            if parent.is_null() {
                break;
            }
            node = key(parent)?;
            if items.get(node).is_none_or(|p| p["kind"] != "folder") {
                return Err(DAMAGED.into());
            }
        }
        verified.extend(seen);
    }
    triggers::bindings(lib)?;
    Ok(())
}

fn access(root: &Path, expected: Option<&str>, update: Option<&Value>) -> Result<Value, String> {
    let dir = root.join("macros");
    if !dir.try_exists().map_err(|_| DAMAGED)? {
        fs::create_dir(&dir).map_err(|_| "无法创建本地宏库目录。")?;
    }
    if dunce::canonicalize(&dir).as_deref().ok() != Some(dir.as_path()) {
        return Err(DAMAGED.into());
    }
    let path = dir.join("library.json");
    let (lib, revision) = if path.try_exists().map_err(|_| DAMAGED)? {
        let bytes = storage::read(&path, usize::MAX).map_err(|_| DAMAGED)?;
        let lib = serde_json::from_slice(&bytes).map_err(|_| DAMAGED)?;
        validate(&lib)?;
        (lib, digest(&bytes))
    } else {
        (json!({"version":1,"items":[]}), String::new())
    };
    if expected.is_some_and(|s| s != revision) {
        return Err(CONFLICT.into());
    }
    if let Some(data) = update {
        validate(data)?;
        let bytes = serde_json::to_vec_pretty(data).map_err(|_| DAMAGED)?;
        storage::write(&path, &bytes).map_err(|_| "无法写入宏库，请检查目录权限和可用空间。")?;
        Ok(json!({"revision":digest(&bytes)}))
    } else {
        Ok(json!({"library":lib,"revision":revision}))
    }
}

struct Run {
    id: String,
    cancelled: Arc<AtomicBool>,
    approval: Arc<Approval>,
    thread: JoinHandle<()>,
}
impl Drop for Run {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub struct Manager {
    run: Option<Run>,
    triggers: triggers::Scheduler,
}
impl Manager {
    pub fn receive(
        &mut self,
        requests: &std::sync::mpsc::Receiver<String>,
        registry: &Arc<Registry>,
        emit: impl Fn(&str, Value),
    ) -> Option<String> {
        use std::sync::mpsc::RecvTimeoutError;
        loop {
            if !self.triggers.active() && self.run.is_none() {
                return requests.recv().ok();
            }
            self.triggers.tick(
                registry,
                self.run.as_ref().map(|r| r.cancelled.as_ref()),
                &emit,
            );
            self.reap();
            match requests.recv_timeout(Duration::from_millis(15)) {
                Ok(raw) => return Some(raw),
                Err(RecvTimeoutError::Timeout) => (),
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn reap(&mut self) {
        if self
            .run
            .as_ref()
            .is_some_and(|run| run.thread.is_finished())
        {
            self.run = None;
            self.triggers.arm(false);
        }
    }

    pub fn handle(
        &mut self,
        root: &Path,
        registry: &Arc<Registry>,
        method: &str,
        params: &Value,
        emit: impl Fn(&str, Value) -> bool + Send + 'static,
    ) -> Result<Value, String> {
        self.reap();
        match method {
            "macro.open" | "macro.put" => {
                let mut data = if method == "macro.open" {
                    access(root, None, None)?
                } else {
                    access(
                        root,
                        Some(params["revision"].as_str().ok_or(CONFLICT)?),
                        Some(&params["library"]),
                    )?
                };
                let library = data.get("library").unwrap_or(&params["library"]);
                self.triggers
                    .configure(triggers::bindings(library)?, self.run.is_some());
                data["triggers"] = self.triggers.status();
                Ok(data)
            }
            "macro.pauseTriggers" => {
                let paused = params["paused"].as_bool().ok_or("无效的触发状态。")?;
                self.triggers.pause(paused, self.run.is_some());
                Ok(self.triggers.status())
            }
            "macro.run" | "macro.windows" => {
                if self.run.is_some() {
                    return Err("宏正在运行，请先停止。".into());
                }
                let id = key(&params["id"])?.to_string();
                if let Some(ticket) = params.get("trigger")
                    && !self.triggers.accept(key(ticket)?, key(&params["macroId"])?)
                {
                    return Err("触发已取消或过期。".into());
                }
                let entries = registry.entries();
                let picker = method == "macro.windows";
                let steps = if picker {
                    let spec = &entries
                        .iter()
                        .find(|e| e.spec["name"] == "list_windows" && e.spec["group"] == "desktop")
                        .ok_or("未找到可用的列出窗口工具。")?
                        .spec;
                    json!([{"kind":"tool","id":"windows","plugin":spec["plugin"],"server":spec["server"],"rawName":"list_windows","definition":spec["definition"],"args":{},"title":"列出窗口"}])
                } else {
                    let mut data = access(
                        root,
                        Some(params["revision"].as_str().ok_or(CONFLICT)?),
                        None,
                    )?;
                    let item = data["library"]["items"]
                        .as_array_mut()
                        .unwrap()
                        .iter_mut()
                        .find(|it| it["kind"] == "macro" && it["id"] == params["macroId"])
                        .ok_or("宏不存在，请检查宏库。")?;
                    item["steps"].take()
                };
                let engine = Engine::new(&steps, entries)?;
                let approval = engine.approval.clone();
                let cancelled = engine.cancelled.clone();
                let flag = cancelled.clone();
                let job = id.clone();
                let armed = self.triggers.arm(!picker);
                let thread = thread::Builder::new()
                    .name("macro".into())
                    .spawn(move || {
                        let start = std::time::Instant::now();
                        if !picker && cfg!(windows) {
                            emit("macro.hotkey", json!({"id":job,"enabled":armed}));
                        }
                        let report = |mut update: Value| {
                            update["id"] = json!(job);
                            if !picker && let Some(obj) = update.as_object_mut() {
                                obj.remove("windows");
                            }
                            emit("macro.step",update)
                        };
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.run(report)))
                            .unwrap_or_else(|_| Err("执行中断，请检查目标程序的实际状态。".into()));
                        emit("macro.done",json!({
                            "id":job,"error":result.err(),"cancelled":flag.load(Ordering::Acquire),
                            "ms":start.elapsed().as_millis()
                        }));
                    })
                    .map_err(|_|"无法启动宏。")?;
                self.run = Some(Run {
                    id,
                    cancelled,
                    approval,
                    thread,
                });
                Ok(Value::Null)
            }
            "macro.stop" | "macro.decide" => {
                let run = self
                    .run
                    .as_ref()
                    .filter(|r| params["id"] == r.id)
                    .ok_or("本次运行已结束。")?;
                if method == "macro.stop" {
                    run.cancelled.store(true, Ordering::Release);
                } else {
                    let decision = params["decision"].as_str().unwrap_or_default();
                    if !matches!(decision, "once" | "chat" | "deny") {
                        return Err("无效的运行授权。".into());
                    }
                    run.approval
                        .decide(params["ticket"].as_str().unwrap_or_default(), decision)?;
                }
                Ok(Value::Null)
            }
            _ => Err("无法识别此操作。".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_preserves_conflicting_edits_and_invalid_files() {
        let dir = std::env::temp_dir().join(storage::unique());
        fs::create_dir(&dir).unwrap();
        let root = dunce::canonicalize(&dir).unwrap();
        let lib = json!({"version":1,"items":[{"id":"f","kind":"folder","name":"分类"},{"id":"m","parent":"f","kind":"macro","name":"测试","steps":[]}]});
        let first = access(&root, Some(""), Some(&lib)).unwrap();
        assert!(access(&root, Some(""), Some(&lib)).is_err());
        let mut bad = lib.clone();
        bad["items"][0]["parent"] = json!("f");
        assert!(access(&root, first["revision"].as_str(), Some(&bad)).is_err());
        assert_eq!(access(&root, None, None).unwrap()["library"], lib);
        let file = root.join("macros/library.json");
        fs::write(&file, b"bad").unwrap();
        assert!(access(&root, None, Some(&lib)).is_err());
        assert_eq!(fs::read(file).unwrap(), b"bad");
        fs::remove_dir_all(dir).unwrap();
    }
}
