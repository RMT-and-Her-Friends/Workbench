//! Asynchronous instances outlive the editor selection and have independent
//! tool bindings, grants, cancellation and result slots. Only the desktop
//! session holds task IDs and outcomes. They are never written to the library.
pub(crate) use super::operation_history::History;
use super::{Approval, End, Engine, Registry, Review, RunControl, Shared};
use crate::{
    domain::Entry,
    macro_engine::Fault,
    tool_executor::{CANCELLED, Cancelled, Checkpoint},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(super) type Emit = Arc<dyn Fn(&str, Value) -> bool + Send + Sync>;
const UNKNOWN: &str = "找不到任务，任务 ID 无效或记录已过期。";
const HISTORY: usize = 256;
const HISTORY_BYTES: usize = 64 * 1024 * 1024;
// A fast loop must not be able to start an unbounded number of OS processes.
const MAX_RUNNING: usize = 32;

struct Active {
    _slot: super::instances::Slot,
    permit: super::access::Permit,
    approval: Arc<Approval>,
    control: Arc<RunControl>,
    // A detached edge starts a new cancellation tree. Keep all ancestors so
    // stopping a grandparent works even after the intermediate task returned.
    ancestors: Vec<String>,
}

struct Outcome {
    finished_at: Instant,
    result: Result<Option<Value>, String>,
    review: Review,
    end: End,
    bytes: usize,
}

// Estimate retained JSON allocations without serializing (or copying) large
// screenshots. Container capacity and strings dominate the retained size.
fn value_bytes(value: &Value) -> usize {
    match value {
        Value::String(s) => s.capacity(),
        Value::Array(items) => {
            items.capacity() * size_of::<Value>() + items.iter().map(value_bytes).sum::<usize>()
        }
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| size_of::<(String, Value)>() + key.capacity() + value_bytes(value))
            .sum(),
        _ => 0,
    }
}

impl Outcome {
    fn status(&self) -> &'static str {
        if self.end == End::Stopped {
            "stopped"
        } else if self.result.is_err() || self.review.unresolved > 0 {
            "error"
        } else {
            "success"
        }
    }
    fn value(&self) -> Option<&Value> {
        self.result
            .as_ref()
            .ok()?
            .as_ref()
            .filter(|_| self.end == End::Exited && self.review.unresolved == 0)
    }
}

#[derive(Default)]
struct State {
    active: HashMap<String, Active>,
    recent: VecDeque<(String, Arc<Outcome>)>,
    waiting: HashMap<String, String>,
}

impl State {
    fn stop_descendants(&self, id: &str) {
        for task in self.active.values() {
            if task.ancestors.iter().any(|parent| parent == id) {
                task.control.stop();
            }
        }
    }

    fn outcome(&self, id: &str) -> Result<Option<Arc<Outcome>>, String> {
        if self.active.contains_key(id) {
            return Ok(None);
        }
        self.recent
            .iter()
            .rev()
            .find(|(key, _)| key == id)
            .map(|(_, result)| Some(result.clone()))
            .ok_or_else(|| UNKNOWN.into())
    }

    fn trim(&mut self, budget: usize) {
        // An oversized result should not evict every other result. Keep it
        // only long enough to deliver it to already registered waiters.
        let pinned = |id: &str| self.waiting.values().any(|target| target == id);
        self.recent
            .retain(|(id, result)| result.bytes <= budget || pinned(id));
        let mut count = self.recent.len();
        let mut bytes: usize = self
            .recent
            .iter()
            .filter(|(_, result)| result.bytes <= budget)
            .map(|(_, result)| result.bytes)
            .sum();
        self.recent.retain(|(id, result)| {
            if (count <= HISTORY && bytes <= budget) || pinned(id) {
                return true;
            }
            count -= 1;
            bytes -= result.bytes;
            false
        });
    }
}

// The service must supply a connected registrar. Isolated engine tests have
// no service process or host and exercise the same scheduling paths locally.
#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Default))]
pub(crate) enum Admission {
    Connected(crate::native::tasks::Client),
    #[cfg(test)]
    #[default]
    Local,
}

impl From<crate::native::tasks::Client> for Admission {
    fn from(client: crate::native::tasks::Client) -> Self {
        Self::Connected(client)
    }
}

