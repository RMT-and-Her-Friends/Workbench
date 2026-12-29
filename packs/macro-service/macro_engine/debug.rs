//! Only a manually debugged worker sends scope previews. It waits on its
//! private pipe before resolving a node, outside any in-flight tool call.
use super::{Node, StepData, Variables};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const STALE: &str = "调试状态已变化，请检查当前步骤。";

pub(super) fn clip(text: &str) -> String {
    if text.contains("data:image/") {
        return "（含图像，已省略）".into();
    }
    if text.len() <= 4096 {
        text.to_owned()
    } else {
        format!("{}…", &text[..text.floor_char_boundary(4096)])
    }
}

// Limit serialization itself. In particular, an image may be several MB.
pub(super) fn preview(value: &impl Serialize) -> String {
    let mut bytes = [0u8; 4096];
    let mut dest = &mut bytes[..];
    let complete = serde_json::to_writer(&mut dest, value).is_ok();
    let len = 4096 - dest.len();
    let text = std::str::from_utf8(&bytes[..len])
        .unwrap_or_else(|err| std::str::from_utf8(&bytes[..err.valid_up_to()]).unwrap_or_default());
    if text.contains("data:image/") {
        return "（含图像，已省略）".into();
    }
    if complete {
        text.to_owned()
    } else {
        format!("{text}…")
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    variables: BTreeMap<String, String>,
    truncated: bool,
}

impl Snapshot {
    pub(super) fn new(scope: &Variables) -> Self {
        let mut variables = BTreeMap::new();
        let mut remaining = 64 * 1024;
        for (name, value) in scope.iter().collect::<BTreeMap<_, _>>() {
            let text = preview(value.as_ref());
            let size = text.len() + name.len();
            if size > remaining {
                break;
            }
            remaining -= size;
            variables.insert(name.clone(), text);
        }
        Self {
            truncated: variables.len() < scope.len(),
            variables,
        }
    }

    pub(super) fn event(&self, id: &str, state: &str, pause: u64, reason: &str) -> Value {
        json!({"nodeId":id,"state":state,"pauseId":pause,"reason":reason,
            "variables":self.variables,"truncated":self.truncated})
    }
}

// Nested flows share one clock. Deduct host pauses in ordinary runs and
// inspection time in debug runs without exposing ordinary scopes.
pub(super) struct Clock<'a> {
    pub(super) debugging: bool,
    host_paused: &'a Cell<Duration>,
    inspecting: Duration,
}

impl<'a> Clock<'a> {
    pub(super) fn new(debugging: bool, host_paused: &'a Cell<Duration>) -> Self {
        Self {
            debugging,
            host_paused,
            inspecting: Duration::ZERO,
        }
    }

    pub(super) fn now(&self) -> Instant {
        Instant::now() - self.host_paused.get() - self.inspecting
    }

    pub(super) fn inspect(
        &mut self,
        node: &Node,
        scope: &mut Variables,
        internal: bool,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, super::Fault>,
    ) -> Result<(), super::Fault> {
        if !self.debugging {
            return Ok(());
        }
        let start = Instant::now();
        let changes = dispatch(node, StepData::Inspect(Snapshot::new(scope), internal))?;
        if let Value::Object(edits) = changes {
            for (path, value) in edits {
                if let Some(slot) = scope.get_mut(&path) {
                    *slot = std::sync::Arc::new(value);
                }
            }
        }
        self.inspecting += start.elapsed();
        Ok(())
    }
}

#[derive(Default)]
struct State {
    pause_id: u64,
    depth: usize,
    over: Option<usize>,
    pending: Option<&'static str>,
    resume: Option<mpsc::Sender<Command>>,
    editable: HashSet<String>,
}

enum Command {
    Set(String, Value),
    Resume,
}

#[derive(Default)]
pub struct Debugger(Mutex<State>);

impl Debugger {
    pub fn control(&self, params: &Value) -> Result<(), String> {
        let mut state = self.0.lock().map_err(|_| STALE)?;
        match params["action"].as_str() {
            Some("pause") if state.resume.is_none() => state.pending = Some("pause"),
            Some("set") if params["pauseId"] == state.pause_id => {
                let path = params["path"].as_str().ok_or(STALE)?;
                if !state.editable.contains(path) {
                    return Err("只能修改当前可见的局部变量和宏变量。".into());
                }
                let value = params.get("value").ok_or("请填写变量值。")?;
                state
                    .resume
                    .as_ref()
                    .ok_or(STALE)?
                    .send(Command::Set(path.to_owned(), value.clone()))
                    .map_err(|_| STALE)?;
            }
            Some(command @ ("continue" | "step" | "over"))
                if params["pauseId"] == state.pause_id =>
            {
                let resume = state.resume.take().ok_or(STALE)?;
                state.editable.clear();
                state.pending = (command == "step").then_some("step");
                state.over = (command == "over").then_some(state.depth);
                resume.send(Command::Resume).map_err(|_| STALE)?;
            }
            _ => return Err(STALE.into()),
        }
        Ok(())
    }

    pub(super) fn enter(&self) -> Result<(), String> {
        self.0.lock().map_err(|_| STALE)?.pending = Some("entry");
        Ok(())
    }

