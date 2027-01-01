//! Keep the worker blocked on its original request. A manual retry can only
//! repeat that action, using the same resolved arguments and tool session.
use super::{Action, Arc, Engine, Entry, Fault, Node, Run, Value, debug, json, target::Target};
use std::{
    sync::{Mutex, atomic::Ordering, mpsc},
    time::Duration,
};

const STALE: &str = "本次修复请求已失效。";
const INVALID: &str = "只能为当前点击动作修改定位。";

enum Decision {
    Retry,
    Replace(Arc<Target>),
    Fail,
}

struct Pending {
    ticket: String,
    replace_id: Option<String>,
    tx: mpsc::Sender<Decision>,
}

pub struct Repair {
    entries: Arc<[Entry]>,
    list: Option<usize>,
    pending: Mutex<Option<Pending>>,
}

impl Engine {
    pub fn enable_repair(&mut self) -> Arc<Repair> {
        let repair = Arc::new(Repair {
            entries: self.entries.clone(),
            list: self.list,
            pending: Mutex::default(),
        });
        self.repair = Some(repair.clone());
        repair
    }
}

fn has_binding(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("$var") || map.values().any(has_binding),
        Value::Array(items) => items.iter().any(has_binding),
        _ => false,
    }
}

// A conversion must not silently lose a return value, a user-defined input
// route, a binding, a failure policy, or an extra operation.
fn can_replace(node: &Node, entries: &[Entry]) -> bool {
    let Action::Tool(call) = &node.action else {
        return matches!(node.action, Action::Target(_));
    };
    let args = &call.args;
    if !call.save_as.is_empty()
        || node.failure.is_some()
        || args.values().any(has_binding)
        || (args.contains_key("window_id") && super::window_selector(args).is_none())
    {
        return false;
    }
    let spec = &entries[call.slot].spec;
    let only = |keys: &[&str]| args.keys().all(|k| keys.contains(&k.as_str()));
    let left = args.get("button").is_none_or(|v| v == "left");
    match (
        call.plugin.as_str(),
        call.server.as_str(),
        call.raw_name.as_str(),
    ) {
        ("rmt-uia", "uia", "invoke_control") => {
            spec["group"] == "uia"
                && only(&[
                    "window_id",
                    "name",
                    "automation_id",
                    "control_type",
                    "parent_id",
                    "parent_name",
                    "ancestors",
                ])
        }
        ("rmt-input", "input", "click_window") => {
            let mode = args
                .get("mode")
                .unwrap_or(&spec["parameters"]["properties"]["mode"]["default"]);
            spec["group"] == "input"
                && left
                && (mode.is_null() || mode == "foreground")
                && args.get("backend").is_none_or(|v| v == "auto")
                && args.get("count").is_none_or(|v| v == 1)
                && args.get("hold_ms").is_none_or(|v| v == 0)
                && args.get("interval_ms").is_none_or(|v| v == 0)
                && only(&[
                    "window_id",
                    "x",
                    "y",
                    "button",
                    "mode",
                    "backend",
                    "count",
                    "hold_ms",
                    "interval_ms",
                ])
        }
        ("rmt-input", "input", "screen_mouse") => {
            spec["group"] == "input"
                && left
                && args.get("action").is_some_and(|v| v == "click")
                && args.get("duration_ms").is_none_or(|v| v == 0)
                && only(&["action", "x", "y", "button", "duration_ms"])
        }
        _ => false,
    }
}

impl Repair {
    // A preview never consumes the live decision or retains the blocked
    // worker. A later failure in the same run has a different ticket.
    pub(crate) fn reviewing(&self, ticket: &str) -> bool {
        self.pending.lock().is_ok_and(|pending| {
            pending
                .as_ref()
                .is_some_and(|p| p.ticket == ticket && p.replace_id.is_some())
        })
    }
    fn replacement(&self, id: &str, value: &Value) -> Result<Arc<Target>, String> {
        if value["kind"] != "target"
            || !value.as_object().is_some_and(|obj| {
                obj.iter().all(|(key, field)| match key.as_str() {
                    "id" => field == id,
                    "breakpoint" => field.is_boolean(),
                    "disabled" => field == false,
                    "drafts" => field.as_object().is_some_and(|map| map.is_empty()),
                    "kind" | "scope" | "windowTitle" | "locators" | "targetAction"
                    | "timeoutMs" => true,
                    _ => false,
                })
            })
            || has_binding(value)
        {
            return Err(INVALID.into());
        }
        let mut target: Target = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
        target
            .validate(&self.entries, self.list)
            .map_err(|fault| fault.message)?;
        Ok(Arc::new(target))
    }

