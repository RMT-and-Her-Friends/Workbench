//! Session task state. Executors own their work and approval tickets. Only
//! bounded, displayable records cross this boundary, never execution handles.
use rmt_protocol::tasks::TaskHandle;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;

mod access;
mod admission;
mod history;
mod registry;
use admission::{Admissions, Endpoint, Producer};
pub(super) use registry::Registry;
#[cfg(test)]
mod admission_tests;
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
    // Derived by the host on admission. Never supplied by a producer,
    // serialized into history or recovered as a grant on the next boot.
    #[serde(skip)]
    audience: access::Audience,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
    source: String,
    name: String,
    kind: String,
    state: State,
    #[serde(default)]
    external: bool,
    #[serde(default)]
    native: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    indicator: bool,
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
            && self
                .run_id
                .as_ref()
                .is_none_or(|run| (1..=256).contains(&run.len()))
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
#[serde(rename_all = "camelCase")]
pub(super) struct Interruption {
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_activation: Option<String>,
    id: String,
    task_id: String,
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
    admissions: Admissions,
    revision: u64,
    history_revision: u64,
    active: Vec<Task>,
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
        let producer = Producer::Native(report.instance);
        let Some(mut patch) = report.data else {
            return self.disconnect(producer);
        };
        let Some(handle) = TaskHandle::parse(&patch["id"]) else {
            return;
        };
        let start = patch["start"] == true;
        let activity = patch["activity"] == true;
        if let TaskHandle::Admission(n) = handle {
            if activity || !patch["runId"].is_string() {
                return;
            }
            patch["id"] = patch["runId"].clone();
            if start || patch["query"] == true {
                return self.registration(producer.address(handle), report.channel, n, patch);
            }
        } else if patch.get("query").is_some() {
            return;
        }
        let key = producer.address(handle);
        let sequence = patch["sequence"].as_u64();
        let data = if start || activity {
            patch
        } else {
            let Some(old) = self.current(&key) else {
                return;
            };
            let mut record = json!(old);
            let Some(fields) = patch.as_object() else {
                return;
            };
            record.as_object_mut().unwrap().extend(fields.clone());
            record
        };
        let Ok(mut task) = serde_json::from_value::<Task>(data) else {
            return;
        };
        task.native = true;
        task.external = false;
        if activity {
            task.audience = access::Audience::native(&report.channel);
            let _ = self.activity(task);
        } else if start {
            let _ = self.admit(key, Endpoint::Native(report.channel), task);
        } else {
            let _ = self.advance(&key, task, sequence);
        }
    }
    pub fn begin(&mut self, epoch: &str) {
        if self.epoch != epoch {
            self.epoch = epoch.into();
            self.admissions.release_views();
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
        let producer = Producer::Plugin(report.instance);
        let Some(data) = report.data else {
            return self.disconnect(producer);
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
        let mut value = json!({"id":id,"source":source,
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
        if (op == "finish") != task.state.terminal() {
            return;
        }
        task.external = true;
        let key = producer.key(id);
        if op == "start" {
            let _ = self.admit(key, Endpoint::Plugin(report.control), task);
        } else {
            let _ = self.advance(&key, task, None);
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
        let brief = |t: &Task| access::brief(t, control);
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
        self.handle_as(request, &access::Access::Platform)
    }

    fn handle_as(
        &mut self,
        request: super::Request,
        access: &access::Access,
    ) -> Result<Value, String> {
        if request.epoch != self.epoch {
            return Err(INVALID.into());
        }
        let p = request.params;
        let id = p["id"].as_str().unwrap_or_default();
        let source = p["source"].as_str().unwrap_or_default();
        let matches_owner = |t: &Task| {
            !id.is_empty()
                && t.owner.as_deref() == Some(id)
                && source == t.source
                && access.manages(t)
        };
        let reserved = source.starts_with("plugin:")
            || source.starts_with("process:")
            || source.starts_with("service:");
        if reserved
            && request.method != "tasks.control"
            && !(source.starts_with("service:")
                && matches!(access, access::Access::Platform)
                && request.method == "tasks.lookup"
                && p["taskId"].is_string())
            && !(source.starts_with("service:")
                && matches!(access, access::Access::Frontend(_))
                && access.presenter(source)
                && matches!(
                    request.method.as_str(),
                    "tasks.lookup" | "tasks.rename" | "tasks.remove"
                ))
        {
            return Err(INVALID.into());
        }
        match request.method.as_str() {
            "tasks.snapshot" => return self.visible(access, p["historyRevision"].as_u64()),
            "tasks.lookup" if access.presenter(source) => return Ok(self.lookup(&p, access)),
            "tasks.report" if !id.starts_with("ext:") => {
                let audience = access.page(source)?;
                let op = p["op"].as_str().ok_or(INVALID)?.to_owned();
                let mut task: Task = serde_json::from_value(p).map_err(|_| INVALID)?;
                task.audience = audience;
                task.external = false;
                task.native = false;
                task.artifacts.clear();
                task.timeline.clear();
                let key = Producer::View(task.source.clone(), task.audience.initiator.clone())
                    .key(&task.id);
                let task_id = match op.as_str() {
                    "start" => Some(self.admit(key, Endpoint::View, task)?),
                    "activity" => {
                        self.activity(task)?;
                        None
                    }
                    "finish" | "update" if (op == "finish") == task.state.terminal() => {
                        Some(self.advance(&key, task, None)?)
                    }
                    _ => return Err(INVALID.into()),
                };
                return Ok(json!({"revision":self.revision,"taskId":task_id}));
            }
            // A retired iframe can no longer make client requests. Only the
            // platform bridge still owns the original, private page wire.
            "tasks.detach" if matches!(access, access::Access::Platform) => {
                let activation = p["activation"].as_str().ok_or(INVALID)?;
                let key = Producer::View(source.into(), Some(activation.into())).key(id);
                if let Some(mut task) = self.current(&key).cloned() {
                    task.state = State::Error;
                    task.result = "执行插件已停用，结果未知".into();
                    self.advance(&key, task, None)?;
                }
                return Ok(Value::Null);
            }
            "tasks.control" => {
                // Dispatch only to the registered instance, never by an unscoped task ID.
                let t = self.active.iter().find(|t| t.id == id).ok_or(INVALID)?;
                let action = p["action"].as_str().ok_or(INVALID)?;
                let allowed = match action {
                    "stop" => t.can_stop,
                    "pause" => t.can_pause,
                    "resume" => t.can_resume,
                    _ => false,
                };
                if !allowed
                    || !access.control(t)
                    || t.state == State::Stopping
                    || p["source"] != t.source
                    || (action != "stop" && p["revision"] != t.revision)
                {
                    return Err(INVALID.into());
                }
                let dispatched = if action == "stop" {
                    self.request_stop(id)?
                } else {
                    self.admissions.dispatch(id, action)?
                };
                if !dispatched {
                    return Ok(json!({"id":id,"source":source,"action":action}));
                }
                return Ok(json!({"dispatched":true}));
            }
            "tasks.ack" if access.acknowledge() => {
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
            "tasks.rename" if access.edits(source) => {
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
            "tasks.remove" if access.edits(source) => {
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

    fn request_stop(&mut self, id: &str) -> Result<bool, String> {
        if self.admissions.indicators.waiting(id) {
            self.reject_before_start(id);
            return Ok(true);
        }
        let mut next = self
            .active
            .iter()
            .find(|t| t.id == id)
            .ok_or(INVALID)?
            .clone();
        if !self.admissions.dispatch(id, "stop")? {
            return Ok(false);
        }
        next.state = State::Stopping;
        next.can_pause = false;
        next.can_resume = false;
        next.can_stop = false;
        self.report("update", next)?;
        Ok(true)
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
                t.audience.clone_from(&old.audience);
                t.indicator = old.indicator;
                if t.indicator && (t.state.terminal() || t.state == State::Stopping) {
                    self.admissions.indicators.remove(&t.id);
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
            && prev.run() == t.run()
            && prev.owner == t.owner
            && prev.native == t.native
            && prev.external == t.external
            && prev.source == t.source
            && prev.audience == t.audience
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
                        && old.audience == t.audience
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
mod tests;