    pub(super) fn inspect(
        &self,
        node: &Node,
        mut snapshot: Snapshot,
        internal: bool,
        depth: usize,
        cancelled: &AtomicBool,
        notify: &impl Fn(Value) -> bool,
    ) -> Result<Value, String> {
        let mut edits = Value::Null;
        let mut state = self.0.lock().map_err(|_| STALE)?;
        // Controller calls and probes are not separate cards. They only
        // interrupt a polling loop when the user explicitly asks to pause.
        let reason = if internal && state.pending != Some("pause") {
            None
        } else {
            state
                .pending
                .take()
                .or_else(|| node.breakpoint.then_some("breakpoint"))
                .or_else(|| state.over.filter(|limit| depth <= *limit).map(|_| "step"))
        };
        if let Some(reason) = reason {
            state.depth = depth;
            state.over = None;
            let (tx, rx) = mpsc::channel();
            state.resume = Some(tx);
            state.editable = snapshot
                .variables
                .keys()
                .filter(|key| key.starts_with("局部.") || key.starts_with("宏."))
                .cloned()
                .collect();
            state.pause_id += 1;
            let pause_id = state.pause_id;
            drop(state);
            if !notify(snapshot.event(&node.id, "paused", pause_id, reason)) {
                return Err("已取消".into());
            }
            loop {
                if cancelled.load(Ordering::Acquire) {
                    return Err("已取消".into());
                }
                match rx.recv_timeout(Duration::from_millis(25)) {
                    Ok(Command::Resume) => break,
                    Ok(Command::Set(path, value)) => {
                        snapshot.variables.insert(path.clone(), preview(&value));
                        edits[path] = value;
                        if !notify(snapshot.event(&node.id, "paused", pause_id, reason)) {
                            return Err("已取消".into());
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => return Err(STALE.into()),
                }
            }
        } else {
            drop(state);
        }
        if cancelled.load(Ordering::Acquire) || !notify(snapshot.event(&node.id, "running", 0, ""))
        {
            return Err("已取消".into());
        }
        Ok(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, sync::Arc};

    fn node() -> Node {
        serde_json::from_value(json!({"kind":"tool","id":"n","plugin":"demo",
            "server":"srv","rawName":"step","breakpoint":true}))
        .unwrap()
    }

    #[test]
    fn ordinary_run_clock_deducts_host_pauses_and_never_inspects_breakpoints() {
        let paused = Cell::default();
        let mut clock = Clock::new(false, &paused);
        clock
            .inspect(&node(), &mut Variables::new(), false, &mut |_, _| {
                panic!("ordinary run exposed a debug snapshot")
            })
            .unwrap();
        let start = clock.now();
        paused.set(Duration::from_secs(5));
        assert!(start.duration_since(clock.now()) > Duration::from_secs(4));
    }

    #[test]
    fn step_skips_controller_calls_and_rejects_replayed_resume() {
        let control = Debugger::default();
        let other = Debugger::default();
        let node = node();
        let stop = AtomicBool::default();
        let seen = RefCell::new(vec![]);
        let notify = |event: Value| {
            if event["state"] == "paused" {
                let id = event["pauseId"].as_u64().unwrap();
                let mut seen = seen.borrow_mut();
                seen.push(event["reason"].as_str().unwrap().to_owned());
                assert_eq!(id, seen.len() as u64);
                let command = json!({"action":if id==1 {"step"} else {"continue"}, "pauseId":id});
                assert!(other.control(&command).is_err());
                assert!(
                    control
                        .control(&json!({"action":"continue","pauseId":id-1}))
                        .is_err()
                );
                control.control(&command).unwrap();
                assert!(control.control(&command).is_err());
            }
            true
        };
        let check = |internal| {
            control
                .inspect(
                    &node,
                    Snapshot::new(&Variables::new()),
                    internal,
                    0,
                    &stop,
                    &notify,
                )
                .unwrap();
        };
        check(false);
        check(true);
        assert_eq!(seen.borrow().len(), 1);
        check(false);
        check(false);
        control.control(&json!({"action":"pause"})).unwrap();
        check(true);
        assert_eq!(
            seen.into_inner(),
            ["breakpoint", "step", "breakpoint", "pause"]
        );
    }

    #[test]
    fn cancellation_at_entry_cannot_dispatch_an_action() {
        let debug = Debugger::default();
        let stop = AtomicBool::default();
        debug.enter().unwrap();
        let result = debug.inspect(
            &node(),
            Snapshot::new(&Variables::new()),
            false,
            0,
            &stop,
            &|event| {
                assert_eq!(event["state"], "paused");
                assert_eq!(event["reason"], "entry");
                stop.store(true, Ordering::Release);
                true
            },
        );
        assert!(result.is_err());
    }

    #[test]
    fn bounded_scope_previews_leave_original_values_intact() {
        let mut vars = Variables::new();
        let value = Arc::new(json!("图".repeat(5000)));
        for i in 0..32 {
            vars.insert(format!("v{i}"), value.clone());
        }
        vars.insert(
            "image".into(),
            Arc::new(json!({"data":"data:image/png;base64,xyz"})),
        );
        let snapshot = Snapshot::new(&vars);
        assert!(snapshot.truncated);
        assert!(!snapshot.variables["image"].contains("base64"));
        assert!(snapshot.variables["v0"].ends_with('…'));
        assert_eq!(vars["v0"].as_str().unwrap().len(), 15000);
    }
}
