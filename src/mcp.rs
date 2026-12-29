//! Workbench MCP client. Only the host decides what a selected tool may do.
mod definition;
#[cfg(test)]
mod instance_tests;
#[cfg(test)]
pub(crate) use definition::current_definition;
mod instances;
mod logging;
mod macro_history;
mod names;
mod packages;
mod preview;
pub(crate) mod tasks;
pub(crate) mod views;
use crate::domain::{
    Arguments, CHANGED, CallError, Dispatch, Effect, Entry, valid_tool_id as valid_id,
    window_session,
};
use crate::journal;
use crate::permissions::{self, Book, Domain, Target};
use crate::plugins::{self, Catalog, Change, Instance, Launch};
pub(crate) use instances::Monitor;
use instances::{Binding, CallTracker, Endpoint, InstanceData, ManagedChild, Processes};
use logging::{SessionLog, label};
use rmcp::{
    ClientHandler, RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, PaginatedRequestParams, Tool, ToolAnnotations},
    service::{NotificationContext, RunningService},
    transport::TokioChildProcess,
};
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

impl Dispatch<'_> {
    fn prepare_click(
        &self,
        bundled_input_version: Option<&str>,
        name: &str,
        args: &mut Arguments,
        check: impl FnOnce() -> Result<(), CallError>,
    ) -> Result<(), CallError> {
        let Some(verify) = self.before_click else {
            return Ok(());
        };
        let version = bundled_input_version.ok_or(CallError::Changed)?;
        let field = |key: &str| args.get(key).and_then(Value::as_str);
        let window = match name {
            "click_window" if field("mode") == Some("foreground") => {
                Some(field("window_id").ok_or(CallError::Changed)?)
            }
            "screen_mouse" if field("action") == Some("click") => {
                if !semver::Version::parse(version)
                    .is_ok_and(|v| v >= semver::Version::new(0, 2, 1))
                {
                    return Err(
                        "请将键鼠插件 rmt-input 更新至 0.2.1 或更高版本，再使用桌面定位点击。"
                            .into(),
                    );
                }
                None
            }
            _ => return Err(CallError::Changed),
        };
        // The input slot and foreground lock are held. Only the original
        // read-only locator can run here. It never takes either lock and
        // never asks for approval. Its synchronous entry re-enters our
        // multithreaded runtime, so leave the async context for that call.
        let stamp = tokio::task::block_in_place(|| verify(self.cancelled))?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(CallError::Cancelled);
        }
        check()?;
        if let Some(id) = window {
            if id != stamp {
                return Err(CallError::Changed);
            }
        } else {
            args.insert("_rmt_target".into(), Value::String(stamp));
        }
        Ok(())
    }
}

