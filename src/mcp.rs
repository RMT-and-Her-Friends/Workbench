//! Workbench MCP client. Only the host decides what a selected tool may do.
mod access;
mod append;
mod consent;
pub(crate) use access::ActionGrant;
use access::LiveSource;
pub(crate) use consent::ConsentScope;
#[cfg(test)]
mod instance_tests;
mod instances;
mod logging;
mod names;
mod operations;
mod preview;
pub(crate) mod tasks;
pub(crate) mod views;
use crate::domain::{
    Arguments, CHANGED, CallError, Dispatch, Effect, Entry, valid_tool_id as valid_id,
    window_session,
};
use crate::journal;
use crate::permissions::{self, Book, Target};
use crate::plugins::{
    self, Activation, Catalog, Instance, Launch, Publication, service::Provider as ServiceProvider,
};
use crate::tool_grants::{Delegator, Domain, Source, Sources, ToolGrant, ToolSet};
pub(crate) use instances::Monitor;
use instances::{Binding, CallTracker, Endpoint, InstanceData, ManagedChild, Processes};
use logging::{SessionLog, label};
use rmcp::{
    ClientHandler, RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, PaginatedRequestParams, Tool},
    service::{NotificationContext, RunningService},
    transport::TokioChildProcess,
};
use rmt_tool_contract::catalog::Audience;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::{
    process::Command,
    runtime::Runtime,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::timeout,
};

const STARTUP: Duration = Duration::from_secs(6);
const SHUTDOWN: Duration = Duration::from_secs(10);
const CALL_LIMIT: Duration = Duration::from_secs(35);
const DISCONNECTED: &str = "工具服务断开，操作可能已经执行，未自动重试。";
const EXTERNAL_FAILURE: &str = "外部服务报告工具执行失败。";

// A transport request carries the check, but only the host can bind it to
// an approved input provider and revalidate the target immediately before use.
trait DispatchCheck {
    fn prepare_click(
        &self,
        provider: Option<(&str, &str)>,
        name: &str,
        args: &mut Arguments,
        check: impl FnOnce() -> Result<(), CallError>,
    ) -> Result<(), CallError>;
}

impl DispatchCheck for Dispatch<'_> {
    fn prepare_click(
        &self,
        provider: Option<(&str, &str)>,
        name: &str,
        args: &mut Arguments,
        check: impl FnOnce() -> Result<(), CallError>,
    ) -> Result<(), CallError> {
        let Some(verify) = self.before_click else {
            return Ok(());
        };
        let (server, version) = provider.ok_or(CallError::Changed)?;
        let rule = plugins::bundled_tool(server, name)
            .and_then(|tool| tool.recheck.as_ref())
            .ok_or(CallError::Changed)?;
        if args.get(&rule.field).and_then(Value::as_str) != Some(rule.equals.as_str()) {
            return Err(CallError::Changed);
        }
        if let Some(minimum) = &rule.minimum_version {
            let min = semver::Version::parse(minimum).map_err(|_| CallError::Changed)?;
            if !semver::Version::parse(version).is_ok_and(|v| v >= min) {
                return Err(format!(
                    "请将工具服务 {server} 更新至 {minimum} 或更高版本，再使用目标复核。"
                )
                .into());
            }
        }
        if let plugins::TargetBinding::Verify(field) = &rule.target
            && !args.get(field).is_some_and(Value::is_string)
        {
            return Err(CallError::Changed);
        }
        // The input slot and foreground lock are held. Only the original
        // read-only locator can run here. It never takes either lock and
        // never asks for approval. Its synchronous entry re-enters our
        // multithreaded runtime, so leave the async context for that call.
        let stamp = tokio::task::block_in_place(|| verify(self.cancelled))?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(CallError::Cancelled);
        }
        check()?;
        match &rule.target {
            plugins::TargetBinding::Verify(field) => {
                if args.get(field).and_then(Value::as_str) != Some(&stamp) {
                    return Err(CallError::Changed);
                }
            }
            plugins::TargetBinding::Inject(field) => {
                args.insert(field.clone(), Value::String(stamp));
            }
        }
        Ok(())
    }
}

#[test]
fn window_dispatch_requires_the_original_foreground_binding_and_live_permission() {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let dispatch = Dispatch {
        cancelled: &stop,
        operation: None,
        before_click: Some(&|_| Ok("bound".to_owned())),
        selector: None,
    };
    let original = json!({"window_id":"bound","mode":"foreground","x":4,"y":8});
    let mut args = original.as_object().unwrap().clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let verify = |args: &mut Arguments, policy| {
            dispatch.prepare_click(Some(("input", "0.2.0")), "click_window", args, || policy)
        };
        verify(&mut args, Ok(())).unwrap();
        assert_eq!(json!(args), original);
        assert_eq!(
            verify(&mut args, Err(CallError::Changed)),
            Err(CallError::Changed)
        );
        args.insert("window_id".into(), json!("other"));
        assert_eq!(verify(&mut args, Ok(())), Err(CallError::Changed));
        args.insert("window_id".into(), json!("bound"));
        args.insert("mode".into(), json!("background"));
        assert_eq!(verify(&mut args, Ok(())), Err(CallError::Changed));
    });
}

fn external_name(id: &str, raw: &str) -> String {
    let name = format!("{id}__{raw}");
    if valid_id(&name) && !id.contains("__") && !raw.contains("__") && id != "skill" {
        return name;
    }
    // Preserve the raw name on tools/call. Adapt only the model's identifier.
    let hash = plugins::digest(&serde_json::to_vec(&(id, raw)).unwrap());
    let readable: String = raw
        .chars()
        .take(32)
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("mcp_{}__{readable}", &hash[..24])
}

struct Observer {
    changes: AtomicU64,
    wake: Option<mpsc::SyncSender<()>>,
}
impl ClientHandler for Observer {
    async fn on_tool_list_changed(&self, _: NotificationContext<RoleClient>) {
        self.changes.fetch_add(1, Ordering::Release);
        if let Some(wake) = &self.wake {
            let _ = wake.try_send(());
        }
    }
}
struct Connection {
    service: RunningService<RoleClient, Observer>,
    tracker: CallTracker,
    log: Arc<SessionLog>,
    pid: u32,
    generation: u64,
    version: String,
}
impl Connection {
    fn closed(&self) -> bool {
        self.service.is_closed() || self.service.is_transport_closed()
    }
    fn revision(&self) -> u64 {
        self.service.service().changes.load(Ordering::Acquire)
    }
}
#[derive(Default, Clone)]
struct State {
    connection: Option<Arc<Connection>>,
    preview_definition: Option<(String, LiveSource, u64)>,
    revision: u64,
    version: Option<String>,
    tools: Vec<Value>,
    error: String,
}
struct Server {
    id: String,
    contributions: Map<String, Value>,
    error_hints: Arc<BTreeMap<String, String>>,
    plugin: String,
    stamp: String,
    instance: String,
    external: bool,
    launch: Launch,
    task_events: Option<tasks::Sink>,
    wake: mpsc::SyncSender<()>,
    runtime: PathBuf,
    catalog: Arc<Endpoint>,
    private: Mutex<BTreeMap<instances::PrivateId, Arc<Endpoint>>>,
    owners: Arc<Semaphore>,
    process_slot: Option<Arc<Semaphore>>,
    closing: watch::Sender<bool>,
    processes: Processes,
}
impl Server {
    fn service_view(&self, state: &State) -> Value {
        let policy = self.launch.policy;
        let online = if policy.instance == Instance::Isolated {
            state.version.is_some()
        } else {
            state.connection.as_ref().is_some_and(|s| !s.closed())
        };
        let name = if self.external {
            self.id.clone()
        } else {
            format!("rmt-{}", self.id)
        };
        json!({"id":self.id,"name":name,"external":self.external,
            "version":state.version,"count":state.tools.len(),
            "instance":policy.instance,"concurrency":policy.concurrency,
            "online":online,"error":state.error})
    }

