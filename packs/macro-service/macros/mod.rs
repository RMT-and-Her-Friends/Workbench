//! Local macro library and independently cancellable runs.
mod access;
pub(crate) mod action;
mod control;
mod defaults;
mod headless;
mod hotkeys;
mod inline;
mod input_links;
mod instances;
pub(crate) mod library;
mod log;
mod operation_evidence;
mod operation_history;
mod outcome;
mod package;
pub(crate) use package::Packages;
mod references;
mod shared_links;
mod start;
mod stops;
pub(crate) use stops::{PendingStart, Stops};
#[cfg(windows)]
pub(crate) mod recorder;
pub(crate) mod tasks;
mod triggers;
use crate::{
    macro_engine::{Debugger, Engine, Repair, Shared},
    mcp::Registry,
    tool_executor::Approval,
};
use control::End;
pub(crate) use control::RunControl;
use outcome::Review;
pub(crate) use package::export_action;
pub(crate) use rmt_window as window;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

const DAMAGED: &str = "宏库文件损坏或格式不受支持。请检查 macros/library.json，原文件已保留。";
pub(crate) const CONFLICT: &str =
    "磁盘上的宏库已变更。已保留当前草稿，请先核对 macros/library.json。";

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
        step_valid(node, ids)?;
    }
    Ok(())
}

fn step_valid(node: &Value, ids: &mut std::collections::HashSet<String>) -> Result<(), String> {
    if !ids.insert(key(&node["id"])?.into())
        || node.get("disabled").is_some_and(|v| !v.is_boolean())
        || node.get("breakpoint").is_some_and(|v| !v.is_boolean())
        || node.get("note").is_some_and(|v| !v.is_string())
    {
        return Err(DAMAGED.into());
    }
    match node["kind"].as_str() {
        Some("comment") if node["note"].is_string() && node.get("breakpoint").is_none() => {}
        Some("group")
            if node["title"].as_str().is_some_and(|s| !s.trim().is_empty())
                && node.get("collapsed").is_none_or(Value::is_boolean)
                && node.get("breakpoint").is_none() =>
        {
            steps_valid(&node["body"], ids)?;
        }
        Some("break" | "continue" | "return") => {}
        Some("target")
            if node["scope"].is_string()
                && node["locators"].as_array().is_some_and(|locators| {
                    locators
                        .iter()
                        .all(|l| l["type"].is_string() && l["args"].is_object())
                }) => {}
        Some("call")
            if node["macroId"].as_str().is_some_and(|id| !id.contains(':'))
                && node["args"].is_object() => {}
        Some("inline")
            if node["title"].as_str().is_some_and(|s| !s.trim().is_empty())
                && node["args"].is_object() =>
        {
            triggers::runtime_limit(node)?;
            steps_valid(&node["body"], ids)?;
        }
        Some("task") if node["op"].is_string() && node.get("taskId").is_some() => {}
        Some("variable")
            if node["name"].is_string() && node["scope"].is_string() && node["op"].is_string() => {}
        Some("tool" | "flow")
            if node["args"].is_object()
                && ["plugin", "server", "rawName"]
                    .iter()
                    .all(|k| node[*k].is_string()) =>
        {
            if node["kind"] == "flow" {
                if let Some(probe) = node.get("probe").filter(|n| !n.is_null()) {
                    if probe["kind"] != "tool" {
                        return Err(DAMAGED.into());
                    }
                    step_valid(probe, ids)?;
                }
                for branch in node["branches"].as_object().ok_or(DAMAGED)?.values() {
                    steps_valid(branch, ids)?;
                }
            }
        }
        Some("while") => steps_valid(&node["body"], ids)?,
        Some("if") => {
            steps_valid(&node["then"], ids)?;
            steps_valid(&node["else"], ids)?;
        }
        Some("try") => {
            for branch in ["body", "catch", "finally"] {
                steps_valid(&node[branch], ids)?;
            }
        }
        _ => return Err(DAMAGED.into()),
    }
    Ok(())
}
fn validate(lib: &Value) -> Result<Vec<triggers::Binding>, String> {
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
    instances::validate(lib)?;
    triggers::bindings(lib)
}

struct Run {
    _slot: Option<instances::Slot>,
    permit: access::Permit,
    // The window picker shares the event protocol but has no macro owner.
    owner: Option<String>,
    control: Arc<RunControl>,
    approval: Arc<Approval>,
    debug: Option<Arc<Debugger>>,
    repair: Option<Arc<Repair>>,
    thread: JoinHandle<()>,
}
impl Run {
    fn stop(&self) {
        self.control.stop();
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg_attr(test, derive(Default))]
struct Runs {
    by_id: HashMap<String, Run>,
    tasks: Arc<tasks::Pool>,
}
impl Drop for Runs {
    fn drop(&mut self) {
        self.stop_all();
    }
}

impl Runs {
    fn new(admission: tasks::Admission) -> Self {
        Self {
            by_id: HashMap::new(),
            tasks: Arc::new(tasks::Pool::new(admission)),
        }
    }

    fn running(&self) -> bool {
        self.by_id.values().any(|run| run.owner.is_some()) || self.tasks.running()
    }

    fn busy(&self, owner: Option<&str>) -> bool {
        match owner {
            Some(id) => self.tasks.instances.available(id) == 0,
            None => self.by_id.values().any(|run| run.owner.is_none()),
        }
    }

