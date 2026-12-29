//! Named values are separate from tool outputs. Only the session store is
//! shared. A read-modify-write holds its lock for the entire operation.
use super::{
    Action, Comparison, Node, Run, Step, StepData, Variables, bindings, check_path, debug, lookup,
    valid_variable,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Local,
    Macro,
    Shared,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Op {
    Set,
    Read,
    Add,
    Subtract,
    Append,
    Delete,
    CompareSet,
    Wait,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Variable {
    scope: Scope,
    name: String,
    op: Op,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    expected: Value,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    save_as: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Operands {
    value: Value,
    expected: Value,
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || !valid_variable(name) {
        return Err("请填写变量名，不能包含点号、控制字符或首尾空格。".into());
    }
    Ok(())
}

// Keep user-selected names and nested JSON fields distinct.
pub(super) fn scoped(path: &str) -> Option<&str> {
    let (scope, rest) = path.split_once('.')?;
    if !matches!(scope, "局部" | "宏" | "共享") {
        return None;
    }
    let name = rest.split('.').next()?;
    Some(&path[..scope.len() + 1 + name.len()])
}

fn collect(value: &Value, names: &mut HashSet<String>) {
    match value {
        Value::Object(map) if map.len() == 1 && map.contains_key("$var") => {
            if let Some(path) = map["$var"].as_str() {
                collect_path(path, names);
            }
        }
        Value::Object(map) => map.values().for_each(|v| collect(v, names)),
        Value::Array(list) => list.iter().for_each(|v| collect(v, names)),
        _ => {}
    }
}

fn collect_path(path: &str, names: &mut HashSet<String>) {
    if let Some(key) = scoped(path).and_then(|key| key.strip_prefix("共享.")) {
        names.insert(key.to_owned());
    }
}

impl Action {
    pub(super) fn shared_inputs(&self) -> Vec<String> {
        let mut names = HashSet::new();
        match self {
            Action::Break | Action::Continue | Action::Try(_) | Action::Target(_) => {}
            Action::Return { value } => collect(value, &mut names),
            Action::Task(task) => collect(&task.task_id, &mut names),
            Action::Call(call) => call.args.values().for_each(|v| collect(v, &mut names)),
            Action::Tool(call) => call.args.values().for_each(|v| collect(v, &mut names)),
            Action::Variable(v) => {
                if !matches!(v.op, Op::Read | Op::Delete) {
                    collect(&v.value, &mut names);
                }
                if v.op == Op::CompareSet {
                    collect(&v.expected, &mut names);
                }
            }
            Action::If { predicate, .. } | Action::While { predicate, .. } => {
                for term in predicate.terms() {
                    collect_path(&term.left, &mut names);
                    if !term.unary() {
                        collect(&term.right, &mut names);
                    }
                }
            }
            Action::Flow(flow) => {
                flow.call.args.values().for_each(|v| collect(v, &mut names));
                if let Some(probe) = &flow.probe
                    && let Action::Tool(call) = &probe.action
                {
                    call.args.values().for_each(|v| collect(v, &mut names));
                }
                for path in flow.feedback.values() {
                    collect_path(path, &mut names);
                }
            }
        }
        names.into_iter().collect()
    }
}

impl Node {
    // Load only the names declared in this step, as a consistent snapshot.
    // Worker messages cannot nominate additional shared variables.
    pub(super) fn load_shared(
        &self,
        vars: &mut Variables,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, super::Fault>,
    ) -> Result<(), super::Fault> {
        if self.shared_inputs.is_empty() {
            return Ok(());
        }
        let Value::Object(values) = dispatch(self, StepData::Load)? else {
            return Err(BUSY.into());
        };
        for (name, value) in values {
            vars.insert(format!("共享.{name}"), Arc::new(value));
        }
        Ok(())
    }

    pub(super) fn clear_shared(&self, vars: &mut Variables) {
        for name in &self.shared_inputs {
            vars.remove(&format!("共享.{name}"));
        }
    }
}

fn sum(before: Option<&Value>, delta: &Value, subtract: bool) -> Result<Value, String> {
    const INVALID: &str = "加减操作需要数字。";
    const OVERFLOW: &str = "变量运算结果超出数值范围。";
    let zero = json!(0);
    let left = before.unwrap_or(&zero);
    let integer = |x: &Value| {
        x.as_i64()
            .map(i128::from)
            .or_else(|| x.as_u64().map(i128::from))
    };
    if let (Some(a), Some(b)) = (integer(left), integer(delta)) {
        let n = if subtract { a - b } else { a + b };
        return serde_json::Number::from_i128(n)
            .map(Value::Number)
            .ok_or(OVERFLOW.into());
    }
    let a = left.as_f64().ok_or(INVALID)?;
    let b = delta.as_f64().ok_or(INVALID)?;
    serde_json::Number::from_f64(if subtract { a - b } else { a + b })
        .map(Value::Number)
        .ok_or(OVERFLOW.into())
}

// Returns the value visible to saveAs, and whether a write occurred.
fn apply(
    values: &mut Variables,
    key: &str,
    op: Op,
    args: Operands,
) -> Result<(Value, bool), String> {
    let before = values.get(key).map(Arc::as_ref);
    let value = match op {
        Op::Read => {
            return Ok((
                before
                    .ok_or_else(|| format!("变量「{key}」尚未设置。"))?
                    .clone(),
                false,
            ));
        }
        Op::Delete => {
            let deleted = values.remove(key).is_some();
            return Ok((json!(deleted), deleted));
        }
        Op::CompareSet => {
            if let Some(current) = before
                && Comparison::Eq.test(current, &args.expected)?
            {
                values.insert(key.to_owned(), Arc::new(args.value));
                return Ok((json!(true), true));
            }
            return Ok((json!(false), false));
        }
        Op::Set => args.value,
        Op::Add | Op::Subtract => sum(before, &args.value, op == Op::Subtract)?,
        Op::Append => {
            let prefix = match before {
                None => "",
                Some(v) => v.as_str().ok_or("只能向文本变量追加内容。")?,
            };
            let suffix = match &args.value {
                Value::String(s) => s.clone(),
                Value::Number(_) | Value::Bool(_) => args.value.to_string(),
                _ => return Err("请追加文本、数字或布尔值。".into()),
            };
            Value::String(format!("{prefix}{suffix}"))
        }
        Op::Wait => return Err("等待仅适用于共享变量。".into()),
    };
    values.insert(key.to_owned(), Arc::new(value.clone()));
    Ok((value, true))
}

impl Variable {
    fn path(&self) -> String {
        let prefix = match self.scope {
            Scope::Local => "局部",
            Scope::Macro => "宏",
            Scope::Shared => "共享",
        };
        format!("{prefix}.{}", self.name)
    }

    fn operands(
        &self,
        resolve: &impl Fn(&str) -> Result<Option<Value>, String>,
    ) -> Result<Operands, String> {
        let mut value = Value::Null;
        let mut expected = Value::Null;
        if !matches!(self.op, Op::Delete | Op::Read) {
            value = self.value.clone();
            bindings(&mut value, resolve)?;
        }
        if self.op == Op::CompareSet {
            expected = self.expected.clone();
            bindings(&mut expected, resolve)?;
        }
        Ok(Operands { value, expected })
    }

    pub(super) fn validate(&self, available: &mut HashSet<String>) -> Result<(), String> {
        check_name(&self.name)?;
        if !self.save_as.is_empty() {
            check_name(&self.save_as)?;
        }
        if self.op == Op::Wait {
            if self.scope != Scope::Shared {
                return Err("等待仅适用于共享变量。".into());
            }
            if !(1..=9_007_199_254_740_991).contains(&self.timeout_ms.unwrap_or(10000)) {
                return Err("等待超时必须为正整数毫秒。".into());
            }
        }
        self.operands(&|path| check_path(available, path))?;
        if self.scope == Scope::Local {
            let key = self.path();
            match self.op {
                Op::Delete => {
                    available.remove(&key);
                }
                Op::Read => {
                    check_path(available, &key)?;
                }
                Op::CompareSet | Op::Wait => {}
                _ => {
                    available.insert(key);
                }
            }
        }
        if !self.save_as.is_empty() {
            available.insert(self.save_as.clone());
        }
        Ok(())
    }

    pub(super) fn execute(
        &self,
        node: &Node,
        vars: &mut Variables,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, super::Fault>,
    ) -> Result<(), super::Fault> {
        let args = self.operands(&|path| lookup(vars, path).map(|v| Some(v.clone())));
        let mut details = None;
        let data = args.and_then(|mut args| {
            if !matches!(self.op, Op::Read | Op::Delete) {
                details = Some(if self.op == Op::CompareSet {
                    debug::preview(&(&args.expected, &args.value))
                } else {
                    debug::preview(&args.value)
                });
            }
            if self.scope != Scope::Shared {
                let (value, _) = apply(vars, &self.path(), self.op, args)?;
                args = Operands {
                    value,
                    expected: Value::Null,
                };
            }
            Ok(args)
        });
        let value = dispatch(node, StepData::Variable(data, details))?;
        if !self.save_as.is_empty() {
            vars.insert(self.save_as.clone(), Arc::new(value));
        }
        Ok(())
    }

    pub(super) fn report(
        &self,
        run: &mut Run<'_>,
        data: Result<Operands, String>,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, super::Fault> {
        run.seq += 1;
        let step = Step::new(run.seq, 1, "variable", emit);
        step.show("running", &self.path())?;
        let result = data.map_err(super::Fault::from).and_then(|args| {
            run.tools.check()?;
            if self.scope == Scope::Shared {
                run.shared
                    .execute(self, args, run.stop, || run.tools.checked_now())
            } else {
                Ok(args.value)
            }
        });
        match result {
            Ok(value) => {
                step.emit(
                    "success",
                    &self.path(),
                    json!({"result":debug::preview(&value)}),
                )?;
                Ok(if self.save_as.is_empty() {
                    Value::Null
                } else {
                    value
                })
            }
            Err(message) => {
                step.show("error", &message.message)?;
                Err(message)
            }
        }
    }
}

#[derive(Clone, Default)]
struct State {
    values: Variables,
    versions: HashMap<String, u64>,
    version: u64,
}

impl State {
    fn into_snapshot(mut self) -> Value {
        let mut result = json!(debug::Snapshot::new(&self.values));
        self.versions
            .retain(|name, _| result["variables"].get(name).is_some());
        result["versions"] = json!(self.versions);
        result["version"] = json!(self.version);
        result
    }
}

#[derive(Default)]
pub struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    dirty: AtomicBool,
}

const BUSY: &str = "共享变量暂时不可用。";

impl Shared {
    fn change(
        &self,
        state: &mut State,
        key: &str,
        op: Op,
        args: Operands,
    ) -> Result<Value, String> {
        let (result, changed) = apply(&mut state.values, key, op, args)?;
        if changed {
            state.version += 1;
            if op == Op::Delete {
                state.versions.remove(key);
            } else {
                // A recreated name must not reuse the deleted value's version.
                state.versions.insert(key.to_owned(), state.version);
            }
            self.dirty.store(true, Ordering::Release);
            self.changed.notify_all();
        }
        Ok(result)
    }

    pub(super) fn load(&self, names: &[String]) -> Result<Value, String> {
        let state = self.state.lock().map_err(|_| BUSY)?;
        let mut out = Map::new();
        for name in names {
            if let Some(v) = state.values.get(name) {
                out.insert(name.clone(), v.as_ref().clone());
            }
        }
        Ok(Value::Object(out))
    }
    fn execute(
        &self,
        variable: &Variable,
        args: Operands,
        stop: &AtomicBool,
        now: impl Fn() -> Result<Instant, crate::tool_executor::Cancelled>,
    ) -> Result<Value, super::Fault> {
        let key = &variable.name;
        if variable.op == Op::Wait {
            let timeout = Duration::from_millis(variable.timeout_ms.unwrap_or(10000));
            let start = now()?;
            loop {
                // A paused reader must not block writers in other runs.
                let elapsed = now()?.duration_since(start);
                let state = self.state.lock().map_err(|_| BUSY)?;
                let left = timeout.saturating_sub(elapsed);
                if left.is_zero() {
                    return Err(super::Fault::timeout(format!(
                        "等待共享变量「{key}」超时。"
                    )));
                }
                if let Some(value) = state.values.get(key)
                    && Comparison::Eq.test(value, &args.value)?
                {
                    return Ok(value.as_ref().clone());
                }
                drop(
                    self.changed
                        .wait_timeout(state, left.min(Duration::from_millis(30)))
                        .map_err(|_| BUSY)?,
                );
            }
        }
        let mut state = self.state.lock().map_err(|_| BUSY)?;
        if stop.load(Ordering::Acquire) {
            return Err(crate::tool_executor::Cancelled.into());
        }
        self.change(&mut state, key, variable.op, args)
            .map_err(Into::into)
    }

    fn snapshot(&self) -> Result<Value, String> {
        let state = self.state.lock().map_err(|_| BUSY)?.clone();
        Ok(state.into_snapshot())
    }

    // A background run may have created a shared value since import preview.
    // Never let an imported step acquire that value by accident.
    pub(crate) fn with_unused<T>(
        &self,
        names: &Value,
        save: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let keys = names.as_array().ok_or("导入的共享变量无效。")?;
        if keys.is_empty() {
            return save();
        }
        let state = self.state.lock().map_err(|_| BUSY)?;
        for key in keys {
            let name = key.as_str().ok_or("导入的共享变量名无效。")?;
            check_name(name)?;
            if state.values.contains_key(name) {
                return Err(format!(
                    "共享变量名称已变化，当前会话已有「{name}」，请先核对后再试。"
                ));
            }
        }
        save()
    }

    pub(crate) fn restore_versions(&self, keys: &Value) -> Result<Value, String> {
        let state = self.state.lock().map_err(|_| BUSY)?;
        let mut versions = Map::new();
        for key in keys.as_array().ok_or(BUSY)? {
            let name = key.as_str().ok_or(BUSY)?;
            versions.insert(name.into(), json!(state.versions.get(name)));
        }
        Ok(Value::Object(versions))
    }

    // The keys are recomputed by recovery, never selected by the UI.
    // Keep the session lock through publication, just as for shared rename.
    pub(crate) fn with_restore_versions<T>(
        &self,
        keys: &Value,
        params: &Value,
        save: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let names = keys.as_array().ok_or(BUSY)?;
        if names.is_empty() {
            return save();
        }
        let state = self.state.lock().map_err(|_| BUSY)?;
        for name in names {
            let name = name.as_str().ok_or(BUSY)?;
            let version = state.versions.get(name);
            if params["sharedVersions"].get(name) != Some(&json!(version)) {
                return Err(format!("共享变量「{name}」已变化，请重新核对恢复范围。"));
            }
            if params["sharedMapping"][name] == "" && version.is_some() {
                return Err(format!(
                    "当前会话已有共享变量「{name}」，请先核对后再找回原定义。"
                ));
            }
        }
        save()
    }

    pub(crate) fn rename_with(
        &self,
        rename: &Value,
        save_library: impl FnOnce() -> Result<Value, String>,
    ) -> Result<Value, String> {
        let from = rename["from"].as_str().ok_or("请填写原变量名。")?;
        let to = rename["to"].as_str().ok_or("请填写新变量名。")?;
        check_name(from)?;
        check_name(to)?;
        if from == to {
            return Err("新旧变量名相同。".into());
        }
        let expected = match rename.get("expectedVersion") {
            Some(Value::Null) => None,
            Some(v) if v.is_u64() => v.as_u64(),
            _ => return Err("请提供共享变量的当前版本。".into()),
        };
        let mut state = self.state.lock().map_err(|_| BUSY)?;
        if state.versions.get(from).copied() != expected {
            return Err("共享变量已变化，请重新打开。".into());
        }
        if state.values.contains_key(to) {
            return Err("已存在同名共享变量，请换一个名称。".into());
        }
        // Keep the version check and move under one lock. Publish the library
        // first so a rejected revision or failed write leaves the session intact.
        let mut result = save_library()?;
        if let Some(value) = state.values.remove(from) {
            state.values.insert(to.to_owned(), value);
            state.versions.remove(from);
            state.version += 1;
            let version = state.version;
            state.versions.insert(to.to_owned(), version);
            self.changed.notify_all();
        }
        result["sharedVersion"] = json!(state.versions.get(to));
        let snapshot = state.clone();
        drop(state);
        result["shared"] = snapshot.into_snapshot();
        Ok(result)
    }

    pub fn update(&self) -> Option<Value> {
        self.dirty
            .swap(false, Ordering::AcqRel)
            .then(|| self.snapshot().ok())
            .flatten()
    }

    pub fn handle(&self, params: &Value) -> Result<Value, String> {
        if params["op"] == "versions" {
            let state = self.state.lock().map_err(|_| BUSY)?;
            return Ok(json!({"versions":state.versions}));
        }
        if params["op"] != "list" {
            let name = params["name"].as_str().ok_or("请填写变量名。")?;
            check_name(name)?;
            let op = match params["op"].as_str() {
                Some("set") if params.get("value").is_some() => Op::Set,
                Some("delete") => Op::Delete,
                _ => return Err("无效的共享变量操作。".into()),
            };
            let mut state = self.state.lock().map_err(|_| BUSY)?;
            // Compare inside the critical section, including the time between
            // opening an editor and submitting it while another macro runs.
            let current = state.versions.get(name).copied();
            if op == Op::Set && params.get("expectedVersion").is_none() {
                if current.is_some() {
                    return Err("已存在同名共享变量，请直接修改。".into());
                }
            } else if current.is_none() || current != params["expectedVersion"].as_u64() {
                return Err("共享变量已变化，请重新打开。".into());
            }
            self.change(
                &mut state,
                name,
                op,
                Operands {
                    value: params["value"].clone(),
                    expected: Value::Null,
                },
            )?;
        }
        self.snapshot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macro_engine::Engine;

    fn action(id: &str, scope: &str, name: &str, op: &str, value: Value) -> Value {
        json!({"kind":"variable","id":id,"scope":scope,"name":name,"op":op,"value":value})
    }

    fn run(shared: &Arc<Shared>, steps: Value) -> Result<Variables, String> {
        let mut engine = Engine::new(&steps, vec![])?;
        engine.shared = shared.clone();
        engine.execute(|_| true).map(|(vars, _)| vars)
    }

    #[test]
    fn nested_numbers_agree_for_conditions_wait_and_compare_set() {
        let store = Arc::new(Shared::default());
        let original = json!({"rows":[{"n":2.0}]});
        let expected = json!({"rows":[{"n":2}]});
        assert!(
            Comparison::Contains
                .test(&json!([original]), &expected)
                .unwrap()
        );
        assert!(!Comparison::Ne.test(&original, &expected).unwrap());
        let mut wait = action("wait", "shared", "a", "wait", expected.clone());
        wait["timeoutMs"] = json!(500);
        let mut cas = action("claim", "shared", "a", "compareSet", json!(42));
        cas["expected"] = expected;
        run(
            &store,
            json!([action("set", "shared", "a", "set", original), wait, cas]),
        )
        .unwrap();
        assert_eq!(store.load(&["a".into()]).unwrap()["a"], 42);
    }

    #[test]
    fn simultaneous_increments_and_single_compare_set_winner() {
        let store = Arc::new(Shared::default());
        let mut cas = action("claim", "shared", "owner", "compareSet", json!(1));
        store
            .handle(&json!({"op":"set","name":"owner","value":0}))
            .unwrap();
        cas["expected"] = json!(0);
        cas["saveAs"] = json!("won");
        let barrier = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        let mut steps = vec![cas.clone()];
                        for i in 0..125 {
                            steps.push(action(
                                &format!("inc{i}"),
                                "shared",
                                "hits",
                                "add",
                                json!(1),
                            ));
                        }
                        let mut engine = Engine::new(&Value::Array(steps), vec![]).unwrap();
                        engine.shared = store.clone();
                        barrier.wait();
                        let (vars, _) = engine.execute(|_| true).unwrap();
                        assert_eq!(vars.len(), 1);
                        vars["won"].as_bool().unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .filter(|won| *won)
                .count()
        });
        assert_eq!(winners, 1);
        assert_eq!(store.load(&["hits".into()]).unwrap()["hits"], 1000);
        assert!(
            store
                .handle(&json!({"op":"delete","name":"hits","expectedVersion":999}))
                .is_err()
        );
        assert!(
            store
                .handle(&json!({"op":"set","name":"hits","value":99,"create":true}))
                .is_err()
        );
        assert_eq!(store.update().unwrap()["variables"]["hits"], "1000");
        assert!(store.update().is_none());
    }

    #[test]
    fn manual_edits_guard_the_exact_shared_write_even_when_previews_match() {
        let store = Arc::new(Shared::default());
        let prefix = "x".repeat(5000);
        let first = store
            .handle(&json!({"op":"set","name":"a","value":format!("{prefix}old")}))
            .unwrap();
        let old = &first["versions"]["a"];
        let delete = json!({"op":"delete","name":"a","expectedVersion":old});
        let edit = json!({"op":"set","name":"a","expectedVersion":old,"value":5});
        let value = json!(format!("{prefix}new"));
        run(
            &store,
            json!([action("write", "shared", "a", "set", value.clone())]),
        )
        .unwrap();
        let second = store.update().unwrap();
        assert_eq!(first["variables"], second["variables"]);
        assert_ne!(old, &second["versions"]["a"]);
        assert!(store.handle(&delete).is_err());
        assert!(store.handle(&edit).is_err());
        assert!(store.handle(&json!({"op":"delete","name":"a"})).is_err());
        assert!(
            store
                .handle(&json!({"op":"set","name":"a","value":5}))
                .is_err()
        );
        assert_eq!(store.load(&["a".into()]).unwrap()["a"], value);

        store
            .handle(&json!({"op":"set","name":"b","value":0}))
            .unwrap();
        let remove = json!({"op":"delete","name":"a","expectedVersion":second["versions"]["a"]});
        assert!(
            store.handle(&remove).unwrap()["versions"]
                .get("a")
                .is_none()
        );
        let restored = store
            .handle(&json!({"op":"set","name":"a","value":value}))
            .unwrap();
        assert!(store.handle(&remove).is_err());
        let changed = store
            .handle(&json!({"op":"set","name":"a","value":5,
            "expectedVersion":restored["versions"]["a"]}))
            .unwrap();
        assert_eq!(changed["variables"]["a"], "5");
    }

    #[test]
    fn rename_moves_the_full_value_even_when_the_preview_omits_the_name() {
        let store = Shared::default();
        let value = json!({"data":"字".repeat(5000),"number":u64::MAX});
        for name in (0..16).map(|i| i.to_string()).chain(["旧".to_owned()]) {
            store
                .handle(&json!({"op":"set","name":name,"value":value}))
                .unwrap();
        }
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot["truncated"], true);
        assert!(snapshot["versions"].get("旧").is_none());
        let all = store.handle(&json!({"op":"versions"})).unwrap();
        assert_eq!(all.as_object().unwrap().len(), 1);
        assert_eq!(all["versions"]["旧"], 17);
        let rename = json!({"from":"旧","to":"新","expectedVersion":17});
        let result = store.rename_with(&rename, || Ok(json!({}))).unwrap();
        assert_eq!(result["sharedVersion"], 18);
        assert_eq!(result["shared"], store.snapshot().unwrap());
        assert!(result["shared"]["versions"].get("新").is_none());
        assert_eq!(
            store.load(&["旧".into(), "新".into()]).unwrap(),
            json!({"新":value})
        );
        let all = store.handle(&json!({"op":"versions"})).unwrap();
        assert_eq!(all["versions"]["新"], 18);
        assert!(all["versions"].get("旧").is_none());
    }

    #[test]
    fn rename_checks_both_names_and_the_exact_version_before_saving() {
        let store = Shared::default();
        let initial = store
            .handle(&json!({"op":"set","name":"a","value":null}))
            .unwrap();
        for rename in [
            json!({"from":"a","to":"a","expectedVersion":1}),
            json!({"from":"a","to":"a.b","expectedVersion":1}),
            json!({"from":" b","to":"b","expectedVersion":null}),
            json!({"from":"b","to":"a","expectedVersion":null}),
            json!({"from":"b","to":"c"}),
            json!({"from":"b","to":"c","expectedVersion":"1"}),
            json!({"from":"b","to":"c","expectedVersion":1}),
            json!({"from":"a","to":"b","expectedVersion":null}),
            json!({"from":"a","to":"b","expectedVersion":2}),
        ] {
            assert!(
                store
                    .rename_with(&rename, || panic!("unexpected save"))
                    .is_err()
            );
        }
        let rename = json!({"from":"a","to":"b","expectedVersion":1});
        assert_eq!(
            store
                .rename_with(&rename, || Err("write failed".into()))
                .unwrap_err(),
            "write failed"
        );
        assert_eq!(store.snapshot().unwrap(), initial);
        let result = store.rename_with(&rename, || Ok(json!({}))).unwrap();
        assert_eq!(result["shared"]["variables"], json!({"b":"null"}));
        assert_eq!(result["sharedVersion"], 2);
    }

    #[test]
    fn scopes_bind_typed_fields_and_never_reuse_a_deleted_shared_value() {
        let store = Arc::new(Shared::default());
        let mut read = action("read", "macro", "info", "read", Value::Null);
        read["saveAs"] = json!("copy");
        let mut steps = json!([
            action("first","shared","info","set",json!({"parts":[7,true]})),
            action("second","macro","info","set",json!({"$var":"共享.info.parts.0"})),
            action("local","local","info","set",json!("n=")),
            action("minus","macro","info","subtract",json!(2)),
            read,
            action("append","local","info","append",json!({"$var":"copy"})),
            {"id":"if","kind":"if","left":"共享.info.parts.1","op":"eq","right":true,
             "then":[action("del","shared","info","delete",Value::Null)], "else":[]}
        ]);
        let vars = run(&store, steps.clone()).unwrap();
        assert_eq!(*vars["局部.info"], "n=5");
        assert_eq!(*vars["宏.info"], 5);
        assert!(!vars.contains_key("共享.info"));
        steps[6]["then"].as_array_mut().unwrap().push(action(
            "after",
            "macro",
            "gone",
            "set",
            json!({"$var":"共享.info.parts.0"}),
        ));
        assert!(
            run(&store, steps)
                .unwrap_err()
                .contains("共享.info.parts.0")
        );
        assert!(
            run(
                &store,
                json!([action("check", "macro", "info", "read", Value::Null)])
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_updates_do_not_mutate_values_and_wait_is_cancellable() {
        let store = Arc::new(Shared::default());
        for (before, delta) in [
            (json!(true), json!(1)),
            (json!(u64::MAX), json!(1)),
            (json!(1), json!("2")),
        ] {
            run(
                &store,
                json!([action("init", "shared", "n", "set", before.clone())]),
            )
            .unwrap();
            assert!(run(&store, json!([action("a", "shared", "n", "add", delta)])).is_err());
            assert_eq!(store.load(&["n".into()]).unwrap()["n"], before);
        }
        let mut engine = Engine::new(
            &json!([action("wait", "shared", "n", "wait", json!(22))]),
            vec![],
        )
        .unwrap();
        engine.shared = store;
        let cancelled = engine.cancelled.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            engine.run(|event| {
                if event["step"]["state"] == "running" {
                    tx.send(()).unwrap();
                }
                true
            })
        });
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        cancelled.store(true, Ordering::Release);
        assert_eq!(thread.join().unwrap().unwrap_err(), "已取消");
    }
}