    pub fn control(&self, params: &Value) -> Result<(), String> {
        let mut pending = self.pending.lock().map_err(|_| STALE)?;
        let request = pending.as_ref().ok_or(STALE)?;
        if params["ticket"] != request.ticket {
            return Err(STALE.into());
        }
        // Validate before consuming the ticket so an editor can correct
        // an invalid replacement without losing the paused action.
        let decision = match (params["action"].as_str(), params.get("target")) {
            (Some("fail"), None) => Decision::Fail,
            (Some("retry"), None) => Decision::Retry,
            (Some("retry"), Some(value)) => {
                let id = request.replace_id.as_deref().ok_or(INVALID)?;
                Decision::Replace(self.replacement(id, value)?)
            }
            _ => return Err("无效的修复操作。".into()),
        };
        pending
            .take()
            .ok_or(STALE)?
            .tx
            .send(decision)
            .map_err(|_| STALE.into())
    }

    fn wait(
        &self,
        node: &Node,
        error: &Fault,
        stop: &super::AtomicBool,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Decision, &'static str> {
        let ticket = rmt_runtime::token().map_err(|_| "无法创建修复请求。")?;
        let replace = can_replace(node, &self.entries);
        let (tx, rx) = mpsc::channel();
        *self.pending.lock().map_err(|_| STALE)? = Some(Pending {
            ticket: ticket.clone(),
            replace_id: replace.then(|| node.id.clone()),
            tx,
        });
        let sent = emit(json!({
            "repair":true, "ticket":ticket, "message":debug::clip(&error.message),
            "canReplace":replace, "effect":error.effect(), "evidence":error.evidence,
        }));
        let result = loop {
            if !sent || stop.load(Ordering::Acquire) {
                break Err(crate::tool_executor::CANCELLED);
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(decision) => break Ok(decision),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break Err(STALE),
            }
        };
        *self.pending.lock().map_err(|_| STALE)? = None;
        result
    }
}