    fn check_start(&self, id: &str, owner: Option<&str>) -> Result<(), String> {
        if self.by_id.contains_key(id) {
            return Err("运行编号已被占用。".into());
        }
        if self.busy(owner) {
            return Err(if owner.is_some() {
                instances::FULL
            } else {
                "正在选择窗口或控件。"
            }
            .into());
        }
        Ok(())
    }

    fn stop_all(&self) {
        for run in self.by_id.values() {
            run.stop();
        }
        self.tasks.stop_all();
    }

    fn control(&self, method: &str, params: &Value) -> Result<Value, String> {
        let id = params["id"].as_str().ok_or("本次运行已结束。")?;
        let Some(run) = self.by_id.get(id) else {
            return self.tasks.control(id, method, params);
        };
        if method == "macro.stop" {
            // A late key release must not cancel the children of a parent
            // whose successful return already won the terminal transition.
            if run.control.stop() {
                self.tasks.stop_descendants(id);
            }
        } else {
            if run.control.cancelled() {
                return Err("本次运行已停止。".into());
            }
            if method == "macro.pause" {
                if run.owner.is_none() || run.debug.is_some() {
                    return Err("仅普通宏与异步任务支持此操作。".into());
                }
                return Ok(json!(run.control.pause(pause_request(params)?)));
            }
            if method == "macro.debug" {
                run.debug
                    .as_ref()
                    .ok_or("当前宏未以调试模式运行。")?
                    .control(params)?;
                return Ok(Value::Null);
            }
            if method == "macro.repair" {
                run.repair
                    .as_ref()
                    .ok_or("当前宏未启用手动修复。")?
                    .control(params)?;
                return Ok(Value::Null);
            }
            return decide(&run.approval, params);
        }
        Ok(Value::Null)
    }
}

fn pause_request(params: &Value) -> Result<bool, String> {
    params["paused"]
        .as_bool()
        .ok_or_else(|| "无效的暂停状态。".into())
}

fn decide(approval: &Approval, params: &Value) -> Result<Value, String> {
    let decision = params["decision"].as_str().unwrap_or_default();
    if !matches!(decision, "once" | "chat" | "deny") {
        return Err("无效的运行授权。".into());
    }
    approval.decide(
        params["ticket"].as_str().unwrap_or_default(),
        if decision == "chat" {
            "session"
        } else {
            decision
        },
    )?;
    Ok(Value::Null)
}

fn execute(
    engine: Engine,
    log: &log::RunLog,
    picker: bool,
    controller: Option<&Debugger>,
    control: &RunControl,
    emit: &tasks::Emit,
) -> (Result<Option<Value>, String>, Review) {
    let job = &log.job;
    let review = std::cell::Cell::new(Review::default());
    let _scope = log.enter();
    log.start();
    let report = |mut update: Value| {
        let mut current = review.get();
        current.observe(&update);
        review.set(current);
        log.step(&update);
        update["id"] = json!(job);
        if !picker && let Some(obj) = update.as_object_mut() {
            if obj.remove("repair") == Some(Value::Bool(true)) {
                return emit("macro.repair", update);
            }
            obj.remove("windows");
            obj.remove("controls");
        }
        emit("macro.step", update)
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::trace::with(&log.trace, || {
            if picker {
                engine.run(report)
            } else {
                engine.run_in_worker(controller, control, report, |mut event| {
                    event["id"] = json!(job);
                    emit("macro.debug", event)
                })
            }
        })
    }))
    .unwrap_or_else(|_| Err("执行中断，请检查目标程序的实际状态。".into()));
    (result, review.get())
}

fn done(
    emit: &tasks::Emit,
    log: &log::RunLog,
    result: &Result<Option<Value>, String>,
    review: Review,
    end: End,
    start: std::time::Instant,
) {
    let job = &log.job;
    log.finish(
        end,
        result.as_ref().err().map(String::as_str),
        review,
        start.elapsed().as_millis(),
    );
    let returned = result
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .filter(|_| end == End::Exited);
    emit(
        "macro.done",
        json!({
            "id":job,"error":result.as_ref().err(),"cancelled":end==End::Stopped,"timedOut":end==End::TimedOut,
            "returned":returned.is_some(),"returnValue":returned.map(crate::macro_engine::return_preview),
            "outcome":review.fields(),
            "ms":start.elapsed().as_millis()
        }),
    );
}

#[derive(Clone)]
struct Native {
    root: std::path::PathBuf,
    revision: String,
    emit: tasks::Emit,
}

crate::native::service_methods! {
    pub(crate) enum Operation("macro") {
        BackupDraft => "backupDraft",
        Calendar => "calendar",
        Controls => "controls",
        Debug => "debug",
        Decide => "decide",
        DismissReview => "dismissReview",
        ImportPackage => "importPackage",
        Locate => "locate",
        Open => "open",
        Evidence => "operationEvidence",
        HeadlessTasks => "headlessTasks",
        HeadlessStart => "headlessStart",
        HeadlessStatus => "headlessStatus",
        RecentOperations => "recentOperations",
        StepOperations => "stepOperations",
        Pause => "pause",
        PauseTriggers => "pauseTriggers",
        Permission => "permission",
        PrepareAutomation => "prepareAutomation",
        CommitAutomation => "commitAutomation",
        Permissions => "permissions",
        Put => "put",
        Ready => "ready",
        #[cfg(windows)] Record => "record",
        RefreshPermissions => "refreshPermissions",
        Repair => "repair",
        Restore => "restore",
        Run => "run",
        Running => "running",
        Shared => "shared",
        Stop => "stop",
        StopAll => "stopAll",
        TriggerGate => "triggerGate",
        Version => "version",
        Versions => "versions",
        Windows => "windows",
    }
}