    fn log(&self, trace: &str, level: &str, message: &str, mut detail: Value) {
        detail["plugin"] = json!(self.plugin);
        detail["server"] = json!(label(&self.id, 160));
        journal::record("mcp", level, trace, message, detail);
    }
    fn state(&self) -> State {
        self.catalog.state.lock().unwrap().clone()
    }
    fn pending_change(&self) -> Option<Refresh> {
        // Wakes are coalesced across services and catalog-only publications.
        // The unacknowledged revision belongs to this exact connection.
        let state = self.catalog.state.lock().unwrap();
        let connection = state.connection.as_ref()?;
        (!connection.closed() && connection.revision() != state.revision)
            .then_some(Refresh::Observer(connection.generation))
    }
    fn has_tool(&self, expected: &Value, connection: Option<u64>) -> bool {
        let state = self.catalog.state.lock().unwrap();
        // A monitoring request queued before a reconnect must not send its
        // previous cursor to the new session. Isolated instances fail on loss.
        connection.is_none_or(|id| {
            state
                .connection
                .as_ref()
                .is_some_and(|c| c.generation == id)
        }) && state.tools.contains(expected)
    }
    fn retire(&self) {
        self.processes.retire();
        self.owners.close();
        self.log(
            &crate::trace::current(),
            "debug",
            "MCP 服务已停用",
            json!({}),
        );
    }
    async fn connect(
        &self,
        slot: Option<OwnedSemaphorePermit>,
    ) -> Result<Arc<Connection>, CallError> {
        let process = self.processes.start(self.closing.subscribe(), slot)?;
        let launch = &self.launch;
        plugins::stdio::verify(launch)?;
        let mut cmd = Command::new(&launch.command);
        cmd.args(&launch.args).kill_on_drop(true).env_clear();
        cmd.current_dir(launch.cwd.as_ref().ok_or("缺少插件工作目录。")?);
        for key in [
            "PATH",
            "PATHEXT",
            "SystemRoot",
            "ComSpec",
            "WINDIR",
            "TEMP",
            "TMP",
            "TMPDIR",
            "APPDATA",
            "LOCALAPPDATA",
            "PROGRAMDATA",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "USERPROFILE",
            "HOME",
            "HOMEDRIVE",
            "HOMEPATH",
            "LANG",
            "LC_ALL",
            "SystemDrive",
            "USERNAME",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
            "OS",
            "COMMONPROGRAMFILES",
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd.envs(&launch.env);
        #[cfg(windows)]
        if let Some(path) = plugins::stdio::runtime_path(launch)? {
            cmd.env("PATH", path);
        }
        cmd.env("RMT_WORKBENCH_HOST", plugins::host_info().to_string());
        let data = InstanceData::create(&self.runtime)?;
        cmd.env("PLUGIN_INSTANCE_ID", &data.id)
            .env("PLUGIN_INSTANCE_DATA", &data.dir);
        if !self.external && plugins::provider(&self.id).is_some_and(|p| p.window_session) {
            // Share opaque window IDs across our preinstalled packages only.
            // No handles, window titles or pixel buffers travel via the environment.
            cmd.env("RMT_HOST_PID", std::process::id().to_string());
            cmd.env("RMT_WINDOW_SESSION", window_session()?);
        }
        #[cfg(windows)]
        let cmd = {
            // rmcp adds a JobObject wrapper so the whole process tree exits.
            // It replaces raw Command flags with CREATE_SUSPENDED, so supply
            // DETACHED_PROCESS through the wrapper's merge-aware API. Stdio
            // is carried by explicit pipes and needs no Windows console.
            use rmcp::transport::child_process::process_wrap::tokio::{
                CommandWrap, CreationFlags, KillOnDrop,
            };
            let mut wrapped = CommandWrap::from(cmd);
            use windows::Win32::System::Threading::DETACHED_PROCESS;
            // The Windows job checks for this wrapper, not Tokio's raw
            // kill_on_drop flag. Closing the host handle on a crash must
            // also stop in-flight tools. Self-managed services have no job.
            wrapped
                .wrap(CreationFlags(DETACHED_PROCESS.0))
                .wrap(KillOnDrop);
            wrapped
        };
        // Keep kill_on_drop on every server. Only a built-in policy can give
        // its children a separate lifetime (e.g. to release keys on pipe EOF).
        let manages_jobs =
            cfg!(windows) && plugins::manages_children(self.external, &self.plugin, &self.id);
        let (transport, _) = TokioChildProcess::builder(cmd)
            .process_tree_cleanup(!manages_jobs)
            .stderr(Stdio::null())
            .max_line_length(8 * 1024 * 1024)
            .spawn()
            .map_err(|_| "启动失败，请检查程序路径。")?;
        let pid = transport.id();
        let log = Arc::new(SessionLog::new(
            &self.plugin,
            &self.id,
            pid.unwrap_or_default(),
        ));
        let (tracker, pending) = CallTracker::pair();
        let (pipe, controls) = self
            .task_events
            .as_ref()
            .map(|output| tasks::Pipe::new(output.clone(), self.plugin.clone(), data.id.clone()))
            .unzip();
        let child = ManagedChild::new(transport, data, process, log.clone(), pending, pipe);
        let pid = pid.ok_or("无法确定服务进程。")?;
        let service = Observer {
            changes: AtomicU64::new(0),
            wake: (launch.policy.instance != Instance::Isolated).then(|| self.wake.clone()),
        }
        .serve(child)
        .await
        .map_err(|_| "MCP 初始化失败。")?;
        let peer = service.peer_info().ok_or("缺少服务器信息。")?;
        if peer.capabilities.tools.is_none() {
            return Err("服务没有声明工具能力。".into());
        }
        let implementation = peer.server_info.as_ref();
        if !self.external && implementation.is_none_or(|s| s.name != format!("rmt-{}", self.id)) {
            return Err("预装工具包标识不匹配。".into());
        }
        if let Some(rx) = controls {
            tasks::Pipe::forward(rx, service.peer().clone());
        }
        let version = implementation
            .map(|i| i.version.chars().take(64).collect())
            .unwrap_or_default();
        // A restarted service can be assigned its predecessor's process ID.
        static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);
        Ok(Arc::new(Connection {
            service,
            tracker,
            log,
            pid,
            generation: NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed),
            version,
        }))
    }
    fn binding(&self, tool: Tool) -> Result<Value, String> {
        let raw = tool.name.as_ref();
        let name = if self.external {
            external_name(&self.id, raw)
        } else {
            raw.to_owned()
        };
        if !valid_id(&name)
            || raw.is_empty()
            || tool.input_schema.get("type").and_then(Value::as_str) != Some("object")
        {
            return Err("工具名称或输入结构无法用于工具调用。".into());
        }
        // Preserve a positive declaration separately from the host's default policy.
        let hints = tool.annotations.as_ref();
        let read_only = hints
            .is_some_and(|a| a.read_only_hint == Some(true) && a.destructive_hint != Some(true));
        let local_only = hints.is_some_and(|a| a.open_world_hint == Some(false));
        let (group, confirm) =
            plugins::classify(&self.id, raw, self.external, read_only, local_only);
        let description = tool.description.as_deref().unwrap_or(raw);
        let title = tool.title.as_deref().unwrap_or(raw);
        let policy_key = plugins::digest(&serde_json::to_vec(&(&self.id, raw)).unwrap());
        let mut spec = json!({"name":name,"rawName":raw,"server":self.id,"group":group,
            "plugin":self.plugin,"policyKey":policy_key,"readOnly":read_only,"localOnly":local_only,
            "title":title,"description":description,"parameters":tool.input_schema.as_ref(),
            "outputSchema":tool.output_schema.as_deref(),"confirm":confirm,
            "approval":matches!(confirm,"once"|"session")});
        if let Some(contribution) = self.contributions.get(raw) {
            spec["metadata"] = contribution["metadata"].clone();
            spec["audiences"] = contribution["audiences"].clone();
            if let Some(outputs) = contribution.get("delegatedOutputs") {
                spec["delegatedOutputs"] = outputs.clone();
            }
        }
        spec["annotations"] = json!(hints);
        if !read_only
            && self.external
            && tool
                .meta
                .as_ref()
                .and_then(|meta| meta.0.get(append::META))
                .and_then(Value::as_str)
                == Some(append::FORMAT)
        {
            spec["append"] = json!(append::FORMAT);
        }
        // Bind the complete declaration, before any live policy decoration.
        spec["definition"] = json!(plugins::digest(&serde_json::to_vec(&spec).unwrap()));
        // Host policy is presentation metadata, outside both plugin fingerprints.
        if self.external {
            spec["ordinaryView"] =
                json!(local_only && hints.is_some_and(|h| h.destructive_hint == Some(false)));
            spec["argumentKiB"] = json!(plugins::argument_limit(&name) / 1024);
        }
        Ok(spec)
    }
    async fn list(&self, connection: &Connection) -> Result<Vec<Value>, String> {
        let mut cursor = None;
        let mut names = HashSet::new();
        let mut tools = vec![];
        for _ in 0..32 {
            let args = cursor
                .take()
                .map(|c| PaginatedRequestParams::default().with_cursor(Some(c)));
            let page = connection
                .service
                .list_tools(args)
                .await
                .map_err(|_| "获取工具列表失败。")?;
            for tool in page.tools {
                let spec = self.binding(tool)?;
                if !names.insert(spec["name"].as_str().unwrap().to_owned()) || tools.len() >= 256 {
                    return Err("工具名称冲突或数量过多。".into());
                }
                tools.push(spec);
            }
            cursor = page.next_cursor;
            if cursor.is_none() {
                return Ok(tools);
            }
        }
        Err("工具列表分页过多。".into())
    }
    async fn refresh(
        &self,
        endpoint: &Endpoint,
        reason: Refresh,
        trace: &str,
        publication: Option<&Publication>,
    ) -> Result<State, CallError> {
        let _guard = endpoint.sync.lock().await;
        if self.processes.retired() {
            return Err(CallError::Changed);
        }
        let force = matches!(reason, Refresh::Reload);
        let current = endpoint.state.lock().unwrap().clone();
        let isolated = self.launch.policy.instance == Instance::Isolated;
        let discovery = isolated && std::ptr::eq(endpoint, self.catalog.as_ref());
        // Discovery never pins a second, idle process for isolated services.
        if discovery && !force && current.version.is_some() {
            return Ok(current);
        }
        let live = current.connection.as_ref().filter(|c| !c.closed());
        // A concurrent listing can fail or replace the connection while this
        // notification waits for the endpoint lock. Never reconnect here.
        if let Refresh::Observer(generation) = reason
            && live.is_none_or(|c| c.generation != generation)
        {
            return Ok(current);
        }
        if isolated
            && !discovery
            && live.is_none()
            && (current.connection.is_some() || !current.error.is_empty())
        {
            return Err("独立服务已断开，本次运行的状态已失效。".into());
        }
        if !force && live.is_some_and(|c| c.revision() == current.revision) {
            return Ok(current);
        }
        // A cancelled service may still own the device while shutting down.
        // Wait before spawning on a call or explicit reload.
        let slot = match (&self.process_slot, live) {
            (Some(slot), None) => Some(
                timeout(SHUTDOWN, slot.clone().acquire_owned())
                    .await
                    .map_err(|_| CallError::Timeout("等待旧服务退出超时。".into()))
                    .and_then(|permit| {
                        permit.map_err(|_| CallError::from("无法确认旧服务已退出。"))
                    })
                    .inspect_err(|reason| self.log(trace, "error", reason.message(), json!({})))?,
            ),
            _ => None,
        };
        let result = timeout(STARTUP, async {
            let connection = match live {
                Some(c) => c.clone(),
                None => {
                    let connection = self.connect(slot).await?;
                    self.log(trace, "info", "MCP 服务已连接",
                        json!({"pid":connection.pid,"instance":self.launch.policy.instance,"discovery":discovery}));
                    connection
                }
            };
            // Acknowledge only the changes preceding this listing, and only
            // when publishing it. Cancellation leaves the old revision intact.
            let revision = connection.revision();
            let tools = self.list(&connection).await?;
            self.log(trace, "debug", "已获取 MCP 工具列表",
                json!({"pid":connection.pid,"count":tools.len(),"revision":revision}));
            Ok::<State, CallError>(State {
                revision,
                preview_definition: None,
                version: Some(connection.version.clone()),
                connection: (!discovery).then_some(connection),
                tools,
                error: String::new(),
            })
        })
        .await
        .unwrap_or_else(|_| Err(CallError::Timeout("连接工具包超时。".into())));
        let next = match &result {
            Ok(state) => state.clone(),
            Err(error) => {
                // connect/list expose host-defined errors only, never RPC payloads.
                self.log(
                    trace,
                    "error",
                    "MCP 服务刷新失败",
                    json!({"reason":error.message()}),
                );
                State {
                    error: error.message().to_owned(),
                    ..Default::default()
                }
            }
        };
        // A call can reconnect without any tools/list_changed notification.
        // Only a catalog change is public, never a private isolated listing.
        let publish = matches!(reason, Refresh::Call)
            && std::ptr::eq(endpoint, self.catalog.as_ref())
            && (next.tools != current.tools
                || next.error != current.error
                || next.version != current.version);
        let commit = || {
            *endpoint.state.lock().unwrap() = next;
        };
        if let Some(publication) = publication {
            if !publication.if_current(commit) {
                return Err(CallError::Changed);
            }
        } else {
            commit();
        }
        // A notification during the first listing may have been consumed
        // before the newly connected service became visible to the observer.
        let pending = live.is_none() && !isolated && self.pending_change().is_some();
        if publish || pending {
            let _ = self.wake.try_send(());
        }
        result
    }
    // Outer errors precede dispatch. Once handed to the client, even a
    // timeout or a broken connection can follow a successful write.
    #[allow(clippy::too_many_arguments)]
    async fn invoke(
        &self,
        binding: &Binding,
        expected: &Value,
        mut args: Arguments,
        dispatch: Dispatch<'_>,
        check: impl Fn() -> Result<(LiveSource, u64), CallError>,
        mut policy_updates: watch::Receiver<()>,
        tag: Option<append::Tag>,
    ) -> Result<Result<Value, CallError>, CallError> {
        let cancelled = dispatch.cancelled;
        // Keep the pending acquire pinned across cancellation checks so the
        // semaphore's FIFO order survives polling. Never dispatch stale work.
        let mut poll = tokio::time::interval(Duration::from_millis(25));
        let mut stop = std::pin::pin!(async {
            loop {
                if cancelled.load(Ordering::Acquire) {
                    break CallError::Cancelled;
                }
                if self.processes.retired() {
                    break CallError::Changed;
                }
                // Wake on policy changes even while the plugin is waiting for a
                // person. Ordinary cancellation ticks never lock the catalog.
                tokio::select! {
                    _ = poll.tick() => (),
                    _ = policy_updates.changed() => if let Err(error) = check() {
                        break error;
                    },
                }
            }
        });
        let endpoint = tokio::select! {
            biased;
            error = &mut stop => return Err(error),
            result = timeout(CALL_LIMIT, binding.endpoint(self)) =>
                result.map_err(|_| CallError::Timeout("等待独占服务超时。".into()))??,
        };
        let trace = crate::trace::current();
        let prepare = async {
            let (permit, busy) = timeout(CALL_LIMIT, async {
                let permit = match &endpoint.calls {
                    Some(calls) => Some(
                        calls
                            .clone()
                            .acquire_owned()
                            .await
                            .map_err(|_| CallError::Changed)?,
                    ),
                    None => None,
                };
                // A cancelled call can leave a pending request even without
                // a concurrency limit. Never retire a busy connection.
                Ok::<_, CallError>((permit, endpoint.busy.read().await))
            })
            .await
            .map_err(|_| CallError::Timeout("等待服务并发空位超时。".into()))??;
            check()?;
            let snapshot = self.refresh(&endpoint, Refresh::Call, &trace, None).await?;
            Ok::<_, CallError>((permit, busy, snapshot))
        };
        // Reconnect only before a call. A broken response never causes the
        // corresponding write, command or physical input to be repeated.
        let (permit, _busy, snapshot) = tokio::select! {
            biased;
            error = &mut stop => return Err(error),
            result = prepare => result?,
        };
        if !snapshot.tools.contains(expected) {
            return Err(CallError::Changed);
        }
        let session = snapshot.connection.ok_or("服务不可用。")?;
        if cancelled.load(Ordering::Acquire) {
            return Err(CallError::Cancelled);
        }
        check()?;
        let name = expected["rawName"].as_str().ok_or(CallError::Changed)?;
        #[cfg(windows)]
        let foreground = if !self.external
            && expected["readOnly"] != true
            && plugins::provider(&self.id)
                .and_then(|p| p.foreground.as_ref())
                .is_some_and(|rule| match rule {
                    plugins::Foreground::Present(field) => args.contains_key(field),
                    plugins::Foreground::Unless { field, equals } => {
                        args.get(field)
                            .unwrap_or(&expected["parameters"]["properties"][field]["default"])
                            != equals.as_str()
                    }
                }) {
            // Prevent a concurrent request from changing focus during a sequence.
            static FOREGROUND: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
            let guard = tokio::select! {
                biased;
                error = &mut stop => return Err(error),
                result = timeout(CALL_LIMIT, FOREGROUND.lock()) =>
                    result.map_err(|_| CallError::Timeout("等待前台输入超时。".into()))?,
            };
            if cancelled.load(Ordering::Acquire) {
                return Err(CallError::Cancelled);
            }
            check()?;
            Some(guard)
        } else {
            None
        };
        dispatch.prepare_click(
            (!self.external).then_some((self.id.as_str(), session.version.as_str())),
            name,
            &mut args,
            || check().map(drop),
        )?;
        // A window may have opened during approval, queuing or the second
        // lookup. Never replace the approved ID with another match.
        if let Some(selector) = dispatch.selector {
            if self.external {
                return Err(CallError::Changed);
            }
            #[cfg(windows)]
            {
                let id = args
                    .get("window_id")
                    .and_then(Value::as_str)
                    .ok_or(CallError::Changed)?;
                rmt_window::verify_selection(id, window_session()?, cancelled, selector)?;
                check()?;
            }
            #[cfg(not(windows))]
            {
                let _ = selector;
                return Err("当前平台不支持窗口定位。".into());
            }
        }
        // All clients must respect the same wire limit.
        // Check the final object using the host's qualified name, never a raw
        // plugin name that could inherit a bundled tool's larger allowance.
        crate::tools::check_argument_size(
            expected["name"].as_str().ok_or(CallError::Changed)?,
            &serde_json::to_string(&args).map_err(|_| "工具参数格式不正确。")?,
        )?;
        #[cfg(windows)]
        if foreground.is_some() {
            // The foreground workbench grants only this trusted child the
            // ability to activate the already approved target.
            unsafe {
                let _ =
                    windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(session.pid);
            }
        }
        // A human can take longer than an ordinary tool call. Cancellation,
        // policy changes and the caller's own step timeout still take effect.
        let call_limit = if self.external {
            CALL_LIMIT
        } else {
            plugins::bundled_tool(&self.id, name)
                .and_then(|p| p.timeout_seconds)
                .map(Duration::from_secs)
                .unwrap_or(CALL_LIMIT)
        };
        let mut params = CallToolRequestParams::new(name.to_owned()).with_arguments(args);
        if let Some(tag) = tag {
            params
                .meta
                .get_or_insert_default()
                .insert(append::META.into(), json!(tag));
        }
        let (source, revision) = check()?;
        if binding.preview_id().is_some() {
            // Bind the resource to an actual approved dispatch, not just a
            // successful handshake. A later denial also revokes this view.
            endpoint.state.lock().unwrap().preview_definition = expected["definition"]
                .as_str()
                .map(|d| (d.to_owned(), source, revision));
        }
        let key = session.tracker.begin(&mut params, trace);
        let result = tokio::select! {
            biased;
            error = &mut stop => Err(error),
            result = timeout(call_limit, session.service.call_tool(params)) =>
                result.map_err(|_| CallError::Timeout("工具调用超时，已请求取消。".into()))
                    .and_then(|response| response.map_err(|_| CallError::from(DISCONNECTED))),
        };
        if result.is_err() && self.launch.policy.instance == Instance::Exclusive {
            session
                .log
                .event("warn", "独占工具调用中断，正在关闭服务连接");
            session.service.cancellation_token().cancel();
        }
        session.tracker.finish(key, permit, &session, &endpoint);
        Ok(result.and_then(|reply| {
            decode(
                reply,
                self.external,
                plugins::bundled_tool(&self.id, name).is_some_and(|p| p.png),
                &self.error_hints,
            )
        }))
    }
}