#[test]
fn window_dispatch_requires_the_original_foreground_binding_and_live_permission() {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let dispatch = Dispatch {
        cancelled: &stop,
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
            dispatch.prepare_click(Some("0.2.0"), "click_window", args, || policy)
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

// Compatibility only affects saved macro steps. Pin the entire new definition,
// including outputs, before exposing a specific predecessor. The historical
// fingerprint folds destructiveHint into readOnly, so verify it separately.
fn saved_macro_definition(
    external: bool,
    spec: &Value,
    hints: Option<&ToolAnnotations>,
) -> Option<&'static plugins::SavedMacro> {
    if external {
        return None;
    }
    let policy = plugins::bundled_tool(spec["server"].as_str()?, spec["rawName"].as_str()?)?
        .saved_macro
        .as_ref()?;
    let hints = hints?;
    (spec["legacyDefinition"] == policy.current
        && hints.read_only_hint == spec["readOnly"].as_bool()
        && hints.open_world_hint == Some(false)
        && hints.destructive_hint == Some(policy.destructive))
    .then_some(policy)
}

#[test]
fn saved_steps_only_accept_an_audited_builtin_definition_pair() {
    let mut spec = json!({
        "plugin":"rmt-files","server":"files","group":"files",
        "name":"read_file","rawName":"read_file","title":"读取文本文件",
        "description":"经用户批准，读取指定本机绝对路径的 UTF-8 文本文件，最大 16 KiB。禁止访问敏感文件和链接。",
        "policyKey":plugins::digest(&serde_json::to_vec(&("files", "read_file")).unwrap()),
        "readOnly":true,"localOnly":true,"confirm":"chat","approval":true,
        "parameters":{"type":"object","additionalProperties":false,"required":["path"],
            "properties":{"path":{"type":"string","minLength":1,"maxLength":1024}}},
        "outputSchema":null
    });
    let digest = |value: &Value| plugins::digest(&serde_json::to_vec(value).unwrap());
    let old = digest(&spec);
    spec["parameters"]["properties"]["path"]["title"] = json!("文件路径");
    spec["outputSchema"] = json!({"type":"object","additionalProperties":false,"required":["text"],
        "properties":{"text":{"type":"string","title":"正文"}}});
    let hints = ToolAnnotations::new()
        .read_only(true)
        .destructive(false)
        .open_world(false);
    let check = |mut spec: Value, external, hints| {
        spec["legacyDefinition"] = json!(digest(&spec));
        saved_macro_definition(external, &spec, hints).map(|policy| policy.previous.as_str())
    };
    assert_eq!(check(spec.clone(), false, Some(&hints)), Some(old.as_str()));
    assert_eq!(check(spec.clone(), true, Some(&hints)), None);
    assert_eq!(check(spec.clone(), false, None), None);
    let destructive = hints.clone().destructive(true);
    assert_eq!(check(spec.clone(), false, Some(&destructive)), None);
    for (path, value) in [
        ("/plugin", json!("other")),
        ("/parameters/properties/path/maxLength", json!(2048)),
        ("/outputSchema/properties/text/type", json!("array")),
        ("/confirm", json!("once")),
    ] {
        let mut changed = spec.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert_eq!(check(changed, false, Some(&hints)), None);
    }
}

// Presentation only. Never derive grants from source labels or tool metadata.
fn policy_scopes(spec: &Value) -> Vec<Domain> {
    let mut sources = vec![];
    if spec.get("flow").is_none() && spec["macro"]["macroOnly"] != true {
        sources.push(Domain::Chat);
        if spec["group"] == "external" && spec["macro"]["trigger"]["mode"] != "event" {
            sources.push(Domain::View);
        }
    }
    if spec["group"] != "conversation" {
        sources.extend([Domain::Macro, Domain::Recording]);
    }
    sources
}

fn valid_flow(spec: &Value) -> bool {
    spec["parameters"]["properties"]["_flow"]["type"] == "object"
        && spec["flow"].get("probe").is_none_or(Value::is_boolean)
        && spec["flow"].get("loop").is_none_or(Value::is_boolean)
        && spec["flow"].get("each").is_none_or(|each| {
            each == false
                || (each == true && spec["flow"]["loop"] == true && spec["flow"]["probe"] != true)
        })
        && spec["flow"]["branches"]
            .as_object()
            .is_some_and(|branches| {
                !branches.is_empty()
                    && branches.iter().all(|(id, label)| {
                        valid_id(id) && label.as_str().is_some_and(|s| !s.trim().is_empty())
                    })
            })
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
    preview_definition: Option<(String, Domain, u64)>,
    revision: u64,
    version: Option<String>,
    tools: Vec<Value>,
    error: String,
}
struct Server {
    id: String,
    flows: Map<String, Value>,
    macro_tools: Map<String, Value>,
    error_hints: Arc<BTreeMap<String, String>>,
    plugin: String,
    stamp: String,
    instance: String,
    external: bool,
    launch: Launch,
    task_events: Option<crate::host::Proxy>,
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
        if !self.external
            && matches!(
                self.id.as_str(),
                "desktop" | "input" | "vision" | "ocr" | "uia"
            )
        {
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
            const DETACHED_PROCESS: u32 = 0x00000008;
            // The Windows job checks for this wrapper, not Tokio's raw
            // kill_on_drop flag. Closing the host handle on a crash must
            // also stop in-flight tools. Self-managed services have no job.
            wrapped
                .wrap(CreationFlags(DETACHED_PROCESS))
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
            .map(|proxy| tasks::Pipe::new(proxy.clone(), self.plugin.clone(), data.id.clone()))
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
            return Err("工具名称或输入结构无法用于当前模型。".into());
        }
        // Preserve a positive declaration separately from the host's default policy.
        let hints = tool.annotations.as_ref();
        let read_only = hints
            .is_some_and(|a| a.read_only_hint == Some(true) && a.destructive_hint != Some(true));
        let local_only = hints.is_some_and(|a| a.open_world_hint == Some(false));
        let confirm = match (self.id.as_str(), raw) {
            _ if self.external => "once",
            ("conversation", "ask_user") => "question",
            ("files", "read_file" | "list_directory") if read_only && local_only => "chat",
            (server, tool)
                if read_only
                    && local_only
                    && plugins::bundled_tool(server, tool).is_some_and(|p| p.auto) =>
            {
                "none"
            }
            _ => "once",
        };
        let group = if self.external {
            "external"
        } else if raw == "list_windows" {
            "desktop"
        } else {
            self.id.as_str()
        };
        let description = tool.description.as_deref().unwrap_or(raw);
        let title = tool.title.as_deref().unwrap_or(raw);
        let policy_key = plugins::digest(&serde_json::to_vec(&(&self.id, raw)).unwrap());
        let mut spec = json!({"name":name,"rawName":raw,"server":self.id,"group":group,
            "plugin":self.plugin,"policyKey":policy_key,"readOnly":read_only,"localOnly":local_only,
            "title":title,"description":description,"parameters":tool.input_schema.as_ref(),
            "outputSchema":tool.output_schema.as_deref(),"confirm":confirm,
            "approval":matches!(confirm,"once"|"chat")});
        if let Some(flow) = self.flows.get(raw) {
            spec["flow"] = flow.clone();
        }
        // Both current fingerprints precede historical exceptions to the v1 hash.
        let approval = definition::approval(&spec, hints);
        let (saved, equivalent) = definition::contract(&spec, hints, self.macro_tools.get(raw));
        // For the bundled loops this adds a host capability only. Keep the
        // previous tool signature for saved macros. External definitions still
        // include the entire flow declaration in their approval boundary.
        let builtin_loop = !self.external && spec["flow"]["loop"] == true;
        if builtin_loop {
            spec["flow"].as_object_mut().unwrap().remove("loop");
        }
        // Do not invalidate saved window/file searches when the only change
        // was adding the optional desktop source. Grants always use the full spec.
        let previous = if read_only
            && local_only
            && matches!(group, "ocr" | "vision")
            && spec["parameters"]["properties"]["desktop"]["type"] == "boolean"
        {
            let mut old = spec.clone();
            old["parameters"]["properties"]
                .as_object_mut()
                .unwrap()
                .remove("desktop");
            Some(plugins::digest(&serde_json::to_vec(&old).unwrap()))
        } else {
            None
        };
        spec["legacyDefinition"] = json!(plugins::digest(&serde_json::to_vec(&spec).unwrap()));
        if let Some(previous) = previous {
            spec["previousDefinition"] = json!(previous);
        } else if let Some(policy) = saved_macro_definition(self.external, &spec, hints) {
            spec["previousDefinition"] = json!(policy.previous);
            if !policy.additional_previous.is_empty() {
                spec["additionalPrevious"] = json!(policy.additional_previous);
            }
            if let Some(fields) = &policy.previous_fields {
                spec["previousFields"] = json!(fields);
            }
        }
        if builtin_loop {
            spec["flow"]["loop"] = json!(true);
        }
        // Also keep older editor clients from migrating unverifiable v1 bindings.
        if !definition::legacy_compatible(&spec) || (self.external && equivalent.is_none()) {
            spec.as_object_mut().unwrap().remove("legacyDefinition");
        }
        spec["definition"] = Value::String(approval);
        spec["macroDefinition"] = Value::String(saved);
        if let Some(equivalent) = equivalent {
            spec["equivalentMacroDefinition"] = Value::String(equivalent);
        }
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
        *endpoint.state.lock().unwrap() = next;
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
    async fn invoke(
        &self,
        binding: &Binding,
        expected: &Value,
        mut args: Arguments,
        dispatch: Dispatch<'_>,
        check: impl Fn() -> Result<(Domain, u64), CallError>,
        mut policy_updates: watch::Receiver<()>,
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
            let snapshot = self.refresh(&endpoint, Refresh::Call, &trace).await?;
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
            && ((self.id == "desktop"
                && expected["readOnly"] != true
                && args.contains_key("window_id"))
                || (self.id == "input"
                    && expected["readOnly"] != true
                    && args
                        .get("mode")
                        .unwrap_or(&expected["parameters"]["properties"]["mode"]["default"])
                        != "background"))
        {
            // Prevent a concurrent chat from changing focus during a sequence.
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
            (!self.external && self.id == "input").then_some(session.version.as_str()),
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
        // Recorder and repair plugins can bypass chat's argument preparation.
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
        let (domain, revision) = check()?;
        if binding.preview_id().is_some() {
            // Bind the resource to an actual approved dispatch, not just a
            // successful handshake. A later denial also revokes this view.
            endpoint.state.lock().unwrap().preview_definition = expected["definition"]
                .as_str()
                .map(|d| (d.to_owned(), domain, revision));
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
        Ok(result.and_then(|reply| decode(reply, self.external, name, &self.error_hints)))
    }
}

fn decode(
    result: CallToolResult,
    external: bool,
    name: &str,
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
        && matches!(name, "capture_window" | "view_image")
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
    history: macro_history::History,
    catalog: Catalog,
    rules: Book,
    servers: Vec<Arc<Server>>,
    revision: u64,
}

enum Selection<'a> {
    Chat,
    Macro,
    Recording,
    Monitor(&'a Value, &'a mut Monitor),
    View(&'a views::Request),
}

// This is held by the loading lock, not by the inventory lock. A disabled
// package may still have transports cleaning up after its last generation.
// Keep the barrier on timeout so neither a retry nor a rollback can bypass it.
#[derive(Default)]
struct Retired {
    pending: BTreeMap<String, Vec<Processes>>,
    #[cfg(test)]
    wait_limit: Option<Duration>,
}

impl Retired {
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
    bundled: PathBuf,
    active: Mutex<Inventory>,
    loading: Mutex<Retired>,
    task_events: Option<crate::host::Proxy>,
    wake: mpsc::SyncSender<()>,
    closing: watch::Sender<bool>,
    policy_updates: watch::Sender<()>,
    preview_slots: Arc<Semaphore>,
    rt: Runtime,
}
impl Registry {
    #[cfg(test)]
    pub fn open(root: &Path, notify: impl Fn(Value) + Send + 'static) -> Arc<Self> {
        Self::with_tasks(root, None, notify)
    }
    pub fn with_tasks(
        root: &Path,
        task_events: Option<crate::host::Proxy>,
        notify: impl Fn(Value) + Send + 'static,
    ) -> Arc<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mcp-stdio")
            .build()
            .expect("MCP runtime");
        let (wake, events) = mpsc::sync_channel(1);
        let exe = std::env::current_exe().expect("workbench path");
        let this = Arc::new(Self {
            root: root.to_owned(),
            bundled: exe.with_file_name("plugins"),
            active: Mutex::new(Inventory {
                history: macro_history::History::open(root),
                rules: Book::open(root),
                catalog: Catalog {
                    plugins: vec![],
                    dir: root.join("plugins"),
                    warnings: vec![],
                },
                servers: vec![],
                revision: 0,
            }),
            loading: Mutex::default(),
            task_events,
            wake,
            closing: watch::Sender::new(false),
            policy_updates: watch::Sender::new(()),
            preview_slots: Arc::new(Semaphore::new(2)),
            rt,
        });
        let weak = Arc::downgrade(&this);
        std::thread::spawn(move || {
            while events.recv().is_ok() {
                std::thread::sleep(Duration::from_millis(50));
                let Some(registry) = weak.upgrade() else {
                    break;
                };
                registry.refresh(Server::pending_change);
                notify(registry.snapshot());
            }
        });
        let warnings =
            if this.task_events.is_some() && !std::env::args_os().any(|a| a == "--builtin-ui") {
                plugins::frontend::seed(root, &this.bundled)
            } else {
                vec![]
            };
        if let Err(e) = this.reload(None) {
            this.active.lock().unwrap().catalog.warnings.push(e);
        }
        this.active
            .lock()
            .unwrap()
            .catalog
            .warnings
            .extend(warnings);
        this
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

    pub fn reload(&self, change: Option<Change>) -> Result<Value, String> {
        let mut retired = self
            .loading
            .try_lock()
            .map_err(|_| "插件正在刷新，请稍后重试。")?;
        self.reload_locked(change, &mut retired)
    }
    fn reload_locked(
        &self,
        change: Option<Change>,
        retired: &mut Retired,
    ) -> Result<Value, String> {
        retired.prune();
        // Catalog::load persists explicit consent. Wait before it can write.
        if let Some(name) = change.as_ref().and_then(Change::enabling) {
            retired.wait(&self.rt, name)?;
        }
        if *self.closing.borrow() {
            return Err(CHANGED.into());
        }
        let recovery = plugins::install::recover(&self.root, &self.bundled).err();
        let trace = crate::trace::current();
        let mut catalog =
            Catalog::load(&self.root, &self.bundled, change).inspect_err(|reason| {
                journal::record(
                    "plugin",
                    "error",
                    &trace,
                    "插件列表刷新失败",
                    json!({"reason":reason}),
                );
            })?;
        if let Some(reason) = recovery {
            catalog.warnings.push(format!("插件替换恢复失败。{reason}"));
        }
        let mut active = self.active.lock().unwrap();
        if *self.closing.borrow() {
            return Err(CHANGED.into());
        }
        let mut servers = vec![];
        for plugin in catalog.plugins.iter().filter(|p| p.services_ready()) {
            for (server, launch) in &plugin.launches {
                let mut launch = launch.clone();
                let external = !plugin.bundled;
                let id = plugin.server_id(server);
                if !external && server == "input" {
                    launch.env.insert(
                        "RMT_INPUT_CONFIG".into(),
                        self.root
                            .join("rmt-input.json")
                            .to_string_lossy()
                            .into_owned(),
                    );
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
                        flows: plugin.flows_for(server),
                        macro_tools: plugin.macro_tools_for(server),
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
        // A plain rescan can replace an enabled server in one operation
        // (manifest change, restored preferences, or a different executable).
        // Do not publish any replacement while a predecessor is still alive.
        if catalog
            .plugins
            .iter()
            .any(|p| p.enabled && retired.pending.contains_key(&p.name))
        {
            active.servers.retain(|s| !s.processes.retired());
            for plugin in &mut active.catalog.plugins {
                if retired.pending.contains_key(&plugin.name) {
                    plugin.enabled = false;
                }
            }
            drop(active);
            for plugin in catalog.plugins.iter_mut().filter(|p| p.enabled) {
                if let Err(reason) = retired.wait(&self.rt, &plugin.name) {
                    plugin.enabled = false;
                    catalog.warnings.push(reason);
                    servers.retain(|s| {
                        if s.plugin != plugin.name {
                            return true;
                        }
                        retired.retire(s);
                        false
                    });
                }
            }
            active = self.active.lock().unwrap();
            if *self.closing.borrow() {
                return Err(CHANGED.into());
            }
        }
        catalog.reuse_skills(&active.catalog);
        catalog.log_changes(&active.catalog, &trace);
        active.catalog = catalog;
        active.servers = servers;
        drop(active);
        self.refresh(|_| Some(Refresh::Reload));
        Ok(self.snapshot())
    }

    fn refresh(&self, select: impl Fn(&Server) -> Option<Refresh>) {
        let servers = self.active.lock().unwrap().servers.clone();
        let trace = crate::trace::current();
        self.rt.block_on(async {
            let mut tasks = tokio::task::JoinSet::new();
            for server in servers {
                let Some(reason) = select(&server) else {
                    continue;
                };
                let trace = trace.clone();
                tasks.spawn(async move {
                    let _ = server.refresh(&server.catalog, reason, &trace).await;
                });
            }
            while let Some(result) = tasks.join_next().await {
                if result.is_err() {
                    journal::record("mcp", "error", &trace, "MCP 刷新任务意外中断", json!({}));
                }
            }
        });
        self.active.lock().unwrap().remember_macro_tools(&self.root);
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
            detail["server"] = json!(label(tool["server"].as_str().unwrap_or_default(), 160));
            detail["tool"] = tool["name"].clone();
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

    #[cfg(windows)]
    pub(crate) fn task_windows(&self, last: &mut Vec<String>) -> Option<Vec<Value>> {
        let active = self.active.lock().unwrap();
        let list: Vec<_> = active
            .catalog
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| {
                let module = p.frontend.as_ref()?;
                let m = &module["manifest"];
                let permissions = m["permissions"].as_array()?;
                let has = |name: &str| permissions.iter().any(|v| v == name);
                (m["window"]["feed"] == "tasks.summary"
                    && has("tasks.summary")
                    && has("windows.overlay")
                    && module["html"].is_string())
                .then_some((&p.stamp, module, has("tasks.control")))
            })
            .take(16)
            .collect();
        if last.iter().eq(list.iter().map(|(stamp, _, _)| *stamp)) {
            return None;
        }
        *last = list.iter().map(|(stamp, _, _)| (*stamp).clone()).collect();
        Some(
            list.into_iter()
                .map(|(stamp, m, control)| {
                    json!({"stamp":stamp,"options":m["manifest"]["window"],
            "html":m["html"],"control":control})
                })
                .collect(),
        )
    }
    pub(crate) fn has_workspace(&self, service: &str) -> bool {
        self.active.lock().unwrap().catalog.plugins.iter().any(|p| {
            p.enabled
                && p.frontend
                    .as_ref()
                    .is_some_and(|m| m["manifest"]["requiresServices"][service].is_number())
        })
    }
    // An enable prompt uses the discovered revision, even while it is disabled.
    pub(crate) fn runtime_spec(&self, name: &str, stamp: &str) -> Option<Value> {
        self.active
            .lock()
            .unwrap()
            .catalog
            .plugins
            .iter()
            .find(|p| p.name == name && p.stamp == stamp)?
            .runtime
            .clone()
    }
    // Called on the reader path for each message. Never clone the full catalog
    // or keep using a channel after its provider has lost the grant.
    pub(crate) fn runtime_enabled(&self, provider: &crate::services::Provider) -> bool {
        let active = self.active.lock().unwrap();
        let mut matches = active.catalog.plugins.iter().filter(|p| {
            p.services_ready()
                && p.runtime
                    .as_ref()
                    .is_some_and(|spec| spec["provides"].get(&provider.id).is_some())
        });
        matches
            .next()
            .is_some_and(|p| p.name == provider.name && p.stamp == provider.stamp)
            && matches.next().is_none()
    }
    pub(crate) fn runtimes(&self) -> Vec<crate::services::Provider> {
        self.active
            .lock()
            .unwrap()
            .catalog
            .plugins
            .iter()
            .filter(|p| p.services_ready())
            .filter_map(|p| {
                crate::services::Provider::from_spec(
                    &p.name,
                    &p.stamp,
                    &p.root,
                    p.runtime_node(),
                    p.runtime.as_ref()?,
                )
            })
            .collect()
    }
    pub fn frontend(&self, name: &str, stamp: &str) -> Result<Value, String> {
        let active = self.active.lock().unwrap();
        let mut module = active
            .catalog
            .plugins
            .iter()
            .find(|p| p.enabled && p.name == name && p.stamp == stamp)
            .and_then(|p| p.frontend.as_ref())
            .cloned()
            .ok_or_else(|| "插件已停用或内容发生变化，请刷新。".to_owned())?;
        let migrations: Value = serde_json::from_str(include_str!(concat!(
            env!("OUT_DIR"),
            "/storage-migrations.json"
        )))
        .expect("compiled workspace storage rules");
        if let Some(rules) = migrations.get(name) {
            module["storageMigration"] = rules.clone();
        }
        Ok(module)
    }

    pub fn snapshot(&self) -> Value {
        let mut active = self.active.lock().unwrap();
        // Serialize receipts and background events at the point of capture.
        // Delivery can be reordered by the IPC workers.
        active.revision += 1;
        let mut tools = vec![];
        let mut flows = vec![];
        let mut warnings = active.catalog.warnings.clone();
        let mut servers = vec![];
        for (server, state) in active.tools(Some(&mut warnings)) {
            let service = server.service_view(&state);
            let online = service["online"] == true;
            servers.push(service);
            for raw in server.flows.keys() {
                if online && !state.tools.iter().any(|s| s["rawName"] == *raw) {
                    warnings.push(format!("找不到流程工具「{}/{raw}」。", server.id));
                }
            }
            for mut spec in state.tools {
                if let Some(hint) = spec["rawName"]
                    .as_str()
                    .and_then(|raw| server.macro_tools.get(raw))
                {
                    spec["macro"] = hint.clone();
                }
                spec["policyScopes"] = json!(policy_scopes(&spec));
                active.history.decorate(&mut spec);
                active
                    .rules
                    .decorate(&server.plugin, &server.stamp, &mut spec);
                if spec.get("flow").is_some() {
                    if !valid_flow(&spec) {
                        warnings.push(format!(
                            "流程「{}/{}」不可用，请检查分支和 _flow 参数。",
                            server.id,
                            spec["rawName"].as_str().unwrap_or_default()
                        ));
                        continue;
                    }
                    // Protocol state is injected at runtime, never editable.
                    if let Some(fields) = spec["parameters"]["properties"].as_object_mut() {
                        fields.remove("_flow");
                    }
                    if let Some(required) = spec["parameters"]["required"].as_array_mut() {
                        required.retain(|k| k != "_flow");
                    }
                    flows.push(spec);
                } else {
                    tools.push(spec);
                }
            }
        }
        let catalog = &active.catalog;
        tools.extend(catalog.skills().filter_map(|s| s.tool()));
        if let Some(w) = active.rules.warning() {
            warnings.push(w.into());
        }
        json!({"catalogRevision":active.revision,"host":plugins::host_info(),"tools":tools,"flows":flows,"servers":servers,"pluginWarnings":warnings,"pluginDir":catalog.dir,
            "policyMigration":active.rules.migration(),
            "policyDomains":[
                {"id":Domain::Chat,"set":"interactive","label":"交互工具"},
                {"id":Domain::Macro,"set":"automation","label":"自动化"},
                {"id":Domain::Recording,"set":"recording","label":"录制"},
                {"id":Domain::View,"label":"插件视图"}
            ],
            "plugins":catalog.plugins.iter().map(|p|active.rules.view(p)).collect::<Vec<_>>()})
    }

    pub fn skill(&self, command: &str) -> Result<String, String> {
        self.active.lock().unwrap().catalog.skill(command)
    }

    pub fn entries(self: &Arc<Self>) -> Vec<Entry> {
        self.collect_entries(Selection::Chat)
    }

    pub fn macro_entries(self: &Arc<Self>) -> Vec<Entry> {
        self.collect_entries(Selection::Macro)
    }

    pub fn recording_entries(self: &Arc<Self>) -> Vec<Entry> {
        self.collect_entries(Selection::Recording)
    }

    // Only offer the selected detector and its optional window resolver. The
    // server binding stays identical to the one used by chat and manual runs.
    pub fn monitor_entries(self: &Arc<Self>, node: &Value, monitor: &mut Monitor) -> Vec<Entry> {
        self.collect_entries(Selection::Monitor(node, monitor))
    }

    fn collect_entries(self: &Arc<Self>, selection: Selection<'_>) -> Vec<Entry> {
        // Monitors, recorders and manual views must never carry state (in
        // particular an opaque cursor) into a different shared connection.
        let pin = !matches!(selection, Selection::Chat | Selection::Macro);
        let (domain, include_flows, mut monitor, view) = match selection {
            Selection::Chat => (Domain::Chat, false, None, None),
            Selection::Macro => (Domain::Macro, true, None, None),
            Selection::Recording => (Domain::Recording, true, None, None),
            Selection::Monitor(node, monitor) => {
                (Domain::Macro, false, Some((node, monitor)), None)
            }
            Selection::View(request) => (Domain::View, false, None, Some(request)),
        };
        let active = self.active.lock().unwrap();
        let mut entries = vec![];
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
                if selected.is_some_and(|(raw, definition)| {
                    spec["rawName"] != raw || spec["definition"] != definition
                }) {
                    continue;
                }
                if spec.get("flow").is_some() && (!include_flows || !valid_flow(&spec)) {
                    continue;
                }
                if let Some((node, _)) = &monitor
                    && !(spec["group"] == "desktop" && spec["name"] == "list_windows")
                    && !["plugin", "server", "rawName"]
                        .iter()
                        .all(|key| spec[*key] == node[*key])
                {
                    continue;
                }
                let access = active
                    .rules
                    .access(domain, &server.plugin, &server.stamp, &spec);
                if access.blocked {
                    continue;
                }
                let binding = spec.clone();
                if let Some(hint) = spec["rawName"]
                    .as_str()
                    .and_then(|raw| server.macro_tools.get(raw))
                {
                    if include_flows || monitor.is_some() {
                        spec["macro"] = hint.clone();
                    } else if hint["macroOnly"] == true {
                        continue;
                    }
                }
                let monitoring = monitor.is_some();
                if matches!(domain, Domain::Macro) {
                    active.history.decorate(&mut spec);
                }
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
                let source = if monitoring { "monitor" } else { domain.name() };
                spec["grantId"] = json!(format!(
                    "{source}:{}:{}:{}",
                    server.instance, spec["definition"], access.revision
                ));
                // Only the entry that saved a grant can dispatch on its new
                // revision. Revoke + reapprove cannot revive other queued calls.
                let revision = Arc::new(AtomicU64::new(access.revision));
                let remember = if access.ask && !access.strict && domain == Domain::Chat {
                    let revision = revision.clone();
                    let registry = self.clone();
                    let server = Arc::downgrade(server);
                    let expected = binding.clone();
                    let save = move || {
                        let server = server.upgrade().ok_or(CHANGED)?;
                        let mut active = registry.active.lock().unwrap();
                        if !active.current(&server, &expected, None)
                            || active
                                .rules
                                .access(domain, &server.plugin, &server.stamp, &expected)
                                .revision
                                != access.revision
                        {
                            return Err(CHANGED.into());
                        }
                        active.rules.set(permissions::Change {
                            source: Target::Domain(domain),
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
                                .access(domain, &server.plugin, &server.stamp, &expected)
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
                            json!({"plugin":server.plugin,"server":label(&server.id,160),"tool":expected["name"],"mode":"approve","source":domain}),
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
                        None => Binding::new(server, manual),
                    })
                    .clone();
                if let Some(id) = scope.preview_id() {
                    spec["sessionPreview"] = json!(id);
                }
                let server = Arc::downgrade(server);
                let invoke = Arc::new(move |args: Arguments, dispatch: Dispatch<'_>| {
                    let server = server.upgrade().ok_or(CallError::Changed)?;
                    // Recheck after any reconnect, including approvals pending in another conversation.
                    let check = || {
                        let active = registry.active.lock().unwrap();
                        let current =
                            active
                                .rules
                                .access(domain, &server.plugin, &server.stamp, &binding);
                        if !active.current(&server, &binding, connection)
                            || current.blocked
                            || current.revision != revision.load(Ordering::Acquire)
                        {
                            return Err(CallError::Changed);
                        }
                        Ok((domain, current.revision))
                    };
                    let updates = registry.policy_updates.subscribe();
                    check()?;
                    registry
                        .rt
                        .block_on(server.invoke(&scope, &binding, args, dispatch, check, updates))
                        .map_err(CallError::before_dispatch)?
                });
                entries.push(Entry {
                    spec,
                    invoke,
                    remember,
                });
            }
        }
        if monitor.is_some() || manual {
            return entries;
        }
        for skill in active.catalog.skills() {
            let Some(spec) = skill.tool() else {
                continue;
            };
            let skill = Arc::downgrade(skill);
            let registry = self.clone();
            let invoke = Arc::new(move |_: Arguments, _: Dispatch<'_>| {
                let skill = skill.upgrade().ok_or(CallError::Changed)?;
                // An in-flight read may keep a retired skill alive.
                if !registry
                    .active
                    .lock()
                    .unwrap()
                    .catalog
                    .skills()
                    .any(|s| Arc::ptr_eq(s, &skill))
                {
                    return Err(CallError::Changed);
                }
                let body = skill.instructions()?;
                Ok(json!({"instructions":body}))
            });
            entries.push(Entry {
                spec,
                invoke,
                remember: None,
            });
        }
        entries
    }
}
