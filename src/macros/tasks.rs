//! Asynchronous instances outlive the editor selection and have independent
//! tool bindings, grants, cancellation and result slots. Only the desktop
//! session holds task IDs and outcomes. They are never written to the library.
use super::{Approval, Engine, Registry, Shared};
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
const CANCELLED: &str = "已取消";
const HISTORY: usize = 256;
const HISTORY_BYTES: usize = 64 * 1024 * 1024;
// A fast loop must not be able to start an unbounded number of OS processes.
const MAX_RUNNING: usize = 32;

struct Active {
    approval: Arc<Approval>,
    cancelled: Arc<AtomicBool>,
    requested: AtomicBool,
    // A detached edge starts a new cancellation tree. Keep all ancestors so
    // stopping a grandparent works even after the intermediate task returned.
    ancestors: Vec<String>,
}

impl Active {
    fn stop(&self) -> bool {
        let first = !self.requested.swap(true, Ordering::AcqRel);
        self.cancelled.store(true, Ordering::Release);
        first
    }
}

struct Outcome {
    result: Result<Option<Value>, String>,
    stopped: bool,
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
        if self.stopped {
            "stopped"
        } else if self.result.is_err() {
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
            .filter(|_| !self.stopped)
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
                task.stop();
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

#[derive(Default)]
pub(super) struct Pool {
    state: Mutex<State>,
    changed: Condvar,
}

impl Pool {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn running(&self) -> bool {
        !self.lock().active.is_empty()
    }

    pub(super) fn stop_all(&self) {
        for task in self.lock().active.values() {
            task.stop();
        }
        self.changed.notify_all();
    }

    pub(super) fn stop_descendants(&self, id: &str) {
        self.lock().stop_descendants(id);
        self.changed.notify_all();
    }

    fn stop(&self, id: &str) -> Result<bool, String> {
        let state = self.lock();
        let Some(task) = state.active.get(id) else {
            return state.outcome(id).map(|_| false);
        };
        let stopped = task.stop();
        state.stop_descendants(id);
        self.changed.notify_all();
        Ok(stopped)
    }

    pub(super) fn control(&self, id: &str, method: &str, params: &Value) -> Result<Value, String> {
        if method == "macro.stop" {
            return self.stop(id).map(|_| Value::Null);
        }
        let state = self.lock();
        let task = state.active.get(id).ok_or("本次运行已结束。")?;
        if method != "macro.decide" || task.cancelled.load(Ordering::Acquire) {
            return Err("当前任务无法接受此操作。".into());
        }
        super::decide(&task.approval, params)
    }

    fn finish(&self, id: &str, result: Result<Option<Value>, String>) -> Arc<Outcome> {
        let bytes = match &result {
            Ok(Some(value)) => value_bytes(value),
            Ok(None) => 0,
            Err(message) => message.capacity(),
        };
        let mut state = self.lock();
        let task = state.active.remove(id).expect("registered task");
        let stopped = task.requested.load(Ordering::Acquire);
        if stopped || result.is_err() {
            state.stop_descendants(id);
        }
        let outcome = Arc::new(Outcome {
            result,
            stopped,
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
        stop: &AtomicBool,
    ) -> Result<Value, String> {
        let start = Instant::now();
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
            if stop.load(Ordering::Acquire) {
                break Err(CANCELLED.into());
            }
            match state.outcome(id) {
                Err(message) => break Err(message),
                Ok(Some(outcome)) => break Ok(outcome),
                Ok(None) => {}
            }
            let mut interval = Duration::from_millis(30);
            if timeout_ms != 0 {
                let left = Duration::from_millis(timeout_ms).saturating_sub(start.elapsed());
                if left.is_zero() {
                    break Err(format!("等待任务超时（{timeout_ms} 毫秒）。"));
                }
                interval = interval.min(left);
            }
            (state, _) = self
                .changed
                .wait_timeout(state, interval)
                .unwrap_or_else(|e| e.into_inner());
        };
        state.waiting.remove(caller);
        state.trim(HISTORY_BYTES);
        drop(state);
        let outcome = result?;
        if outcome.stopped {
            return Err("等待的任务已停止。".into());
        }
        match &outcome.result {
            Ok(value) => Ok(value.clone().unwrap_or(Value::Null)),
            Err(message) => Err(format!("等待的任务执行失败。{message}")),
        }
    }
}

struct Program {
    library: Value,
    registry: Arc<Registry>,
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
    pub(super) fn root(
        pool: Arc<Pool>,
        library: Value,
        registry: Arc<Registry>,
        engine: &Engine,
        emit: Emit,
        id: &str,
        macro_id: &str,
    ) -> Result<Self, String> {
        let program = Arc::new(Program {
            library,
            registry,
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

    pub(crate) fn spawn(
        &self,
        macro_id: &str,
        args: Map<String, Value>,
        save_as: &str,
        detached: bool,
        stop: &AtomicBool,
    ) -> Result<Value, String> {
        let name = self.name(macro_id)?.to_owned();
        let id = rmt_workbench::token().map_err(|_| "无法创建任务 ID。")?;
        let mut engine = Engine::from_target(
            &self.program.library,
            macro_id,
            self.program.registry.macro_entries(),
            Some(Value::Object(args)),
        )?;
        engine.shared = self.program.shared.clone();
        let mut ancestors = Vec::new();
        if !detached {
            ancestors.clone_from(&self.ancestors);
            ancestors.push(self.id.clone());
        }
        let child = Self {
            pool: self.pool.clone(),
            program: self.program.clone(),
            id: id.clone(),
            name: name.clone(),
            ancestors,
        };
        {
            let mut state = self.pool.lock();
            // Serialize registration with stop-all and parent cancellation.
            if stop.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            if state.active.len() >= MAX_RUNNING {
                return Err(format!(
                    "已有 {MAX_RUNNING} 个异步任务在运行，请先等待部分任务完成。"
                ));
            }
            state.active.insert(
                id.clone(),
                Active {
                    approval: engine.approval.clone(),
                    cancelled: engine.cancelled.clone(),
                    requested: AtomicBool::default(),
                    ancestors: child.ancestors.clone(),
                },
            );
        }
        let emit = &self.program.emit;
        let started = Instant::now();
        let event = json!({"id":id,"name":name,"macroId":macro_id,"parentId":self.id,
            "parentName":self.name,"detached":detached,"saveAs":save_as});
        if !emit("macro.task", event) {
            self.pool.finish(&id, Err(CANCELLED.into()));
            return Err(CANCELLED.into());
        }
        engine.tasks = Some(child.clone());
        let log = super::log::RunLog::new(&id, macro_id, &name, "task", Some(&self.id));
        let task_log = log.clone();
        if thread::Builder::new()
            .name("macro-task".into())
            .spawn(move || {
                let result = super::execute(engine, &task_log, false, None, &child.program.emit);
                let outcome = child.pool.finish(&child.id, result);
                super::done(
                    &child.program.emit,
                    &task_log,
                    &outcome.result,
                    outcome.stopped,
                    started,
                );
            })
            .is_err()
        {
            let message = "无法启动异步任务。".to_owned();
            let outcome = self.pool.finish(&id, Err(message.clone()));
            super::done(emit, &log, &outcome.result, outcome.stopped, started);
            return Err(message);
        }
        Ok(Value::String(id))
    }

    pub(crate) fn wait(
        &self,
        id: &str,
        timeout_ms: u64,
        stop: &AtomicBool,
    ) -> Result<Value, String> {
        self.pool.wait(&self.id, id, timeout_ms, stop)
    }

    pub(crate) fn query(&self, id: &str) -> Result<Value, String> {
        let outcome = self.pool.lock().outcome(id)?;
        let result = outcome.as_deref();
        Ok(
            json!({"id":id,"status":result.map_or("running",Outcome::status),
            "result":result.and_then(Outcome::value),
            "error":result.filter(|v|!v.stopped).and_then(|v|v.result.as_ref().err())}),
        )
    }

    pub(crate) fn stop(&self, id: &str) -> Result<bool, String> {
        self.pool.stop(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn register(pool: &Pool, id: &str, ancestors: &[&str]) -> Arc<AtomicBool> {
        let cancelled = Arc::new(AtomicBool::default());
        pool.lock().active.insert(
            id.into(),
            Active {
                approval: Arc::default(),
                cancelled: cancelled.clone(),
                requested: AtomicBool::default(),
                ancestors: ancestors.iter().map(|s| (*s).into()).collect(),
            },
        );
        cancelled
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

    #[test]
    fn waits_reject_cycles_and_clear_edges_on_timeout_or_cancellation() {
        let pool = Pool::default();
        register(&pool, "b", &[]);
        let stop = AtomicBool::default();
        assert!(pool.wait("a", "a", 1, &stop).unwrap_err().contains("自身"));
        pool.lock().waiting.insert("b".into(), "a".into());
        assert!(pool.wait("a", "b", 1, &stop).unwrap_err().contains("循环"));
        pool.lock().waiting.remove("b");
        assert!(pool.wait("a", "b", 1, &stop).unwrap_err().contains("超时"));
        assert!(pool.lock().waiting.is_empty());
        stop.store(true, Ordering::Release);
        assert_eq!(pool.wait("a", "b", 0, &stop).unwrap_err(), CANCELLED);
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
        let stop = AtomicBool::default();
        let wait = |id| pool.wait("caller", id, 1, &stop);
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
        assert_eq!(wait("data").unwrap(), data);
        assert_eq!(wait("0").unwrap_err(), UNKNOWN);
        assert_eq!(wait("1").unwrap(), Value::Null);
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
