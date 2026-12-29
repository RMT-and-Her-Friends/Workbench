//! Session task state. Executors own their work and approval tickets. Only
//! bounded, displayable records cross this boundary, never execution handles.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

mod history;
use history::HistoryWriter;

const HISTORY: usize = 50;
const INVALID: &str = "任务状态无效或已过期。";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum State {
    Queued,
    Running,
    Checking,
    Approval,
    Pausing,
    Paused,
    Stopping,
    Success,
    Stopped,
    Error,
    Skipped,
}

impl State {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Success | Self::Stopped | Self::Error | Self::Skipped
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Task {
    id: String,
    source: String,
    name: String,
    kind: String,
    state: State,
    #[serde(default)]
    external: bool,
    #[serde(default)]
    native: bool,
    #[serde(default)]
    timeline: Vec<Value>,
    #[serde(default)]
    artifacts: Vec<String>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    trace_id: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    parent_name: Option<String>,
    #[serde(default)]
    detached: bool,
    #[serde(default)]
    save_as: Option<String>,
    #[serde(default)]
    stage: String,
    #[serde(default)]
    step: Option<u64>,
    #[serde(default)]
    can_pause: bool,
    #[serde(default)]
    can_resume: bool,
    #[serde(default)]
    can_stop: bool,
    #[serde(default)]
    deciding: bool,
    #[serde(default)]
    timed_out: bool,
    #[serde(default)]
    result: String,
    #[serde(default)]
    ms: Option<u64>,
    #[serde(default)]
    started_at: u64,
    #[serde(default)]
    ended_at: u64,
    #[serde(default)]
    count: u64,
    #[serde(default)]
    revision: u64,
}

impl Task {
    fn valid_identity(&self) -> bool {
        (1..=256).contains(&self.id.len())
            && (1..=72).contains(&self.source.len())
            && !(self.can_pause && self.can_resume)
            && [&self.owner, &self.parent_id, &self.trace_id]
                .into_iter()
                .flatten()
                .all(|id| id.len() <= 256)
    }
}

// Interruption is an edge, not a diff of two paginated task snapshots.
// Only the host can emit it, after matching and removing the original route.
#[derive(Serialize, Debug, PartialEq)]
pub(super) struct Interruption {
    id: String,
    source: String,
}
#[derive(Serialize)]
pub(super) struct Change {
    revision: u64,
    pub waiting: u32,
    pub errors: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    interrupted: Vec<Interruption>,
}

#[derive(Default)]
pub(super) struct Service {
    interrupted: Vec<Interruption>,
    epoch: String,
    store: Option<HistoryWriter>,
    native_routes: HashMap<String, (String, crate::services::TaskChannel, u64)>,
    revision: u64,
    history_revision: u64,
    active: Vec<Task>,
    routes: HashMap<String, tokio::sync::mpsc::WeakSender<Value>>,
    recent: Arc<VecDeque<Task>>,
    failures: Arc<VecDeque<Task>>,
    // The count is independent of the 50 most recent activities.
    errors: u64,
}

impl Service {
    fn commit(&mut self, history: bool) {
        self.revision += 1;
        if history {
            self.history_revision = self.revision;
        }
    }

    pub fn changes_since(&mut self, previous: u64) -> Option<Change> {
        if self.revision == previous {
            return None;
        }
        let (waiting, errors) = self.counts();
        Some(Change {
            revision: self.revision,
            waiting,
            errors,
            interrupted: std::mem::take(&mut self.interrupted),
        })
    }