#[cfg_attr(test, derive(Default))]
pub struct Manager {
    book: library::Book,
    access: access::Ledger,
    pub(crate) packages: package::Packages,
    opened: bool,
    #[cfg(windows)]
    recording: Option<recorder::Session>,
    #[cfg(windows)]
    pub(crate) recorded: Option<Arc<recorder::Delivery>>,
    runs: Runs,
    triggers: triggers::Scheduler,
    native: Option<Native>,
    shared: Arc<Shared>,
}
impl Manager {
    pub(crate) fn write_status(&self, root: &Path, params: &Value) -> Result<Value, String> {
        let mut status = library::status(root, params)?;
        if let Some(value) = status.get_mut("value") {
            value["triggers"] = self.triggers.status();
        }
        Ok(status)
    }
    pub(crate) fn new(
        stops: Stops,
        stamp: String,
        storage_id: String,
        admission: tasks::Admission,
    ) -> Self {
        let mut manager = Self {
            book: Default::default(),
            access: access::Ledger::for_provider(stamp, storage_id),
            packages: Default::default(),
            opened: false,
            #[cfg(windows)]
            recording: None,
            #[cfg(windows)]
            recorded: None,
            runs: Runs::new(admission),
            triggers: Default::default(),
            native: None,
            shared: Default::default(),
        };
        stops.bind("", &manager.runs.tasks);
        manager.triggers.stops = stops;
        manager
    }

    // A replaced process lost both its editor gate and its emergency state.
    // Never arm startup or silently lift a previous pause during recovery.
    pub(crate) fn prepare_resume(&mut self) {
        self.opened = true;
        self.triggers.startup_revision = None;
        self.triggers.pause(true, self.runs.running());
    }

    pub(crate) fn has_trigger_gate(&self) -> bool {
        self.native.is_some()
    }
    pub(crate) fn quiesce(&mut self, release: Arc<std::sync::atomic::AtomicBool>) -> bool {
        !self.updating_blocked() && self.triggers.reserve(release)
    }

    pub(crate) fn updating_blocked(&self) -> bool {
        #[cfg(windows)]
        if self.recording.is_some() {
            return true;
        }
        !self.runs.by_id.is_empty() || self.runs.tasks.running()
    }

    pub fn repair_owner(&self, id: &str) -> Option<&str> {
        let run = self.runs.by_id.get(id)?;
        run.repair.as_ref()?;
        run.owner.as_deref()
    }
    pub fn pending_repair(&self, id: &str) -> Option<std::sync::Weak<Repair>> {
        self.runs.by_id.get(id)?.repair.as_ref().map(Arc::downgrade)
    }
    // A WebView reload replaces jobs and hotkeys, not the workbench session.
    pub fn reload(&mut self, epoch: &str) {
        #[cfg(windows)]
        {
            self.recording = None;
            self.recorded = None;
        }
        self.packages = package::Packages::default();
        self.native = None;
        self.access.reset_reviews();
        self.runs = Runs::new(self.runs.tasks.admission);
        self.triggers.reload();
        self.triggers.stops.bind(epoch, &self.runs.tasks);
    }

    fn interrupted<T>(&mut self, emit: impl Fn(&str, Value) -> T) {
        if let Some(emergency) = self.triggers.stops.take_interrupt() {
            self.access.reset_reviews();
            #[cfg(windows)]
            if emergency {
                self.interrupt_recording(true);
            }
            self.triggers
                .interrupted(emergency, &self.runs, |name, value| {
                    emit(name, value);
                });
        }
    }

    pub(super) fn stop_automation(&mut self, owner: &str, grant_id: &str) {
        self.triggers.forget_automation(owner);
        let affected = |permit: &access::Permit| permit.for_automation(owner, grant_id);
        for run in self.runs.by_id.values().filter(|r| affected(&r.permit)) {
            run.stop();
        }
        // Detached children retain the root permit even after their parent exits.
        self.runs.tasks.stop_matching(affected);
    }

    fn dispatch_triggers<T>(
        &mut self,
        registry: &Arc<Registry>,
        startup_revision: Option<&str>,
        emit: impl Fn(&str, Value) -> T,
    ) {
        // 调度器先登记本轮票据，再按发出顺序启动。未接管调度时仍由调用方消费票据。
        let mut due = Vec::new();
        let route = |name: &str, data: Value| {
            if name == "macro.trigger" && self.native.is_some() {
                due.push(data);
            } else {
                emit(name, data);
            }
        };
        match startup_revision {
            Some(revision) => self.triggers.ready(revision, &self.runs, route),
            None => self.triggers.tick(registry, &self.runs, route),
        }
        for event in due {
            self.automatic(registry, event);
        }
    }

