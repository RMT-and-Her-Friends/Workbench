//! Callers own result disclosure and presentation. All sessions use the
//! same revocable handles and one-use approval tickets.
pub mod tools;
use rmt_service_sdk::{
    domain::{CallError, ClickCheck, Dispatch, DispatchEvidence, Effect, Entry, OperationAttempt},
    journal, trace,
};

use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const APPROVAL_TIMEOUT: Duration = Duration::from_secs(180);
pub use rmt_service_sdk::domain::CANCELLED;
pub use rmt_service_sdk::mcp::Operation;
// A failed checkpoint or disconnected reporter aborts the host operation.
// Keep this signal distinct from arbitrary text supplied by tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

// Only time actually spent paused is excluded from action deadlines.
pub type Checkpoint = Result<Option<std::ops::Range<Instant>>, Cancelled>;

impl From<Cancelled> for String {
    fn from(_: Cancelled) -> Self {
        CANCELLED.into()
    }
}

const STALE: &str = "这次授权请求已失效。";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Decision {
    Once,
    Remember,
    RememberPlugin,
    Always,
    LocalPreview,
    Choice(usize),
    Deny,
}

#[derive(Clone, Copy)]
enum Prompt {
    Tool {
        session: bool,
        save: bool,
        group: bool,
        preview: bool,
    },
    Question(usize),
}

struct Pending {
    ticket: String,
    tx: Sender<Decision>,
    prompt: Prompt,
}

// Each job can wait on one user decision. The unguessable, one-use
// ticket belongs to the pending action, not to a model-controlled call ID.
#[derive(Default)]
pub struct Approval(Mutex<Option<Pending>>);

impl Approval {
    pub fn choose(
        &self,
        cancelled: &AtomicBool,
        count: usize,
        show: impl FnOnce(String) -> Result<(), String>,
    ) -> Result<Option<usize>, String> {
        Ok(match self.ask(cancelled, Prompt::Question(count), show)? {
            Some(Decision::Choice(n)) => Some(n),
            _ => None,
        })
    }

    pub fn waiting(&self) -> bool {
        self.0.lock().is_ok_and(|pending| pending.is_some())
    }