fn decode(
    result: CallToolResult,
    external: bool,
    png: bool,
    hints: &BTreeMap<String, String>,
) -> Result<Value, CallError> {
    if result.is_error == Some(true) {
        // Error classification and display are independent. Neither metadata
        // field can grant, revoke or cancel the user's authorization.
        let meta = |key: &str| result.meta.as_ref()?.0.get(key)?.as_str();
        let timeout = meta("local.rmt/errorCode") == Some("timeout");
        let hint = meta("local.rmt/errorHint")
            .filter(|_| external)
            .and_then(|key| hints.get(key))
            .map(|hint| format!("插件提示 · {hint}"));
        let effect = result
            .meta
            .as_ref()
            .and_then(|meta| meta.0.get("local.rmt/effect"))
            .map(|value| match value.as_str() {
                Some("none") => Effect::None,
                Some("applied") => Effect::Applied,
                _ => Effect::Unknown,
            });
        let message = if external {
            EXTERNAL_FAILURE.to_owned()
        } else {
            result
                .content
                .iter()
                .find_map(|b| b.as_text())
                .map(|t| t.text.chars().take(500).collect())
                .unwrap_or_else(|| "工具执行失败。".into())
        };
        return Err(CallError::Reported {
            message,
            hint,
            timeout,
            effect,
        });
    }
    let mut value=result.structured_content.unwrap_or_else(||json!({
        "text":result.content.iter().filter_map(|b|b.as_text()).map(|t|t.text.as_str()).collect::<Vec<_>>().join("\n")
    }));
    if !external
        && png
        && let Some(image) = result.content.iter().find_map(|b| b.as_image())
    {
        if image.mime_type != "image/png" || image.data.len() > 4 * 1024 * 1024 {
            return Err("图片格式或大小不受支持。".into());
        }
        value["image"] = Value::String(format!("data:image/png;base64,{}", image.data));
    }
    if external && value.to_string().len() > 256 * 1024 {
        return Err("外部工具返回的数据过大。".into());
    }
    Ok(value)
}

