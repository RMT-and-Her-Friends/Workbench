//! Workbench MCP client. Only the host decides what a selected tool may do.
#[cfg(test)]
mod instance_tests;
mod instances;
mod logging;
use crate::journal;
use crate::permissions::{self, Book};
use crate::plugins::{self, Catalog, Change, Instance, ServicePolicy};
pub(crate) use instances::Monitor;
use instances::{Binding, Endpoint, InstanceData, ManagedChild};
use logging::{SessionLog, label};
use rmcp::{
    ClientHandler, RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, PaginatedRequestParams, Tool},
    service::{NotificationContext, RunningService},
    transport::TokioChildProcess,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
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
pub(crate) const CHANGED: &str = "工具定义已变更，请刷新并重新确认。";
const DISCONNECTED: &str = "工具服务断开，操作可能已经执行，未自动重试。";

type Arguments = Map<String, Value>;
type Invoke = dyn Fn(Arguments, &AtomicBool) -> Result<Value, String> + Send + Sync;
#[derive(Clone)]
pub struct Entry {
    pub spec: Value,
    pub invoke: Arc<Invoke>,
    pub remember: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Launch {
    pub(crate) command: PathBuf,
    #[serde(default)]
    pub(crate) args: Vec<String>,
    #[serde(default)]
    pub(crate) env: BTreeMap<String, String>,
    #[serde(skip)]
    pub(crate) cwd: Option<PathBuf>,
    #[serde(skip)]
    pub(crate) policy: ServicePolicy,
}
fn valid_id(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn valid_flow(spec: &Value) -> bool {
    spec["parameters"]["properties"]["_flow"]["type"] == "object"
        && spec["flow"].get("probe").is_none_or(Value::is_boolean)
        && spec["flow"].get("loop").is_none_or(Value::is_boolean)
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
    log: Arc<SessionLog>,
    pid: u32,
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
    revision: u64,
    version: Option<String>,
    tools: Vec<Value>,
    error: String,
}
struct Server {
    id: String,
    flows: Map<String, Value>,
    plugin: String,
    stamp: String,
    instance: String,
    external: bool,
    launch: Launch,
    wake: mpsc::SyncSender<()>,
    runtime: PathBuf,
    catalog: Arc<Endpoint>,
    private: Mutex<BTreeMap<String, Arc<Endpoint>>>,
    owners: Arc<Semaphore>,
    process_slot: Option<Arc<Semaphore>>,
    closing: watch::Sender<bool>,
    retired: AtomicBool,
}
pub(crate) fn window_session() -> Result<&'static str, String> {
    static SESSION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SESSION
        .get_or_init(|| rmt_workbench::token().ok())
        .as_deref()
        .ok_or_else(|| "无法初始化窗口会话。".into())
}

impl Server {
    fn log(&self, trace: &str, level: &str, message: &str, mut detail: Value) {
        detail["plugin"] = json!(self.plugin);
        detail["server"] = json!(label(&self.id, 160));
        journal::record("mcp", level, trace, message, detail);
    }
    fn state(&self) -> State {
        self.catalog.state.lock().unwrap().clone()
    }
    fn has_tool(&self, expected: &Value) -> bool {
        self.catalog.state.lock().unwrap().tools.contains(expected)
    }
    fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        self.owners.close();
        self.log(
            &crate::trace::current(),
            "debug",
            "MCP 服务已停用",
            json!({}),
        );
    }
    async fn connect(&self, slot: Option<OwnedSemaphorePermit>) -> Result<Arc<Connection>, String> {
        let closing = self.closing.subscribe();
        if *closing.borrow() || self.retired.load(Ordering::Acquire) {
            return Err(CHANGED.into());
        }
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
            use rmcp::transport::child_process::process_wrap::tokio::{CommandWrap, CreationFlags};
            let mut wrapped = CommandWrap::from(cmd);
            const DETACHED_PROCESS: u32 = 0x00000008;
            wrapped.wrap(CreationFlags(DETACHED_PROCESS));
            wrapped
        };
        let (transport, _) = TokioChildProcess::builder(cmd)
            .stderr(Stdio::null())
            .max_line_length(8 * 1024 * 1024)
            .spawn()
            .map_err(|_| "启动失败，请检查程序路径。")?;
        let pid = transport.id().ok_or("无法确定服务进程。")?;
        let log = Arc::new(SessionLog::new(&self.plugin, &self.id, pid));
        let service = Observer {
            changes: AtomicU64::new(0),
            wake: (launch.policy.instance != Instance::Isolated).then(|| self.wake.clone()),
        }
        .serve(ManagedChild::new(
            transport,
            data,
            slot,
            closing,
            log.clone(),
        ))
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
        let version = implementation
            .map(|i| i.version.chars().take(64).collect())
            .unwrap_or_default();
        Ok(Arc::new(Connection {
            service,
            log,
            pid,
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
            (
                "basic",
                "calculate" | "get_current_time" | "wait" | "repeat_count" | "wait_condition"
                | "while_condition",
            )
            | ("conversation", "update_plan") => "none",
            ("conversation", "ask_user") => "question",
            ("files", "read_file" | "list_directory") => "chat",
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
        // For the bundled loops this adds a host capability only. Keep the
        // previous tool signature for saved macros. External definitions still
        // include the entire flow declaration in their approval boundary.
        let builtin_loop = !self.external && spec["flow"]["loop"] == true;
        if builtin_loop {
            spec["flow"].as_object_mut().unwrap().remove("loop");
        }
        // Do not invalidate saved window/file searches when the only change
        // was adding the optional desktop source. Grants always use the full spec.
        let previous = if matches!(group, "ocr" | "vision")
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
        spec["definition"] = json!(plugins::digest(&serde_json::to_vec(&spec).unwrap()));
        if let Some(previous) = previous {
            spec["previousDefinition"] = json!(previous);
        }
        if builtin_loop {
            spec["flow"]["loop"] = json!(true);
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
        force: bool,
        trace: &str,
    ) -> Result<State, String> {
        let _guard = endpoint.sync.lock().await;
        if self.retired.load(Ordering::Acquire) {
            return Err(CHANGED.into());
        }
        let current = endpoint.state.lock().unwrap().clone();
        let isolated = self.launch.policy.instance == Instance::Isolated;
        let discovery = isolated && std::ptr::eq(endpoint, self.catalog.as_ref());
        // Discovery never pins a second, idle process for isolated services.
        if discovery && !force && current.version.is_some() {
            return Ok(current);
        }
        let live = current.connection.as_ref().filter(|c| !c.closed());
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
        // Wait before spawning, including on a background refresh or reload.
        let slot = match (&self.process_slot, live) {
            (Some(slot), None) => Some(
                timeout(SHUTDOWN, slot.clone().acquire_owned())
                    .await
                    .map_err(|_| "等待旧独占服务退出超时。")
                    .and_then(|permit| permit.map_err(|_| "无法确认旧独占服务已退出。"))
                    .inspect_err(|reason| self.log(trace, "error", reason, json!({})))?,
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
            Ok::<State, String>(State {
                revision,
                version: Some(connection.version.clone()),
                connection: (!discovery).then_some(connection),
                tools,
                error: String::new(),
            })
        })
        .await
        .unwrap_or_else(|_| Err("连接工具包超时。".into()));
        *endpoint.state.lock().unwrap() = match &result {
            Ok(state) => state.clone(),
            Err(error) => {
                // connect/list expose host-defined errors only, never RPC payloads.
                self.log(trace, "error", "MCP 服务刷新失败", json!({"reason":error}));
                State {
                    error: error.clone(),
                    ..Default::default()
                }
            }
        };
        result
    }
    async fn invoke(
        &self,
        binding: &Binding,
        expected: &Value,
        args: Arguments,
        cancelled: &AtomicBool,
        check: impl Fn() -> Result<(), String>,
    ) -> Result<Value, String> {
        // Keep the pending acquire pinned across cancellation checks so the
        // semaphore's FIFO order survives polling. Never dispatch stale work.
        let mut poll = tokio::time::interval(Duration::from_millis(25));
        let mut stop = std::pin::pin!(async {
            loop {
                if cancelled.load(Ordering::Acquire) {
                    break "已取消";
                }
                if self.retired.load(Ordering::Acquire) {
                    break CHANGED;
                }
                poll.tick().await;
            }
        });
        let endpoint = tokio::select! {
            biased;
            error = &mut stop => return Err(error.into()),
            result = timeout(CALL_LIMIT, binding.endpoint(self)) =>
                result.map_err(|_| "等待独占服务超时。")??,
        };
        let trace = crate::trace::current();
        let prepare = async {
            let permit = match &endpoint.calls {
                Some(calls) => Some(
                    timeout(CALL_LIMIT, calls.acquire())
                        .await
                        .map_err(|_| "等待服务并发空位超时。")?
                        .map_err(|_| CHANGED)?,
                ),
                None => None,
            };
            check()?;
            let snapshot = self.refresh(&endpoint, false, &trace).await?;
            Ok::<_, String>((permit, snapshot))
        };
        // Reconnect only before a call. A broken response never causes the
        // corresponding write, command or physical input to be repeated.
        let (_permit, snapshot) = tokio::select! {
            biased;
            error = &mut stop => return Err(error.into()),
            result = prepare => result?,
        };
        if !snapshot.tools.contains(expected) {
            return Err(CHANGED.into());
        }
        let session = snapshot.connection.ok_or("服务不可用。")?;
        if cancelled.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        check()?;
        let name = expected["rawName"].as_str().ok_or(CHANGED)?;
        #[cfg(windows)]
        let _foreground = if !self.external
            && ((self.id == "desktop" && name == "focus_window")
                || (self.id == "input"
                    && name != "list_windows"
                    && args
                        .get("mode")
                        .unwrap_or(&expected["parameters"]["properties"]["mode"]["default"])
                        != "background"))
        {
            // Prevent a concurrent chat from changing focus during a sequence.
            static FOREGROUND: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
            let guard = tokio::select! {
                biased;
                error = &mut stop => return Err(error.into()),
                result = timeout(CALL_LIMIT, FOREGROUND.lock()) =>
                    result.map_err(|_| "等待前台输入超时。")?,
            };
            if cancelled.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            check()?;
            // The foreground workbench grants only this trusted child the
            // ability to activate the already approved target.
            unsafe {
                let _ =
                    windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(session.pid);
            }
            Some(guard)
        } else {
            None
        };
        let params = CallToolRequestParams::new(name.to_owned()).with_arguments(args);
        let call = session.log.calling(&trace);
        // The SDK cancels the request when dropped. An exclusive device may
        // ignore that notification, so don't hand that same connection to the
        // next owner after an interrupted call. Never tear down other callers'
        // shared connections on cancellation.
        let result = tokio::select! {
            biased;
            error = &mut stop => Err(error),
            result = timeout(CALL_LIMIT, session.service.call_tool(params)) =>
                result.map_err(|_| "工具调用超时，已请求取消。")
                    .and_then(|response| response.map_err(|_| DISCONNECTED)),
        };
        if result.is_err() && self.launch.policy.instance == Instance::Exclusive {
            session
                .log
                .event("warn", "独占工具调用中断，正在关闭服务连接");
            session.service.cancellation_token().cancel();
        }
        drop(call);
        decode(result?, self.external, name)
    }
}

fn decode(result: CallToolResult, external: bool, name: &str) -> Result<Value, String> {
    if result.is_error == Some(true) {
        if external {
            return Err("外部服务报告工具执行失败。".into());
        }
        return Err(result
            .content
            .iter()
            .find_map(|b| b.as_text())
            .map(|t| t.text.chars().take(500).collect())
            .unwrap_or_else(|| "工具执行失败。".into()));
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

struct Inventory {
    catalog: Catalog,
    rules: Book,
    servers: Vec<Arc<Server>>,
    exclusive: BTreeMap<String, Arc<Semaphore>>,
}
impl Inventory {
    fn macro_hint(&self, server: &Server, spec: &Value) -> Option<&Value> {
        self.catalog
            .plugins
            .iter()
            .find(|p| p.name == server.plugin)?
            .macro_hint(&server.id, spec["rawName"].as_str()?)
    }

    // Several standalone packages provide list_windows. Prefer desktop.
    fn tools(&self) -> impl Iterator<Item = (&Arc<Server>, State)> {
        let mut listed = false;
        self.servers.iter().map(move |server| {
            let mut state = server.state();
            state.tools.retain(|spec| {
                spec["name"] != "list_windows" || !std::mem::replace(&mut listed, true)
            });
            (server, state)
        })
    }
}

pub struct Registry {
    root: PathBuf,
    bundled: PathBuf,
    active: Mutex<Inventory>,
    loading: Mutex<()>,
    wake: mpsc::SyncSender<()>,
    closing: watch::Sender<bool>,
    rt: Runtime,
}
impl Registry {
    pub fn open(root: &Path, notify: impl Fn(Value) + Send + 'static) -> Arc<Self> {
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
                rules: Book::open(root),
                catalog: Catalog {
                    plugins: vec![],
                    dir: root.join("plugins"),
                    warnings: vec![],
                },
                servers: vec![],
                exclusive: BTreeMap::new(),
            }),
            loading: Mutex::new(()),
            wake,
            closing: watch::Sender::new(false),
            rt,
        });
        let weak = Arc::downgrade(&this);
        std::thread::spawn(move || {
            while events.recv().is_ok() {
                std::thread::sleep(Duration::from_millis(50));
                let Some(registry) = weak.upgrade() else {
                    break;
                };
                registry.refresh(false);
                notify(registry.snapshot());
            }
        });
        if let Err(e) = this.reload(None) {
            this.active.lock().unwrap().catalog.warnings.push(e);
        }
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
        let _loading = self
            .loading
            .try_lock()
            .map_err(|_| "插件正在刷新，请稍后重试。")?;
        let trace = crate::trace::current();
        let catalog = Catalog::load(&self.root, &self.bundled, change).inspect_err(|reason| {
            journal::record(
                "plugin",
                "error",
                &trace,
                "插件列表刷新失败",
                json!({"reason":reason}),
            );
        })?;
        let mut active = self.active.lock().unwrap();
        if *self.closing.borrow() {
            return Err(CHANGED.into());
        }
        let mut servers = vec![];
        for plugin in catalog.plugins.iter().filter(|p| p.enabled) {
            for (server, launch) in &plugin.launches {
                let mut launch = launch.clone();
                let external = !plugin.bundled;
                let id = if !external || *server == plugin.name {
                    server.clone()
                } else {
                    format!("{}/{}", plugin.name, server)
                };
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
                    let process_slot = (launch.policy.instance == Instance::Exclusive).then(|| {
                        active
                            .exclusive
                            .entry(id.clone())
                            .or_insert_with(|| Arc::new(Semaphore::new(1)))
                            .clone()
                    });
                    servers.push(Arc::new(Server {
                        id,
                        flows: plugin.flows_for(server),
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
                        retired: AtomicBool::new(false),
                        launch,
                        wake: self.wake.clone(),
                    }));
                }
            }
        }
        for old in &active.servers {
            if !servers.iter().any(|live| Arc::ptr_eq(old, live)) {
                old.retire();
            }
        }
        catalog.log_changes(&active.catalog, &trace);
        active.catalog = catalog;
        active.servers = servers;
        drop(active);
        self.refresh(true);
        Ok(self.snapshot())
    }

