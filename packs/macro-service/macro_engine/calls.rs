//! Synchronous calls share the root job. Async calls start a separate
//! interpreter with explicitly resolved arguments and a fresh tool session.
use super::{
    Action, Engine, Entry, Fault, HashMap, HashSet, Map, Node, Run, Step, StepData, Value,
    Variables, bindings, check_path, checked_steps, debug, json, lookup, valid_variable, walk,
};
use crate::macros::action::Definition;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Instant};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Invocation {
    pub(super) macro_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) linked_preset_id: Option<String>,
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
    action: Option<Definition>,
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
            repeated || matches!(node.action, Action::Flow(_) | Action::While { .. }),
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
            Action::While { body, .. } => visit(body, depth + 1, true, each),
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
    #[cfg(test)]
    pub fn from_library(library: &Value, root: &str, entries: Vec<Entry>) -> Result<Self, String> {
        Self::from_target(library, root, entries, None)
    }
    pub fn from_target(
        library: &Value,
        root: &str,
        entries: Vec<Entry>,
        parameters: Option<Value>,
    ) -> Result<Self, String> {
        Self::prepare_target(library, root, entries, parameters).map_err(|fault| fault.message)
    }

    // A running parent needs the error kind when it rechecks a child against
    // the live catalogue. Only the top-level launch converts errors to text.
    pub(crate) fn prepare_target(
        library: &Value,
        root: &str,
        entries: Vec<Entry>,
        parameters: Option<Value>,
    ) -> Result<Self, Fault> {
        let mut items = HashMap::new();
        for item in library["items"]
            .as_array()
            .ok_or("宏库无效。")?
            .iter()
            .filter(|item| item["kind"] == "macro")
        {
            if items
                .insert(item["id"].as_str().ok_or("宏编号无效。")?, item)
                .is_some()
            {
                return Err("宏编号重复。".into());
            }
        }
        let item = items.get(root).ok_or("宏不存在，请检查宏库。")?;
        let action = Definition::parse(item)?;
        let parameters = match (parameters, &action) {
            (Some(Value::Object(args)), Some(def)) => Some(Value::Object(def.bind(args)?)),
            (None, Some(def)) => Some(Value::Object(def.bind(Map::new())?)),
            (args @ (None | Some(Value::Object(_))), None) => args,
            _ => return Err("宏参数必须为对象。".into()),
        };
        let output = action.as_ref().map_or("", |def| def.output.as_str());
        let mut engine = Self::with_parameters(&item["steps"], entries, parameters, output)?;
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
    ) -> Result<usize, Fault> {
        let mut depth = 0;
        let mut targets = Vec::new();
        visit(nodes, 1, false, &mut |node, level, _| {
            depth = depth.max(level);
            if let Action::Call(call) = &node.action {
                targets.push((call, level));
            }
        });
        let too_deep = "子宏调用和分支嵌套过深，请减少嵌套层级。";
        if offset + depth > MAX_DEPTH {
            return Err(too_deep.into());
        }
        for (call, level) in targets {
            let id = &call.macro_id;
            let item = items
                .get(id.as_str())
                .ok_or("找不到被调用的宏，请重新选择。")?;
            let name = item["name"].as_str().unwrap_or_default();
            if !children.contains_key(id) {
                if !path.insert(id.clone()) {
                    return Err(format!("检测到循环调用「{name}」，请检查调用关系。").into());
                }
                let action = Definition::parse(item)
                    .map_err(|err| format!("子宏「{name}」无法运行。{err}"))?;
                let output = action.as_ref().map_or("", |def| def.output.as_str());
                let steps = checked_steps(&item["steps"], &self.entries, self.list, true, output);
                let steps = steps.map_err(|mut fault| {
                    fault.message = format!("子宏「{name}」无法运行。{}", fault.message);
                    fault
                })?;
                let height = self.prepare_calls(&steps, items, children, path, offset + level)?;
                path.remove(id);
                children.insert(
                    id.clone(),
                    Child {
                        name: name.to_owned(),
                        nodes: steps,
                        action,
                        depth: height,
                    },
                );
            }
            let definition = children[id].action.as_ref();
            let args = Definition::overlay(
                definition,
                call.linked_preset_id.as_deref(),
                call.args.clone(),
            )?;
            if let Some(def) = definition {
                def.check(&args, true)
                    .map_err(|err| format!("子宏「{name}」无法运行。{err}"))?;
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
            let bound = dispatch(node, StepData::Enter(resolved.map(|()| args)))?;
            let mut scope = super::initial_scope(Some(bound));
            match walk(&target.nodes, children, &mut scope, debug, dispatch) {
                Ok(control) => {
                    let value = control.returned().unwrap_or(Value::Null);
                    dispatch(node, StepData::Leave(Ok(debug::preview(&value))))?;
                    value
                }
                Err(mut fault) => {
                    if !fault.is_fatal() {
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
        if self.stack.is_empty() || self.stop.load(std::sync::atomic::Ordering::Acquire) {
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
    ) -> Result<Value, super::Fault> {
        let mismatch = "子宏调用与当前执行位置不符。";
        match data {
            StepData::Enter(args) => {
                let child = self.children.get(&call.macro_id).ok_or(mismatch)?;
                let args = args.and_then(|args| match &child.action {
                    Some(def) => def.bind(Definition::overlay(
                        Some(def),
                        call.linked_preset_id.as_deref(),
                        args,
                    )?),
                    None => Ok(args),
                });
                self.seq += 1;
                let frame = Frame {
                    macro_id: call.macro_id.clone(),
                    caught: node.caught,
                    name: child.name.clone(),
                    call_id: node.id.clone(),
                    seq: self.seq,
                    start: Instant::now(),
                    arguments: args
                        .as_ref()
                        .ok()
                        .filter(|_| self.debugging)
                        .map(debug::preview),
                };
                if let Err(message) = args {
                    self.report_call(&frame, "error", &message, None)?;
                    return Err(message.into());
                }
                self.report_call(&frame, "running", &child.name, None)?;
                self.stack.push(frame);
                Ok(Value::Object(args?))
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
    ) -> Result<(), crate::tool_executor::Cancelled> {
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
    fn linked_preset_is_pinned_for_synchronous_calls_and_never_rebound_by_name() {
        let mut invoke = call("child");
        invoke["linkedPresetId"] = json!("stable");
        let root = item(
            "root",
            json!([invoke,{"kind":"return","id":"done","value":{"$var":"result"}}]),
        );
        let mut child = item(
            "child",
            json!([{"kind":"return","id":"done","value":{"$var":"参数.x"}}]),
        );
        child["action"] = json!({"enabled":false,"inputs":[{"name":"x","type":"number","default":1}],
            "presets":[{"id":"stable","name":"常用","args":{"x":7}}]});
        let mut items = json!([root, child]);
        let original = prepare(items.clone()).unwrap();
        items[1]["action"]["presets"][0]["args"]["x"] = json!(8);
        assert_eq!(original.run(|_| true).unwrap(), Some(json!(7)));
        assert_eq!(
            prepare(items.clone()).unwrap().run(|_| true).unwrap(),
            Some(json!(8))
        );
        items[0]["steps"][0]["args"] = json!({"x":0});
        assert_eq!(
            prepare(items.clone()).unwrap().run(|_| true).unwrap(),
            Some(json!(0))
        );
        items[1]["action"]["presets"][0]["id"] = json!("replacement");
        assert!(prepare(items.clone()).is_err());
        items[0]["steps"][0]
            .as_object_mut()
            .unwrap()
            .remove("linkedPresetId");
        assert_eq!(
            prepare(items).unwrap().run(|_| true).unwrap(),
            Some(json!(0))
        );
    }

    #[test]
    fn action_inputs_are_typed_and_preserve_defaults_nulls_and_extra_arguments() {
        let mut root = item(
            "root",
            json!([{"id":"ret","kind":"return","value":{"$var":"参数"}}]),
        );
        root["action"] = json!({"enabled":false,"inputs":[
            {"name":"文","type":"text","required":true},
            {"name":"数","type":"number","default":0},
            {"name":"开","type":"boolean","required":true,"default":false},
            {"name":"选","type":"choice","options":["甲","乙"],"default":"乙"},
            {"name":"文件","type":"file"},
            {"name":"窗口","type":"window"},
            {"name":"数据","type":"json","default":{"$var":"原样"}},
            {"name":"空","type":"json","required":true,"default":null}
        ],"presets":[{"name":"部分","args":{"数":1}}]});
        let lib = json!({"items":[root]});
        let start = |args| Engine::from_target(&lib, "root", vec![], Some(args));
        assert!(prepare(json!([root])).err().unwrap().contains("必填"));
        assert!(start(json!([])).is_err());
        let result = start(json!({"文":"值","额外":true,"窗口":{"$window":"完整标题"}}))
            .unwrap()
            .run(|_| true)
            .unwrap();
        assert_eq!(
            result,
            Some(json!({
                "文":"值","额外":true,"数":0,"开":false,"选":"乙","文件":null,
                "窗口":{"$window":"完整标题"},"数据":{"$var":"原样"},"空":null
            }))
        );
        for (name, bad) in [
            ("文", json!(" ")),
            ("数", json!("1")),
            ("开", json!(1)),
            ("选", json!("丙")),
            ("文件", json!([])),
            ("窗口", json!("窗口")),
            ("窗口", json!({"$window":" "})),
            ("窗口", json!({"$window":"标题","id":"假的"})),
        ] {
            let mut args = json!({"文":"值"});
            args[name] = bad;
            assert!(start(args).err().unwrap().contains(name));
        }
    }

    #[test]
    fn calls_validate_each_site_then_recheck_resolved_values_before_entry() {
        let mut child = item(
            "child",
            json!([
                {"id":"set","kind":"variable","scope":"macro","name":"计数","op":"set","value":{"$var":"参数.n"}},
                {"id":"early","kind":"if","left":"参数.stop","op":"eq","right":true,
                  "then":[{"id":"end","kind":"return","value":"提前"}]}
            ]),
        );
        child["action"] = json!({"enabled":true,"inputs":[
            {"name":"n","type":"number","required":true},{"name":"stop","type":"boolean","default":false}
        ],"output":"宏.计数"});
        let mut root = item(
            "root",
            json!([
                {"id":"set","kind":"variable","scope":"macro","name":"x","op":"set","value":7},
                {"id":"a","kind":"call","macroId":"child","args":{"n":{"$var":"宏.x"}},"saveAs":"first"},
                {"id":"b","kind":"call","macroId":"child","args":{"n":8,"stop":true},"saveAs":"second"},
                {"id":"ret","kind":"return","value":[{"$var":"first"},{"$var":"second"}]}
            ]),
        );
        let result = prepare(json!([root, child]))
            .unwrap()
            .run(|_| true)
            .unwrap();
        assert_eq!(result, Some(json!([7, "提前"])));
        root["steps"][0]["value"] = json!("7");
        let error = prepare(json!([root, child]))
            .unwrap()
            .run(|event| {
                assert!(event.get("stack").is_none());
                true
            })
            .unwrap_err();
        assert!(error.contains("n"));
        for mode in ["sync", "async"] {
            root["steps"][2]["mode"] = json!(mode);
            for bad in [json!({}), json!({"n":false})] {
                root["steps"][2]["args"] = bad;
                let error = prepare(json!([root, child])).err().unwrap();
                assert!(error.contains("child") && error.contains("n"));
            }
        }
    }

    #[test]
    fn async_arguments_reenter_the_same_checked_target_as_manual_runs() {
        let mut child = item(
            "child",
            json!([
                {"id":"set","kind":"variable","scope":"macro","name":"out","op":"set",
                 "value":{"value":[{"$var":"参数.n"},{"$var":"参数.default"}]}}
            ]),
        );
        child["action"] = json!({"enabled":true,"inputs":[
            {"name":"n","type":"number","required":true},{"name":"default","type":"boolean","default":true}
        ],"output":"宏.out.value"});
        let mut root = item(
            "root",
            json!([
                {"id":"set","kind":"variable","scope":"macro","name":"x","op":"set","value":0},
                {"id":"a","kind":"call","mode":"async","macroId":"child","args":{"n":{"$var":"宏.x"}}}
            ]),
        );
        for value in [json!(9), json!("9")] {
            let valid = value.is_number();
            root["steps"][0]["value"] = value;
            let library = json!({"items":[root,child]});
            let engine = Engine::from_library(&library, "root", vec![]).unwrap();
            let grants = super::super::Grants::default();
            let mut run = engine.session(&|_| true, &grants, &engine.cancelled);
            let mut spawned = false;
            walk(
                &engine.nodes,
                &engine.children,
                &mut Variables::new(),
                None,
                &mut |node, data| {
                    if let StepData::Spawn(args) = data {
                        spawned = true;
                        let target = Engine::from_target(
                            &library,
                            "child",
                            vec![],
                            Some(Value::Object(args?)),
                        );
                        if valid {
                            assert_eq!(
                                target.unwrap().run(|_| true).unwrap(),
                                Some(json!([9, true]))
                            );
                        } else {
                            assert!(target.err().unwrap().contains("n"));
                        }
                        Ok(Value::Null)
                    } else {
                        run.dispatch(node, data)
                    }
                },
            )
            .unwrap();
            assert!(spawned);
        }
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