#[derive(Clone, Copy)]
enum Refresh {
    Reload,
    Observer(u64),
    Call,
}

struct Inventory {
    catalog: Arc<Publication>,
    rules: Book,
    consents: consent::Ledger,
    servers: Vec<Arc<Server>>,
    revision: u64,
}

// This publication is the authority for provider availability. The policy
// ledger only receives verified identities and explicit tool grants.
pub(crate) fn policy_sources(catalog: &Publication) -> Sources {
    let mut sources = Sources::new();
    for provider in catalog.runtimes() {
        if plugins::service::delegation::enabled(&provider.contract) {
            // A reviewed action is never eligible for a durable source rule.
            continue;
        }
        let Ok(grants) = ToolGrant::parse(&provider.contract["toolSets"]) else {
            continue;
        };
        for grant in grants.into_values() {
            sources.add(
                provider.tool_source(grant.set.domain()),
                provider.tool_endpoint(),
                grant,
            );
        }
    }
    sources
}

enum Selection<'a> {
    Service(
        &'a ServiceProvider,
        &'a ToolGrant,
        Option<(&'a Value, &'a mut Monitor)>,
    ),
    Delegated(LiveSource, &'a ToolGrant, &'a Delegator),
    View(&'a views::Request),
}

// This is held by the loading lock, not by the inventory lock. A disabled
// package may still have transports cleaning up after its last generation.
// Keep the barrier on timeout so neither a retry nor a rollback can bypass it.
#[derive(Default)]
pub(crate) struct Retired {
    pending: BTreeMap<String, Vec<Processes>>,
    #[cfg(test)]
    pub(crate) wait_limit: Option<Duration>,
}