impl Run<'_> {
    pub(super) fn repairable(
        &mut self,
        node: &Node,
        emit: &dyn Fn(Value) -> bool,
        original: impl Fn(&mut Self, bool) -> Result<Value, Fault>,
    ) -> Result<Value, Fault> {
        let Some(repair) = self.repair else {
            return original(self, false);
        };
        let key = (
            self.stack.last().map(|frame| frame.macro_id.clone()),
            node.id.clone(),
        );
        let mut retry = false;
        loop {
            self.tools.check()?;
            let result = match self.replacements.get(&key).cloned() {
                Some(target) => target.execute(self, emit),
                None => original(self, retry),
            };
            let Err(error) = result else { return result };
            // An interrupted append may already be in the original file.
            // Finish the task so its receipt can be inspected without
            // offering a new write in the repair dialog.
            if let Action::Tool(call) = &node.action
                && self.entries[call.slot].spec["append"] == "jsonl-v1"
                && error.evidence != crate::domain::DispatchEvidence::NotSent
            {
                return Err(error);
            }
            if error.is_fatal()
                || error.disposition != super::Disposition::Propagate
                || node.caught
                || self.stack.iter().any(|frame| frame.caught)
            {
                return Err(error);
            }
            self.tools.check()?;
            let decision = repair
                .wait(node, &error, self.stop, emit)
                .map_err(Fault::fatal)?;
            self.tools.check()?;
            match decision {
                Decision::Fail => return Err(error),
                Decision::Retry => {}
                Decision::Replace(target) => {
                    self.replacements.insert(key.clone(), target);
                }
            }
            self.windows = None;
            retry = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Entry {
        Entry {
            spec: json!({"name":"screen_mouse","rawName":"screen_mouse","plugin":"rmt-input",
                "server":"input","group":"input","parameters":{"type":"object"}}),
            invoke: Arc::new(|_, _| panic!("unexpected input")),
            remember: None,
        }
    }

    fn click() -> Value {
        json!({"kind":"tool","id":"click","plugin":"rmt-input","server":"input",
            "rawName":"screen_mouse","args":{"action":"click","x":1,"y":1}})
    }

    fn target() -> Value {
        json!({"kind":"target","scope":"desktop","id":"click",
            "locators":[{"type":"point","args":{"x":2,"y":2}}]})
    }

    #[test]
    fn replacement_requires_an_unbound_plain_click_and_checked_destination() {
        let allowed =
            |step: &Value| can_replace(&serde_json::from_value(step.clone()).unwrap(), &[input()]);
        assert!(allowed(&click()));
        for (key, value) in [
            ("x", json!({"$var":"macro.x"})),
            ("action", json!("drag")),
            ("button", json!("right")),
            ("duration_ms", json!(1)),
            ("extra", json!(false)),
        ] {
            let mut step = click();
            step["args"][key] = value;
            assert!(!allowed(&step));
        }
        for (key, value) in [
            ("plugin", json!("spoof")),
            ("saveAs", json!("x")),
            ("failure", json!({"retries":1})),
        ] {
            let mut step = click();
            step[key] = value;
            assert!(!allowed(&step));
        }
        let mut window = click();
        window["rawName"] = json!("click_window");
        window["args"] = json!({"x":1,"y":2,"window_id":{"$window":"Target"}});
        assert!(allowed(&window));
        for (key, value) in [
            ("mode", json!("background")),
            ("window_id", json!("opaque-id")),
            ("count", json!(2)),
            ("hold_ms", json!(5)),
            ("backend", json!("windows_event")),
        ] {
            let mut step = window.clone();
            step["args"][key] = value;
            assert!(!allowed(&step));
        }
        let mut blocked = input();
        blocked.spec["blocked"] = json!(true);
        let mut engine = Engine::new(&json!([{"kind":"return","id":"r"}]), vec![blocked]).unwrap();
        let repair = engine.enable_repair();
        assert!(repair.replacement("click", &target()).is_err());
    }

    #[test]
    fn repair_accepts_visual_options_without_overriding_the_source_or_match_limit() {
        let mut detector = input();
        detector.spec = json!({"name":"find_color_pattern","rawName":"find_color_pattern",
            "plugin":"rmt-vision","server":"vision","group":"vision","readOnly":true,
            "parameters":{"type":"object"}});
        let mut engine = Engine::new(&json!([click()]), vec![input(), detector]).unwrap();
        let repair = engine.enable_repair();
        let mut updated = target();
        updated["locators"][0] = json!({"type":"color","args":{"color":"#00aabb","tolerance":12,
            "region":{"x":2,"y":0,"width":40,"height":25}}});
        assert!(repair.replacement("click", &updated).is_ok());
        for (key, value) in [
            ("max_results", json!(1)),
            ("path", json!("C:/other.png")),
            ("window_id", json!("unrelated")),
            ("tolerance", json!(300)),
        ] {
            let mut bad = updated.clone();
            bad["locators"][0]["args"][key] = value;
            assert!(repair.replacement("click", &bad).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn replacement_is_revalidated_and_reused_only_in_the_matching_macro() {
        use std::{cell::Cell, sync::atomic::AtomicUsize};
        let mut tool = input();
        tool.spec["approval"] = json!(true);
        let calls = Arc::new(AtomicUsize::default());
        let count = calls.clone();
        tool.invoke = Arc::new(move |args, _| {
            let index = count.fetch_add(1, Ordering::SeqCst);
            assert_eq!(args["x"], [1, 2, 2, 1][index]);
            if index == 0 {
                Err("初次点击失败".into())
            } else {
                Ok(json!({}))
            }
        });
        let lib = json!({"items":[{"id":"main","kind":"macro","steps":[
            {"id":"one","kind":"call","macroId":"child","args":{}},
            {"id":"two","kind":"call","macroId":"child","args":{}},
            click()]},{"id":"child","kind":"macro","name":"子宏","steps":[click()]}]});
        let mut engine = Engine::from_library(&lib, "main", vec![tool]).unwrap();
        engine.desktop_fixture = Some("repair-test-screen");
        let retried = Cell::new(false);
        let repair = engine.enable_repair();
        let approval = engine.approval.clone();
        let prompts = Cell::new(0);
        engine
            .run(|event| {
                if event["repair"] == true {
                    assert!(
                        !retried.replace(true),
                        "unexpected second repair request: {event}"
                    );
                    assert_eq!(event["canReplace"], true);
                    assert_eq!(event["stack"][0]["callId"], "one");
                    let replace = |target: Value| {
                        repair.control(
                            &json!({"ticket":event["ticket"],"action":"retry","target":target}),
                        )
                    };
                    for (key, value) in [
                        ("id", json!("other")),
                        ("kind", json!("tool")),
                        ("timeoutMs", json!(60001)),
                        (
                            "locators",
                            json!([{"type":"text","args":{"text":"unknown tool"}}]),
                        ),
                        ("saveAs", json!("value")),
                        (
                            "locators",
                            json!([{"type":"point","args":{"x":{"$var":"x"},"y":0}}]),
                        ),
                    ] {
                        let mut invalid = target();
                        invalid[key] = value;
                        assert!(replace(invalid).is_err());
                    }
                    replace(target()).unwrap();
                    assert!(replace(target()).is_err());
                } else if event["step"]["state"] == "approval" {
                    prompts.set(prompts.get() + 1);
                    approval
                        .decide(event["ticket"].as_str().unwrap(), "once")
                        .unwrap();
                }
                true
            })
            .unwrap();
        assert_eq!(prompts.get(), 4);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
}