    pub fn decide(&self, ticket: &str, decision: &str) -> Result<(), String> {
        let mut pending = self.0.lock().map_err(|_| STALE)?;
        let request = pending.as_ref().ok_or(STALE)?;
        if request.ticket != ticket {
            return Err(STALE.into());
        }
        let decision = match (request.prompt, decision) {
            (_, "deny") => Decision::Deny,
            (Prompt::Question(count), answer) => {
                let index = answer
                    .strip_prefix("choice-")
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|i| *i < count)
                    .ok_or("请选择有效选项。")?;
                Decision::Choice(index)
            }
            (Prompt::Tool { .. }, "once") => Decision::Once,
            (Prompt::Tool { session: true, .. }, "session") => Decision::Remember,
            (Prompt::Tool { group: true, .. }, "session-plugin") => Decision::RememberPlugin,
            (Prompt::Tool { save: true, .. }, "always") => Decision::Always,
            (Prompt::Tool { preview: true, .. }, "local") => Decision::LocalPreview,
            _ => return Err("无效的授权选择。".into()),
        };
        pending
            .take()
            .ok_or(STALE)?
            .tx
            .send(decision)
            .map_err(|_| STALE.into())
    }

    fn ask(
        &self,
        cancelled: &AtomicBool,
        prompt: Prompt,
        show: impl FnOnce(String) -> Result<(), String>,
    ) -> Result<Option<Decision>, String> {
        let ticket = rmt_runtime::token().map_err(|_| "无法创建授权请求。")?;
        let (tx, rx) = mpsc::channel();
        *self.0.lock().map_err(|_| STALE)? = Some(Pending {
            ticket: ticket.clone(),
            tx,
            prompt,
        });
        let start = Instant::now();
        if let Err(error) = show(ticket) {
            *self.0.lock().map_err(|_| STALE)? = None;
            return Err(error);
        }
        let result = loop {
            if cancelled.load(Ordering::Acquire) {
                break Err(CANCELLED.into());
            }
            if start.elapsed() >= APPROVAL_TIMEOUT {
                break Ok(None);
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(choice) => break Ok(Some(choice)),
                Err(RecvTimeoutError::Disconnected) => break Err(STALE.into()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        *self.0.lock().map_err(|_| STALE)? = None;
        result
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct Permission {
    tool: String,
    scope: Scope,
}

// Session approvals match exactly. In particular, ordinary window access
// never implies access to the desktop, even for the same tool.
#[derive(Clone, Hash, PartialEq, Eq)]
enum Scope {
    Default,
    Desktop,
    Resource(String),
}

impl Permission {
    fn new(entry: &Entry, scope: Scope) -> Self {
        let tool = entry.spec["grantId"]
            .as_str()
            .or_else(|| entry.spec["name"].as_str())
            .unwrap_or_default()
            .to_owned();
        Self { tool, scope }
    }

    fn for_action(entry: &Entry, input: &str, args: &serde_json::Map<String, Value>) -> Self {
        let spec = &entry.spec;
        let desktop = matches!(spec["group"].as_str(), Some("vision" | "ocr" | "desktop"))
            && args.get("desktop") == Some(&Value::Bool(true));
        let scope = if spec["name"] == "export_screenshot" {
            Scope::Resource(
                json!([
                    desktop,
                    input,
                    args.get("destination"),
                    args.get("output_path")
                ])
                .to_string(),
            )
        } else if desktop {
            Scope::Desktop
        } else if spec["name"] == "http_request" || spec["confirm"] == "session" {
            // Prepared HTTP method + origin, or the specific file/directory path.
            Scope::Resource(input.to_owned())
        } else {
            Scope::Default
        };
        Self::new(entry, scope)
    }
}

// One instance per independent execution scope.
#[derive(Default)]
pub struct Grants {
    permissions: Mutex<HashSet<Permission>>,
    windows: Mutex<HashMap<String, String>>,
}

// One implicit ID lives for the whole action, including its automatic
// retries. Explicit list_windows IDs retain their separate listing lifetime.
pub struct ForegroundWindow<'a> {
    grants: &'a Grants,
    id: String,
}

impl ForegroundWindow<'_> {
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for ForegroundWindow<'_> {
    fn drop(&mut self) {
        if let Ok(mut windows) = self.grants.windows.lock() {
            windows.remove(&self.id);
        }
    }
}

impl Grants {
    #[cfg(any(windows, test))]
    fn bind_foreground(&self, id: String, title: String) -> Result<ForegroundWindow<'_>, String> {
        let mut windows = self.windows.lock().map_err(|_| STALE)?;
        if windows.contains_key(&id) {
            return Err(STALE.into());
        }
        windows.insert(id.clone(), title);
        Ok(ForegroundWindow { grants: self, id })
    }

    fn permits(&self, key: &Permission) -> bool {
        self.permissions
            .lock()
            .is_ok_and(|permissions| permissions.contains(key))
    }
    fn allow(&self, key: Permission) -> Result<(), String> {
        self.permissions.lock().map_err(|_| STALE)?.insert(key);
        Ok(())
    }
}

type Answer = fn(&mut Value, &Approval, &AtomicBool, &Step<'_>) -> Result<Option<String>, String>;
type Preview = fn(&str, &str) -> Option<&'static str>;
/// Callers select retention, disclosure and reporting rules. They cannot
/// override strict prompts or create missing persistent grants.
#[derive(Default)]
pub struct Options<'a> {
    pub source: &'a str,
    pub peers: &'a [Entry],
    pub input_limit: Option<usize>,
    pub remember_session: bool,
    pub persistent: bool,
    pub return_hints: bool,
    pub preview: Option<Preview>,
    pub summary: Option<fn(&str, &str, &Value) -> String>,
    pub report: Option<fn(&str, &str, &Value) -> Value>,
    pub answer: Option<Answer>,
}

/// Local consumers receive typed evidence alongside the failure. Never parse
/// a tool's successful JSON payload as an execution envelope.
#[derive(Debug)]
pub struct ToolFailure {
    pub code: &'static str,
    pub message: String,
    pub evidence: DispatchEvidence,
    pub read_only: bool,
}

#[derive(Debug)]
pub enum ToolOutcome {
    Success(Value),
    Failure(ToolFailure),
}

impl ToolOutcome {
    /// Only this projection is suitable for a tool reply. Dispatch metadata
    /// and local approvals are not part of the provider's output.
    pub fn into_reply(self) -> Value {
        match self {
            Self::Success(value) => json!({"ok":true,"result":value}),
            Self::Failure(failure) => json!({
                "ok":false,"code":failure.code,"error":failure.message,
                "effect":failure.evidence.effect(failure.read_only),
            }),
        }
    }
}

struct TimedCall {
    result: Result<Value, CallError>,
    expired: bool,
}

pub struct ToolSession<'a> {
    approval: &'a Approval,
    cancelled: &'a AtomicBool,
    checkpoint: Option<&'a dyn Fn() -> Checkpoint>,
    paused: Cell<Duration>,
    grants: &'a Grants,
    options: Options<'a>,
    denied: HashSet<Permission>,
    // Successful permanent saves bridge only this generation's old catalog.
    // Future generations load the live policy and dispatch still rechecks it.
    saved: HashSet<String>,
}

impl<'a> ToolSession<'a> {
    pub fn new(
        approval: &'a Approval,
        cancelled: &'a AtomicBool,
        grants: &'a Grants,
        options: Options<'a>,
    ) -> Self {
        Self {
            approval,
            cancelled,
            checkpoint: None,
            paused: Cell::default(),
            grants,
            options,
            denied: HashSet::new(),
            saved: HashSet::new(),
        }
    }
    pub fn set_checkpoint(&mut self, checkpoint: &'a dyn Fn() -> Checkpoint) {
        self.checkpoint = Some(checkpoint);
    }

