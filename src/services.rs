//! Versioned stdio services. Plugin identity is assigned at discovery. No
//! capability from a previous connection is reused after a restart.
mod admission;
mod prepared;
pub(crate) use prepared::Reviews as PreparedReviews;
mod broker;
mod control;
pub(crate) mod delegation;
pub(crate) use admission::{Admission, Gateway};
mod continuation;
mod discovery;
mod drain;
use continuation::Continuation;
pub(crate) use continuation::{TaskOrigin, TaskReader};
mod health;
mod recovery;
pub(crate) use control::{TaskChannel, TaskProducer};
pub(crate) use recovery::Reviews as RecoveryReviews;
mod process;
mod shortcuts;
mod skills;
mod startup;
mod tree;
mod worker;
use crate::{
    mcp::Registry,
    plugins::{
        Activation, Catalog, Directory, Publication,
        service::{Access, Provider, Slot},
    },
};
use rmt_protocol::Request;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Debug)]
pub struct Report {
    pub instance: String,
    pub channel: TaskChannel,
    pub data: Option<Value>,
}
/// Outbound service capabilities. Execution never owns a window or an
/// event loop. The desktop and headless drivers supply their own receivers.
pub(crate) trait Delivery: Send + Sync {
    fn packet(&self, value: Value);
    fn task(&self, report: Report);
    fn review(&self, provider: &Provider, value: &Value);
    #[cfg(windows)]
    fn pick(&self, epoch: String, id: u64, image: bool) -> Result<(), String>;
    fn reject(&self, request: &Request, detail: String) {
        self.packet(json!({"epoch":request.epoch,"id":request.id,"error":{"code":"requestFailed","detail":detail}}))
    }
}
type Output = Arc<dyn Delivery>;