    fn refresh(&self, force: bool) {
        let servers = self.active.lock().unwrap().servers.clone();
        let trace = crate::trace::current();
        self.rt.block_on(async {
            let mut tasks = tokio::task::JoinSet::new();
            for server in servers {
                let trace = trace.clone();
                tasks.spawn(async move {
                    let _ = server.refresh(&server.catalog, force, &trace).await;
                });
            }
            while let Some(result) = tasks.join_next().await {
                if result.is_err() {
                    journal::record("mcp", "error", &trace, "MCP 刷新任务意外中断", json!({}));
                }
            }
        });
    }

    pub fn set_policy(&self, change: permissions::Change) -> Result<Value, String> {
        let mut active = self.active.lock().unwrap();
        if !active
            .catalog
            .plugins
            .iter()
            .any(|p| p.enabled && p.name == change.plugin && p.stamp == change.stamp)
        {
            return Err(CHANGED.into());
        }
        let mut detail = json!({"plugin":change.plugin,"mode":change.mode,
            "scope":if change.tool.is_some() {"tool"} else {"plugin"}});
        if let Some(key) = change.tool.as_deref() {
            let tool = active
                .tools()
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
        let active = self.active.lock().unwrap();
        let mut tools = vec![];
        let mut flows = vec![];
        let mut warnings = active.catalog.warnings.clone();
        let mut servers = vec![];
        for (server, state) in active.tools() {
            let policy = server.launch.policy;
            let online = if policy.instance == Instance::Isolated {
                state.version.is_some()
            } else {
                state.connection.as_ref().is_some_and(|s| !s.closed())
            };
            let name = if server.external {
                server.id.clone()
            } else {
                format!("rmt-{}", server.id)
            };
            servers.push(
                json!({"id":server.id,"name":name,"external":server.external,
                "version":state.version,"count":state.tools.len(),
                "instance":policy.instance,"concurrency":policy.concurrency,
                "online":online,"error":state.error}),
            );
            for raw in server.flows.keys() {
                if online && !state.tools.iter().any(|s| s["rawName"] == *raw) {
                    warnings.push(format!("找不到流程工具「{}/{raw}」。", server.id));
                }
            }
            for mut spec in state.tools {
                if let Some(hint) = active.macro_hint(server, &spec) {
                    spec["macro"] = hint.clone();
                }
                active
                    .rules
                    .access(&server.plugin, &server.stamp, &spec)
                    .decorate(&mut spec);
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
        json!({"tools":tools,"flows":flows,"servers":servers,"pluginWarnings":warnings,"pluginDir":catalog.dir,
            "plugins":catalog.plugins.iter().map(|p|active.rules.view(p)).collect::<Vec<_>>()})
    }

    pub fn expand_skill(&self, messages: &mut [Value]) -> Result<(), String> {
        self.active.lock().unwrap().catalog.expand_skill(messages)
    }

    pub fn entries(self: &Arc<Self>) -> Vec<Entry> {
        self.collect_entries(None, false)
    }

    pub fn macro_entries(self: &Arc<Self>) -> Vec<Entry> {
        self.collect_entries(None, true)
    }

    // Only offer the selected detector and its optional window resolver. The
    // server binding stays identical to the one used by chat and manual runs.
    pub fn monitor_entries(self: &Arc<Self>, node: &Value, monitor: &mut Monitor) -> Vec<Entry> {
        self.collect_entries(Some((node, monitor)), false)
    }

    fn collect_entries(
        self: &Arc<Self>,
        mut monitor: Option<(&Value, &mut Monitor)>,
        include_flows: bool,
    ) -> Vec<Entry> {
        let active = self.active.lock().unwrap();
        let mut entries = vec![];
        for (server, state) in active.tools() {
            let mut scope = None;
            for mut spec in state.tools {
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
                let access = active.rules.access(&server.plugin, &server.stamp, &spec);
                if access.blocked {
                    continue;
                }
                let binding = spec.clone();
                if (include_flows || monitor.is_some())
                    && let Some(hint) = active.macro_hint(server, &spec)
                {
                    spec["macro"] = hint.clone();
                }
                if monitor.is_some() {
                    spec["connection"] = json!(state.connection.as_ref().map(|c| c.pid));
                }
                access.decorate(&mut spec);
                spec["grantId"] = json!(format!(
                    "{}:{}:{}",
                    server.instance, spec["definition"], access.revision
                ));
                let remember = if access.ask {
                    let registry = self.clone();
                    let server = Arc::downgrade(server);
                    let expected = binding.clone();
                    let save = move || {
                        let server = server.upgrade().ok_or(CHANGED)?;
                        let mut active = registry.active.lock().unwrap();
                        if !active.servers.iter().any(|s| Arc::ptr_eq(&server, s))
                            || !server.has_tool(&expected)
                            || active
                                .rules
                                .access(&server.plugin, &server.stamp, &expected)
                                .revision
                                != access.revision
                        {
                            return Err(CHANGED.into());
                        }
                        active.rules.set(permissions::Change {
                            plugin: server.plugin.clone(),
                            stamp: server.stamp.clone(),
                            tool: Some(expected["policyKey"].as_str().ok_or(CHANGED)?.to_owned()),
                            mode: "approve".into(),
                            definition: expected["definition"].as_str().map(str::to_owned),
                        })?;
                        drop(active);
                        journal::record(
                            "plugin",
                            "info",
                            &crate::trace::current(),
                            "已记住工具授权",
                            json!({"plugin":server.plugin,"server":label(&server.id,160),"tool":expected["name"],"mode":"approve"}),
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
                        None => Binding::new(server),
                    })
                    .clone();
                let server = Arc::downgrade(server);
                let invoke = Arc::new(move |args: Arguments, cancelled: &AtomicBool| {
                    let server = server.upgrade().ok_or(CHANGED)?;
                    // Recheck after any reconnect, including approvals pending in another conversation.
                    let check = || {
                        let active = registry.active.lock().unwrap();
                        let current = active.rules.access(&server.plugin, &server.stamp, &binding);
                        if !active.servers.iter().any(|s| Arc::ptr_eq(&server, s))
                            || !server.has_tool(&binding)
                            || current.blocked
                            || (current.ask && current.revision != access.revision)
                        {
                            return Err(CHANGED.into());
                        }
                        Ok(())
                    };
                    check()?;
                    registry
                        .rt
                        .block_on(server.invoke(&scope, &binding, args, cancelled, check))
                });
                entries.push(Entry {
                    spec,
                    invoke,
                    remember,
                });
            }
        }
        if monitor.is_some() {
            return entries;
        }
        for skill in active.catalog.skills() {
            let Some(spec) = skill.tool() else {
                continue;
            };
            let skill = Arc::downgrade(skill);
            let invoke = Arc::new(move |_: Arguments, _: &AtomicBool| {
                let body = skill.upgrade().ok_or(CHANGED)?.instructions()?;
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
