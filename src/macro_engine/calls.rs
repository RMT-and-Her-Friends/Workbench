//! Synchronous calls share the root job. Async calls start a separate
//! interpreter with explicitly resolved arguments and a fresh tool session.
use super::{
    Action, Engine, Entry, HashMap, HashSet, Map, Node, Run, Step, StepData, Value, Variables,
    bindings, check_path, checked_steps, debug, json, lookup, valid_variable, walk,
};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Instant};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Invocation {
    pub(super) macro_id: String,
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    pub(super) detached: bool,
    pub(super) args: Map<String, Value>,
    #[serde(default)]
    pub(super) save_as: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Sync,
    Async,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Child {
    name: String,
    pub(super) nodes: Vec<Node>,
    #[serde(skip)]
    depth: usize,
}

pub(super) type Children = HashMap<String, Child>;

// Include both branch nesting and synchronous calls in the interpreter's
// stack budget. A flat map keeps diamonds from expanding into copies.
const MAX_DEPTH: usize = 64;

pub(super) fn visit<'a>(
    nodes: &'a [Node],
    depth: usize,
    repeated: bool,
    each: &mut impl FnMut(&'a Node, usize, bool),
) {
    for node in nodes.iter().filter(|n| !n.disabled) {
        each(
            node,
            depth,
            repeated || matches!(node.action, Action::Flow(_)),
        );
        match &node.action {
            Action::Try(handler) => {
                for branch in [&handler.body, &handler.catch, &handler.finally] {
                    visit(branch, depth + 1, repeated, each);
                }
            }
            Action::If {
                then, otherwise, ..
            } => {
                visit(then, depth + 1, repeated, each);
                visit(otherwise, depth + 1, repeated, each);
            }
            Action::Flow(flow) => {
                for branch in flow.branches.values() {
                    visit(branch, depth + 1, true, each);
                }
            }
            _ => {}
        }
    }
}

impl Engine {
    pub fn from_library(library: &Value, root: &str, entries: Vec<Entry>) -> Result<Self, String> {
        Self::from_target(library, root, entries, None)
    }
    pub fn from_target(
        library: &Value,
        root: &str,
        entries: Vec<Entry>,
        parameters: Option<Value>,
    ) -> Result<Self, String> {
        let items: HashMap<_, _> = library["items"]
            .as_array()
            .ok_or("宏库无效。")?
            .iter()
            .filter(|item| item["kind"] == "macro")
            .filter_map(|item| Some((item["id"].as_str()?, item)))
            .collect();
        let item = items.get(root).ok_or("宏不存在，请检查宏库。")?;
        let mut engine = Self::with_parameters(&item["steps"], entries, parameters)?;
        let mut path = HashSet::from([root.to_owned()]);
        let mut children = Children::new();
        engine.prepare_calls(&engine.nodes, &items, &mut children, &mut path, 0)?;
        // A breakpoint in a separately scheduled task must not suppress
        // the initial pause of this job. Only ship synchronous callees.
        let mut synchronous = HashSet::new();
        let mut pending = vec![engine.nodes.as_slice()];
        while let Some(nodes) = pending.pop() {
            visit(nodes, 1, false, &mut |node, _, _| {
                if let Action::Call(call) = &node.action
                    && !call.asynchronous()
                    && synchronous.insert(call.macro_id.clone())
                {
                    pending.push(&children[&call.macro_id].nodes);
                }
            });
        }
        children.retain(|id, _| synchronous.contains(id));
        engine.children = children;
        Ok(engine)
    }

    fn prepare_calls(
        &self,
        nodes: &[Node],
        items: &HashMap<&str, &Value>,
        children: &mut Children,
        path: &mut HashSet<String>,
        offset: usize,
    ) -> Result<usize, String> {
        let mut depth = 0;
        let mut targets = Vec::new();
        visit(nodes, 1, false, &mut |node, level, _| {
            depth = depth.max(level);
            if let Action::Call(call) = &node.action {
                targets.push((&call.macro_id, level));
            }
        });
        let too_deep = "子宏调用和分支嵌套过深，请减少嵌套层级。";
        if offset + depth > MAX_DEPTH {
            return Err(too_deep.into());
        }
        for (id, level) in targets {
            let item = items
                .get(id.as_str())
                .ok_or("找不到被调用的宏，请重新选择。")?;
            let name = item["name"].as_str().unwrap_or_default();
            if !children.contains_key(id) {
                if !path.insert(id.clone()) {
                    return Err(format!("检测到循环调用「{name}」，请检查调用关系。"));
                }
                let steps = checked_steps(&item["steps"], &self.entries, self.list, true)
                    .map_err(|err| format!("子宏「{name}」无法运行。{err}"))?;
                let height = self.prepare_calls(&steps, items, children, path, offset + level)?;
                path.remove(id);
                children.insert(
                    id.clone(),
                    Child {
                        name: name.to_owned(),
                        nodes: steps,
                        depth: height,
                    },
                );
            }
            depth = depth.max(level + children[id].depth);
            if offset + depth > MAX_DEPTH {
                return Err(too_deep.into());
            }
        }
        Ok(depth)
    }
}

impl Invocation {
    pub(super) fn asynchronous(&self) -> bool {
        matches!(self.mode, Mode::Async)
    }

    pub(super) fn validate(&mut self, available: &mut HashSet<String>) -> Result<(), String> {
        if self.macro_id.is_empty() {
            return Err("请选择要调用的宏。".into());
        }
        for (key, value) in &mut self.args {
            if key.is_empty() || !valid_variable(key) {
                return Err("请检查子宏参数名，不能留空或包含点号、控制字符或首尾空格。".into());
            }
            bindings(value, &|path| check_path(available, path))?;
        }
        if !valid_variable(&self.save_as) {
            return Err("请检查子宏返回值的保存名称。".into());
        }
        if !self.save_as.is_empty() {
            available.insert(self.save_as.clone());
        }
        Ok(())
    }

    pub(super) fn execute(
        &self,
        node: &Node,
        children: &Children,
        variables: &mut Variables,
        debug: Option<&mut debug::Clock>,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, super::Fault>,
    ) -> Result<(), super::Fault> {
        let mut args = self.args.clone();
        let resolved = args.values_mut().try_for_each(|value| {
            bindings(value, &|path| {
                lookup(variables, path).map(|v| Some(v.clone()))
            })
        });
        node.clear_shared(variables);
        let result = if self.asynchronous() {
            dispatch(node, StepData::Spawn(resolved.map(|()| args)))?
        } else {
            let target = children.get(&self.macro_id).ok_or("找不到被调用的宏。")?;
            dispatch(
                node,
                StepData::Enter(resolved.map(|()| debug.is_some().then(|| debug::preview(&args)))),
            )?;
            let mut scope = super::initial_scope(Some(Value::Object(args)));
            match walk(&target.nodes, children, &mut scope, debug, dispatch) {
                Ok(control) => {
                    let value = control.returned().unwrap_or(Value::Null);
                    dispatch(node, StepData::Leave(Ok(debug::preview(&value))))?;
                    value
                }
                Err(mut fault) => {
                    if !fault.fatal {
                        dispatch(node, StepData::Leave(Err(fault.message.clone())))?;
                        fault.message =
                            format!("子宏「{}」执行失败。{}", target.name, fault.message);
                    }
                    return Err(fault);
                }
            }
        };
        if !self.save_as.is_empty() {
            variables.insert(self.save_as.clone(), Arc::new(result));
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Frame {
    pub(super) macro_id: String,
    #[serde(skip)]
    pub(super) caught: bool,
    name: String,
    call_id: String,
    #[serde(skip)]
    seq: usize,
    #[serde(skip)]
    start: Instant,
    #[serde(skip)]
    arguments: Option<String>,
}

pub(super) fn stack_value(stack: &[Frame]) -> Option<Value> {
    (!stack.is_empty()).then(|| json!(stack))
}

impl Run<'_> {
    pub(super) fn child_error(&self, message: String) -> String {
        if self.stack.is_empty() || message == "已取消" {
            return message;
        }
        let path = self
            .stack
            .iter()
            .map(|frame| frame.name.as_str())
            .collect::<Vec<_>>()
            .join(" › ");
        format!("子宏「{path}」执行失败。{message}")
    }

    pub(super) fn invoke_child(
        &mut self,
        node: &Node,
        call: &Invocation,
        data: StepData,
    ) -> Result<Value, String> {
        let mismatch = "子宏调用与当前执行位置不符。";
        match data {
            StepData::Enter(args) => {
                let child = self.children.get(&call.macro_id).ok_or(mismatch)?;
                self.seq += 1;
                let frame = Frame {
                    macro_id: call.macro_id.clone(),
                    caught: node.caught,
                    name: child.name.clone(),
                    call_id: node.id.clone(),
                    seq: self.seq,
                    start: Instant::now(),
                    arguments: args.as_ref().ok().cloned().flatten(),
                };
                if let Err(message) = args {
                    self.report_call(&frame, "error", &message, None)?;
                    return Err(message);
                }
                self.report_call(&frame, "running", &child.name, None)?;
                self.stack.push(frame);
                Ok(Value::Null)
            }
            StepData::Leave(result) => {
                let frame = self.stack.pop().ok_or(mismatch)?;
                if frame.call_id != node.id || frame.macro_id != call.macro_id {
                    return Err(mismatch.into());
                }
                match &result {
                    Ok(preview) => {
                        self.report_call(&frame, "success", &frame.name, Some(preview))?
                    }
                    Err(message) => self.report_call(&frame, "error", message, None)?,
                }
                Ok(Value::Null)
            }
            _ => Err(mismatch.into()),
        }
    }

    fn report_call(
        &self,
        frame: &Frame,
        state: &str,
        text: &str,
        result: Option<&str>,
    ) -> Result<(), String> {
        let emit = |mut event: Value| {
            event["nodeId"] = json!(frame.call_id);
            if let Some(stack) = stack_value(&self.stack) {
                event["stack"] = stack;
            }
            if self.debugging {
                event["step"]["elapsedMs"] = json!(frame.start.elapsed().as_millis());
                event["step"]["arguments"] = json!(frame.arguments);
            }
            (self.report)(event)
        };
        Step::new(frame.seq, 1, "call", &emit).emit(state, text, json!({"result":result}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn item(id: &str, steps: Value) -> Value {
        json!({"kind":"macro","id":id,"name":id,"steps":steps})
    }
    fn call(target: &str) -> Value {
        json!({"id":"call","kind":"call","macroId":target,"args":{},"saveAs":"result"})
    }
    fn prepare(items: Value) -> Result<Engine, String> {
        Engine::from_library(&json!({"items":items}), "root", vec![])
    }

    #[test]
    fn async_targets_are_checked_but_do_not_share_the_callers_debugger() {
        let mut launch = call("child");
        launch["mode"] = json!("async");
        let mut join = json!({"id":"join","kind":"task","op":"wait","taskId":{"$var":"result"},"saveAs":"answer"});
        let root = item("root", json!([launch, join]));
        let child = item(
            "child",
            json!([{"id":"ret","kind":"return","value":{"$var":"参数.x"},"breakpoint":true}]),
        );
        assert!(prepare(json!([root, child])).unwrap().children.is_empty());
        let cycle = item("child", json!([call("root")]));
        assert!(
            prepare(json!([root, cycle]))
                .err()
                .unwrap()
                .contains("循环调用")
        );
        join["taskId"] = json!("");
        assert!(prepare(json!([item("root", json!([launch, join])), child])).is_err());
        launch["mode"] = json!("invalid");
        assert!(prepare(json!([item("root", json!([launch])), child])).is_err());
    }

    #[test]
    fn children_are_checked_before_execution_and_cannot_escape_their_own_loops() {
        for (child, expected) in [
            (call("root"), "循环调用"),
            (call("child"), "循环调用"),
            (call("missing"), "找不到"),
            (json!({"kind":"break","id":"bad"}), "循环内部"),
            (
                json!({"kind":"return","id":"bad","value":{"$var":"局部.a"}}),
                "找不到变量",
            ),
            (
                json!({"kind":"return","id":"bad","drafts":{"call":[]}}),
                "参数编辑",
            ),
        ] {
            let root = item(
                "root",
                json!([{"kind":"variable","scope":"local","name":"a","op":"set","value":1,"id":"set"},
                {"kind":"if","id":"cond","left":"局部.a","op":"eq","right":0,"then":[call("child")]}]),
            );
            let error = prepare(json!([root, item("child", json!([child]))]))
                .err()
                .unwrap();
            assert!(error.contains(expected), "{error}");
        }
        let mut skipped = call("missing");
        skipped["disabled"] = json!(true);
        let root = item(
            "root",
            json!([skipped,{"kind":"return","id":"ok","value":7}]),
        );
        let unused = item("unused", json!([call("unused")]));
        assert_eq!(
            prepare(json!([root, unused]))
                .unwrap()
                .run(|_| true)
                .unwrap(),
            Some(json!(7))
        );
    }

    #[test]
    fn nested_calls_use_fresh_scopes_typed_returns_and_one_snapshot() {
        let root = item(
            "root",
            json!([
                {"id":"set","kind":"variable","scope":"shared","name":"payload","op":"set","value":{"items":[true,4]}},
                {"id":"call","kind":"call","macroId":"middle","args":{"arg":{"$var":"共享.payload"}},"saveAs":"first"},
                {"id":"again","kind":"call","macroId":"middle","args":{"arg":false},"saveAs":"second"},
                {"id":"done","kind":"return","value":[{"$var":"first"},{"$var":"second"},{"$var":"共享.count"}]}
            ]),
        );
        let middle = item(
            "middle",
            json!([
                {"id":"call","kind":"call","macroId":"leaf","args":{"input":{"$var":"参数.arg"}},"saveAs":"x"},
                {"id":"done","kind":"return","value":{"$var":"x"}}
            ]),
        );
        let leaf = item(
            "leaf",
            json!([
                {"id":"visit","kind":"variable","scope":"shared","name":"count","op":"add","value":1},
                {"id":"private","kind":"variable","scope":"macro","name":"n","op":"add","value":1},
                {"id":"done","kind":"return","value":[{"$var":"参数.input"},{"$var":"宏.n"}]},
                {"id":"bad","kind":"return","value":null}
            ]),
        );
        let engine = prepare(json!([root, middle, leaf])).unwrap();
        assert_eq!(engine.children.len(), 2);
        let events = RefCell::new(vec![]);
        let (scope, result) = engine
            .execute(|event| {
                if event["step"]["state"] == "success" {
                    events.borrow_mut().push(event);
                }
                true
            })
            .unwrap();
        assert_eq!(result, Some(json!([[{"items":[true,4]},1],[false,1],2])));
        assert_eq!(scope.len(), 2);
        let events = events.into_inner();
        assert!(!events.iter().any(|e| e["nodeId"] == "bad"));
        let inner = events.iter().find(|e| e["nodeId"] == "visit").unwrap();
        assert_eq!(
            inner["stack"],
            json!([{"name":"middle","macroId":"middle","callId":"call"},
            {"name":"leaf","macroId":"leaf","callId":"call"}])
        );
        assert!(events.last().unwrap().get("stack").is_none());
    }

    #[test]
    fn falling_off_the_end_returns_null_and_child_errors_stop_the_caller() {
        let root = item(
            "root",
            json!([call("child"),{"id":"done","kind":"return","value":{"$var":"result"}}]),
        );
        let child = item(
            "child",
            json!([{"kind":"variable","id":"set","name":"n","scope":"local","op":"set","value":17}]),
        );
        assert_eq!(
            prepare(json!([root, child]))
                .unwrap()
                .run(|_| true)
                .unwrap(),
            Some(Value::Null)
        );
        let broken = item(
            "child",
            json!([{"id":"done","kind":"return","value":{"$var":"参数.missing"}}]),
        );
        let error = prepare(json!([root, broken]))
            .unwrap()
            .run(|event| {
                assert!(event["nodeId"] != "done" || event["stack"][0]["macroId"] == "child");
                true
            })
            .unwrap_err();
        assert!(
            error.contains("child") && error.contains("参数.missing"),
            "{error}"
        );
    }
}