#[cfg_attr(test, derive(Default))]
pub(super) struct Pool {
    pub(super) instances: super::instances::Instances,
    pub(super) admission: Admission,
    state: Mutex<State>,
    changed: Condvar,
}

impl Pool {
    pub(super) fn new(admission: Admission) -> Self {
        Self {
            admission,
            instances: Default::default(),
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    pub(super) fn admit(
        self: &Arc<Self>,
        data: &Value,
        control: &Arc<RunControl>,
    ) -> Result<(), String> {
        use crate::native::tasks::Control;
        let id = data["id"].as_str().ok_or("缺少任务编号。")?.to_owned();
        let pausable = data["mode"] != "debug";
        let target = Arc::downgrade(control);
        let pool = Arc::downgrade(self);
        let signal = move |action| {
            let Some(target) = target.upgrade() else {
                return;
            };
            match action {
                Control::Stop => {
                    if target.stop()
                        && let Some(pool) = pool.upgrade()
                    {
                        pool.stop_descendants(&id);
                    }
                }
                Control::Pause | Control::Resume if pausable => {
                    target.pause(action == Control::Pause);
                }
                _ => {}
            }
        };
        match self.admission {
            Admission::Connected(client) => {
                crate::tasks::admit(client, data, control.cancellation(), signal)
            }
            #[cfg(test)]
            Admission::Local => Ok(()),
        }
    }

    pub(super) fn revoke(&self, id: &str, auto: bool) {
        self.stop_matching(|permit| permit.matches(id, auto));
    }

    pub(super) fn stop_matching(&self, matches: impl Fn(&super::access::Permit) -> bool) {
        for task in self.lock().active.values().filter(|t| matches(&t.permit)) {
            task.control.stop();
        }
        self.changed.notify_all();
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn running(&self) -> bool {
        !self.lock().active.is_empty()
    }

    pub(super) fn active_controls(&self) -> Vec<Arc<RunControl>> {
        self.lock()
            .active
            .values()
            .map(|t| t.control.clone())
            .collect()
    }

    pub(super) fn stop_all(&self) {
        for task in self.lock().active.values() {
            task.control.stop();
        }
        self.changed.notify_all();
    }

    pub(super) fn stop_descendants(&self, id: &str) {
        self.lock().stop_descendants(id);
        self.changed.notify_all();
    }

    pub(super) fn stop(&self, id: &str) -> Result<bool, String> {
        let state = self.lock();
        let Some(task) = state.active.get(id) else {
            return state.outcome(id).map(|_| false);
        };
        let stopped = task.control.stop();
        if stopped {
            state.stop_descendants(id);
        }
        self.changed.notify_all();
        Ok(stopped)
    }

    fn pause(&self, id: &str, paused: bool) -> Result<bool, String> {
        let state = self.lock();
        let Some(task) = state.active.get(id) else {
            return state.outcome(id).map(|_| false);
        };
        let control = task.control.clone();
        drop(state);
        Ok(control.pause(paused))
    }

    pub(super) fn control(&self, id: &str, method: &str, params: &Value) -> Result<Value, String> {
        if method == "macro.stop" {
            return self.stop(id).map(|_| Value::Null);
        }
        if method == "macro.pause" {
            return self
                .pause(id, super::pause_request(params)?)
                .map(Value::Bool);
        }
        let state = self.lock();
        let task = state.active.get(id).ok_or("本次运行已结束。")?;
        if method != "macro.decide" || task.control.cancelled() {
            return Err("当前任务无法接受此操作。".into());
        }
        super::decide(&task.approval, params)
    }

    fn finish(&self, id: &str, result: Result<Option<Value>, String>) -> Arc<Outcome> {
        self.complete(id, result, Review::default())
    }

    fn complete(
        &self,
        id: &str,
        mut result: Result<Option<Value>, String>,
        review: Review,
    ) -> Arc<Outcome> {
        let bytes = result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map_or(0, value_bytes);
        let mut state = self.lock();
        let task = state.active.remove(id).expect("registered task");
        let end = task.control.finish(&mut result);
        let bytes = result.as_ref().err().map_or(bytes, String::capacity);
        if end != End::Exited || result.is_err() {
            state.stop_descendants(id);
        }
        let outcome = Arc::new(Outcome {
            finished_at: Instant::now(),
            result,
            review,
            end,
            bytes,
        });
        state.recent.push_back((id.to_owned(), outcome.clone()));
        state.trim(HISTORY_BYTES);
        self.changed.notify_all();
        outcome
    }

    fn wait(
        &self,
        caller: &str,
        id: &str,
        timeout_ms: u64,
        checkpoint: impl Fn() -> Checkpoint,
    ) -> Result<Option<Value>, Fault> {
        let start = Instant::now();
        let timeout = Duration::from_millis(timeout_ms);
        let mut paused = Duration::ZERO;
        let mut state = self.lock();
        let mut target = id;
        loop {
            if target == caller {
                return Err("任务不能等待自身或形成循环等待。".into());
            }
            let Some(next) = state.waiting.get(target) else {
                break;
            };
            target = next;
        }
        state.waiting.insert(caller.to_owned(), id.to_owned());
        let result = loop {
            // Keep the wait edge and pinned result, but don't hold the pool
            // while a caller is paused. Other tasks must be free to finish.
            drop(state);
            let pause = checkpoint();
            state = self.lock();
            let pause = match pause {
                Ok(interval) => interval,
                Err(cancelled) => break Err(Fault::from(cancelled)),
            };
            let outcome = match state.outcome(id) {
                Err(message) => break Err(message.into()),
                Ok(result) => result,
            };
            let mut interval = Duration::from_millis(30);
            if !timeout.is_zero() {
                // A delayed wakeup can see either an on-time or a late result.
                // A pause after completion must not undo an expired deadline.
                let until = outcome
                    .as_ref()
                    .map_or_else(Instant::now, |o| o.finished_at);
                if let Some(interval) = pause {
                    paused += until
                        .min(interval.end)
                        .saturating_duration_since(interval.start);
                }
                let elapsed = until
                    .saturating_duration_since(start)
                    .saturating_sub(paused);
                let left = timeout.saturating_sub(elapsed);
                if left.is_zero() {
                    break Ok(None);
                }
                interval = interval.min(left);
            }
            if outcome.is_some() {
                break Ok(outcome);
            }
            (state, _) = self
                .changed
                .wait_timeout(state, interval)
                .unwrap_or_else(|e| e.into_inner());
        };
        state.waiting.remove(caller);
        state.trim(HISTORY_BYTES);
        drop(state);
        // None means the wait expired. A completed task with no return
        // value is Some(Null), distinct from a timeout.
        let Some(outcome) = result? else {
            return Ok(None);
        };
        if outcome.end == End::Stopped {
            return Err("等待的任务已停止。".into());
        }
        if outcome.review.unresolved > 0 {
            return Err("子任务中有操作的效果待核对，请检查原目标。".into());
        }
        match &outcome.result {
            Ok(value) => Ok(Some(value.clone().unwrap_or(Value::Null))),
            Err(message) => Err(format!("等待的任务执行失败。{message}").into()),
        }
    }
}

type ResolveTask =
    dyn Fn(&str, &super::access::Permit) -> Result<(Arc<Value>, Vec<Entry>), String> + Send + Sync;

#[derive(Clone)]
pub(super) struct Program {
    permit: super::access::Permit,
    library: Arc<Value>,
    resolve: Arc<ResolveTask>,
    shared: Arc<Shared>,
    emit: Emit,
}

impl Program {
    fn name(&self, macro_id: &str) -> Result<&str, String> {
        self.library["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["id"] == macro_id && item["kind"] == "macro")
            })
            .and_then(|item| item["name"].as_str())
            .ok_or_else(|| "找不到被调用的宏。".into())
    }
}

#[derive(Clone)]
pub(crate) struct Context {
    pool: Arc<Pool>,
    program: Arc<Program>,
    id: String,
    pub(super) name: String,
    ancestors: Vec<String>,
}

impl Context {
    pub(crate) fn history(&self) -> Option<History> {
        Some(History::new(
            self.program.permit.history_binding()?,
            &self.id,
            self.program.library.clone(),
        ))
    }

    pub(super) fn root(
        pool: Arc<Pool>,
        library: Arc<Value>,
        (registry, permit): (Arc<Registry>, super::access::Permit),
        engine: &Engine,
        emit: Emit,
        id: &str,
        macro_id: &str,
    ) -> Result<Self, String> {
        // Rebind sessions, but never acquire a new definition, plugin
        // instance or policy revision on an asynchronous edge.
        let allowed = engine.entries.clone();
        let program = Arc::new(Program {
            permit,
            library,
            resolve: Arc::new(move |target, permit| {
                let mut current = registry.macro_entries();
                current.retain_mut(|e| {
                    let Some(old) = allowed.iter().find(|a| {
                        a.spec["grantId"] == e.spec["grantId"]
                            && super::access::identity(&a.spec) == super::access::identity(&e.spec)
                    }) else {
                        return false;
                    };
                    e.spec["approval"] = old.spec["approval"].clone();
                    e.spec["strict"] = old.spec["strict"].clone();
                    true
                });
                let library = permit.refresh(target, &mut current)?;
                Ok((library, current))
            }),
            shared: engine.shared.clone(),
            emit,
        });
        let name = program.name(macro_id)?.to_owned();
        Ok(Self {
            pool,
            program,
            id: id.to_owned(),
            name,
            ancestors: Vec::new(),
        })
    }

    pub(crate) fn name(&self, macro_id: &str) -> Result<&str, String> {
        self.program.name(macro_id)
    }

    pub(super) fn prepare_spawn(
        &self,
        macro_id: &str,
        link: Option<&str>,
        args: Map<String, Value>,
    ) -> Result<(Engine, Arc<Program>), Fault> {
        let (library, entries) =
            (self.program.resolve)(macro_id, &self.program.permit).map_err(Fault::permission)?;
        fn lookup<'a>(lib: &'a Value, id: &str) -> Result<&'a Value, Fault> {
            lib["items"]
                .as_array()
                .and_then(|items| items.iter().find(|item| item["id"] == id))
                .ok_or_else(|| Fault::permission("原目标宏已失效，请重新确认。"))
        }
        let prior = lookup(&self.program.library, macro_id)?;
        let item = lookup(&library, macro_id)?;
        for name in args.keys() {
            let identity = |item: &Value| {
                item["action"]["inputs"]
                    .as_array()
                    .and_then(|inputs| inputs.iter().find(|i| i["name"] == *name))
                    .map(|input| input["id"].clone())
            };
            if identity(prior) != identity(item) {
                return Err(Fault::permission("子宏参数身份已变化，请重新核对。"));
            }
        }
        let args = if link.is_some() {
            use super::action::Definition;
            Definition::overlay(Definition::parse(item)?.as_ref(), link, args)
                .map_err(Fault::permission)?
        } else {
            args
        };
        let program = Arc::new(Program {
            library,
            ..self.program.as_ref().clone()
        });
        let mut engine = Engine::prepare_target(
            &program.library,
            macro_id,
            entries,
            Some(Value::Object(args)),
        )?;
        engine.shared = self.program.shared.clone();
        Ok((engine, program))
    }