    fn automatic(&mut self, registry: &Arc<Registry>, mut event: Value) {
        let Some(native) = self.native.clone() else {
            return;
        };
        let owner = event["macroId"].as_str().unwrap_or_default().to_owned();
        let id = event["id"].clone();
        if !self
            .triggers
            .offered(&owner, id.as_str().unwrap_or_default())
        {
            // An earlier launch in this tick may have invalidated the grant.
            return;
        }
        let pending = if self.runs.busy(None) {
            Err("正在选择窗口或控件")
        } else if self.book.revision() != native.revision {
            Err("宏库修订已变化")
        } else {
            self.triggers
                .stops
                .automatic(id.as_str().unwrap_or_default(), &owner)
        };
        let pending = match pending {
            Ok(pending) => pending,
            Err(reason) => {
                self.triggers
                    .discard(&owner, id.as_str().unwrap_or_default());
                let notice = triggers::skipped(
                    &owner,
                    event["triggerId"].as_str().unwrap_or_default(),
                    reason,
                );
                (native.emit)("macro.skipped", notice);
                return;
            }
        };
        event["revision"] = json!(native.revision);
        let params = json!({"id":id,"trigger":id,"macroId":owner,"revision":native.revision});
        if let Err(error) = self.start(
            registry,
            start::Launch {
                root: &native.root,
                method: "macro.run",
                params: &params,
                emit: native.emit.clone(),
                pending,
                started: Some(event.clone()),
            },
        ) {
            self.triggers
                .discard(&owner, id.as_str().unwrap_or_default());
            if self
                .triggers
                .automations
                .get(&owner)
                .is_some_and(|a| a["blocked"] == true)
            {
                // The new blocked state was already reported by schedule().
                return;
            }
            crate::journal::record(
                "macro",
                "error",
                id.as_str().unwrap_or_default(),
                "宏未能启动",
                json!({"itemId":owner,"triggerId":event["triggerId"]}),
            );
            event["error"] = json!(error);
            (native.emit)("macro.triggerError", event);
        }
    }