    pub fn check(&self) -> Checkpoint {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(Cancelled);
        }
        let paused = self
            .checkpoint
            .map_or(Ok(None), |checkpoint| checkpoint())?;
        if let Some(interval) = &paused {
            self.paused
                .set(self.paused.get() + interval.end.duration_since(interval.start));
        }
        Ok(paused)
    }

    // Only actual cooperative pauses freeze action timers. Consent and
    // plugin invocation still use their independent real-time limits.
    pub fn paused(&self) -> Duration {
        self.paused.get()
    }

    pub fn now(&self) -> Instant {
        Instant::now() - self.paused()
    }

    pub fn checked_now(&self) -> Result<Instant, Cancelled> {
        self.check()?;
        Ok(self.now())
    }

    pub fn delay(&self, duration: Duration) -> Result<(), Cancelled> {
        let start = self.now();
        loop {
            let left = duration.saturating_sub(self.checked_now()?.duration_since(start));
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(15)));
        }
    }

    #[cfg(windows)]
    pub fn foreground_window(&self) -> Result<ForegroundWindow<'a>, String> {
        self.check()?;
        let (id, title) =
            rmt_window::foreground_window(rmt_service_sdk::domain::window_session()?)?;
        self.grants.bind_foreground(id, title)
    }

    #[cfg(not(windows))]
    pub fn foreground_window(&self) -> Result<ForegroundWindow<'a>, String> {
        Err("当前平台不支持前台输入。".into())
    }

    // Only the invocation is timed. Keep it on the calling thread so that
    // cancellation and cleanup finish before another action can be dispatched.
    fn invoke(
        &self,
        timeout_ms: u64,
        call: impl FnOnce(&AtomicBool) -> Result<Value, CallError>,
    ) -> Result<TimedCall, String> {
        if timeout_ms == 0 {
            return Ok(TimedCall {
                result: call(self.cancelled),
                expired: false,
            });
        }
        let limit = Duration::from_millis(timeout_ms);
        let cancelled = self.cancelled;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let stop = &stop;
            // Send the start time after spawning. Dropping the sender wakes
            // the watcher immediately on completion, including on unwind.
            let (timer, watch) = mpsc::channel::<Instant>();
            thread::Builder::new()
                .spawn_scoped(scope, move || {
                    let Ok(start) = watch.recv() else { return };
                    loop {
                        let left = limit.saturating_sub(start.elapsed());
                        if left.is_zero() || cancelled.load(Ordering::Acquire) {
                            stop.store(true, Ordering::Release);
                            return;
                        }
                        if watch.recv_timeout(left.min(Duration::from_millis(10)))
                            != Err(RecvTimeoutError::Timeout)
                        {
                            return;
                        }
                    }
                })
                .map_err(|e| format!("无法监控工具执行超时。{e}"))?;
            self.check()?;
            let start = Instant::now();
            timer.send(start).map_err(|_| "工具超时监控已停止。")?;
            let result = call(stop);
            let on_time = start.elapsed() < limit;
            drop(timer);
            // A timer may request local cancellation, but it must never
            // downgrade an actual revocation to a catchable timeout.
            let expired = !on_time
                && !result.as_ref().is_err_and(|e| {
                    matches!(e.cause(), CallError::Changed | CallError::Refused(_))
                });
            Ok(TimedCall { result, expired })
        })
    }

    pub fn execute(
        &mut self,
        entry: &Entry,
        arguments: &str,
        step: Step<'_>,
    ) -> Result<Value, String> {
        self.execute_checked(entry, arguments, step, 0, |_| Ok(()))
            .map(ToolOutcome::into_reply)
    }

    pub fn execute_checked(
        &mut self,
        entry: &Entry,
        arguments: &str,
        mut step: Step<'_>,
        timeout_ms: u64,
        validate: impl FnOnce(&Value) -> Result<(), String>,
    ) -> Result<ToolOutcome, String> {
        let name = step.name;
        self.check()?;
        let mut action = match tools::prepare(
            entry,
            arguments,
            &*self.grants.windows.lock().map_err(|_| STALE)?,
        ) {
            Ok(action) => action,
            Err(message) => return step.error("invalid_arguments", &message),
        };
        if self
            .options
            .input_limit
            .is_some_and(|limit| action.input.len() > limit)
        {
            return step.error(
                "invalid_arguments",
                "工具参数过长，无法完整显示和保存，请缩短后重试。",
            );
        }
        step.input = action.input;
        let before_click = match step.target {
            TargetStep::Lookup => {
                action.preview =
                    format!("命中后，点击前会用相同参数再查一次。\n{}", action.preview);
                None
            }
            TargetStep::Click(check) => {
                action.preview = format!(
                    "定位目标、位置或前台窗口变化时将取消点击。\n{}",
                    action.preview
                );
                Some(check)
            }
            TargetStep::None => None,
        };
        let group_id = entry.spec["group"].as_str().unwrap_or_default();
        let mut local_preview = false;
        if entry.spec["approval"] == true {
            let key = Permission::for_action(entry, &step.input, &action.args);
            if self.denied.contains(&key) {
                return step.error("denied", "本次任务中已拒绝该请求。");
            }
            let strict = entry.spec["strict"] == true;
            let rememberable =
                !strict && (self.options.remember_session || entry.spec["confirm"] == "session");
            let can_save = !strict && self.options.persistent && entry.remember.is_some();
            if strict || (!self.saved.contains(&key.tool) && !self.grants.permits(&key)) {
                let send_preview = self.options.preview.and_then(|f| f(group_id, name));
                let preview = send_preview.is_some();
                let peers = self.options.peers;
                let siblings: Vec<_> = peers
                    .iter()
                    .filter(|other| {
                        can_save
                            && entry.spec["group"] == "external"
                            && other.spec["group"] == "external"
                            && entry.spec["plugin"] == other.spec["plugin"]
                            && other.remember.is_some()
                    })
                    .collect();
                let group = siblings.len() > 1;
                let group_tools: Vec<_> = siblings
                    .iter()
                    .map(|e| {
                        format!(
                            "{} / {}",
                            e.spec["server"].as_str().unwrap_or_default(),
                            e.spec["rawName"].as_str().unwrap_or_default()
                        )
                    })
                    .collect();
                let prompt = Prompt::Tool {
                    session: can_save || rememberable,
                    save: can_save,
                    preview,
                    group,
                };
                let decision = self.approval.ask(self.cancelled, prompt, |ticket| {
                    step.emit(
                        "approval",
                        "",
                        json!({"ticket":ticket,"review":{"ticket":ticket,"summary":[format!("工具　{name}"),format!("请求　{}",action.preview)]},"rememberable":rememberable,"canSave":can_save,
                        "sessionPlugin":group,"groupTools":group_tools,"preview":action.preview,"sendPreview":send_preview}),
                    ).map_err(Into::into)
                })?;
                self.check()?;
                match decision {
                    Some(Decision::Once) => {}
                    Some(Decision::Remember) => self.grants.allow(key)?,
                    Some(Decision::RememberPlugin) => {
                        for sibling in siblings {
                            self.grants
                                .allow(Permission::new(sibling, Scope::Default))?;
                        }
                    }
                    Some(Decision::Always) => {
                        if let Err(message) = entry.remember.as_ref().ok_or(STALE)?() {
                            return step.error("permission_error", &message);
                        }
                        self.saved.insert(key.tool);
                    }
                    Some(Decision::LocalPreview) if preview => local_preview = true,
                    other => {
                        self.denied.insert(key);
                        return step.error(
                            "denied",
                            if other.is_none() {
                                "等待确认超时，未执行。"
                            } else {
                                "用户已拒绝，未执行。"
                            },
                        );
                    }
                }
            }
        }
        self.check()?;
        step.attempt = Some(
            step.operation
                .take()
                .unwrap_or(&mut Operation::default())
                .next_attempt()?,
        );
        if let Some(id) = entry.spec["sessionPreview"].as_str() {
            step.emit("running", "", json!({"sessionPreview":id}))?;
        } else {
            step.show("running", "")?;
        }
        self.check()?;
        let trace = trace::current();
        if journal::enabled("mcp", "debug") {
            let fields: Vec<_> = action
                .args
                .keys()
                .filter(|k| entry.spec["parameters"]["properties"].get(k).is_some())
                .take(32)
                .collect();
            journal::record(
                "mcp",
                "debug",
                &trace,
                &format!("开始调用 {name}"),
                json!({"plugin":entry.spec["plugin"],"server":entry.spec["server"],"name":name,"seq":step.seq,"fields":fields}),
            );
        }
        let started = Instant::now();
        let result = self.invoke(timeout_ms, |cancelled| {
            (entry.invoke)(
                action.args,
                Dispatch {
                    cancelled,
                    operation: step.attempt.as_ref(),
                    before_click,
                    selector: step.selector,
                },
            )
        });
        let (level, state) = match &result {
            _ if self.cancelled.load(Ordering::Acquire) => ("info", "已取消"),
            Ok(call)
                if call.expired
                    || call
                        .result
                        .as_ref()
                        .is_err_and(|error| error.code() == "timeout") =>
            {
                ("error", "执行超时")
            }
            Ok(call) if call.result.is_ok() => ("info", "调用完成"),
            _ => ("error", "调用失败"),
        };
        if journal::enabled("mcp", level) {
            let mut meta = json!({"plugin":entry.spec["plugin"],"server":entry.spec["server"],"name":name,"seq":step.seq,
                "elapsedMs":started.elapsed().as_millis(),"origin":self.options.source});
            if let Ok(TimedCall {
                result: Ok(value),
                expired: false,
            }) = &result
                && journal::enabled("mcp", "debug")
            {
                for field in ["found", "matched", "invoked", "updated"] {
                    if let Some(flag) = value[field].as_bool() {
                        meta[field] = json!(flag);
                    }
                }
            }
            journal::record("mcp", level, &trace, &format!("{name} · {state}"), meta);
        }
        let TimedCall { result, expired } = result?;
        self.check()?;
        let read_only = entry.spec["readOnly"] == true;
        let evidence = result.as_ref().err().map_or(
            DispatchEvidence::Responded { reported: None },
            CallError::evidence,
        );
        let failed = |code: &'static str, message: &str, hint: Option<&str>| {
            let display = hint.unwrap_or(message);
            let effect = evidence.effect(read_only);
            let warning = match effect {
                Effect::None => "",
                Effect::Applied => "提供方报告操作已生效，请先核对结果。",
                Effect::Unknown => "操作可能已生效，请先核对结果。",
            };
            // Keep localized guidance out of the original error binding.
            step.emit(
                if code == "denied" { "denied" } else { "error" },
                &format!("{warning}{display}"),
                json!({"evidence":evidence,"effect":effect}),
            )?;
            let error = if self.options.return_hints {
                display
            } else {
                message
            };
            Ok(ToolOutcome::Failure(ToolFailure {
                code,
                message: error.to_owned(),
                evidence,
                read_only,
            }))
        };
        if expired {
            return failed(
                "timeout",
                &format!("工具执行超时（{timeout_ms} 毫秒）。"),
                None,
            );
        }
        match result {
            Ok(mut value) => {
                if name == "list_windows" {
                    let mut windows = self.grants.windows.lock().map_err(|_| STALE)?;
                    windows.clear();
                    for window in value["windows"].as_array().into_iter().flatten() {
                        if let (Some(id), Some(title)) =
                            (window["window_id"].as_str(), window["title"].as_str())
                        {
                            windows.insert(id.to_owned(), title.to_owned());
                        }
                    }
                }
                if entry.spec["confirm"] == "question" {
                    let Some(answer) = self.options.answer else {
                        return failed("denied", "缺少交互处理器。", None);
                    };
                    if let Some(error) = answer(&mut value, self.approval, self.cancelled, &step)? {
                        return failed("denied", &error, None);
                    }
                }
                if let Err(message) = validate(&value) {
                    return failed("condition_failed", &message, None);
                }
                let mut summary = self.options.summary.map_or_else(
                    || tools::summary(name, &value),
                    |format| format(group_id, name, &value),
                );
                if entry.spec["group"] == "input"
                    && value["mode"] == "foreground"
                    && let Some(backend) = value["backend"].as_str()
                {
                    summary.push_str(&format!(" · 前台 {backend}"));
                }
                if local_preview {
                    summary.push_str(" · 仅本机");
                }
                let details = self
                    .options
                    .report
                    .map_or_else(|| json!({}), |report| report(group_id, name, &value));
                step.emit("success", &summary, details)?;
                if local_preview {
                    value = json!({"local_preview_only":true});
                }
                Ok(ToolOutcome::Success(value))
            }
            Err(error) => {
                // A recheck may provide its own hint. Its effect belongs to
                // that read, never to the write it prevented.
                let hint = match error.cause() {
                    CallError::Reported { hint, .. } => hint.as_deref(),
                    _ => None,
                };
                failed(error.code(), error.message(), hint)
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
pub enum TargetStep<'a> {
    #[default]
    None,
    Lookup,
    Click(&'a ClickCheck<'a>),
}

pub struct Step<'a> {
    seq: usize,
    round: usize,
    name: &'a str,
    input: String,
    report: &'a dyn Fn(Value) -> bool,
    pub target: TargetStep<'a>,
    pub selector: Option<&'a Value>,
    pub operation: Option<&'a mut Operation>,
    attempt: Option<OperationAttempt>,
}