    pub(crate) fn spawn(
        &self,
        macro_id: &str,
        link: Option<&str>,
        args: Map<String, Value>,
        save_as: &str,
        detached: bool,
        stop: &AtomicBool,
    ) -> Result<Value, Fault> {
        self.name(macro_id)?;
        let slot = self.pool.instances.acquire(macro_id)?;
        let id = rmt_runtime::token().map_err(|_| "无法创建任务 ID。")?;
        let (mut engine, program) = self.prepare_spawn(macro_id, link, args)?;
        let name = program.name(macro_id)?.to_owned();
        let mut ancestors = Vec::new();
        if !detached {
            ancestors.clone_from(&self.ancestors);
            ancestors.push(self.id.clone());
        }
        let child = Self {
            pool: self.pool.clone(),
            program,
            id: id.clone(),
            name: name.clone(),
            ancestors,
        };
        let emit = &self.program.emit;
        let seconds = super::control::limit(&child.program.library, macro_id, None);
        let control = RunControl::new(&id, &engine.cancelled, seconds, emit);
        {
            let mut state = self.pool.lock();
            // Serialize registration with stop-all and parent cancellation.
            if stop.load(Ordering::Acquire) {
                return Err(Cancelled.into());
            }
            if state.active.len() >= MAX_RUNNING {
                return Err(
                    format!("已有 {MAX_RUNNING} 个异步任务在运行，请先等待部分任务完成。").into(),
                );
            }
            state.active.insert(
                id.clone(),
                Active {
                    _slot: slot,
                    permit: self.program.permit.clone(),
                    approval: engine.approval.clone(),
                    control: control.clone(),
                    ancestors: child.ancestors.clone(),
                },
            );
        }
        let started = Instant::now();
        let event = json!({"id":id,"name":name,"macroId":macro_id,"parentId":self.id,
            "parentName":self.name,"detached":detached,"saveAs":save_as});
        // No pool or event lock may span a host round trip.
        if let Err(error) = self.pool.admit(&event, &control) {
            self.pool.finish(&id, Err(error.clone()));
            return Err(error.into());
        }
        if !emit("macro.task", event) {
            crate::tasks::unstarted(&id);
            self.pool.finish(&id, Err(CANCELLED.into()));
            return Err(Cancelled.into());
        }
        engine.tasks = Some(child.clone());
        let log = super::log::RunLog::new(&id, macro_id, &name, "task", Some(&self.id));
        let task_log = log.clone();
        if thread::Builder::new()
            .name("macro-task".into())
            .spawn(move || {
                let (result, review) = super::execute(
                    engine,
                    &task_log,
                    false,
                    None,
                    &control,
                    &child.program.emit,
                );
                let outcome = child.pool.complete(&child.id, result, review);
                super::done(
                    &child.program.emit,
                    &task_log,
                    &outcome.result,
                    outcome.review,
                    outcome.end,
                    started,
                );
            })
            .is_err()
        {
            let message = "无法启动异步任务。".to_owned();
            let outcome = self.pool.finish(&id, Err(message.clone()));
            super::done(
                emit,
                &log,
                &outcome.result,
                outcome.review,
                outcome.end,
                started,
            );
            return Err(message.into());
        }
        Ok(Value::String(id))
    }