type Sender = mpsc::SyncSender<Value>;
impl Provider {
    fn startup_issue(
        &self,
        catalog: &crate::plugins::Publication,
        tools: &Registry,
    ) -> Option<String> {
        if self.startup.after_discovery && !catalog.tools_ready() {
            return Some("正在加载服务所需的工具。".into());
        }
        tools.missing_tool(catalog.revision, &self.startup.tools, self)
    }
    fn command(&self) -> Result<Command, String> {
        self.command_with(|name| std::env::var_os(name))
    }
    fn command_with(
        &self,
        binding: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<Command, String> {
        let mut cmd = if let Some(file) = &self.executable {
            let mut c = Command::new(self.path.join(file));
            c.arg("--serve");
            c
        } else {
            let mut c = Command::new(self.node.as_ref().ok_or("需要可用的 Node.js")?);
            c.arg(self.path.join("server.mjs"));
            c
        };
        cmd.env_clear();
        for key in ["TEMP", "TMP", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        // The verified installation stamp includes the path, manifest, contents
        // and install revision. No value enters the hello, catalog or logs.
        for slot in &self.inputs {
            if let Some(value) = binding(&format!(
                "RMT_SERVICE_INPUT_{}_{slot}",
                self.activation.stamp
            )) {
                cmd.env(format!("RMT_INPUT_{slot}"), value);
            }
        }
        #[cfg(windows)]
        {
            if let Some(root) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", root);
            }
            if let Ok(exe) = std::env::current_exe()
                && let Some(dir) = exe.parent()
            {
                // Provide the packaged runtime to services and their workers.
                cmd.env("RMT_RUNTIME_DIR", dir);
                let path = std::env::var_os("PATH").unwrap_or_default();
                if let Ok(paths) = std::env::join_paths(
                    std::iter::once(dir.to_owned()).chain(std::env::split_paths(&path)),
                ) {
                    cmd.env("PATH", paths);
                }
            }
        }
        Ok(cmd)
    }
    fn hello(
        &self,
        storage: Option<&crate::plugins::service_storage::Storage>,
    ) -> Result<Value, String> {
        let mut hello = json!({"api":rmt_workbench::platform::RUNTIME_API,"service":self.id,"version":self.version,"ping":true,
            "providerStamp":self.activation.stamp,"permissions":self.permissions});
        if self.contract["contractId"].is_string() {
            hello["registration"] = json!(1);
        }
        if let Some(source) = &self.task_source {
            hello["taskSource"] = json!(source);
            hello["taskIdentity"] = json!(1);
            hello["taskAdmission"] = json!(1);
            hello["taskIndicator"] = json!(1);
            if self.contract["operations"]
                .as_object()
                .is_some_and(|ops| ops.values().any(|r| r.get("task").is_some()))
            {
                hello["taskContinuation"] = json!(1);
                if rmt_service_contract::supports_handover(&self.contract) {
                    hello["taskHandover"] = json!(1);
                }
            }
        }
        if self.permissions.contains("data.private") {
            let storage = storage.ok_or("服务私有存储不可用。")?;
            if self.permissions.contains("data.exchange") != storage.has_exchange() {
                return Err("文件交换权限已变化。".into());
            }
            hello["storage"] = json!(storage);
        }
        if self.permissions.contains("window.session") {
            hello["window"] = json!(crate::domain::window_session()?);
        }
        Ok(hello)
    }
    pub(crate) fn task_label(&self) -> Option<String> {
        let source = self.task_source.as_ref()?;
        Some(if self.multiplexed {
            format!("service:{}:{}", self.activation.name, self.id)
        } else if self.contract["publisher"].is_string() {
            format!("service:{}", self.activation.name)
        } else {
            source.clone()
        })
    }
    fn task(&self, mut data: Value) -> Option<Value> {
        let source = self.task_source.as_ref()?;
        let handle = rmt_protocol::tasks::TaskHandle::parse(&data["id"])?;
        if (matches!(handle, rmt_protocol::tasks::TaskHandle::Admission(_))
            && data.get("runId").is_none())
            || data
                .get("runId")
                .is_some_and(|run| !run.as_str().is_some_and(|s| (1..=256).contains(&s.len())))
            || data.get("source").is_some_and(|s| s != source)
        {
            return None;
        }
        data["source"] = json!(self.task_label()?);
        // Preserve host-owned routing, timestamps and history. Service input
        // never gets to impersonate a process pipeline or attach its files.
        let record = data.as_object_mut()?;
        for key in [
            "native",
            "external",
            "artifacts",
            "timeline",
            "revision",
            "count",
            "startedAt",
            "endedAt",
        ] {
            record.remove(key);
        }
        Some(data)
    }
}
use startup::Background;
use startup::Initializer;
use worker::{Destination, Page, Worker};

/// A monotonic timestamp set by the native inbox before any review or queue.
/// Neither reserialization during review nor a cold start resets the budget.
pub(crate) fn tick() -> u64 {
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn deadline(req: &Request, spec: &Value) -> Result<Instant, String> {
    let timeout = req.params["timeout"]
        .as_u64()
        .or_else(|| spec["timeout"].as_u64())
        .unwrap_or(30_000)
        .clamp(100, 1_800_000);
    // An existing task does not grant an unbounded new service call.
    let timeout = if matches!(
        rmt_service_contract::task_role(spec),
        Some(
            rmt_service_contract::TaskRole::Continues { .. }
                | rmt_service_contract::TaskRole::TakesOver { .. }
        )
    ) {
        timeout.min(30_000)
    } else {
        timeout
    };
    let start = req.params["admittedAt"]
        .as_u64()
        .ok_or("请求缺少接收时间")?;
    let now = Instant::now();
    let left = timeout.saturating_sub(tick().saturating_sub(start));
    if left == 0 {
        return Err("服务请求已过期，未派发".into());
    }
    Ok(now + Duration::from_millis(left))
}

struct Check {
    request: Request,
    name: Option<String>,
    probes: Vec<worker::IdleProbe>,
    until: Instant,
}
impl Check {
    fn blocks(&self, name: &str) -> bool {
        self.name.as_ref().is_none_or(|n| n == name)
    }
    fn ready(&mut self) -> Option<bool> {
        if Instant::now() >= self.until {
            return Some(false);
        }
        let mut ready = true;
        for probe in &mut self.probes {
            match probe.poll() {
                Some(true) => {}
                Some(false) => return Some(false),
                None => ready = false,
            }
        }
        ready.then(|| {
            self.probes
                .iter_mut()
                .all(worker::IdleProbe::reserve_admission)
        })
    }
}
/// The WebView thread only sets a flag and wakes the owning supervisor.
/// Until the call is routed, the same flag travels with the queued request.
#[derive(Default, Debug)]
pub(crate) struct Cancellation {
    cancelled: AtomicBool,
    wake: std::sync::OnceLock<mpsc::SyncSender<()>>,
}

impl Cancellation {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(tx) = self.wake.get() {
            let _ = tx.try_send(());
        }
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

struct OwnerCheck {
    admission: Admission,
    authority: Activation,
    request: Request,
    probe: mpsc::Receiver<Value>,
    until: Instant,
}

pub struct Hub {
    clients: worker::clients::Router,
    processes: process::Pool,
    root: PathBuf,
    directory: Arc<Directory>,
    tools: Arc<Registry>,
    output: Output,
    epoch: Arc<Mutex<String>>,
    workers: HashMap<Slot, Worker>,
    monitors: HashMap<Slot, Arc<health::Monitor>>,
    outcomes: health::Outcomes,
    background: HashMap<Slot, Background>,
    allow_background: bool,
    retiring: HashMap<String, PendingRetirement>,
    drains: HashMap<String, drain::Wait>,
    recoveries: HashMap<Slot, recovery::Case>,
    pub(crate) recovery_reviews: RecoveryReviews,
    pub(crate) prepared_reviews: PreparedReviews,
    check: Option<Check>,
    owners: Vec<OwnerCheck>,
    inspections: Vec<discovery::Inspection>,
    maintenance: Instant,
}
impl Hub {
    pub fn new(
        root: PathBuf,
        directory: Arc<Directory>,
        tools: Arc<Registry>,
        output: Output,
        epoch: Arc<Mutex<String>>,
        allow_background: bool,
    ) -> Self {
        let mut hub = Self {
            clients: Default::default(),
            processes: process::Pool::default(),
            root,
            directory,
            tools,
            output,
            epoch,
            workers: HashMap::new(),
            monitors: HashMap::new(),
            outcomes: health::Outcomes::default(),
            background: HashMap::new(),
            allow_background,
            retiring: HashMap::new(),
            drains: HashMap::new(),
            recoveries: HashMap::new(),
            recovery_reviews: RecoveryReviews::default(),
            prepared_reviews: PreparedReviews::default(),
            check: None,
            owners: Vec::new(),
            inspections: Vec::new(),
            maintenance: Instant::now(),
        };
        hub.maintain();
        hub
    }
    fn busy(&self, name: &str) -> bool {
        self.retiring.contains_key(name)
            || self.drains.contains_key(name)
            || self.recoveries.values().any(|r| r.activation.name == name)
            || self.check.as_ref().is_some_and(|check| check.blocks(name))
    }
    fn collect_retirements(&mut self) {
        self.retiring
            .retain(|_, pending| !pending.apply(&mut self.background, Instant::now()));
    }
    pub fn process(&mut self, req: &Request) -> Result<Value, String> {
        self.collect_retirements();
        if req.method == "process.run"
            && self.busy(req.params["caller"].as_str().unwrap_or_default())
        {
            return Err("插件正在停用".into());
        }
        self.processes
            .handle(&self.directory, &self.output, &self.root, req)
    }
    fn unconfirmed(&self, slot: &Slot) -> bool {
        self.monitors
            .iter()
            .any(|(id, h)| id.overlaps(slot) && h.unconfirmed.load(Ordering::Acquire))
    }
    fn worker(&mut self, p: Provider) -> Result<&mut Worker, String> {
        let id = p.slot();
        if self
            .retiring
            .values()
            .any(|old| old.slots.iter().any(|s| s.key.overlaps(&id)))
        {
            return Err("旧服务仍在停用，请重新发现。".into());
        }
        if self.unconfirmed(&id) {
            return Err("旧进程组退出状态未核实，请完全退出工作台后重试。".into());
        }
        if self
            .workers
            .iter()
            .any(|(key, w)| key.overlaps(&id) && w.provider().activation != p.activation)
        {
            return Err("服务正在替换，请重新发现".into());
        }
        if let Some(w) = self.workers.get(&id) {
            if !w.provider().same_endpoint(&p) || !w.live() {
                return Err("服务正在替换，请重新发现".into());
            }
        } else {
            let members = if p.multiplexed {
                self.directory
                    .snapshot()
                    .runtimes()
                    .into_iter()
                    .filter(|other| other.activation == p.activation)
                    .collect::<Vec<_>>()
            } else {
                vec![p.clone()]
            };
            if members.iter().any(|m| self.workers.contains_key(&m.slot())) {
                return Err("服务组正在退出，请重新发现。".into());
            }
            let diagnostics = health::Diagnostics::default();
            let mut endpoints = Vec::new();
            for member in members {
                let mut monitor = self.outcomes.connect(&member);
                monitor.diagnostics = diagnostics.clone();
                let monitor = Arc::new(monitor);
                self.monitors.insert(member.slot(), monitor.clone());
                endpoints.push((member, monitor));
            }
            for worker in Worker::start(p, endpoints, self, diagnostics)? {
                self.workers.insert(worker.provider().slot(), worker);
            }
        }
        self.workers
            .get_mut(&id)
            .ok_or_else(|| "启动的服务组缺少目标能力。".into())
    }
    pub fn maintain(&mut self) {
        self.maintenance = Instant::now() + Duration::from_millis(500);
        let catalog = self.directory.snapshot();
        self.processes.sweep(&catalog);
        self.collect_retirements();
        let all = catalog.runtimes();
        self.workers.retain(|id, w| {
            if !catalog.runtime_enabled(w.provider()) {
                w.stop();
            }
            if !w.finished() {
                if self
                    .recoveries
                    .values()
                    .find(|case| case.covers(id))
                    .is_none_or(recovery::Case::needs_heartbeat)
                {
                    w.poll_health();
                }
                return true;
            }
            let p = w.provider();
            if let Some(state) = self
                .background
                .get_mut(id)
                .filter(|b| b.activation == p.activation)
            {
                state.disconnected(p.contract["resume"] == true, Instant::now());
            }
            false
        });
        // Reaping can publish an unconfirmed exit *after* disable. Do not
        // discard its monitor while either owner can still be finishing.
        self.monitors.retain(|id, record| {
            self.workers.contains_key(id)
                || self
                    .retiring
                    .values()
                    .any(|old| old.slots.iter().any(|s| s.key == *id))
                || record.unconfirmed.load(Ordering::Acquire)
                || all
                    .iter()
                    .any(|p| p.slot() == *id && p.activation == record.activation)
        });
        self.outcomes.prune(Instant::now());
        if !self.allow_background {
            return;
        }
        self.background.retain(|key, b| {
            all.iter()
                .any(|p| p.background && p.slot() == *key && p.activation == b.activation)
        });
        for p in all {
            if !p.background
                || self.busy(&p.activation.name)
                || self
                    .monitors
                    .get(&p.slot())
                    .is_some_and(|m| m.activation == p.activation && m.rejection().is_some())
            {
                continue;
            }
            let key = p.slot();
            if !self.workers.contains_key(&key) && p.startup_issue(&catalog, &self.tools).is_some()
            {
                continue;
            }
            let waiting = Initializer::for_provider(&catalog, &p).is_some();
            // An old worker may still be closing its pipes. Do not consume the
            // one startup opportunity before the new provider can accept it.
            if self
                .workers
                .get(&key)
                .is_some_and(|w| !w.live() || !w.provider().same_endpoint(&p))
            {
                continue;
            }
            let now = Instant::now();
            let state = self
                .background
                .entry(key.clone())
                .or_insert_with(|| Background::new(&p.activation, now));
            if !state.launch(waiting, now) {
                continue;
            }
            let method = state.method();
            let attempt = state.attempt.clone();
            let result = self.worker(p).and_then(|worker| {
                worker.issue(
                    method,
                    Value::Null,
                    None,
                    Destination::Background(attempt, worker.provider().activation.admission()?),
                    now + Duration::from_secs(30),
                )
            });
            if let Err(error) = result {
                if let Some(state) = self.background.get_mut(&key) {
                    state.rejected(now);
                }
                crate::journal::record(
                    "app",
                    "error",
                    "",
                    "后台服务启动失败",
                    json!({"plugin":key.package,"service":key.service,"version":key.major,"error":error}),
                );
            }
        }
    }
    // Idle probes run concurrently. While checking, freeze new calls only to
    // the affected plugin, or all services for a pending application restart.
    pub fn prepare(&mut self, request: Request) {
        self.collect_retirements();
        let name = if request.method == "plugins.setEnabled" {
            Some(
                request.params["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        } else {
            None
        };
        if let Some(name) = &name
            && (self.drains.contains_key(name) || request.params.get("waitId").is_some())
        {
            if let Err(detail) = self.confirm_drain(name, &request) {
                self.output.reject(&request, detail);
            }
            return;
        }
        let result = (|| {
            if self.check.is_some()
                || (name.is_none() && !self.drains.is_empty())
                || self
                    .recoveries
                    .values()
                    .any(|r| r.blocks_change(name.as_deref()))
                || !self.processes.idle(name.as_deref())
                || self
                    .retiring
                    .keys()
                    .any(|n| name.as_ref().is_none_or(|t| t == n))
            {
                return Err("正在执行任务或插件变更，请稍后重试。".to_string());
            }
            let mut probes = Vec::new();
            for w in self.workers.values_mut() {
                let p = w.provider();
                // A request-only service may be disconnected on explicit disable.
                if name.as_ref().is_some_and(|n| {
                    p.activation.name != *n
                        || (!p.multiplexed && !p.background && p.task_source.is_none())
                }) {
                    continue;
                }
                if w.live() {
                    probes.push(w.prepare()?);
                }
            }
            Ok(probes)
        })();
        match result {
            Ok(probes) => {
                self.check = Some(Check {
                    request,
                    name,
                    probes,
                    until: Instant::now() + Duration::from_millis(1250),
                })
            }
            Err(e) => self.output.reject(&request, e),
        }
    }
    pub fn wait(&self) -> Duration {
        let delay = self.maintenance.saturating_duration_since(Instant::now());
        if self.check.is_some()
            || self.clients_pending()
            || self.drains.values().any(drain::Wait::polling)
            || !self.owners.is_empty()
            || !self.inspections.is_empty()
            || self.recoveries.values().any(recovery::Case::probing)
        {
            delay.min(Duration::from_millis(10))
        } else {
            delay
        }
    }
    pub fn poll(&mut self) -> Option<(Request, Vec<worker::IdleProbe>)> {
        if Instant::now() >= self.maintenance {
            self.maintain()
        }
        self.poll_recovery();
        self.poll_clients();
        self.poll_inspections();
        if let Some(confirmed) = self.poll_drains() {
            // The wait continues to own its reservations until retirement.
            return Some((confirmed, vec![]));
        }
        let owners = std::mem::take(&mut self.owners);
        for probe in owners {
            if probe.admission.cancel.cancelled() {
                continue;
            }
            if !self.directory.snapshot().active(&probe.authority) {
                self.reject(&probe.request, "运行归属服务已变化，请重新核对。".into());
                continue;
            }
            let value = match probe.probe.try_recv() {
                Ok(value) => value["value"].clone(),
                Err(mpsc::TryRecvError::Empty) if Instant::now() < probe.until => {
                    self.owners.push(probe);
                    continue;
                }
                _ => Value::Null,
            };
            if let Err(error) = self.route_inner(&probe.request, Some(value), probe.admission) {
                self.reject(&probe.request, error)
            }
        }
        let idle = self.check.as_mut()?.ready()?;
        let check = self.check.take().unwrap();
        if idle && self.processes.idle(check.name.as_deref()) {
            return Some((check.request, check.probes));
        }
        let detail = if check.name.is_some() {
            "该服务仍在使用中，请先结束相关操作。"
        } else {
            "仍有任务或服务正在运行，请结束相关操作后再重启。"
        };
        self.output.reject(&check.request, detail.into());
        None
    }

    pub fn retire(&mut self, name: &Value, stamp: &Value) -> Option<Retirement> {
        let name = name.as_str()?;
        let stamp = stamp.as_str()?;
        let catalog = self.directory.snapshot();
        let activation = catalog.activation(name, stamp)?.clone();
        let mut slots = Vec::new();
        let mut workers = Vec::new();
        for provider in catalog
            .runtimes()
            .into_iter()
            .filter(|p| p.activation == activation)
        {
            let key = provider.slot();
            let worker = self.workers.remove(&key);
            slots.push(RetiringSlot {
                key,
                stopped: worker.is_some(),
                resumable: provider.contract["resume"] == true,
            });
            if let Some(w) = worker {
                w.stop();
                workers.push(w);
            }
        }
        if slots.is_empty() {
            return None;
        }
        let (result, outcome) = mpsc::channel();
        let monitors = slots
            .iter()
            .filter_map(|s| self.monitors.get(&s.key))
            .filter(|m| m.activation == activation)
            .cloned()
            .collect();
        self.retiring.insert(
            name.into(),
            PendingRetirement {
                activation,
                slots,
                outcome,
            },
        );
        Some(Retirement {
            workers,
            monitors,
            result,
        })
    }
    pub fn stop_all(&self) {
        for worker in self.workers.values() {
            worker.stop();
        }
    }

    pub fn hide(&mut self) {
        for w in self
            .workers
            .values_mut()
            .filter(|w| w.provider().background)
        {
            let _ = w.probe("runtime.hide", Value::Null);
        }
    }
    fn reject(&self, req: &Request, detail: String) {
        self.output.packet(
            json!({"epoch":req.epoch,"id":req.id,"error":{"code":"notDispatched","detail":detail}}),
        );
    }
    pub fn route(&mut self, req: &Request, admission: Admission) {
        if let Err(error) = self.route_inner(req, None, admission) {
            self.reject(req, error)
        }
    }
    fn route_inner(
        &mut self,
        req: &Request,
        resolved_owner: Option<Value>,
        admission: Admission,
    ) -> Result<(), String> {
        if admission.cancel.cancelled() {
            return Ok(());
        }
        self.collect_retirements();
        let name = req.params["service"].as_str().ok_or("缺少服务名")?;
        let action = req.params["operation"]
            .as_str()
            .filter(|s| crate::domain::valid_tool_id(s))
            .ok_or("无效服务方法")?;
        let version = req.params["version"].as_u64().ok_or("缺少服务版本")?;
        let params = &req.params["params"];
        let catalog = self.directory.snapshot();
        let provider = catalog
            .serving(&admission.binding.caller, name)
            .ok_or_else(|| format!("服务 {name} 未安装、已停用或存在冲突"))?;
        let slot = provider.slot();
        if !admission.binding.current(&catalog, &provider, req) {
            return Err("服务或调用方已重新启用，请重新发起调用。".into());
        }
        if self.workers.get(&slot).is_none_or(Worker::finished)
            && let Some(reason) = provider.startup_issue(&catalog, &self.tools)
        {
            return Err(reason);
        }
        if self.workers.get(&slot).is_some_and(Worker::finished)
            || (provider.background
                && self.allow_background
                && !self
                    .background
                    .get(&slot)
                    .is_some_and(|b| b.activation == provider.activation))
        {
            self.maintain();
        }
        if self
            .background
            .get(&slot)
            .is_some_and(|b| b.activation == provider.activation && !b.accepts_calls())
        {
            return Err("后台服务正在恢复或恢复失败，请查看服务状态。".into());
        }
        if provider.version != version {
            return Err(format!("服务 {name} 版本不匹配"));
        }
        let continuing = admission.binding.continuation.as_ref();
        if let Some(scope) = continuing
            && !self.workers.get(&slot).is_some_and(|w| scope.original(w))
        {
            return Err("原任务所在的服务连接已关闭。".into());
        }
        if self.busy(&provider.activation.name)
            && !(continuing.is_some()
                && self
                    .drains
                    .get(&provider.activation.name)
                    .is_some_and(drain::Wait::allows_continuation))
        {
            return Err("服务正在停用".into());
        }
        if req.params["providerStamp"] != provider.activation.stamp
            || self
                .workers
                .get(&slot)
                .is_some_and(|w| !w.provider().same_endpoint(&provider))
        {
            return Err("服务已变化，请重试".into());
        }
        let caller = req.params["caller"].as_str().ok_or("缺少调用方")?;
        let stamp = req.params["stamp"].as_str().ok_or("缺少实例")?;
        catalog
            .with_frontend(caller, stamp, |m| {
                let registration = self
                    .monitors
                    .get(&slot)
                    .filter(|h| {
                        h.activation == provider.activation
                            && self.workers.get(&slot).is_some_and(Worker::online)
                    })
                    .and_then(|h| h.registered());
                let access = Access::new(m, &provider, registration);
                access.required().and_then(|_| access.authorize(action))
            })
            .ok_or("调用方插件已停用或内容发生变化")??;
        let spec = &provider.contract["operations"][action];
        if provider.contract["contractId"].is_string() {
            rmt_service_contract::check(&spec["params"], params)
                .map_err(|reason| format!("{name}.{action} 参数不符合契约，{reason}。"))?;
        }
        let until = deadline(req, spec)?;
        if spec["approval"]["kind"] == "prepared" {
            let scope = admission.binding.page_scope(&req.epoch);
            let Some(worker) = self.workers.get(&slot).filter(|w| w.online()) else {
                return Err("原预览服务连接已关闭。".into());
            };
            if !admission
                .prepared
                .as_ref()
                .is_some_and(|proof| proof.matches(worker.instance(), &scope, action, params))
            {
                return Err("本次操作未取得有效的原服务确认。".into());
            }
        } else if admission.prepared.is_some() {
            return Err("预览目标已变化。".into());
        }
        if spec.get("delegation").is_some() != admission.reviewed.is_some() {
            return Err("没有与当前请求匹配的委托确认。".into());
        }
        #[cfg(windows)]
        if let Some(kind) = spec["picker"].as_str() {
            return self.output.pick(req.epoch.clone(), req.id, kind == "image");
        }
        if resolved_owner.is_none()
            && let Some(authority) = spec["runAuthority"].as_str()
            && let Some(source) = catalog.legacy_runtime(authority)
            && let Some(worker) = self.workers.get_mut(&source.slot())
        {
            if self.owners.len() >= 128 {
                return Err("等待服务确认的请求过多".into());
            }
            if !catalog.runtime_enabled(worker.provider()) {
                return Err("运行归属服务已变化，请重新核对。".into());
            }
            let probe = worker.probe("runtime.owner", json!({"runId":params["runId"]}))?;
            self.owners.push(OwnerCheck {
                admission,
                authority: worker.provider().activation.clone(),
                request: req.clone(),
                probe,
                until: until.min(Instant::now() + Duration::from_millis(1200)),
            });
            return Ok(());
        }
        let Admission {
            prepared,
            cancel,
            reviewed,
            skills,
            binding,
        } = admission;
        let skills = match (req.params.get("skills"), skills) {
            (None, None) => None,
            (Some(_), Some(offer)) => Some(offer.bind(req)?),
            _ => return Err("未确认本次技能选择。".into()),
        };
        let delegation = match (spec.get("delegation"), reviewed) {
            (None, None) => None,
            (Some(_), Some(offer)) => Some(Box::new(offer.bind(req, cancel.clone())?)),
            _ => return Err("没有与当前请求匹配的委托确认。".into()),
        };
        let owner = resolved_owner
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned);
        let initialize = self
            .background
            .get(&slot)
            .filter(|_| {
                Initializer::for_provider(&catalog, &provider)
                    .is_some_and(|init| init.matches(caller, stamp, action))
            })
            .map(|b| b.attempt.clone());
        let page = Page {
            skills,
            generation: binding.generation,
            continuation: binding.continuation,
            delegation,
            cancel,
            epoch: req.epoch.clone(),
            id: req.id,
            operation: action.into(),
            caller: binding.caller,
            initialize,
        };
        let worker = if page.continuation.is_some() || prepared.is_some() {
            self.workers
                .get_mut(&slot)
                .ok_or("原任务所在的服务连接已关闭。")?
        } else {
            self.worker(provider)?
        };
        worker.issue(
            &format!("{name}.{action}"),
            params.clone(),
            owner,
            Destination::Page(page),
            until,
        )
    }
}

// Stopping a worker precedes the catalog transaction. A failed commit must
// not create a fresh opportunity to replay startup on that same revision.
struct RetiringSlot {
    key: Slot,
    stopped: bool,
    resumable: bool,
}
struct PendingRetirement {
    activation: Activation,
    slots: Vec<RetiringSlot>,
    outcome: mpsc::Receiver<bool>,
}
impl PendingRetirement {
    fn apply(&self, states: &mut HashMap<Slot, Background>, now: Instant) -> bool {
        let committed = match self.outcome.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => false,
            Ok(value) => value,
        };
        for slot in &self.slots {
            if let Some(state) = states
                .get_mut(&slot.key)
                .filter(|s| s.activation == self.activation)
            {
                if committed {
                    states.remove(&slot.key);
                } else if slot.stopped {
                    state.disconnected(slot.resumable, now);
                }
            }
        }
        true
    }
}

pub struct Retirement {
    workers: Vec<Worker>,
    monitors: Vec<Arc<health::Monitor>>,
    result: mpsc::Sender<bool>,
}
impl Retirement {
    pub fn commit<T>(mut self, publish: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        // Join the supervisors on the reload thread before persistence or publication.
        self.workers.clear();
        let result = if self
            .monitors
            .iter()
            .any(|m| m.unconfirmed.load(Ordering::Acquire))
        {
            Err("无法核实原进程组已退出，未提交停用。请完全退出工作台后重试。".into())
        } else {
            publish()
        };
        let _ = self.result.send(result.is_ok());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Hub {
        // The process group API can fail to verify termination. Retain the
        // original monitor as a real supervisor would while finishing.
        pub(crate) fn delayed_exit_failure(&self, id: &str) -> impl FnOnce() + use<> {
            let slot = self.directory.snapshot().legacy_runtime(id).unwrap().slot();
            let record = self.monitors[&slot].clone();
            move || record.unconfirmed.store(true, Ordering::Release)
        }

        // Drive the real transport with a synthetic greeting. The installed
        // fixture, its process, and all admission checks remain unchanged.
        pub(crate) fn start_fixture(&mut self, id: &str, setup: impl FnOnce(&mut Provider)) {
            let mut provider = self.directory.snapshot().legacy_runtime(id).unwrap();
            setup(&mut provider);
            self.worker(provider).unwrap();
        }
    }

    fn provider(name: &str, spec: Value) -> Provider {
        Provider::from_spec(
            Activation::sample(name, "grant"),
            Path::new("package"),
            Some("node".into()),
            &spec,
        )
        .unwrap()
    }

    #[test]
    fn retirement_only_forgets_startup_after_a_successful_catalog_commit() {
        for success in [true, false] {
            let now = Instant::now();
            let activation = Activation::sample("test", "s");
            let state = Background::new(&activation, now);
            state.attempt.dispatched();
            let key = Slot {
                package: "test".into(),
                service: "example".into(),
                major: 1,
                legacy: true,
            };
            let mut states = HashMap::from([(key.clone(), state)]);
            let (tx, outcome) = mpsc::channel();
            let pending = PendingRetirement {
                activation,
                slots: vec![RetiringSlot {
                    key: key.clone(),
                    stopped: true,
                    resumable: true,
                }],
                outcome,
            };
            assert!(!pending.apply(&mut states, now));
            tx.send(success).unwrap();
            assert!(pending.apply(&mut states, now));
            if success {
                assert!(states.is_empty());
            } else {
                assert_eq!(states[&key].method(), "runtime.resume");
                assert!(!states[&key].accepts_calls());
            }
        }
    }

    #[test]
    fn discovery_lists_only_explicit_operations_authorized_for_the_consumer() {
        let p = provider(
            "provider",
            json!({"provides":{"timer":1},"contract":{
                "requires":["timer.read"],"operations":{"list":{},"start":{"requires":["timer.write"]}}
            }}),
        );
        let mut m = json!({"uses":{"timer":1},"servicePermissions":{"timer":["timer.read"]}});
        assert_eq!(Access::new(&m, &p, None).operations(), vec!["list"]);
        m["servicePermissions"]["timer"] = json!(["timer.write"]);
        assert_eq!(Access::new(&m, &p, None).operations(), vec!["start"]);
        m["uses"]["timer"] = json!(2);
        assert!(Access::new(&m, &p, None).operations().is_empty());
    }

    #[test]
    fn executable_names_do_not_grant_service_capabilities() {
        let exe = format!("bin/engine{}", std::env::consts::EXE_SUFFIX);
        let service = provider(
            "cache-service",
            json!({
                "provides":{"cache":1},"executable":exe
            }),
        );
        let cmd = service.command().unwrap();
        assert_eq!(cmd.get_program(), service.path.join(&exe));
        assert_eq!(cmd.get_args().next().unwrap(), "--serve");
        assert!(
            cmd.get_envs()
                .all(|(key, _)| !key.to_string_lossy().starts_with("RMT_INPUT_"))
        );
        assert_eq!(
            service.hello(None).unwrap(),
            json!({
                "api":1,"service":"cache","version":1,"permissions":[],"ping":true,"providerStamp":"grant"
            })
        );
        assert!(
            service
                .task(json!({"id":"demo","source":"cache"}))
                .is_none()
        );
    }

    #[test]
    fn independent_service_process_receives_only_slots_bound_to_its_installation() {
        use std::fs;
        let home = dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rmt-inputs-{}", rmt_workbench::storage::unique()));
        let bundled = home.join("app");
        let root = home.join("plugins").join("example-service");
        fs::create_dir_all(&bundled).unwrap();
        fs::create_dir_all(&root).unwrap();
        let mut doc: Value = serde_json::from_str(include_str!(
            "../packs/examples/service-provider/plugin.json"
        ))
        .unwrap();
        let ext = &mut doc["extensions"]["local.rmt.workbench"];
        ext["requires"]["capabilities"] = json!(["services.inputs.v1"]);
        ext["runtimeService"]["permissions"] = json!(["service.inputs"]);
        ext["runtimeService"]["inputs"] = json!(["REGION", "PATH"]);
        fs::write(root.join("plugin.json"), doc.to_string()).unwrap();
        fs::write(
            root.join("server.mjs"),
            r#"
            const slots = Object.keys(process.env).filter(k=>/^RMT_(SERVICE_)?INPUT_/i.test(k))
            process.stdout.write(JSON.stringify({slots,region:process.env.RMT_INPUT_REGION}))
        "#,
        )
        .unwrap();
        let activate = || {
            let p = Catalog::load(&home, &bundled, None)
                .unwrap()
                .plugins
                .remove(0);
            assert!(!p.enabled);
            let change =
                serde_json::from_value(json!({"name":p.name,"stamp":p.stamp,"enabled":true}))
                    .unwrap();
            let (_, publisher) = Directory::open(&home);
            publisher
                .commit(
                    Catalog::load(&home, &bundled, Some(change)).unwrap(),
                    true,
                    |_| Ok(()),
                )
                .unwrap()
                .legacy_runtime("echo")
                .unwrap()
        };
        let p = activate();
        let bindings = HashMap::from([
            (
                format!("RMT_SERVICE_INPUT_{}_REGION", p.activation.stamp),
                "north",
            ),
            (
                format!("RMT_SERVICE_INPUT_{}_SECRET", p.activation.stamp),
                "private",
            ),
            (
                format!("RMT_SERVICE_INPUT_{}_PATH", "a".repeat(64)),
                "other",
            ),
            ("PATH".to_owned(), "ambient"),
        ]);
        let probe = |service: &Provider| {
            crate::plugins::validate_runtime_entry(
                &root,
                &service.activation.name,
                &service.activation.stamp,
                &home,
            )
            .unwrap();
            // Launch through the production process group. Command::output
            // attaches the child to the test runner's console on Windows.
            use std::{io::Read, process::Stdio};
            let mut child = tree::Tree::spawn(
                service
                    .command_with(|key| bindings.get(key).map(Into::into))
                    .unwrap()
                    .current_dir(&root)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped()),
            )
            .unwrap();
            let mut bytes = Vec::new();
            child
                .child
                .stdout
                .take()
                .unwrap()
                .take(4096)
                .read_to_end(&mut bytes)
                .unwrap();
            let status = child.child.wait().unwrap();
            assert!(child.reap(), "fixture group did not exit");
            assert!(status.success(), "fixture returned {status}");
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        assert_eq!(
            probe(&p),
            json!({"slots":["RMT_INPUT_REGION"],"region":"north"})
        );
        assert!(!p.hello(None).unwrap().to_string().contains("north"));
        doc["version"] = json!("2.0.0");
        fs::write(root.join("plugin.json"), doc.to_string()).unwrap();
        let revised = activate();
        assert_ne!(p.activation.stamp, revised.activation.stamp);
        assert_eq!(probe(&revised), json!({"slots":[]}));
        doc["name"] = json!("example-other");
        fs::write(root.join("plugin.json"), doc.to_string()).unwrap();
        let other = activate();
        assert_ne!(p.activation.stamp, other.activation.stamp);
        assert_eq!(probe(&other), json!({"slots":[]}));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn script_and_executable_obtain_the_same_declared_grants() {
        let storage = crate::plugins::service_storage::Storage::sample();
        for entry in [
            json!({"script":"server.mjs"}),
            json!({"executable":"bin/custom.exe"}),
        ] {
            let mut spec = json!({"provides":{"sync":1},"taskSource":"transfer","background":true,
                "permissions":["data.private","window.session","tools.catalog"]});
            spec.as_object_mut()
                .unwrap()
                .extend(entry.as_object().unwrap().clone());
            let p = provider("alternate-provider", spec);
            assert!(p.hello(None).is_err());
            let handshake = p.hello(Some(&storage)).unwrap();
            assert!(handshake.get("root").is_none());
            assert_eq!(handshake["storage"], json!(storage));
            assert!(handshake["window"].is_string());
            assert_eq!(handshake["taskSource"], "transfer");
            assert_eq!(handshake["taskIdentity"], 1);
            assert_eq!(handshake["taskAdmission"], 1);
            assert_eq!(handshake["taskIndicator"], 1);
            assert!(p.task(json!({"id":"a","runId":false})).is_none());
            assert!(p.background);
            assert!(p.task(json!({"id":"a","source":"other"})).is_none());
            assert!(p.task(json!({"id":"ext:foreign:run"})).is_none());
            assert_eq!(
                p.task(json!({"id":"a","external":true,"timeline":[1],
                "artifacts":["forged"],"count":17,"revision":42}))
                    .unwrap(),
                json!({"id":"a","source":"transfer"})
            );
        }
    }
}