    pub fn receive<T>(
        &mut self,
        requests: &std::sync::mpsc::Receiver<T>,
        registry: &Arc<Registry>,
        emit: impl Fn(&str, Value),
    ) -> Option<T> {
        use std::sync::mpsc::RecvTimeoutError;
        loop {
            #[cfg(windows)]
            self.record_tick(&emit);
            if let Some(snapshot) = self.shared.update() {
                emit("macro.shared", snapshot);
            }
            if !self.triggers.listening() && !self.updating_blocked() && !self.triggers.reserved() {
                self.triggers.arm(false);
                #[cfg(windows)]
                if let Some(delivery) = &self.recorded {
                    match requests.recv_timeout(delivery.remaining()) {
                        Ok(request) => return Some(request),
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return None,
                    }
                }
                return requests.recv().ok();
            }
            let request = requests.recv_timeout(Duration::from_millis(15));
            if matches!(request, Err(RecvTimeoutError::Disconnected)) {
                return None;
            }
            self.interrupted(&emit);
            if self.triggers.release_cancelled() {
                emit("macro.triggers", self.triggers.status());
            }
            self.dispatch_triggers(registry, None, &emit);
            self.reap(&emit);
            match request {
                Ok(raw) => return Some(raw),
                Err(RecvTimeoutError::Timeout) => (),
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn reap<T>(&mut self, emit: impl Fn(&str, Value) -> T) {
        let before = self.runs.by_id.len();
        let mut changed = false;
        self.runs.by_id.retain(|id, run| {
            if !run.thread.is_finished() {
                return true;
            }
            if let Some(owner) = &run.owner {
                changed |= self.triggers.finished(owner, id);
            }
            false
        });
        if self.runs.by_id.len() != before {
            self.triggers.arm(self.runs.running());
        }
        if changed {
            emit("macro.triggers", self.triggers.status());
        }
    }

    fn put(
        &mut self,
        write: &mut crate::native::receipts::Write,
        root: &Path,
        params: &Value,
    ) -> Result<Value, String> {
        if params.get("imageTicket").is_some() {
            return self.save_image_version(write, root, params);
        }
        let mut save = || {
            let (result, _) = self.book.save(write, root, params)?;
            Ok(result)
        };
        let result = if let Some(rename) = params.get("renameShared") {
            // Detached tasks can recreate a shared key from an old snapshot.
            if self.runs.running() {
                return Err("请等宏和异步任务结束后再重命名共享变量。".into());
            }
            self.shared.rename_with(rename, save)?
        } else {
            save()?
        };
        Ok(result)
    }

    pub fn handle(
        &mut self,
        root: &Path,
        registry: &Arc<Registry>,
        request: (&str, &Value, Option<&str>),
        start: Option<PendingStart>,
        emit: impl Fn(&str, Value) -> bool + Send + Sync + 'static,
    ) -> Result<Value, String> {
        let (method, params, _) = request;
        crate::receipts::apply(root, method, params, |write| {
            self.dispatch(root, registry, request, start, emit, write)
        })
    }

    fn dispatch(
        &mut self,
        root: &Path,
        registry: &Arc<Registry>,
        (method, params, _scope): (&str, &Value, Option<&str>),
        start: Option<PendingStart>,
        emit: impl Fn(&str, Value) -> bool + Send + Sync + 'static,
        write: &mut crate::native::receipts::Write,
    ) -> Result<Value, String> {
        self.interrupted(&emit);
        self.reap(&emit);
        if self.triggers.reserved() {
            return Err("正在准备停用或重启。".into());
        }
        #[cfg(windows)]
        if self.recording.is_some() {
            match method {
                "macro.stopAll" => self.interrupt_recording(true),
                "macro.pauseTriggers"
                | "macro.importPackage"
                | "macro.restore"
                | "macro.run"
                | "macro.headlessStart"
                | "macro.windows"
                | "macro.controls"
                | "macro.locate" => {
                    return Err("请先结束录制。".into());
                }
                _ => {}
            }
        }
        match Operation::parse(method).ok_or("无法识别此操作。")? {
            #[cfg(windows)]
            Operation::Record => self.record(
                registry,
                params,
                _scope.ok_or("录制需要原工作区页面。")?,
                emit,
            ),
            Operation::Calendar => self.triggers.preview(params),
            Operation::Shared => self.shared.handle(params),
            Operation::Ready | Operation::TriggerGate => {
                let ready = method == "macro.ready";
                let revision = params["revision"].as_str().unwrap_or_default();
                let emit: tasks::Emit = Arc::new(emit);
                // Older independently installed UIs do not send a gate.
                // Keep handing them one-use tickets, never also auto-start.
                if let Some(blocked) = params["blocked"].as_bool() {
                    let version = params["gateVersion"]
                        .as_u64()
                        .filter(|v| *v != 0)
                        .ok_or("无效的触发器状态。")?;
                    if self.native.is_none() {
                        // If a full queue lost the initial ready, the next
                        // gate can still enable scheduling, never replay startup.
                        if !ready {
                            self.triggers.startup_revision = None;
                        }
                        self.native = Some(Native {
                            root: root.to_owned(),
                            revision: revision.into(),
                            emit: emit.clone(),
                        });
                        // Background startup opens the library before the
                        // native gate exists. Report those blocks once too.
                        self.notify_blocked(&Default::default());
                    }
                    let valid = params["revision"].is_string() && revision == self.book.revision();
                    // A trigger draft is isolated from the saved library.
                    // A missing owner or invalid revision blocks every macro.
                    let owner = if blocked {
                        key(&params["macroId"]).ok()
                    } else {
                        None
                    };
                    let block_all = blocked && owner.is_none();
                    let applied = self.triggers.stops.apply_gate(
                        version,
                        revision,
                        block_all || !valid,
                        owner,
                    );
                    if let Some(affected) = &applied {
                        self.triggers.skip_pending(|id| affected.blocks(id));
                    }
                    if ready
                        && (applied.is_none() || block_all || !valid)
                        && self.triggers.startup_revision.take().is_some()
                    {
                        crate::journal::record(
                            "macro",
                            "info",
                            "",
                            "编辑器或宏库状态已变化，已跳过启动时运行。",
                            Value::Null,
                        );
                    }
                    if applied.is_some() && !block_all {
                        if !valid {
                            return Err(CONFLICT.into());
                        }
                        if let Some(native) = &mut self.native {
                            native.revision = revision.into();
                        }
                    }
                } else if ready && self.native.is_some() {
                    return Ok(json!({"hostTriggers":true}));
                } else if !ready {
                    return Err("无效的触发器状态。".into());
                }
                if ready {
                    let revision = params["revision"].as_str().ok_or(CONFLICT)?;
                    self.dispatch_triggers(registry, Some(revision), emit.as_ref());
                    if self.native.is_some() {
                        return Ok(json!({"hostTriggers":true}));
                    }
                }
                Ok(Value::Null)
            }
            Operation::RecentOperations => {
                let (stamp, storage_id) = self.access.history_identity();
                Ok(json!({"runIds":operation_history::recent(root,stamp,storage_id)?}))
            }
            Operation::StepOperations => {
                let (stamp, storage_id) = self.access.history_identity();
                operation_history::step_operations(root, stamp, storage_id, params)
            }
            Operation::Evidence => self.operation_evidence(root, registry, params),
            Operation::HeadlessTasks => Ok(json!({"plans": self.headless_plans()})),
            Operation::HeadlessStart | Operation::HeadlessStatus => {
                self.headless_request(root, registry, method, params, Arc::new(emit))
            }
            Operation::PrepareAutomation | Operation::CommitAutomation => {
                self.automation_request(root, registry, method, params)
            }
            Operation::Permissions
            | Operation::Permission
            | Operation::RefreshPermissions
            | Operation::DismissReview => self.permission_request(root, registry, method, params),
            Operation::Versions => library::list(root),
            Operation::BackupDraft => {
                library::backup_draft(root, &params["library"], &params["sharedIds"])
            }
            Operation::Version => {
                let mut result = library::preview(root, params)?;
                if params.get("item").is_some() && result["sharedKeys"].is_array() {
                    result["sharedVersions"] =
                        self.shared.restore_versions(&result["sharedKeys"])?;
                }
                Ok(result)
            }
            Operation::Open if params["revisionOnly"] == true => library::revision(root),
            Operation::Open | Operation::Put | Operation::Restore | Operation::ImportPackage => {
                if method != "macro.open" && params["referenceVersion"] != 2 {
                    return Err("当前界面不支持宏引用，请恢复内置界面后再保存。".into());
                }
                // The first attempt consumes startup, even on a damaged file.
                let first = method == "macro.open" && !std::mem::replace(&mut self.opened, true);
                let revision = self.book.revision().to_owned();
                let previous = self.book.snapshot_before_edit();
                let entries = registry.macro_entries();
                let grant = if method == "macro.put" && params.get("automationTicket").is_some() {
                    Some(self.access.take_automation(root, params, &entries)?)
                } else {
                    None
                };
                let mut data = if method == "macro.put" {
                    self.put(write, root, params)?
                } else if method == "macro.importPackage" {
                    self.import_package(write, root, params)?
                } else {
                    let (data, _) = if method == "macro.restore" {
                        if self.runs.running() {
                            return Err("请等宏和异步任务结束后再恢复宏库。".into());
                        }
                        self.book.restore(write, &self.shared, root, params)?
                    } else {
                        self.book.open(root, None)?
                    };
                    data
                };
                let lib = self.book.current().ok_or(CONFLICT)?;
                if let Some((id, scope)) = grant {
                    self.access.grant_automation(&id, scope);
                }
                if let Err(error) =
                    self.access
                        .reconcile(root, lib, method, params, previous.as_deref())
                {
                    // The library write already succeeded. Never let a ledger
                    // failure trigger a replay of an import or a restore.
                    data["accessWarning"] = json!(error);
                }
                self.triggers.load_pause(root, self.runs.running());
                if revision != self.book.revision() {
                    self.triggers.clear_offers();
                }
                self.schedule(&entries, triggers::bindings(lib)?);
                if first {
                    self.triggers.startup_revision = data["revision"].as_str().map(str::to_owned);
                }
                data["triggers"] = self.triggers.status();
                if method == "macro.open" {
                    data["failurePolicyVersion"] = json!(2);
                }
                Ok(data)
            }
            Operation::PauseTriggers => {
                let paused = params["paused"].as_bool().ok_or("无效的触发状态。")?;
                if !paused
                    && !self
                        .triggers
                        .stops
                        .can_resume(params["emergencyVersion"].as_u64())
                {
                    // An emergency may have arrived since the initial pump.
                    self.interrupted(&emit);
                    return Ok(self.triggers.status());
                }
                if paused {
                    self.triggers.pause(true, self.runs.running());
                }
                library::directory(root.join("macros"))?;
                self.triggers.load_pause(root, self.runs.running());
                if let Err(error) = self.triggers.set_user_pause(paused, self.runs.running()) {
                    emit("macro.triggers", self.triggers.status());
                    return Err(error);
                }
                self.interrupted(&emit);
                if !paused
                    && !self
                        .triggers
                        .stops
                        .can_resume(params["emergencyVersion"].as_u64())
                {
                    return Ok(self.triggers.status());
                }
                crate::journal::record(
                    "macro",
                    "info",
                    "",
                    if paused {
                        "已暂停触发器"
                    } else {
                        "已恢复触发器"
                    },
                    Value::Null,
                );
                Ok(self.triggers.status())
            }
            Operation::Run | Operation::Windows | Operation::Controls | Operation::Locate => {
                if self.native.is_some() && params.get("trigger").is_some() {
                    return Err("此触发器已由工作台调度。".into());
                }
                self.start(
                    registry,
                    start::Launch {
                        root,
                        method,
                        params,
                        emit: Arc::new(emit),
                        pending: start.ok_or("运行请求已取消或过期。")?,
                        started: None,
                    },
                )
            }
            Operation::Running => Ok(json!(self.runs.by_id.contains_key(key(&params["id"])?))),
            Operation::Stop
            | Operation::Pause
            | Operation::Decide
            | Operation::Debug
            | Operation::Repair => self.runs.control(method, params),
            Operation::StopAll => {
                self.runs.stop_all();
                Ok(Value::Null)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmt_runtime::storage;
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};

    impl Runs {
        // No MCP calls or desktop input. These runs stay tracked until reaped.
        pub(super) fn track(&mut self, id: &str, owner: Option<&str>) -> Arc<AtomicBool> {
            self.check_start(id, owner).unwrap();
            let cancelled = Arc::new(AtomicBool::new(false));
            let emit: tasks::Emit = Arc::new(|_, _| true);
            self.by_id.insert(
                id.to_owned(),
                Run {
                    _slot: owner.map(|o| self.tasks.instances.acquire(o).unwrap()),
                    permit: Default::default(),
                    owner: owner.map(str::to_owned),
                    control: RunControl::new(id, &cancelled, 0, &emit),
                    approval: Arc::default(),
                    debug: None,
                    repair: None,
                    thread: thread::spawn(|| ()),
                },
            );
            cancelled
        }
    }

    #[test]
    fn concurrent_runs_and_picker_have_independent_ids_and_cancellation() {
        let mut runs = Runs::default();
        let picker = runs.track("windows", None);
        assert!(!runs.running());
        assert!(runs.check_start("second", None).is_err());
        let first = runs.track("job1", Some("a"));
        assert!(runs.check_start("job2", Some("a")).is_err());
        assert!(runs.check_start("job1", Some("b")).is_err());
        let second = runs.track("job2", Some("b"));
        assert!(runs.running());
        assert!(runs.control("macro.stop", &json!({"id":"a"})).is_err());
        assert!(!first.load(Ordering::Acquire));
        runs.control("macro.stop", &json!({"id":"job1"})).unwrap();
        assert!(first.load(Ordering::Acquire));
        assert!(!second.load(Ordering::Acquire));
        assert!(!picker.load(Ordering::Acquire));
        // Stopping still owns the slot until input cleanup completes.
        assert!(runs.check_start("job3", Some("a")).is_err());
        runs.by_id.remove("job1");
        assert!(runs.check_start("job3", Some("a")).is_ok());
        assert!(runs.running());
        runs.stop_all();
        assert!(second.load(Ordering::Acquire));
        assert!(picker.load(Ordering::Acquire));
        let last = runs.track("job3", Some("a"));
        drop(runs);
        assert!(last.load(Ordering::Acquire));
    }

    #[test]
    fn pause_only_routes_to_the_selected_ordinary_run() {
        let mut runs = Runs::default();
        runs.track("one", Some("first"));
        runs.track("two", Some("second"));
        runs.track("picker", None);
        runs.track("debug", Some("third"));
        runs.by_id.get_mut("debug").unwrap().debug = Some(Arc::default());
        let pause =
            |id: &str, paused| runs.control("macro.pause", &json!({"id":id,"paused":paused}));
        for id in ["first", "picker", "debug"] {
            assert!(pause(id, true).is_err());
        }
        assert!(runs.control("macro.pause", &json!({"id":"one"})).is_err());
        assert_eq!(pause("one", true).unwrap(), true);
        assert_eq!(runs.by_id["one"].control.status(), "pausing");
        assert_eq!(runs.by_id["two"].control.status(), "running");
        assert_eq!(pause("two", false).unwrap(), false);
        assert_eq!(pause("one", false).unwrap(), true);
        runs.stop_all();
        assert!(pause("one", true).is_err());
    }

    #[test]
    fn a_decision_requires_the_matching_run_id_and_ticket() {
        let entry = crate::domain::Entry {
            spec: json!({"name":"demo","rawName":"demo","plugin":"demo","server":"demo",
                "definition":"v1","group":"external","approval":true,"parameters":{"type":"object"}}),
            invoke: Arc::new(|_, _| Ok(json!({}))),
            remember: None,
        };
        let steps = json!([{"kind":"tool","id":"step","plugin":"demo","server":"demo",
            "rawName":"demo","definition":"v1","args":{}}]);
        let engine = Engine::new(&steps, vec![entry]).unwrap();
        let mut runs = Runs::default();
        runs.track("job1", Some("a"));
        runs.track("job2", Some("b"));
        runs.by_id.get_mut("job1").unwrap().approval = engine.approval.clone();
        let asked = std::cell::Cell::new(false);
        engine
            .run(|mut event| {
                event["id"] = json!("job1");
                crate::contract_tests::event("macro.step", &event);
                if event["step"]["state"] == "approval" {
                    asked.set(true);
                    let decide = |id: &str, ticket: &str| {
                        let params = json!({"id":id,"ticket":ticket,"decision":"once"});
                        crate::contract_tests::validate("decide", "params", &params);
                        runs.control("macro.decide", &params)
                    };
                    let ticket = event["ticket"].as_str().unwrap();
                    assert!(decide("job2", ticket).is_err());
                    assert!(decide("job1", "stale").is_err());
                    let accepted = decide("job1", ticket).unwrap();
                    crate::contract_tests::validate("decide", "result", &accepted);
                    assert!(decide("job1", ticket).is_err());
                }
                true
            })
            .unwrap();
        assert!(asked.get());
    }

    #[test]
    fn paused_repairs_are_job_scoped_and_stop_all_invalidates_the_wait() {
        let entry = crate::domain::Entry {
            spec: json!({"name":"demo","rawName":"demo","plugin":"demo","server":"demo",
                "definition":"v1","group":"external","parameters":{"type":"object"}}),
            invoke: Arc::new(|_, _| Err("测试失败".into())),
            remember: None,
        };
        let steps = json!([{"kind":"tool","id":"n","plugin":"demo","server":"demo",
            "rawName":"demo","definition":"v1","args":{}}]);
        let mut runs = Runs::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let handles = ["first", "second"].map(|id| {
            let mut engine = Engine::new(&steps, vec![entry.clone()]).unwrap();
            engine.cancelled = runs.track(id, Some(id));
            runs.by_id.get_mut(id).unwrap().repair = Some(engine.enable_repair());
            let tx = tx.clone();
            thread::spawn(move || {
                engine.run(|mut event| {
                    if event["repair"] == true {
                        event["id"] = json!(id);
                        crate::contract_tests::event("macro.repair", &event);
                        tx.send((id, event["ticket"].clone())).unwrap();
                    }
                    true
                })
            })
        });
        let tickets: HashMap<_, _> = (0..2)
            .map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        let failed = |id: &str, ticket: &Value| {
            runs.control(
                "macro.repair",
                &json!({"id":id,"action":"fail","ticket":ticket}),
            )
        };
        assert!(failed("second", &tickets["first"]).is_err());
        assert!(failed("first", &json!("stale")).is_err());
        failed("first", &tickets["first"]).unwrap();
        assert!(failed("first", &tickets["first"]).is_err());
        let [first, second] = handles;
        assert_eq!(first.join().unwrap().unwrap_err(), "测试失败");
        runs.stop_all();
        assert!(failed("second", &tickets["second"]).is_err());
        assert_eq!(
            second.join().unwrap().unwrap_err(),
            crate::tool_executor::CANCELLED
        );
    }

    #[test]
    fn invalid_action_drafts_can_be_saved_but_never_executed() {
        let mut library = json!({"version":1,"items":[
            {"id":"draft","kind":"macro","name":"草稿","steps":[{"id":"x","kind":"return"}]},
            {"id":"other","kind":"macro","name":"正常","steps":[{"id":"x","kind":"return"}]}
        ]});
        for action in [
            json!({"enabled":true,"inputs":[{"name":"","type":"number"}]}),
            json!({"enabled":false,"inputs":[{"name":"a","type":"text"},{"name":"a","type":"number"}]}),
            json!({"enabled":true,"inputs":[{"name":"a","type":"choice","options":["x","x"]}]}),
            json!({"enabled":true,"inputs":[{"name":"a","type":"file","default":true}]}),
            json!({"enabled":true,"inputs":[{"name":"a","type":"unknown"}]}),
            json!({"enabled":true,"inputs":[],"output":"a..b"}),
            json!({"enabled":true,"inputs":[],"presets":[{"name":"p","args":{}},{"name":"p","args":{}}]}),
            json!({"enabled":true,"inputs":[{"name":"x","type":"number"}],"presets":[{"name":"p","args":{"x":"wrong"}}]}),
        ] {
            library["items"][0]["action"] = action;
            validate(&library).unwrap();
            assert!(Engine::from_library(&library, "draft", vec![]).is_err());
            assert!(Engine::from_library(&library, "other", vec![]).is_ok());
        }
    }

    #[test]
    fn shared_rename_and_library_save_respect_runs_and_revision_together() {
        let dir = std::env::temp_dir().join(storage::unique());
        fs::create_dir(&dir).unwrap();
        let root = dunce::canonicalize(&dir).unwrap();
        let mut manager = Manager::default();
        let library = |name: &str| {
            json!({"version":1,"items":[
                {"id":"m","kind":"macro","name":"测试","steps":[
                    {"id":"s","kind":"variable","scope":"shared","name":name,"op":"read"}
                ]}
            ]})
        };
        let mut params = json!({"revision":"","library":library("a")});
        let first = manager
            .put(&mut Default::default(), &root, &params)
            .unwrap();
        assert!(first.get("shared").is_none());
        params["revision"] = first["revision"].clone();
        params["library"] = library("b");
        params["renameShared"] = json!({"from":"a","to":"b","expectedVersion":null});
        manager.runs.track("job", Some("m"));
        assert!(
            manager
                .put(&mut Default::default(), &root, &params)
                .unwrap_err()
                .contains("异步任务")
        );
        assert_eq!(
            manager.book.open(&root, None).unwrap().0["library"],
            library("a")
        );
        manager.runs.by_id.clear();
        let absent = manager
            .put(&mut Default::default(), &root, &params)
            .unwrap();
        assert_eq!(absent.get("sharedVersion"), Some(&Value::Null));
        assert_eq!(absent["shared"]["variables"], json!({}));
        let before = manager
            .shared
            .handle(&json!({"op":"set","name":"b","value":42}))
            .unwrap();
        params["library"] = library("c");
        params["renameShared"] = json!({"from":"b","to":"c","expectedVersion":1});
        assert_eq!(
            manager
                .put(&mut Default::default(), &root, &params)
                .unwrap_err(),
            CONFLICT
        );
        assert_eq!(
            manager.shared.handle(&json!({"op":"list"})).unwrap(),
            before
        );
        params["revision"] = absent["revision"].clone();
        params["renameShared"]["expectedVersion"] = Value::Null;
        assert!(
            manager
                .put(&mut Default::default(), &root, &params)
                .is_err()
        );
        assert_eq!(
            manager.book.open(&root, None).unwrap().0["library"],
            library("b")
        );
        params["renameShared"]["expectedVersion"] = json!(1);
        let saved = manager
            .put(&mut Default::default(), &root, &params)
            .unwrap();
        assert_eq!(saved["sharedVersion"], 2);
        assert_eq!(saved["shared"]["variables"], json!({"c":"42"}));
        assert_eq!(
            manager
                .book
                .open(&root, saved["revision"].as_str())
                .unwrap()
                .0["library"],
            library("c")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn library_preserves_conflicting_edits_and_invalid_files() {
        let dir = std::env::temp_dir().join(storage::unique());
        fs::create_dir(&dir).unwrap();
        let root = dunce::canonicalize(&dir).unwrap();
        let lib = json!({"version":1,"items":[{"id":"f","kind":"folder","name":"分类"},{"id":"m","parent":"f","kind":"macro","name":"测试","steps":[]}]});
        let mut manager = Manager::default();
        let first = manager
            .put(
                &mut Default::default(),
                &root,
                &json!({"library":lib,"revision":""}),
            )
            .unwrap();
        assert!(
            manager
                .put(
                    &mut Default::default(),
                    &root,
                    &json!({"library":lib,"revision":""})
                )
                .is_err()
        );
        let mut bad = lib.clone();
        bad["items"][0]["parent"] = json!("f");
        assert!(
            manager
                .put(
                    &mut Default::default(),
                    &root,
                    &json!({"library":bad,"revision":first["revision"]})
                )
                .is_err()
        );
        assert_eq!(manager.book.open(&root, None).unwrap().0["library"], lib);
        let file = root.join("macros/library.json");
        fs::write(&file, b"bad").unwrap();
        assert!(
            manager
                .put(
                    &mut Default::default(),
                    &root,
                    &json!({"library":lib,"revision":crate::plugins::digest(b"bad")})
                )
                .is_err()
        );
        assert_eq!(fs::read(file).unwrap(), b"bad");
        fs::remove_dir_all(dir).unwrap();
    }
}