pub(crate) struct Bindings(Vec<Arc<Server>>);
impl Bindings {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn exclude(&mut self, name: &str, retired: &mut Retired) {
        self.0.retain(|s| {
            if s.plugin != name {
                return true;
            }
            retired.retire(s);
            false
        });
    }
}
impl Retired {
    pub(crate) fn holds(&self, name: &str) -> bool {
        self.pending.contains_key(name)
    }
    fn retire(&mut self, server: &Server) {
        server.retire();
        self.pending
            .entry(server.plugin.clone())
            .or_default()
            .push(server.processes.clone());
    }

    fn prune(&mut self) {
        self.pending.retain(|_, groups| {
            groups.retain(|group| !group.finished());
            !groups.is_empty()
        });
    }

    fn wait(&mut self, rt: &Runtime, name: &str) -> Result<(), String> {
        let Some(groups) = self.pending.get(name) else {
            return Ok(());
        };
        let limit = SHUTDOWN;
        #[cfg(test)]
        let limit = self.wait_limit.unwrap_or(limit);
        rt.block_on(async {
            timeout(limit, async {
                for group in groups {
                    group.wait().await?;
                }
                Ok::<_, String>(())
            })
            .await
        })
        .map_err(|_| format!("等待插件「{name}」的旧服务退出超时，已保留原文件，请稍后重试。"))??;
        self.pending.remove(name);
        Ok(())
    }
}