    pub(crate) fn wait(
        &self,
        id: &str,
        timeout_ms: u64,
        checkpoint: impl Fn() -> Checkpoint,
    ) -> Result<Option<Value>, Fault> {
        self.pool.wait(&self.id, id, timeout_ms, checkpoint)
    }

    pub(crate) fn query(&self, id: &str) -> Result<Value, String> {
        let state = self.pool.lock();
        let outcome = state.outcome(id)?;
        let active = state.active.get(id).map(|task| task.control.status());
        drop(state);
        let result = outcome.as_deref();
        Ok(
            json!({"id":id,"status":active.or_else(||result.map(Outcome::status)),
            "result":result.and_then(Outcome::value),
            "outcome":result.map(|v|v.review.fields()),
            "error":result.filter(|v|v.end!=End::Stopped).and_then(|v|v.result.as_ref().err().map(String::as_str)
                .or_else(|| (v.review.unresolved>0).then_some("子任务中有操作的效果待核对。")))}),
        )
    }

    pub(crate) fn pause(&self, id: &str, paused: bool) -> Result<bool, String> {
        self.pool.pause(id, paused)
    }

    pub(crate) fn stop_descendants(&self) {
        self.pool.stop_descendants(&self.id);
    }

    pub(crate) fn stop(&self, id: &str) -> Result<bool, String> {
        self.pool.stop(id)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn async_recheck_stops_on_changed_dependencies_but_catches_bad_arguments() {
        let tool = Entry {
            spec: json!({"name":"read","plugin":"demo","server":"demo","rawName":"read",
                "macroDefinition":"v2:read","group":"uia",
                "parameters":{"type":"object","properties":{"window_id":{"type":"string"}}}}),
            invoke: Arc::new(|_, _| panic!("preflight must not call tools")),
            remember: None,
        };
        let mut list = tool.clone();
        list.spec = json!({"group":"desktop","name":"list_windows"});
        let mut changed = tool.clone();
        changed.spec["macroDefinition"] = json!("v2:new");
        let initial = vec![tool.clone(), list.clone()];
        for (nested, argument, live, expected) in [
            (false, json!(1), vec![list.clone()], "工具授权"),
            (true, json!(1), vec![changed, list], "定义已变化"),
            (true, json!(1), vec![tool], "列出窗口"),
            (false, json!("1"), initial.clone(), "动作参数"),
        ] {
            let read = json!({"id":"read","kind":"tool","plugin":"demo","server":"demo",
                "rawName":"read","definition":"v2:read","args":{"window_id":{"$window":"目标"}}});
            let body = if nested {
                json!({"id":"nested","kind":"call","macroId":"leaf","args":{}})
            } else {
                read.clone()
            };
            let library = json!({"items":[
                {"kind":"macro","id":"root","name":"root","steps":[
                    {"id":"bind","kind":"variable","scope":"macro","op":"set","name":"n","value":argument},
                    {"id":"try","kind":"try","body":[
                        {"id":"spawn","kind":"call","mode":"async","macroId":"child","args":{"n":{"$var":"宏.n"}}}
                    ],"catch":[{"id":"caught","kind":"return","value":{"$var":"错误.message"}}],
                    "finally":[{"id":"cleanup","kind":"variable","scope":"macro","op":"set","name":"done","value":true}]}
                ]},
                {"kind":"macro","id":"child","name":"child","steps":[body],
                    "action":{"enabled":true,"inputs":[{"name":"n","type":"number","required":true}]}},
                {"kind":"macro","id":"leaf","name":"leaf","steps":[read]}
            ]});
            // A run owns an immutable library. Only the tool catalogue changes
            // between the initial preflight and the actual spawn.
            let mut engine = Engine::from_library(&library, "root", initial.clone()).unwrap();
            engine.tasks = Some(Context {
                pool: Arc::default(),
                program: Arc::new(Program {
                    permit: Default::default(),
                    library: Arc::new(library.clone()),
                    resolve: Arc::new(move |_, _| Ok((Arc::new(library.clone()), live.clone()))),
                    shared: engine.shared.clone(),
                    emit: Arc::new(|_, _| panic!("a failed launch must not register a task")),
                }),
                id: "job".into(),
                name: "root".into(),
                ancestors: vec![],
            });
            let events = std::cell::RefCell::new(Vec::new());
            let result = engine.run(|event| {
                events.borrow_mut().push(event);
                true
            });
            let events = events.into_inner();
            let caught = argument.is_string();
            for branch in ["catch", "finally"] {
                assert_eq!(events.iter().any(|e| e["step"]["name"] == branch), caught);
            }
            if caught {
                let message = result.unwrap().unwrap();
                assert!(message.as_str().unwrap().contains(expected), "{message}");
            } else {
                let message = result.unwrap_err();
                assert!(message.contains(expected), "{message}");
                assert_eq!(message.contains("leaf"), nested);
            }
        }
    }

    pub(in crate::macros) fn register(
        pool: &Pool,
        id: &str,
        ancestors: &[&str],
    ) -> Arc<AtomicBool> {
        let cancelled = Arc::new(AtomicBool::default());
        let emit: Emit = Arc::new(|_, _| true);
        pool.lock().active.insert(
            id.into(),
            Active {
                _slot: pool.instances.acquire(id).unwrap(),
                permit: Default::default(),
                approval: Arc::default(),
                control: RunControl::new(id, &cancelled, 0, &emit),
                ancestors: ancestors.iter().map(|s| (*s).into()).collect(),
            },
        );
        cancelled
    }

    #[test]
    fn stopping_an_automation_targets_its_root_and_detached_children_by_grant() {
        use crate::macros::{Manager, access::Permit};

        let mut manager = Manager::default();
        let root = manager.runs.track("run", Some("a"));
        manager.runs.by_id.get_mut("run").unwrap().permit = Permit::test_automation("a", "old");
        let pool = manager.runs.tasks.clone();
        let task = |id, owner, grant| {
            let flag = register(&pool, id, &[]);
            pool.lock().active.get_mut(id).unwrap().permit = Permit::test_automation(owner, grant);
            flag
        };
        let detached = task("child", "a", "old");
        let replacement = task("replacement", "a", "new");
        let independent = task("independent", "b", "old");
        let manual = register(&pool, "manual", &[]);
        assert!(pool.pause("child", true).unwrap());
        manager.stop_automation("a", "old");
        assert!(root.load(Ordering::Acquire));
        assert!(detached.load(Ordering::Acquire));
        for flag in [replacement, independent, manual] {
            assert!(!flag.load(Ordering::Acquire));
        }
    }

    #[test]
    fn an_unverified_child_effect_survives_an_explicit_return_and_blocks_a_dependent_wait() {
        let pool = Pool::default();
        register(&pool, "child", &[]);
        let outcome = pool.complete(
            "child",
            Ok(Some(json!(42))),
            Review {
                ignored: 0,
                unresolved: 1,
            },
        );
        assert_eq!(outcome.status(), "error");
        assert_eq!(outcome.value(), None);
        let error = pool.wait("parent", "child", 0, || Ok(None)).unwrap_err();
        assert!(error.message.contains("待核对"));
    }

    #[test]
    fn cancellation_crosses_completed_parents_but_not_detached_edges() {
        let pool = Pool::default();
        register(&pool, "root", &[]);
        register(&pool, "middle", &["root"]);
        let linked = register(&pool, "leaf", &["root", "middle"]);
        let detached = register(&pool, "independent", &[]);
        let other = register(&pool, "other", &["independent"]);
        pool.finish("middle", Ok(None));
        assert!(!linked.load(Ordering::Acquire));
        assert!(pool.stop("root").unwrap());
        assert!(!pool.stop("root").unwrap());
        assert!(linked.load(Ordering::Acquire));
        assert!(!detached.load(Ordering::Acquire));
        assert!(!other.load(Ordering::Acquire));
        pool.stop_all();
        assert!(detached.load(Ordering::Acquire));
        assert!(other.load(Ordering::Acquire));
    }

    pub(in crate::macros) fn finish_cancelled(pool: &Pool, id: &str) {
        assert_eq!(pool.finish(id, Err(CANCELLED.into())).end, End::Stopped);
    }

    #[test]
    fn paused_waiters_pin_results_without_locking_the_pool() {
        let pool = Arc::new(Pool::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let emit: Emit = Arc::new(move |_, event| tx.send(event).is_ok());
        let cancelled = register(&pool, "caller", &[]);
        let control = RunControl::new("caller", &cancelled, 0, &emit);
        pool.lock().active.get_mut("caller").unwrap().control = control.clone();
        register(&pool, "target", &["caller"]);
        let pause = |id: &str, paused| pool.control(id, "macro.pause", &json!({"paused":paused}));
        assert!(pause("missing", true).is_err());
        assert_eq!(pause("caller", true).unwrap(), true);
        assert_eq!(pause("caller", true).unwrap(), false);
        let waiting = pool.clone();
        let join =
            thread::spawn(move || waiting.wait("caller", "target", 0, || control.checkpoint()));
        for state in ["pausing", "paused"] {
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(3)).unwrap()["state"],
                state
            );
        }
        assert_eq!(pool.lock().active["target"].control.status(), "running");
        pool.finish("target", Ok(Some(json!(42))));
        assert_eq!(pause("target", true).unwrap(), false);
        assert!(!join.is_finished());
        assert_eq!(pause("caller", false).unwrap(), true);
        assert_eq!(join.join().unwrap().unwrap(), Some(json!(42)));
        assert!(pool.lock().waiting.is_empty());
    }