impl<'a> Step<'a> {
    pub fn new(seq: usize, round: usize, name: &'a str, report: &'a dyn Fn(Value) -> bool) -> Self {
        Self {
            seq,
            round,
            name,
            input: String::new(),
            report,
            target: TargetStep::None,
            selector: None,
            operation: None,
            attempt: None,
        }
    }

    pub fn show(&self, state: &str, output: &str) -> Result<(), Cancelled> {
        self.emit(state, output, json!({}))
    }

    pub fn emit(&self, state: &str, output: &str, mut update: Value) -> Result<(), Cancelled> {
        if let Some(attempt) = &self.attempt {
            update["operation"] = json!(attempt);
        }
        update["step"] = json!({
            "seq":self.seq,"round":self.round,"name":self.name,"state":state,
            "input":self.input,"output":output
        });
        if (self.report)(update) {
            Ok(())
        } else {
            Err(Cancelled)
        }
    }

    /// Only for checks that prevented dispatch of the requested action.
    pub fn error(&self, code: &'static str, message: &str) -> Result<ToolOutcome, String> {
        let evidence = DispatchEvidence::NotSent;
        self.emit(
            if code == "denied" { "denied" } else { "error" },
            message,
            json!({"evidence":evidence,"effect":Effect::None}),
        )?;
        Ok(ToolOutcome::Failure(ToolFailure {
            code,
            message: message.to_owned(),
            evidence,
            read_only: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn sample() -> Options<'static> {
        Options {
            source: "test",
            persistent: true,
            input_limit: Some(rmt_service_sdk::domain::STEP_INPUT_LIMIT),
            preview: Some(|_, name| {
                matches!(name, "read_clipboard" | "list_controls" | "find_control")
                    .then_some("test")
            }),
            report: Some(|_, _, value| json!({"receipt":value})),
            ..Default::default()
        }
    }

    fn tool(run: impl Fn(&AtomicBool) -> Result<Value, String> + Send + Sync + 'static) -> Entry {
        Entry {
            spec: json!({"name":"demo","server":"test","rawName":"demo","group":"external"}),
            invoke: Arc::new(move |_, dispatch| run(dispatch.cancelled).map_err(Into::into)),
            remember: None,
        }
    }

    fn wait_for_stop(stop: &AtomicBool) {
        let start = Instant::now();
        while !stop.load(Ordering::Acquire) {
            assert!(start.elapsed() < Duration::from_secs(2));
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn http_tool() -> Entry {
        let mut entry = tool(|_| Ok(json!({"status":200,"bytes":0})));
        entry.spec = json!({"group":"http","name":"http_request","approval":true,
            "grantId":"http:request:1","parameters":{"required":["url"]}});
        entry.remember = Some(Arc::new(|| Ok(())));
        entry
    }

    #[test]
    fn permanent_consent_bridges_only_the_saved_snapshot_and_still_checks_dispatch() {
        let approval = Approval::default();
        let grants = Grants::default();
        let cancelled = AtomicBool::default();
        let mut entry = http_tool();
        let mut session = ToolSession::new(&approval, &cancelled, &grants, sample());
        let prompts = Cell::new(0);
        let report = |event: Value| {
            if let Some(ticket) = event["ticket"].as_str() {
                prompts.set(prompts.get() + 1);
                approval.decide(ticket, "always").unwrap();
            }
            true
        };
        let call = |session: &mut ToolSession<'_>, entry: &Entry, url: &str| {
            session
                .execute(
                    entry,
                    &json!({"url":url}).to_string(),
                    Step::new(1, 1, "http_request", &report),
                )
                .unwrap()
        };
        let url = "https://one.test/a";
        entry.remember = Some(Arc::new(|| Err("保存失败".into())));
        assert_eq!(call(&mut session, &entry, url)["code"], "permission_error");
        entry = http_tool();
        for target in [url, url, "https://two.test/b"] {
            assert_eq!(call(&mut session, &entry, target)["ok"], true);
        }
        assert_eq!(prompts.get(), 2);
        let mut revoked = entry.clone();
        revoked.invoke = Arc::new(|_, _| Err(CallError::Changed));
        assert_eq!(
            call(&mut session, &revoked, url)["code"],
            "permission_error"
        );
        assert_eq!(prompts.get(), 2);
        let mut fresh = ToolSession::new(&approval, &cancelled, &grants, sample());
        assert_eq!(call(&mut fresh, &entry, url)["ok"], true);
        entry.spec["grantId"] = json!("http:request:2");
        assert_eq!(call(&mut session, &entry, url)["ok"], true);
        assert_eq!(prompts.get(), 4);
    }

    #[test]
    fn temporary_consent_matches_only_the_http_method_and_origin() {
        let approval = Approval::default();
        let grants = Grants::default();
        let cancelled = AtomicBool::default();
        let entry = http_tool();
        let prompts = Cell::new(0);
        let report = |event: Value| {
            if let Some(ticket) = event["ticket"].as_str() {
                prompts.set(prompts.get() + 1);
                approval.decide(ticket, "session").unwrap();
            }
            true
        };
        for (method, url, count) in [
            ("GET", "https://one.test/a", 1),
            ("GET", "https://one.test/b", 1),
            ("POST", "https://one.test/b", 2),
            ("GET", "https://two.test/b", 3),
        ] {
            let mut session = ToolSession::new(&approval, &cancelled, &grants, sample());
            let args = json!({"url":url,"method":method}).to_string();
            let reply = session
                .execute(&entry, &args, Step::new(1, 1, "http_request", &report))
                .unwrap();
            assert_eq!(reply["ok"], true);
            assert_eq!(prompts.get(), count);
        }
    }

    #[test]
    fn temporary_consent_never_treats_a_default_or_empty_resource_as_a_wildcard() {
        let grants = Grants::default();
        let mut entry = tool(|_| unreachable!());
        let key = |entry: &Entry, input: &str, args: Value| {
            Permission::for_action(entry, input, args.as_object().unwrap())
        };
        entry.spec = json!({"group":"files","name":"read_file","confirm":"session"});
        grants.allow(key(&entry, "", json!({}))).unwrap();
        assert!(!grants.permits(&key(&entry, "other.txt", json!({}))));

        entry.spec = json!({"group":"ocr","name":"find_text"});
        grants.allow(key(&entry, "window", json!({}))).unwrap();
        assert!(!grants.permits(&key(&entry, "desktop", json!({"desktop":true}))));

        entry.spec = json!({"group":"desktop","name":"export_screenshot"});
        let file = json!({"destination":"file","output_path":"a.png"});
        grants.allow(key(&entry, "window", file.clone())).unwrap();
        assert!(!grants.permits(&key(&entry, "other", file)));
        for other in [
            json!({"destination":"clipboard"}),
            json!({"destination":"file","output_path":"b.png"}),
        ] {
            assert!(!grants.permits(&key(&entry, "window", other)));
        }
    }

    #[test]
    fn oversized_chat_subject_is_rejected_before_consent_or_execution() {
        let approval = Approval::default();
        let grants = Grants::default();
        let cancelled = AtomicBool::new(false);
        let mut session = ToolSession::new(&approval, &cancelled, &grants, sample());
        let mut entry = tool(|_| unreachable!());
        entry.spec = json!({"name":"write_file","group":"files","approval":true,
            "parameters":{"properties":{"path":{},"content":{}}}});
        let args = json!({"path":"路".repeat(6000),"content":"abc"}).to_string();
        let report = |event: Value| {
            assert_eq!(event["step"]["state"], "error");
            assert_eq!(event["step"]["input"], "");
            assert!(event.get("ticket").is_none());
            true
        };
        let result = session
            .execute(&entry, &args, Step::new(1, 1, "write_file", &report))
            .unwrap();
        assert_eq!(result["code"], "invalid_arguments");
        assert!(result["error"].as_str().unwrap().contains("过长"));
    }

    #[test]
    fn session_preview_and_plugin_hints_do_not_enter_chat_results() {
        let approval = Approval::default();
        let grants = Grants::default();
        let cancelled = AtomicBool::new(false);
        let mut session = ToolSession::new(&approval, &cancelled, &grants, sample());
        let mut entry = tool(|_| unreachable!());
        entry.spec["sessionPreview"] = json!("local-preview-id");
        entry.invoke = Arc::new(|_, _| {
            Err(CallError::Reported {
                hint: Some("插件提示 · 页面加载失败。".into()),
                message: "工具执行失败。".into(),
                timeout: true,
                effect: None,
            })
        });
        let states = std::cell::RefCell::new(Vec::new());
        let report = |event: Value| {
            let step = &event["step"];
            assert!(!step.to_string().contains("local-preview-id"));
            if step["state"] == "running" {
                assert_eq!(event["sessionPreview"], "local-preview-id");
            } else {
                assert!(event.get("sessionPreview").is_none());
                assert!(
                    step["output"]
                        .as_str()
                        .unwrap()
                        .ends_with("插件提示 · 页面加载失败。")
                );
            }
            states.borrow_mut().push(step["state"].clone());
            true
        };
        let result = session
            .execute(&entry, "{}", Step::new(1, 1, "demo", &report))
            .unwrap();
        assert_eq!(*states.borrow(), ["running", "error"]);
        assert_eq!(result["code"], "timeout");
        assert!(!result.to_string().contains("页面加载失败"));
        assert!(!result.to_string().contains("local-preview-id"));
    }

    #[test]
    fn local_preview_keeps_control_and_clipboard_text_out_of_chat_results_and_history() {
        let approval = Approval::default();
        let grants = Grants::default();
        let cancelled = AtomicBool::new(false);
        let mut session = ToolSession::new(&approval, &cancelled, &grants, sample());
        grants
            .windows
            .lock()
            .unwrap()
            .insert("id".into(), "测试窗口".into());
        for (group, name, args, result) in [
            (
                "desktop",
                "read_clipboard",
                json!({}),
                json!({"text":"私人信息"}),
            ),
            (
                "uia",
                "list_controls",
                json!({"window_id":"id"}),
                json!({"controls":[{"name":"私人信息"}],"truncated":true}),
            ),
            (
                "uia",
                "find_control",
                json!({"window_id":"id","automation_id":"save"}),
                json!({"found":true,"name":"私人信息"}),
            ),
        ] {
            let data = result.clone();
            let mut entry = tool(move |_| Ok(data.clone()));
            entry.spec = json!({"name":name,"group":group,"approval":true,"confirm":"once"});
            let report = |event: Value| {
                assert!(!event["step"].to_string().contains("私人信息"));
                if let Some(ticket) = event["ticket"].as_str() {
                    approval.decide(ticket, "local").unwrap();
                }
                if event["step"]["state"] == "success" {
                    assert_eq!(event["receipt"], result);
                    assert!(event["step"]["output"].as_str().unwrap().contains("仅本机"));
                }
                true
            };
            let reply = session
                .execute(&entry, &args.to_string(), Step::new(1, 1, name, &report))
                .unwrap();
            assert_eq!(reply["result"], json!({"local_preview_only":true}));
        }
    }

    #[test]
    fn uia_writes_require_a_known_window_and_selector_and_only_preview_the_value_for_consent() {
        let approval = Approval::default();
        let grants = Grants::default();
        let cancelled = AtomicBool::new(false);
        let mut session = ToolSession::new(&approval, &cancelled, &grants, sample());
        let name = "set_control_value";
        let mut entry = tool(|_| Ok(json!({"updated":true})));
        entry.spec = json!({"name":name,"group":"uia","approval":true,"confirm":"once"});
        let args = json!({"window_id":"id","name":"收件人","parent_id":"form","value":"私人信息"});
        assert!(tools::prepare(&entry, &args.to_string(), &HashMap::new()).is_err());
        grants
            .windows
            .lock()
            .unwrap()
            .insert("id".into(), "测试窗口".into());
        let report = |event: Value| {
            assert!(!event["step"].to_string().contains("私人信息"));
            if let Some(ticket) = event["ticket"].as_str() {
                assert_eq!(event["step"]["input"], "「测试窗口」 · id");
                let preview = event["preview"].as_str().unwrap();
                for field in ["收件人", "form", "私人信息"] {
                    assert!(preview.contains(field));
                }
                assert!(approval.decide(ticket, "local").is_err());
                approval.decide(ticket, "once").unwrap();
            }
            true
        };
        for invalid in [
            json!({"window_id":"id","value":"x"}),
            json!({"window_id":"id","name":"收件人","value":1}),
        ] {
            let reply = session
                .execute(&entry, &invalid.to_string(), Step::new(1, 1, name, &report))
                .unwrap();
            assert_eq!(reply["code"], "invalid_arguments");
        }
        let reply = session
            .execute(&entry, &args.to_string(), Step::new(2, 1, name, &report))
            .unwrap();
        assert_eq!(reply["result"]["updated"], true);
    }

    #[test]
    fn implicit_foreground_ids_expire_after_each_action_and_keep_the_listing() {
        let grants = Grants::default();
        grants
            .windows
            .lock()
            .unwrap()
            .insert("listed".into(), "显式窗口".into());
        for index in 0..1024 {
            let id = format!("window-{index}");
            let window = grants
                .bind_foreground(id.clone(), "前台窗口".into())
                .unwrap();
            assert_eq!(window.id(), id);
            let windows = grants.windows.lock().unwrap();
            assert_eq!(windows.len(), 2);
            assert_eq!(windows[window.id()], "前台窗口");
        }
        let windows = grants.windows.lock().unwrap();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows["listed"], "显式窗口");
    }

    #[test]
    fn timeout_waits_for_cleanup_and_only_stops_one_invocation() {
        let (approval, grants, cancelled) = (
            Approval::default(),
            Grants::default(),
            AtomicBool::new(false),
        );
        let mut session = ToolSession::new(&approval, &cancelled, &grants, Options::default());
        let cleaned_up = Arc::new(AtomicBool::new(false));
        let done = cleaned_up.clone();
        let slow = tool(move |stop| {
            wait_for_stop(stop);
            thread::sleep(Duration::from_millis(10));
            done.store(true, Ordering::Release);
            Ok(json!("late result"))
        });
        let report = |event: Value| {
            if event["step"]["state"] == "error" {
                assert!(cleaned_up.load(Ordering::Acquire));
            }
            true
        };
        let reply = session
            .execute_checked(
                &slow,
                "{}",
                Step::new(1, 1, "demo", &report),
                10,
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(reply.into_reply()["code"], "timeout");
        assert!(cleaned_up.load(Ordering::Acquire));
        let next = tool(|stop| {
            assert!(!stop.load(Ordering::Acquire));
            Ok(json!(42))
        });
        let reply = session
            .execute(&next, "{}", Step::new(2, 1, "demo", &report))
            .unwrap();
        assert_eq!(reply["result"], 42);
    }

    #[test]
    fn late_revocation_is_never_reclassified_as_a_timeout() {
        let (approval, grants, cancelled) = (
            Approval::default(),
            Grants::default(),
            AtomicBool::new(false),
        );
        let mut session = ToolSession::new(&approval, &cancelled, &grants, Options::default());
        let mut entry = tool(|_| unreachable!());
        entry.invoke = Arc::new(|_, dispatch| {
            wait_for_stop(dispatch.cancelled);
            Err(CallError::Changed)
        });
        let reply = session
            .execute_checked(&entry, "{}", Step::new(1, 1, "demo", &|_| true), 10, |_| {
                Ok(())
            })
            .unwrap();
        assert_eq!(reply.into_reply()["code"], "permission_error");
    }

    #[test]
    fn cancelling_the_macro_interrupts_a_timed_call() {
        let (approval, grants, cancelled) = (
            Approval::default(),
            Grants::default(),
            Arc::new(AtomicBool::new(false)),
        );
        let mut session = ToolSession::new(&approval, &cancelled, &grants, Options::default());
        let abort = cancelled.clone();
        let entry = tool(move |stop| {
            abort.store(true, Ordering::Release);
            wait_for_stop(stop);
            Err(CANCELLED.into())
        });
        let reply = session.execute_checked(
            &entry,
            "{}",
            Step::new(1, 1, "demo", &|_| true),
            60_000,
            |_| Ok(()),
        );
        assert_eq!(reply.unwrap_err(), CANCELLED);
    }

    #[test]
    fn timeout_excludes_approval_and_preserves_denial() {
        let (approval, grants, cancelled) = (
            Approval::default(),
            Grants::default(),
            AtomicBool::new(false),
        );
        let mut session = ToolSession::new(&approval, &cancelled, &grants, Options::default());
        let mut entry = tool(|_| Ok(json!(42)));
        entry.spec["approval"] = json!(true);
        for (decision, expected) in [("once", "success"), ("deny", "denied")] {
            let report = |event: Value| {
                if let Some(ticket) = event["ticket"].as_str() {
                    thread::sleep(Duration::from_millis(60));
                    approval.decide(ticket, decision).unwrap();
                }
                true
            };
            let reply = session
                .execute_checked(&entry, "{}", Step::new(1, 1, "demo", &report), 40, |_| {
                    Ok(())
                })
                .unwrap();
            let reply = reply.into_reply();
            assert_eq!(reply["code"].as_str().unwrap_or("success"), expected);
            assert_eq!(reply["ok"], decision == "once");
        }
    }

    #[test]
    fn approval_is_single_use_and_cannot_be_replayed_across_jobs() {
        let first = Approval::default();
        let second = Approval::default();
        let choice = first
            .ask(
                &AtomicBool::new(false),
                Prompt::Tool {
                    session: false,
                    save: false,
                    group: false,
                    preview: false,
                },
                |ticket| {
                    assert!(first.decide(&ticket, "session").is_err());
                    assert!(first.decide(&ticket, "session-plugin").is_err());
                    assert!(first.decide(&ticket, "always").is_err());
                    assert!(first.decide(&ticket, "local").is_err());
                    assert!(second.decide(&ticket, "once").is_err());
                    assert!(first.decide("forged", "once").is_err());
                    assert!(first.decide(&ticket, "invalid").is_err());
                    first.decide(&ticket, "deny")?;
                    assert!(first.decide(&ticket, "session").is_err());
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(choice, Some(Decision::Deny));
    }

    #[test]
    fn answering_a_question_cannot_grant_a_permission_and_vice_versa() {
        let approval = Approval::default();
        let cancelled = AtomicBool::new(false);
        let answer = approval
            .ask(&cancelled, Prompt::Question(2), |ticket| {
                for invalid in [
                    "once",
                    "session",
                    "session-plugin",
                    "always",
                    "local",
                    "choice-2",
                    "choice--1",
                    "choice-",
                ] {
                    assert!(approval.decide(&ticket, invalid).is_err());
                }
                approval.decide(&ticket, "choice-1")
            })
            .unwrap();
        assert_eq!(answer, Some(Decision::Choice(1)));
        for prompt in [
            Prompt::Tool {
                session: true,
                save: true,
                group: false,
                preview: true,
            },
            Prompt::Tool {
                session: true,
                save: true,
                group: true,
                preview: false,
            },
        ] {
            let decision = approval
                .ask(&cancelled, prompt, |ticket| {
                    assert!(approval.decide(&ticket, "choice-0").is_err());
                    approval.decide(&ticket, "deny")
                })
                .unwrap();
            assert_eq!(decision, Some(Decision::Deny));
        }
    }
}