    pub fn native(&mut self, report: crate::services::Report) {
        let instance = report.instance;
        let Some(patch) = report.data else {
            let ids: Vec<_> = self
                .native_routes
                .iter()
                .filter(|(_, r)| r.0 == instance)
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                if let Some((_, channel, _)) = self.native_routes.remove(&id) {
                    channel.accepted(false);
                }
                if let Some(mut task) = self.active.iter().find(|t| t.id == id).cloned() {
                    task.state = State::Error;
                    task.result = "执行服务已断开，任务中断。".into();
                    let source = task.source.clone();
                    if self.report("finish", task).is_ok() {
                        self.interrupted.push(Interruption { id, source });
                    }
                }
            }
            return;
        };
        if patch["activity"] == true {
            if let Ok(mut item) = serde_json::from_value::<Task>(patch) {
                item.native = true;
                item.external = false;
                let _ = self.report("activity", item);
            }
            return;
        }
        let Some(id) = patch["id"].as_str().map(str::to_owned) else {
            return;
        };
        let start = patch["start"] == true;
        let old = self.active.iter().find(|t| t.id == id);
        if start {
            // Services and UI executors own separate runs. A matching ID and
            // source alone cannot transfer a live run to a new connection.
            if old.is_some() || self.native_routes.contains_key(&id) {
                return;
            }
        } else {
            let Some(route) = self.native_routes.get_mut(&id) else {
                return;
            };
            if route.0 != instance {
                return;
            }
            if let Some(seq) = patch["sequence"].as_u64() {
                if route.2 >= seq {
                    return;
                }
                route.2 = seq;
            }
        }
        let mut record = old.map(|t| json!(t)).unwrap_or(json!({}));
        record
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        let Ok(mut task) = serde_json::from_value::<Task>(record) else {
            return;
        };
        if old.is_some_and(|t| t.state == State::Stopping) && !task.state.terminal() {
            return;
        }
        task.native = true;
        let op = if task.state.terminal() {
            "finish"
        } else if old.is_none() {
            "start"
        } else {
            "update"
        };
        if self.report(op, task).is_err() {
            return;
        }
        if start {
            report.channel.accepted(true);
            self.native_routes
                .insert(id.clone(), (instance, report.channel, 0));
        }
        if op == "finish"
            && let Some((_, channel, _)) = self.native_routes.remove(&id)
        {
            channel.accepted(false);
        }
    }
    pub fn begin(&mut self, epoch: &str) {
        if self.epoch != epoch {
            self.epoch = epoch.into();
            // MCP processes outlive a WebView reload. Their local run IDs and
            // return channels remain bound to the original stdio connection.
            let keep = |t: &Task| t.external || t.native;
            let active = self.active.len();
            let history = (self.recent.len(), self.failures.len());
            self.active.retain(keep);
            Arc::make_mut(&mut self.recent).retain(keep);
            Arc::make_mut(&mut self.failures).retain(keep);
            let history_changed = history != (self.recent.len(), self.failures.len());
            if history_changed {
                self.errors = self.failures.iter().map(|t| t.count).sum();
            }
            if history_changed || active != self.active.len() {
                self.commit(history_changed);
            }
        }
    }

    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    pub fn plugin(&mut self, report: crate::mcp::tasks::Report) {
        let instance = report.instance;
        let Some(data) = report.data else {
            self.routes.remove(&instance);
            let pending: Vec<_> = self
                .active
                .iter()
                .filter(|t| t.external && t.owner.as_ref() == Some(&instance))
                .cloned()
                .collect();
            for mut t in pending {
                t.state = State::Error;
                t.result = "插件连接已断开，未收到执行结果。".into();
                let _ = self.report("finish", t);
            }
            return;
        };
        let (Some(id), Some(op)) = (data["id"].as_str(), data["op"].as_str()) else {
            return;
        };
        if id.is_empty()
            || id.len() > 96
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
            || !matches!(op, "start" | "update" | "finish")
        {
            return;
        }
        let source = format!("plugin:{}", report.plugin);
        if op == "start" && self.active.iter().filter(|t| t.source == source).count() >= 64 {
            return;
        }
        // The sender never chooses its source, public ID, parent or trace.
        let mut value = json!({"id":format!("ext:{instance}:{id}"),"source":source,"owner":instance,
            "kind":report.plugin,"state":data["state"],"name":data["name"]});
        for key in [
            "stage",
            "step",
            "canStop",
            "canPause",
            "canResume",
            "result",
        ] {
            if let Some(field) = data.get(key) {
                value[key] = field.clone();
            }
        }
        let Ok(mut task) = serde_json::from_value::<Task>(value) else {
            return;
        };
        if task.name.trim().is_empty()
            || !matches!(
                task.state,
                State::Queued
                    | State::Running
                    | State::Paused
                    | State::Pausing
                    | State::Stopping
                    | State::Success
                    | State::Stopped
                    | State::Error
            )
        {
            return;
        }
        if !task.state.terminal()
            && self
                .active
                .iter()
                .any(|t| t.id == task.id && t.state == State::Stopping)
        {
            return;
        }
        task.external = true;
        if self.report(op, task).is_err() {
            return;
        }
        if op == "start" {
            self.routes.insert(instance, report.control);
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn counts(&self) -> (u32, u32) {
        (
            self.active
                .iter()
                .filter(|t| t.state == State::Approval && !t.deciding)
                .count() as u32,
            self.errors.min(u32::MAX as u64) as u32,
        )
    }

    #[cfg(windows)]
    pub(super) fn summary(&self, control: bool) -> Value {
        let brief = |t: &Task| {
            json!({"native":t.native,"external":t.external,"id":t.id,"source":t.source,"revision":t.revision,"name":t.name,
            "state":t.state,"stage":t.stage,"kind":t.kind,"step":t.step,
            "startedAt":t.started_at,"endedAt":t.ended_at,"ms":t.ms,
            "canPause":control&&t.can_pause,"canResume":control&&t.can_resume,"canStop":control&&t.can_stop})
        };
        json!({"revision":self.revision,"active":self.active.iter().map(brief).collect::<Vec<_>>(),
            "recent":self.recent.iter().map(brief).collect::<Vec<_>>()})
    }
    fn snapshot(&self, known_history: Option<u64>) -> Value {
        let (waiting, errors) = self.counts();
        let mut snapshot = json!({"revision":self.revision,"active":self.active,
            "historyRevision":self.history_revision,"waiting":waiting,"errors":errors});
        // Progress reports should not resend the last 50 results.
        if known_history != Some(self.history_revision) {
            snapshot["recent"] = json!(self.recent);
            snapshot["failures"] = json!(self.failures.iter().take(20).collect::<Vec<_>>());
        }
        snapshot
    }

    pub fn handle(&mut self, request: super::Request) -> Result<Value, String> {
        if request.epoch != self.epoch {
            return Err(INVALID.into());
        }
        let p = request.params;
        let id = p["id"].as_str().unwrap_or_default();
        let matches_owner =
            |t: &Task| !id.is_empty() && t.owner.as_deref() == Some(id) && p["source"] == t.source;
        if request.method != "tasks.control"
            && (p["source"]
                .as_str()
                .is_some_and(|s| s.starts_with("plugin:") || s.starts_with("process:"))
                || (request.method == "tasks.report" && id.starts_with("ext:")))
        {
            return Err(INVALID.into());
        }
        match request.method.as_str() {
            "tasks.snapshot" => return Ok(self.snapshot(p["historyRevision"].as_u64())),
            "tasks.lookup" => {
                // The run can finish before a lost start receipt is checked.
                // Absence is not a rejection: history is bounded.
                let task = self
                    .active
                    .iter()
                    .chain(self.recent.iter())
                    .chain(self.failures.iter())
                    .find(|t| t.native && t.id == id && p["source"] == t.source);
                return Ok(task.map_or(Value::Null, |t| {
                    json!({
                        "state":t.state,"terminal":t.state.terminal(),
                        "result":t.result,"ms":t.ms,"timedOut":t.timed_out
                    })
                }));
            }
            "tasks.report" => {
                let op = p["op"].as_str().ok_or(INVALID)?.to_owned();
                // Only the owning service connection can update or finish its runs.
                if self.native_routes.contains_key(id)
                    || self.recent.iter().any(|t| t.native && t.id == id)
                {
                    return Ok(json!({"revision":self.revision}));
                }
                let mut task: Task = serde_json::from_value(p).map_err(|_| INVALID)?;
                task.external = false;
                task.native = false;
                task.artifacts.clear();
                task.timeline.clear();
                self.report(&op, task)?;
                return Ok(json!({"revision":self.revision}));
            }
            "tasks.control" => {
                // Dispatch only to the registered instance, never by macro name or chat ID.
                let t = self.active.iter().find(|t| t.id == id).ok_or(INVALID)?;
                let action = p["action"].as_str().ok_or(INVALID)?;
                let allowed = match action {
                    "stop" => t.can_stop,
                    "pause" => t.can_pause,
                    "resume" => t.can_resume,
                    _ => false,
                };
                if !allowed
                    || t.state == State::Stopping
                    || p["source"] != t.source
                    || (action != "stop" && p["revision"] != t.revision)
                {
                    return Err(INVALID.into());
                }
                if t.native {
                    let route = self.native_routes.get(id).ok_or(INVALID)?;
                    route.1.dispatch(id, action).map_err(|_| INVALID)?;
                    if action == "stop" {
                        let mut task = t.clone();
                        task.state = State::Stopping;
                        task.can_stop = false;
                        task.can_pause = false;
                        task.can_resume = false;
                        self.report("update", task)?;
                    }
                    return Ok(json!({"dispatched":true}));
                }
                if t.external {
                    let route = self
                        .routes
                        .get(t.owner.as_ref().ok_or(INVALID)?)
                        .and_then(|s| s.upgrade())
                        .ok_or(INVALID)?;
                    let local = id.rsplit_once(':').ok_or(INVALID)?.1;
                    route
                        .try_send(json!({"id":local,"action":action}))
                        .map_err(|_| INVALID)?;
                    if action == "stop" {
                        let mut next = t.clone();
                        next.state = State::Stopping;
                        next.can_pause = false;
                        next.can_resume = false;
                        next.can_stop = false;
                        self.report("update", next)?;
                    }
                    return Ok(json!({"dispatched":true}));
                }
                return Ok(json!({"id":id,"source":t.source,"action":action}));
            }
            "tasks.ack" => {
                let index = self
                    .failures
                    .iter()
                    .position(|t| t.id == id)
                    .ok_or(INVALID)?;
                let count = p["count"]
                    .as_u64()
                    .filter(|n| *n > 0 && *n <= self.failures[index].count)
                    .ok_or(INVALID)?;
                self.errors -= count;
                let failures = Arc::make_mut(&mut self.failures);
                failures[index].count -= count;
                if failures[index].count == 0 {
                    failures.remove(index);
                }
            }
            "tasks.rename" => {
                let name = p["name"].as_str().ok_or(INVALID)?;
                for t in self
                    .active
                    .iter_mut()
                    .chain(Arc::make_mut(&mut self.recent))
                    .chain(Arc::make_mut(&mut self.failures))
                {
                    if matches_owner(t) {
                        t.name = name.chars().take(512).collect();
                        t.revision = self.revision + 1;
                    }
                }
            }
            "tasks.remove" => {
                Arc::make_mut(&mut self.recent).retain(|t| !matches_owner(t));
                Arc::make_mut(&mut self.failures).retain(|t| !matches_owner(t));
                self.errors = self.failures.iter().map(|t| t.count).sum();
            }
            _ => return Err(INVALID.into()),
        }
        // Only ack, rename and remove reach this point.
        self.commit(true);
        Ok(json!({"revision":self.revision}))
    }

    fn report(&mut self, op: &str, task: Task) -> Result<(), String> {
        self.apply(op, task)?;
        self.commit(matches!(op, "activity" | "finish"));
        Ok(())
    }

    fn apply(&mut self, op: &str, mut t: Task) -> Result<(), String> {
        if !t.valid_identity() {
            return Err(INVALID.into());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        t.revision = self.revision + 1;
        t.name = t.name.chars().take(512).collect();
        t.stage = t.stage.chars().take(128).collect();
        t.kind = t.kind.chars().take(128).collect();
        for text in [&mut t.parent_name, &mut t.save_as].into_iter().flatten() {
            *text = text.chars().take(512).collect();
        }
        if !t.state.terminal() {
            t.result.clear();
        }
        let index = self.active.iter().position(|a| a.id == t.id);
        if let Some(old) = index.map(|i| &self.active[i]) {
            t.timeline = old.timeline.clone();
        }
        if index.is_none_or(|i| self.active[i].state != t.state || self.active[i].stage != t.stage)
        {
            if t.timeline.len() >= 32 {
                t.timeline.remove(0);
            }
            t.timeline
                .push(json!({"at":now,"state":t.state,"stage":t.stage,"step":t.step}));
        }
        match op {
            "start" if !t.state.terminal() && index.is_none() => {
                if self
                    .recent
                    .iter()
                    .chain(self.failures.iter())
                    .any(|a| a.id == t.id)
                {
                    return Err(INVALID.into());
                }
                t.started_at = now;
                self.active.push(t);
                return Ok(());
            }
            "update" | "finish" if (op == "finish") == t.state.terminal() => {
                let i = index.ok_or(INVALID)?;
                let old = &self.active[i];
                if old.source != t.source || old.owner != t.owner {
                    return Err(INVALID.into());
                }
                t.started_at = old.started_at;
                if op == "update" {
                    self.active[i] = t;
                    return Ok(());
                }
                self.active.remove(i);
            }
            "activity" if matches!(t.state, State::Skipped | State::Error) && index.is_none() => {
                t.started_at = now;
            }
            _ => return Err(INVALID.into()),
        }
        t.can_pause = false;
        t.can_resume = false;
        t.can_stop = false;
        t.ended_at = now;
        if op == "finish" && t.ms.is_none() {
            t.ms = Some(now.saturating_sub(t.started_at));
        }
        t.result = t.result.chars().take(4096).collect();
        t.count = 1;
        if t.state == State::Skipped
            && let Some(prev) = Arc::make_mut(&mut self.recent).front_mut()
            && prev.state == State::Skipped
            && prev.id == t.id
            && prev.source == t.source
            && prev.result == t.result
        {
            prev.count += 1;
            prev.ended_at = now;
            return Ok(());
        }
        if t.state == State::Error {
            if self.failures.iter().any(|old| old.id == t.id) {
                return Ok(());
            }
            self.errors = self.errors.saturating_add(1);
            let failures = Arc::make_mut(&mut self.failures);
            if failures.len() >= 100
                && let Some(old) = failures.iter_mut().find(|old| {
                    old.source == t.source
                        && old.owner == t.owner
                        && old.name == t.name
                        && (old.native || old.external) == (t.native || t.external)
                })
            {
                old.count = old.count.saturating_add(1);
            } else {
                let mut failure = t.clone();
                failure.result = failure.result.chars().take(1024).collect();
                failures.push_back(failure);
                history::bound(failures);
            }
        }
        let recent = Arc::make_mut(&mut self.recent);
        recent.push_front(t);
        recent.truncate(HISTORY);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(service: &mut Service, method: &str, params: Value) -> Result<Value, String> {
        service.handle(crate::host::Request {
            epoch: "page".into(),
            id: 7,
            method: format!("tasks.{method}"),
            params,
        })
    }

    fn report(
        service: &mut Service,
        source: &str,
        id: &str,
        op: &str,
        state: &str,
    ) -> Result<Value, String> {
        call(
            service,
            "report",
            json!({"id":id,"source":source,"name":"同名","kind":"测试","op":op,
            "owner":"owner","state":state,"canStop":true,"canPause":source=="macro","ticket":"secret",
            "content":"private","messages":["private"],"args":{"key":"private"}}),
        )
    }

    #[test]
    fn service_start_cannot_adopt_a_live_ui_task() {
        let mut s = Service::default();
        s.begin("page");
        report(&mut s, "transfer", "a", "start", "running").unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        s.native(crate::services::Report {
            instance: "new".into(),
            channel: tx.into(),
            data: Some(
                json!({"id":"a","source":"transfer","name":"different","kind":"test",
                "start":true,"state":"running","canStop":true}),
            ),
        });
        let response = call(
            &mut s,
            "control",
            json!({"id":"a","source":"transfer","action":"stop"}),
        )
        .unwrap();
        assert_eq!(response["action"], "stop");
        assert!(rx.try_recv().is_err());
        assert!(!s.active[0].native);
        assert!(s.native_routes.is_empty());
    }

    #[test]
    fn service_runs_survive_pages_and_route_to_one_instance() {
        let mut s = Service::default();
        s.begin("page");
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let report = |instance: &str, data| crate::services::Report {
            instance: instance.into(),
            channel: tx.clone().into(),
            data,
        };
        for id in ["a", "b"] {
            s.native(report("first",Some(json!({"source":"test","id":id,"name":"同名","kind":"模拟","state":"running","canPause":true,"canStop":true,"start":true}))));
        }
        let before = s.revision();
        s.begin("next");
        s.begin("page");
        assert!(s.changes_since(before).is_none());
        assert_eq!(s.active.len(), 2);
        assert!(
            call(
                &mut s,
                "control",
                json!({"id":"a","source":"test","revision":0,"action":"pause"})
            )
            .is_err()
        );
        call(
            &mut s,
            "control",
            json!({"id":"a","source":"test","revision":0,"action":"stop"}),
        )
        .unwrap();
        assert_eq!(rx.try_recv().unwrap()["run"], "a");
        assert_eq!(s.active[0].state, State::Stopping);
        assert_eq!(s.active[1].state, State::Running);
        s.native(report("foreign", Some(json!({"id":"a","state":"stopped"}))));
        assert_eq!(s.active.len(), 2);
        s.native(report("first", Some(json!({"id":"a","state":"success"}))));
        s.native(report("first", Some(json!({"id":"a","state":"stopped"}))));
        assert_eq!(s.recent.len(), 1);
        assert_eq!(s.recent[0].state, State::Success);
        assert_eq!(s.recent[0].timeline.len(), 3);
        assert_eq!(
            call(&mut s, "lookup", json!({"source":"test","id":"a"})).unwrap()["state"],
            "success"
        );
        assert_eq!(
            call(&mut s, "lookup", json!({"source":"other","id":"a"})).unwrap(),
            Value::Null
        );
        let before = s.revision();
        s.native(report("first", None));
        let delta = s.changes_since(before).unwrap();
        assert_eq!(
            json!(delta)["interrupted"],
            json!([{"source":"test","id":"b"}])
        );
        let after = s.revision();
        s.native(report("first", None));
        assert!(s.changes_since(after).is_none());
        assert!(s.active.is_empty());
        assert_eq!(s.recent[0].state, State::Error);
        s.native(report("second", Some(json!({"source":"test","id":"c","name":"同名","kind":"模拟","state":"running","canStop":true,"start":true}))));
        s.native(report("first", Some(json!({"id":"c","state":"stopped"}))));
        assert!(
            call(
                &mut s,
                "control",
                json!({"id":"b","source":"test","revision":0,"action":"stop"})
            )
            .is_err()
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(s.active.len(), 1);
        assert_eq!(s.active[0].state, State::Running);
    }

    #[test]
    fn plugin_controls_are_scoped_to_the_originating_connection() {
        let mut s = Service::default();
        let (a, mut first) = tokio::sync::mpsc::channel(1);
        let (b, mut second) = tokio::sync::mpsc::channel(1);
        let event = |instance: &str, tx: &tokio::sync::mpsc::Sender<Value>, data| {
            crate::mcp::tasks::Report {
                plugin: "demo".into(),
                instance: instance.into(),
                control: tx.downgrade(),
                data,
            }
        };
        let start = json!({"op":"start","id":"local","name":"任务","state":"running","source":"chat",
            "traceId":"injected","owner":"other","canStop":true,"parentId":"another"});
        s.plugin(event("one", &a, Some(start.clone())));
        s.plugin(event("two", &b, Some(start.clone())));
        s.begin("page");
        assert_eq!(s.active.len(), 2);
        assert_eq!(s.active[0].owner.as_deref(), Some("one"));
        assert!(s.active[0].trace_id.is_none() && s.active[0].parent_id.is_none());
        assert!(
            call(
                &mut s,
                "control",
                json!({"id":"ext:one:local","action":"stop","source":"chat"})
            )
            .is_err()
        );
        assert!(
            call(
                &mut s,
                "report",
                json!({"id":"ext:one:local","op":"finish","name":"spoof",
            "state":"success","source":"plugin:demo","owner":"one","kind":"demo"})
            )
            .is_err()
        );
        let result = call(
            &mut s,
            "control",
            json!({"id":"ext:one:local","action":"stop","source":"plugin:demo"}),
        )
        .unwrap();
        assert_eq!(result["dispatched"], true);
        assert_eq!(
            first.try_recv().unwrap(),
            json!({"id":"local","action":"stop"})
        );
        assert!(second.try_recv().is_err());
        s.plugin(event("one", &a, None));
        assert_eq!(s.active[0].id, "ext:two:local");
        assert_eq!(s.failures.len(), 1);
        s.plugin(event(
            "two",
            &b,
            Some(json!({"op":"finish","id":"local","name":"任务","state":"success"})),
        ));
        assert!(s.active.is_empty());
        assert_eq!(s.recent[0].state, State::Success);
    }

    #[test]
    fn independent_controls_and_terminal_outcomes() {
        let mut s = Service::default();
        s.begin("page");
        report(&mut s, "macro", "a", "start", "running").unwrap();
        report(&mut s, "chat", "b", "start", "approval").unwrap();
        assert_eq!(s.counts(), (1, 0));
        assert!(report(&mut s, "chat", "a", "start", "running").is_err());
        assert!(report(&mut s, "chat", "a", "finish", "error").is_err());
        assert!(
            call(
                &mut s,
                "control",
                json!({"source":"chat","id":"b","action":"pause","revision":2})
            )
            .is_err()
        );
        assert!(
            call(
                &mut s,
                "control",
                json!({"source":"macro","id":"a","action":"pause","revision":0})
            )
            .is_err()
        );
        let stop = json!({"source":"macro","id":"a","action":"stop","revision":1});
        assert_eq!(call(&mut s, "control", stop.clone()).unwrap()["id"], "a");
        report(&mut s, "macro", "a", "update", "stopping").unwrap();
        assert!(call(&mut s, "control", stop.clone()).is_err());
        assert_eq!(s.snapshot(None)["active"][1]["state"], "approval");
        report(&mut s, "macro", "a", "finish", "success").unwrap();
        assert!(call(&mut s, "control", stop).is_err());
        assert!(report(&mut s, "macro", "a", "finish", "stopped").is_err());
        let snapshot = s.snapshot(None);
        let known = snapshot["historyRevision"].as_u64();
        report(&mut s, "chat", "b", "update", "running").unwrap();
        assert!(s.snapshot(known).get("recent").is_none());
        report(&mut s, "chat", "b", "finish", "error").unwrap();
        assert_eq!(s.snapshot(known)["failures"][0]["id"], "b");
        assert_eq!(snapshot["recent"][0]["state"], "success");
        for secret in ["secret", "private", "ticket", "args", "messages"] {
            assert!(!snapshot.to_string().contains(secret));
        }
        let revision = s.revision();
        let history = s.history_revision;
        s.begin("other");
        let delta = s.changes_since(revision).unwrap();
        assert_eq!(delta.revision, revision + 1);
        assert_eq!((delta.waiting, delta.errors), (0, 0));
        assert_eq!(s.snapshot(Some(history))["recent"], json!([]));
        let revision = s.revision();
        s.begin("other");
        assert!(s.changes_since(revision).is_none());
        assert!(call(&mut s, "snapshot", Value::Null).is_err());
        assert_eq!(s.counts(), (0, 0));
        assert!(s.active.is_empty() && s.recent.is_empty());
    }

    #[test]
    fn failures_are_independent_of_recent_history_and_owner_namespaces() {
        let mut s = Service::default();
        s.begin("page");
        for (source, id) in [("chat", "a"), ("macro", "b")] {
            report(&mut s, source, id, "start", "running").unwrap();
            report(&mut s, source, id, "finish", "error").unwrap();
        }
        for _ in 0..500 {
            report(&mut s, "timer", "tick", "activity", "skipped").unwrap();
        }
        assert_eq!(s.snapshot(None)["recent"][0]["count"], 500);
        for i in 0..55 {
            report(&mut s, "timer", &format!("tick{i}"), "activity", "skipped").unwrap();
        }
        assert_eq!(s.recent.len(), 50);
        assert_eq!(s.counts(), (0, 2));
        call(
            &mut s,
            "rename",
            json!({"source":"chat","id":"owner","name":"新标题"}),
        )
        .unwrap();
        assert_eq!(s.failures[0].name, "新标题");
        assert_eq!(s.failures[1].name, "同名");
        call(&mut s, "remove", json!({"source":"chat","id":"owner"})).unwrap();
        assert_eq!(s.counts(), (0, 1));
        assert!(call(&mut s, "ack", json!({"id":"b","count":2})).is_err());
        call(&mut s, "ack", json!({"id":"b","count":1})).unwrap();
        assert_eq!(s.counts(), (0, 0));
    }

    struct HistoryDir(std::path::PathBuf);
    impl HistoryDir {
        fn new() -> Self {
            let dir = std::env::temp_dir()
                .join(format!("rmt-tasks-{}", rmt_workbench::storage::unique()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for HistoryDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn failed_restore_never_publishes_an_empty_history_over_the_original() {
        for bytes in [
            b"{broken".to_vec(),
            br#"{"revision":4,"active":[],"recent":[],"failures":[false]}"#.to_vec(),
            vec![b' '; 8 * 1024 * 1024 + 1],
        ] {
            let root = HistoryDir::new();
            let file = root.0.join("task-history.json");
            std::fs::write(&file, &bytes).unwrap();
            let mut s = Service::default();
            s.restore(&root.0);
            drop(s);
            assert!(std::fs::read(&file).unwrap() == bytes);
        }
    }

    impl HistoryDir {
        fn history(&self) -> std::path::PathBuf {
            self.0.join("task-history.json")
        }
        fn load(&self) -> Service {
            let mut s = Service::default();
            s.restore(&self.0);
            s.begin("page");
            s
        }
        fn backups(&self) -> Vec<std::path::PathBuf> {
            std::fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| {
                    p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("task-history.backup-")
                })
                .collect()
        }
    }

    #[test]
    fn damaged_history_is_backed_up_byte_for_byte_before_the_first_real_change() {
        let root = HistoryDir::new();
        let original = b"{\xffbroken\n";
        std::fs::write(root.history(), original).unwrap();
        let mut s = root.load();
        assert!(root.backups().is_empty());
        for id in ["new-a", "new-b"] {
            let task = serde_json::from_value(json!({"id":id,"name":"待核对",
                "kind":"test","source":"sample","state":"error","native":true}))
            .unwrap();
            s.report("activity", task).unwrap();
            s.persist();
        }
        drop(s);
        let backups = root.backups();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(&backups[0]).unwrap(), original);
        assert_eq!(root.load().counts(), (0, 2));
    }

    #[test]
    fn oversized_legacy_history_migrates_and_marks_interrupted_work_only_once() {
        let root = HistoryDir::new();
        let original = serde_json::to_vec(&json!({"revision":42,
            "active":[{"id":"running","name":"进行中","kind":"test","source":"sample",
                "state":"running","native":true,"startedAt":100}],
            "recent":[],
            "failures":[{"id":"old","name":"旧记录","kind":"test","source":"sample","state":"error",
                "count":41,"native":true,"result":"x".repeat(8*1024*1024)}]}))
        .unwrap();
        std::fs::write(root.history(), &original).unwrap();
        {
            let s = root.load();
            assert_eq!(s.counts(), (0, 42));
            assert!(s.active.is_empty());
            assert_eq!(s.recent[0].id, "running");
            assert!(s.recent[0].result.contains("中断"));
        }
        assert!(root.history().metadata().unwrap().len() <= 8 * 1024 * 1024);
        let backups = root.backups();
        assert_eq!(backups.len(), 1);
        assert!(std::fs::read(&backups[0]).unwrap() == original);
        let mut s = root.load();
        assert_eq!(s.counts(), (0, 42));
        assert_eq!(s.recent.len(), 1);
        call(&mut s, "ack", json!({"id":"old","count":41})).unwrap();
        s.persist();
        drop(s);
        let restored = root.load();
        assert_eq!(restored.counts(), (0, 1));
        assert_eq!(restored.failures[0].id, "running");
        assert_eq!(root.backups(), backups);
    }

    #[test]
    fn unreadable_legacy_file_blocks_further_writes_for_the_session() {
        let root = HistoryDir::new();
        let size = 64 * 1024 * 1024 + 1;
        let file = std::fs::File::create(root.history()).unwrap();
        file.set_len(size).unwrap();
        drop(file);
        let mut s = root.load();
        report(&mut s, "timer", "tick", "activity", "skipped").unwrap();
        s.persist();
        drop(s);
        assert_eq!(root.history().metadata().unwrap().len(), size);
        assert!(root.backups().is_empty());
    }

    #[test]
    fn failure_backlog_fits_the_reader_and_preserves_counts_and_recent_tasks() {
        let root = HistoryDir::new();
        let mut s = Service::default();
        s.restore(&root.0);
        for i in 0..2800 {
            let item = serde_json::from_value(json!({"id":format!("id{i}"),"name":format!("job{i}"),
                "kind":"test","source":"sample","state":"error","native":true,"result":"错".repeat(1024)})).unwrap();
            s.report("activity", item).unwrap();
        }
        s.persist();
        drop(s);
        assert!(root.0.join("task-history.json").metadata().unwrap().len() <= 8 * 1024 * 1024);
        let mut s = Service::default();
        s.restore(&root.0);
        s.begin("page");
        assert_eq!(s.counts(), (0, 2800));
        assert_eq!(s.recent.len(), HISTORY);
        assert_eq!(s.recent[0].id, "id2799");
        let first = s.failures[0].clone();
        call(&mut s, "ack", json!({"id":first.id,"count":1})).unwrap();
        assert_eq!(s.counts(), (0, 2799));
    }
}