    #[test]
    fn task_timeout_uses_active_execution_time() {
        let pool = Pool::default();
        register(&pool, "target", &[]);
        let value = pool
            .wait("caller", "target", 10, || {
                let paused = Instant::now();
                thread::sleep(Duration::from_millis(18));
                pool.finish("target", Ok(Some(json!(42))));
                Ok(Some(paused..Instant::now()))
            })
            .unwrap();
        assert_eq!(value, Some(json!(42)));
    }

    #[test]
    fn task_deadline_uses_completion_time_even_if_observation_is_delayed() {
        for late in [true, false] {
            let pool = Pool::default();
            register(&pool, "target", &[]);
            let value = pool
                .wait("caller", "target", 10, || {
                    if late {
                        thread::sleep(Duration::from_millis(18));
                    }
                    pool.finish("target", Ok(Some(json!(42))));
                    thread::sleep(Duration::from_millis(18));
                    Ok(None)
                })
                .unwrap();
            assert_eq!(value, (!late).then_some(json!(42)));
            assert!(pool.lock().waiting.is_empty());
            // Timeout of this wait must not erase the completed task.
            assert_eq!(
                pool.wait("later", "target", 1, || Ok(None)).unwrap(),
                Some(json!(42))
            );
        }
    }

    #[test]
    fn a_pause_after_the_result_cannot_reclassify_a_late_completion() {
        let pool = Pool::default();
        register(&pool, "target", &[]);
        assert!(
            pool.wait("caller", "target", 10, || {
                thread::sleep(Duration::from_millis(18));
                pool.finish("target", Ok(Some(json!(42))));
                let paused = Instant::now();
                thread::sleep(Duration::from_millis(18));
                Ok(Some(paused..Instant::now()))
            })
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn waits_reject_cycles_and_clear_edges_on_timeout_or_cancellation() {
        let pool = Pool::default();
        register(&pool, "b", &[]);
        assert!(
            pool.wait("a", "a", 1, || Ok(None))
                .unwrap_err()
                .message
                .contains("自身")
        );
        pool.lock().waiting.insert("b".into(), "a".into());
        assert!(
            pool.wait("a", "b", 1, || Ok(None))
                .unwrap_err()
                .message
                .contains("循环")
        );
        pool.lock().waiting.remove("b");
        assert_eq!(pool.wait("a", "b", 1, || Ok(None)).unwrap(), None);
        assert!(pool.lock().waiting.is_empty());
        assert_eq!(
            pool.wait("a", "b", 0, || Err(Cancelled))
                .unwrap_err()
                .message,
            CANCELLED
        );
        assert!(pool.lock().waiting.is_empty());
    }

    #[test]
    fn history_counts_nested_results_and_protects_waiters_during_eviction() {
        let pool = Pool::default();
        for id in ["one", "two", "large"] {
            register(&pool, id, &[]);
            let size = if id == "large" { 8192 } else { 2048 };
            pool.finish(id, Ok(Some(json!({"nested":["x".repeat(size)]}))));
        }
        let mut state = pool.lock();
        state.waiting.insert("reader".into(), "large".into());
        state.trim(4096);
        assert!(state.outcome("one").is_err());
        assert!(state.outcome("two").unwrap().is_some());
        assert!(state.outcome("large").unwrap().is_some());
        state.waiting.clear();
        state.trim(4096);
        assert!(state.outcome("large").is_err());
        assert_eq!(state.recent.len(), 1);
        assert!(state.outcome("two").unwrap().unwrap().bytes <= 4096);
    }

    #[test]
    fn completed_results_are_typed_and_pinned_for_pending_waiters() {
        let pool = Pool::default();
        let wait = |id| {
            pool.wait("caller", id, 1, || Ok(None))
                .map_err(|e| e.message)
        };
        register(&pool, "data", &[]);
        pool.lock().waiting.insert("caller".into(), "data".into());
        let data = json!([false, 4, null, {"$var":"literal"}]);
        pool.finish("data", Ok(Some(data.clone())));
        for i in 0..HISTORY {
            let id = i.to_string();
            register(&pool, &id, &[]);
            pool.finish(&id, Ok(None));
        }
        assert_eq!(pool.lock().recent.len(), HISTORY);
        assert_eq!(wait("data").unwrap(), Some(data));
        assert_eq!(wait("0").unwrap_err(), UNKNOWN);
        assert_eq!(wait("1").unwrap(), Some(Value::Null));
        register(&pool, "bad", &[]);
        let child = register(&pool, "child", &["bad"]);
        pool.finish("bad", Err("失败详情".into()));
        assert!(child.load(Ordering::Acquire));
        pool.finish("child", Ok(Some(json!(42))));
        assert!(wait("bad").unwrap_err().contains("失败详情"));
        assert!(wait("child").unwrap_err().contains("已停止"));
        assert!(!pool.stop("child").unwrap());
        assert_eq!(wait("data").unwrap_err(), UNKNOWN);
    }
}