pub struct Registry {
    root: PathBuf,
    operations: operations::Ledger,
    active: Mutex<Inventory>,
    task_events: Option<tasks::Sink>,
    wake: mpsc::SyncSender<()>,
    closing: watch::Sender<bool>,
    policy_updates: watch::Sender<()>,
    preview_slots: Arc<Semaphore>,
    rt: Runtime,
}
impl Registry {
    pub(crate) fn new(
        root: &Path,
        catalog: Arc<Publication>,
        task_events: Option<tasks::Sink>,
    ) -> (Arc<Self>, mpsc::Receiver<()>) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mcp-stdio")
            .build()
            .expect("MCP runtime");
        let (wake, events) = mpsc::sync_channel(1);
        let this = Arc::new(Self {
            root: root.to_owned(),
            operations: operations::Ledger::new(root),
            active: Mutex::new(Inventory {
                rules: Book::open(root),
                consents: consent::Ledger::open(root),
                catalog,
                servers: vec![],
                revision: 0,
            }),
            task_events,
            wake,
            closing: watch::Sender::new(false),
            policy_updates: watch::Sender::new(()),
            preview_slots: Arc::new(Semaphore::new(2)),
            rt,
        });
        (this, events)
    }

    pub(crate) fn closing(&self) -> bool {
        *self.closing.borrow()
    }

    pub(crate) fn prepare(
        &self,
        retired: &mut Retired,
        enabling: Option<&str>,
    ) -> Result<(), String> {
        retired.prune();
        if let Some(name) = enabling {
            retired.wait(&self.rt, name)?;
        }
        if self.closing() {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    pub(crate) fn serving(&self, name: &str) -> bool {
        self.active
            .lock()
            .unwrap()
            .servers
            .iter()
            .any(|s| s.plugin == name)
    }

    pub(crate) fn status(&self, plugin: &plugins::Plugin, id: &str) -> Option<Value> {
        let active = self.active.lock().unwrap();
        let server = active
            .servers
            .iter()
            .find(|s| s.plugin == plugin.name && s.stamp == plugin.stamp && s.id == id)?;
        Some(server.service_view(&server.catalog.state.lock().unwrap()))
    }

    pub fn shutdown(&self) {
        self.closing.send_replace(true);
        for server in self.active.lock().unwrap().servers.drain(..) {
            server.retire();
        }
        // One receiver per transport, including discovery, retired instances
        // and handshakes in progress. Its directory is removed before it drops.
        self.rt.block_on(async {
            if timeout(SHUTDOWN, self.closing.closed()).await.is_err() {
                journal::record(
                    "mcp",
                    "warn",
                    &crate::trace::current(),
                    "等待 MCP 服务退出超时",
                    json!({}),
                );
            }
        });
    }

    // Prepare transports, without publishing plugin metadata or granting
    // permissions. The coordinator owns both the barrier and final commit.
    pub(crate) fn plan(
        &self,
        catalog: &Catalog,
        retired: &mut Retired,
    ) -> Result<Bindings, String> {
        let active = self.active.lock().unwrap();
        if *self.closing.borrow() {
            return Err(CHANGED.into());
        }
        let mut servers = vec![];
        for plugin in catalog.plugins.iter().filter(|p| p.services_ready()) {
            for (server, launch) in &plugin.launches {
                let mut launch = launch.clone();
                let external = !plugin.bundled;
                let id = plugin.server_id(server);
                if !external && let Some(provider) = plugins::provider(server) {
                    for (key, file) in &provider.config_files {
                        launch.env.insert(
                            key.clone(),
                            self.root.join(file).to_string_lossy().into_owned(),
                        );
                    }
                }
                if let Some(live) = active.servers.iter().find(|s| {
                    s.id == id
                        && s.plugin == plugin.name
                        && s.stamp == plugin.stamp
                        && s.external == external
                        && s.launch == launch
                }) {
                    servers.push(live.clone());
                } else {
                    let process_slot = (launch.policy.instance != Instance::Isolated)
                        .then(|| Arc::new(Semaphore::new(1)));
                    servers.push(Arc::new(Server {
                        id,
                        contributions: plugin.contributions_for(server),
                        error_hints: plugin.error_hints.clone(),
                        plugin: plugin.name.clone(),
                        stamp: plugin.stamp.clone(),
                        instance: rmt_workbench::storage::unique(),
                        external,
                        catalog: Arc::new(Endpoint::new(launch.policy)),
                        runtime: self.root.join("runtime"),
                        private: Default::default(),
                        owners: Arc::new(Semaphore::new(1)),
                        process_slot,
                        closing: self.closing.clone(),
                        processes: Processes::default(),
                        launch,
                        wake: self.wake.clone(),
                        task_events: self.task_events.clone(),
                    }));
                }
            }
        }
        for old in &active.servers {
            if !servers.iter().any(|live| Arc::ptr_eq(old, live)) {
                retired.retire(old);
            }
        }
        Ok(Bindings(servers))
    }
    pub(crate) fn retained(&self) -> Bindings {
        Bindings(
            self.active
                .lock()
                .unwrap()
                .servers
                .iter()
                .filter(|s| !s.processes.retired())
                .cloned()
                .collect(),
        )
    }
    pub(crate) fn attach(
        &self,
        catalog: Arc<Publication>,
        bindings: Bindings,
    ) -> Result<impl Drop + '_, String> {
        let mut active = self.active.lock().unwrap();
        if self.closing() {
            return Err(CHANGED.into());
        }
        active.servers = bindings.0;
        active.catalog = catalog;
        Ok(active)
    }
    pub(crate) fn request_discovery(&self) {
        let _ = self.wake.try_send(());
    }
    pub(crate) fn discover(&self, catalog: &Arc<Publication>) -> bool {
        if catalog.tools_ready() || self.closing() {
            return false;
        }
        let servers = {
            let active = self.active.lock().unwrap();
            if !Arc::ptr_eq(catalog, &active.catalog) {
                return false;
            }
            active.servers.clone()
        };
        self.refresh(catalog, servers, |_| Some(Refresh::Reload));
        let active = self.active.lock().unwrap();
        Arc::ptr_eq(catalog, &active.catalog) && !self.closing()
    }

    pub(crate) fn refresh_changed(&self) {
        let (catalog, servers) = {
            let active = self.active.lock().unwrap();
            (active.catalog.clone(), active.servers.clone())
        };
        self.refresh(&catalog, servers, Server::pending_change);
    }

    fn refresh(
        &self,
        catalog: &Arc<Publication>,
        servers: Vec<Arc<Server>>,
        select: impl Fn(&Server) -> Option<Refresh>,
    ) {
        let trace = crate::trace::current();
        self.rt.block_on(async {
            let mut tasks = tokio::task::JoinSet::new();
            for server in servers {
                let Some(reason) = select(&server) else {
                    continue;
                };
                let trace = trace.clone();
                let publication = catalog.clone();
                tasks.spawn(async move {
                    let _ = server
                        .refresh(&server.catalog, reason, &trace, Some(&publication))
                        .await;
                });
            }
            while let Some(result) = tasks.join_next().await {
                if result.is_err() {
                    journal::record("mcp", "error", &trace, "MCP 刷新任务意外中断", json!({}));
                }
            }
        });
    }

    pub(crate) fn approvals(&self) -> Result<Value, String> {
        self.active
            .lock()
            .unwrap()
            .rules
            .approvals()
            .map(Value::Array)
    }

    pub(crate) fn revoke_approval(&self, selected: Value) -> Result<Value, String> {
        let result = self.active.lock().unwrap().rules.revoke(selected)?;
        self.policy_updates.send_replace(());
        Ok(result)
    }

    pub fn set_policy(&self, change: permissions::Change) -> Result<Value, String> {
        let mut active = self.active.lock().unwrap();
        if !change.discarding()
            && !active
                .catalog
                .plugins
                .iter()
                .any(|p| p.enabled && p.name == change.plugin && p.stamp == change.stamp)
        {
            return Err(CHANGED.into());
        }
        let mut detail = json!({"plugin":change.plugin,"mode":change.mode,"source":change.source,
            "scope":if change.tool.is_some() {"tool"} else {"plugin"}});
        if let Some(keep) = &change.keep {
            detail["keep"] = json!(keep);
        }
        let sources = policy_sources(&active.catalog);
        if let Some(key) = change.tool.as_deref()
            && !change.discarding()
        {
            let tool = active
                .tools(None)
                .filter(|(s, _)| s.plugin == change.plugin)
                .flat_map(|(_, state)| state.tools)
                .find(|t| {
                    t["policyKey"] == key
                        && t["definition"].as_str() == change.definition.as_deref()
                })
                .ok_or(CHANGED)?;
            if !change.eligible(&sources, Some(&tool)) {
                return Err(CHANGED.into());
            }
            detail["server"] = json!(label(tool["server"].as_str().unwrap_or_default(), 160));
            detail["tool"] = tool["name"].clone();
        } else if !change.eligible(&sources, None) {
            return Err(CHANGED.into());
        }
        active.rules.set(change)?;
        drop(active);
        self.policy_updates.send_replace(());
        journal::record(
            "plugin",
            "info",
            &crate::trace::current(),
            "已更改插件授权",
            detail,
        );
        Ok(self.snapshot())
    }

    pub fn snapshot(&self) -> Value {
        let mut active = self.active.lock().unwrap();
        // Serialize receipts and background events at the point of capture.
        // Delivery can be reordered by the IPC workers.
        active.revision += 1;
        let sources = policy_sources(&active.catalog);
        let mut tools = vec![];
        let mut warnings = active.catalog.warnings.clone();
        let mut servers = vec![];
        for (server, state) in active.tools(Some(&mut warnings)) {
            let service = server.service_view(&state);
            servers.push(service);
            for mut spec in state.tools {
                active
                    .rules
                    .decorate(&sources, &server.plugin, &server.stamp, &mut spec);
                tools.push(spec);
            }
        }
        let catalog = &active.catalog;
        if let Some(w) = active.rules.warning() {
            warnings.push(w.into());
        }
        json!({"catalogRevision":active.revision, "pluginRevision":catalog.revision,"toolsReady":catalog.tools_ready(),"host":plugins::host_info(),"tools":tools,"servers":servers,"pluginWarnings":warnings,"pluginDir":catalog.dir,
            "policyMigration":active.rules.migration(),
            "policyDomains":sources.catalog(),
            "plugins":catalog.plugins.iter().map(|p|{
                let mut view=p.view();
                if let Some(a)=catalog.activation(&p.name,&p.stamp) {
                    view["activationId"]=json!(a.id());
                }
                if let Value::Object(policy)=active.rules.plugin_policy(&sources,&p.name,&p.stamp){
                    view.as_object_mut().unwrap().extend(policy);
                }
                view
            }).collect::<Vec<_>>()})
    }

    // Consult the same audience and policy used for an actual dispatch.
    // Discovering a server does not guarantee a particular tool is usable.
    pub(crate) fn missing_tool(
        &self,
        revision: u64,
        needs: &[crate::tool_grants::Dependency],
        caller: &ServiceProvider,
    ) -> Option<String> {
        if needs.is_empty() {
            return None;
        }
        let active = self.active.lock().unwrap();
        if active.catalog.revision != revision || !active.catalog.tools_ready() {
            return Some("正在加载服务所需的工具。".into());
        }
        let discovered = active.tools(None).as_slice().to_vec();
        for dep in needs {
            let domain = dep.set.domain();
            let source = LiveSource::service(caller, domain);
            if !source.active(&active.catalog, None) {
                return Some(CHANGED.into());
            }
            let mut blocked = false;
            let found = discovered.iter().any(|(server, state)| {
                server.service_view(state)["online"] == true
                    && state.tools.iter().any(|spec| {
                        if !dep.matches(spec) || !domain.audience().accepts(spec, None) {
                            return false;
                        }
                        if active
                            .rules
                            .access(&source.policy, &server.plugin, &server.stamp, spec)
                            .blocked
                        {
                            blocked = true;
                            return false;
                        }
                        true
                    })
            });
            if !found {
                let reason = if blocked {
                    "权限已禁用"
                } else {
                    "未发现可用工具"
                };
                return Some(format!("服务启动等待 {} · {reason}", dep.label()));
            }
        }
        None
    }
    pub(crate) fn service_entries(
        self: &Arc<Self>,
        caller: &ServiceProvider,
        grant: &ToolGrant,
        monitor: Option<(&Value, &mut Monitor)>,
    ) -> Result<Vec<Entry>, String> {
        if (grant.set == ToolSet::Monitor) != monitor.is_some() {
            return Err("监控参数与授权的工具集不匹配".into());
        }
        Ok(self.collect_entries(Selection::Service(caller, grant, monitor)))
    }

    pub(crate) fn operation_status(
        self: &Arc<Self>,
        caller: &ServiceProvider,
        grant: &ToolGrant,
        id: &str,
    ) -> Result<crate::domain::OperationReceipt, String> {
        // Resolve the current batch from host grants. A caller-provided
        // provider name or a historical batch is never proof of access.
        let source = caller.tool_source(grant.set.domain());
        let owners = self
            .service_entries(caller, grant, None)?
            .iter()
            .filter_map(|entry| {
                Some(operations::owner(
                    &source,
                    entry.spec["sourceStamp"].as_str()?,
                    &entry.spec,
                ))
            })
            .collect();
        self.operations.status(id, &owners).map_err(str::to_owned)
    }

    // This path reads only the original host receipt. It cannot acquire a
    // live tool handle or reconnect a provider that has since been disabled.
    pub(crate) fn operation_evidence(
        &self,
        caller: &ServiceProvider,
        grant: &ToolGrant,
        id: &str,
        binding: &Value,
    ) -> Result<Value, String> {
        if grant.set == ToolSet::Monitor
            || plugins::service::delegation::enabled(&caller.contract)
            || !grant.permits(binding)
        {
            return Err("当前来源无法核对这条工具操作记录。".into());
        }
        let scope = operations::fingerprint(&(caller.tool_endpoint(), grant.set));
        let source = caller.tool_source(grant.set.domain());
        self.operations
            .evidence(id, &source, &scope, binding)
            .map_err(str::to_owned)
    }

    pub(crate) fn delegated_entry(
        self: &Arc<Self>,
        caller: &ServiceProvider,
        grant: &ToolGrant,
        upstream: &Delegator,
    ) -> Result<(Entry, Arc<ActionGrant>), String> {
        if grant.single_interactive().is_none() {
            return Err("委托工具范围无效。".into());
        }
        let mut entries = self.resolve_entries(Selection::Delegated(
            LiveSource::service(caller, Domain::Interactive),
            grant,
            upstream,
        ));
        if entries.len() != 1 {
            return Err("委托工具不可用、已禁止或目标不唯一。".into());
        }
        let (entry, authority) = entries.pop().unwrap();
        Ok((entry, authority.ok_or(CHANGED)?))
    }

    fn collect_entries(self: &Arc<Self>, selection: Selection<'_>) -> Vec<Entry> {
        self.resolve_entries(selection)
            .into_iter()
            .map(|(entry, _)| entry)
            .collect()
    }

    fn resolve_entries(
        self: &Arc<Self>,
        selection: Selection<'_>,
    ) -> Vec<(Entry, Option<Arc<ActionGrant>>)> {
        let (source, grant, mut monitor, view, delegator, history) = match selection {
            Selection::Service(caller, grant, monitor) => (
                LiveSource::service(caller, grant.set.domain()),
                Some(grant),
                monitor,
                None,
                None,
                Some(operations::fingerprint(&(
                    caller.tool_endpoint(),
                    grant.set,
                ))),
            ),
            Selection::Delegated(source, grant, upstream) => {
                (source, Some(grant), None, None, Some(upstream), None)
            }
            Selection::View(request) => (LiveSource::view(), None, None, Some(request), None, None),
        };
        let domain = source.policy.domain;
        // Opaque cursors and view selections belong to a single connection.
        let audience = if monitor.is_some() {
            Audience::Monitor
        } else {
            domain.audience()
        };
        let pin = audience.pin_connection() || delegator.is_some();
        let active = self.active.lock().unwrap();
        let mut entries = vec![];
        if !source.active(&active.catalog, delegator) {
            return entries;
        }
        let manual = view.is_some();
        for (server, state) in active.tools(None) {
            let selected = match view {
                Some(request) => match request.tool_for(&active.catalog, server) {
                    Some(raw) => Some((raw, request.definition.as_str())),
                    None => continue,
                },
                None => None,
            };
            let mut scope = None;
            for mut spec in state.tools {
                if grant.is_some_and(|grant| !grant.permits(&spec)) {
                    continue;
                }
                if selected.is_some_and(|(raw, definition)| {
                    spec["rawName"] != raw || spec["definition"] != definition
                }) {
                    continue;
                }
                if !audience.accepts(&spec, monitor.as_ref().map(|(target, _)| *target)) {
                    continue;
                }
                let access =
                    active
                        .rules
                        .access(&source.policy, &server.plugin, &server.stamp, &spec);
                if access.blocked {
                    continue;
                }
                let binding = spec.clone();
                let monitoring = monitor.is_some();
                let connection = state
                    .connection
                    .as_ref()
                    .filter(|_| pin)
                    .map(|c| c.generation);
                if monitoring {
                    spec["connection"] = json!(connection);
                }
                access.decorate(&mut spec);
                spec["sourceStamp"] = json!(server.stamp);
                let source = source.clone();
                let upstream = delegator.cloned();
                let principal = match &upstream {
                    Some(owner) => operations::fingerprint(&(&source.policy, owner)),
                    None => source.live_id(),
                };
                spec["grantId"] = json!(format!(
                    "{principal}:{monitoring}:{}:{}:{}",
                    server.instance, spec["definition"], access.revision
                ));
                // Only the entry that saved a grant can dispatch on its new
                // revision. Revoke + reapprove cannot revive other queued calls.
                let revision = Arc::new(AtomicU64::new(access.revision));
                let remember = if upstream.is_none()
                    && access.ask
                    && !access.strict
                    && domain == Domain::Interactive
                {
                    let revision = revision.clone();
                    let registry = self.clone();
                    let server = Arc::downgrade(server);
                    let expected = binding.clone();
                    let source = source.clone();
                    let save = move || {
                        let server = server.upgrade().ok_or(CHANGED)?;
                        let mut active = registry.active.lock().unwrap();
                        if !source.active(&active.catalog, None)
                            || !active.current(&server, &expected, None)
                            || active
                                .rules
                                .access(&source.policy, &server.plugin, &server.stamp, &expected)
                                .revision
                                != access.revision
                        {
                            return Err(CHANGED.into());
                        }
                        active.rules.set(permissions::Change {
                            source: Target::Domain(source.policy.clone()),
                            keep: None,
                            plugin: server.plugin.clone(),
                            stamp: server.stamp.clone(),
                            tool: Some(expected["policyKey"].as_str().ok_or(CHANGED)?.to_owned()),
                            mode: "approve".into(),
                            definition: expected["definition"].as_str().map(str::to_owned),
                        })?;
                        revision.store(
                            active
                                .rules
                                .access(&source.policy, &server.plugin, &server.stamp, &expected)
                                .revision,
                            Ordering::Release,
                        );
                        drop(active);
                        registry.policy_updates.send_replace(());
                        journal::record(
                            "plugin",
                            "info",
                            &crate::trace::current(),
                            "已记住工具授权",
                            json!({"plugin":server.plugin,"server":label(&server.id,160),"tool":expected["name"],"mode":"approve","source":source.policy}),
                        );
                        let _ = registry.wake.try_send(());
                        Ok(())
                    };
                    Some(Arc::new(save) as Arc<dyn Fn() -> Result<(), String> + Send + Sync>)
                } else {
                    None
                };
                let registry = self.clone();
                let scope = scope
                    .get_or_insert_with(|| match monitor.as_mut() {
                        Some((_, m)) => m.binding(server),
                        None => Binding::new(server, !manual && delegator.is_none()),
                    })
                    .clone();
                if let Some(id) = scope.preview_id() {
                    spec["sessionPreview"] = json!(id);
                }
                let handle = rmt_workbench::storage::unique();
                let authority = Arc::new(ActionGrant {
                    registry,
                    server: Arc::downgrade(server),
                    source,
                    binding,
                    connection,
                    revision,
                    upstream,
                    consent: Default::default(),
                });
                let dispatch_grant = authority.clone();
                let history = history.clone();
                let invoke = Arc::new(move |args: Arguments, dispatch: Dispatch<'_>| {
                    let registry = &dispatch_grant.registry;
                    let server = dispatch_grant.server.upgrade().ok_or(CallError::Changed)?;
                    let binding = &dispatch_grant.binding;
                    let check = || dispatch_grant.check(&server);
                    let updates = registry.policy_updates.subscribe();
                    let (_, permission) = check()?;
                    let issue = |args, dispatch, tag| {
                        registry
                            .rt
                            .block_on(
                                server.invoke(&scope, binding, args, dispatch, check, updates, tag),
                            )
                            .map_err(CallError::before_dispatch)?
                    };
                    if binding["readOnly"] == true {
                        return issue(args, dispatch, None);
                    }
                    let owner =
                        operations::owner(&dispatch_grant.source.policy, &server.stamp, binding);
                    let owner = match &dispatch_grant.upstream {
                        Some(origin) => operations::fingerprint(&(&owner, origin)),
                        None => owner,
                    };
                    let request = operations::fingerprint(&(
                        &handle,
                        permission,
                        &args,
                        dispatch.selector,
                        dispatch.before_click.is_some(),
                    ));
                    let attempt = match dispatch.operation {
                        Some(a) => a.clone(),
                        None => crate::domain::OperationAttempt {
                            id: rmt_workbench::token().map_err(|_| {
                                CallError::Refused("无法创建工具操作编号。".into())
                                    .before_dispatch()
                            })?,
                            number: 1,
                        },
                    };
                    let history = history.as_ref().map(|scope| {
                        operations::history_key(
                            &owner,
                            scope,
                            binding,
                            &operations::fingerprint(&args),
                        )
                    });
                    let tag = append::Tag::for_write(binding, &attempt)?;
                    let witness = history
                        .as_ref()
                        .and(tag.as_ref())
                        .and_then(|tag| append::Witness::prepare(&server, &args, tag));
                    registry.operations.dispatch(
                        &attempt,
                        &owner,
                        &request,
                        history.as_deref(),
                        || issue(args, dispatch, tag),
                        || witness.as_ref().and_then(append::Witness::verify),
                    )
                });
                entries.push((
                    Entry {
                        spec,
                        invoke,
                        remember,
                    },
                    Some(authority),
                ));
            }
        }
        entries
    }
}
