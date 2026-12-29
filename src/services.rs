//! Versioned stdio services. Plugin identity is assigned at discovery. No
//! capability from a previous connection is reused after a restart.
mod broker;
mod control;
pub(crate) use control::TaskChannel;
mod legacy;
mod process;
mod shortcuts;
mod startup;
mod tree;
mod worker;
use crate::{
    host::{Proxy, Request, send},
    mcp::Registry,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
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
type Sender = mpsc::SyncSender<Value>;
#[derive(Clone)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub version: u64,
    pub path: PathBuf,
    pub stamp: String,
    executable: Option<String>,
    permissions: HashSet<String>,
    environment: Vec<&'static str>,
    task_source: Option<String>,
    pub background: bool,
    pub contract: Value,
    pub node: Option<PathBuf>,
}
/// Resolve only audited service inputs. Neither an entry path nor a service
/// identifier can grant access to any variable.
pub(crate) fn environment(spec: &Value) -> Result<Vec<&'static str>, String> {
    const INVALID: &str = "服务环境变量未获授权或声明无效。";
    let has = |name: &str| {
        spec["permissions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| p == name))
    };
    if !has("service.environment") {
        if spec.get("environment").is_some() {
            return Err(INVALID.into());
        }
        return Ok(if has("model.environment") {
            legacy::ENVIRONMENT.to_vec()
        } else {
            vec![]
        });
    }
    if has("model.environment") {
        return Err(INVALID.into());
    }
    let names = spec["environment"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or(INVALID)?;
    let mut allowed = vec![];
    for name in names {
        let key = legacy::ENVIRONMENT
            .iter()
            .copied()
            .find(|k| name == *k)
            .ok_or(INVALID)?;
        if allowed.contains(&key) {
            return Err(INVALID.into());
        }
        allowed.push(key);
    }
    Ok(allowed)
}

// Capability grants belong to the approved package revision. An executable
// and a script have the same wire format and the same set of possible grants.
impl Provider {
    pub(crate) fn from_spec(
        name: &str,
        stamp: &str,
        path: &Path,
        node: Option<PathBuf>,
        spec: &Value,
    ) -> Option<Self> {
        let (id, version) = spec["provides"].as_object()?.iter().next()?;
        let permissions = spec["permissions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        Some(Self {
            id: id.clone(),
            name: name.into(),
            version: version.as_u64()?,
            path: path.to_owned(),
            stamp: stamp.into(),
            executable: spec["executable"].as_str().map(str::to_owned),
            permissions,
            environment: environment(spec).ok()?,
            task_source: spec["taskSource"].as_str().map(str::to_owned),
            background: spec["background"] == true,
            contract: spec["contract"].clone(),
            node,
        })
    }
    fn command(&self) -> Result<Command, String> {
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
        for key in &self.environment {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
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
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        Ok(cmd)
    }
    fn hello(&self, root: &Path) -> Result<Value, String> {
        let mut hello = json!({"api":1,"service":self.id,"version":self.version,
            "permissions":self.permissions});
        if let Some(source) = &self.task_source {
            hello["taskSource"] = json!(source);
        }
        if self.permissions.contains("data.root") {
            hello["root"] = json!(root);
        }
        if self.permissions.contains("window.session") {
            hello["window"] = json!(crate::domain::window_session()?);
        }
        Ok(hello)
    }
    fn task(&self, mut data: Value) -> Option<Value> {
        let source = self.task_source.as_ref()?;
        let id = data["id"].as_str()?;
        if id.is_empty()
            || id.len() > 256
            || id.starts_with("ext:")
            || data.get("source").is_some_and(|s| s != source)
        {
            return None;
        }
        data["source"] = json!(source);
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
pub(crate) use startup::Initializer;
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
    probes: Vec<mpsc::Receiver<Value>>,
    until: Instant,
}
impl Check {
    fn blocks(&self, name: &str) -> bool {
        self.name.as_ref().is_none_or(|n| n == name)
    }
    fn ready(&mut self) -> Option<bool> {
        let mut failed = false;
        self.probes.retain(|rx| match rx.try_recv() {
            Ok(value) if value["value"] == true => false,
            Err(mpsc::TryRecvError::Empty) => true,
            _ => {
                failed = true;
                false
            }
        });
        if failed || Instant::now() >= self.until {
            Some(false)
        } else if self.probes.is_empty() {
            Some(true)
        } else {
            None
        }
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
    cancel: Arc<Cancellation>,
    request: Request,
    probe: mpsc::Receiver<Value>,
    until: Instant,
}

pub struct Hub {
    processes: process::Pool,
    root: PathBuf,
    registry: Arc<Registry>,
    proxy: Proxy,
    epoch: Arc<Mutex<String>>,
    workers: HashMap<String, Worker>,
    background: HashMap<String, Background>,
    allow_background: bool,
    retiring: HashMap<String, PendingRetirement>,
    check: Option<Check>,
    owners: Vec<OwnerCheck>,
    maintenance: Instant,
}
impl Hub {
    pub fn new(
        root: PathBuf,
        registry: Arc<Registry>,
        proxy: Proxy,
        epoch: Arc<Mutex<String>>,
    ) -> Self {
        let mut hub = Self {
            processes: process::Pool::default(),
            root,
            registry,
            proxy,
            epoch,
            workers: HashMap::new(),
            background: HashMap::new(),
            allow_background: !std::env::args_os().any(|v| v == "--builtin-ui"),
            retiring: HashMap::new(),
            check: None,
            owners: Vec::new(),
            maintenance: Instant::now(),
        };
        hub.maintain();
        hub
    }
    fn busy(&self, name: &str) -> bool {
        self.retiring.contains_key(name)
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
            .handle(&self.registry, &self.proxy, &self.root, req)
    }
    fn worker(&mut self, p: Provider) -> Result<&mut Worker, String> {
        let id = p.id.clone();
        if let Some(w) = self.workers.get(&id) {
            if w.provider().stamp != p.stamp || w.provider().name != p.name || !w.live() {
                return Err("服务正在替换，请重新发现".into());
            }
        } else {
            self.workers.insert(id.clone(), Worker::start(p, self)?);
        }
        Ok(self.workers.get_mut(&id).unwrap())
    }
    pub fn maintain(&mut self) {
        self.maintenance = Instant::now() + Duration::from_millis(500);
        self.processes.sweep(&self.registry);
        self.collect_retirements();
        let all = self.registry.runtimes();
        self.workers.retain(|id, w| {
            if !self.registry.runtime_enabled(w.provider()) {
                w.stop();
            }
            if !w.finished() {
                return true;
            }
            let p = w.provider();
            if let Some(state) = self.background.get_mut(id).filter(|b| b.stamp == p.stamp) {
                state.disconnected(p.contract["resume"] == true, Instant::now());
            }
            false
        });
        if !self.allow_background {
            return;
        }
        self.background.retain(|key, b| {
            all.iter()
                .any(|p| p.background && p.id == *key && p.stamp == b.stamp)
        });
        for p in all {
            if !p.background || self.busy(&p.name) {
                continue;
            }
            let key = p.id.clone();
            let waiting = self.registry.initializer(&p).is_some();
            // An old worker may still be closing its pipes. Do not consume the
            // one startup opportunity before the new provider can accept it.
            if self
                .workers
                .get(&key)
                .is_some_and(|w| !w.live() || w.provider().stamp != p.stamp)
            {
                continue;
            }
            let now = Instant::now();
            let state = self
                .background
                .entry(key.clone())
                .or_insert_with(|| Background::new(&p.stamp, now));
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
                    Destination::Background(attempt),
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
                    json!({"service":key,"error":error}),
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
        let result = (|| {
            if self.check.is_some()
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
                if name
                    .as_ref()
                    .is_some_and(|n| p.name != *n || (!p.background && p.task_source.is_none()))
                {
                    continue;
                }
                if w.live() {
                    probes.push(w.probe("runtime.idle", Value::Null)?);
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
            Err(e) => crate::host::reply(&self.proxy, &request.epoch, request.id, Err(e)),
        }
    }
    pub fn wait(&self) -> Duration {
        let delay = self.maintenance.saturating_duration_since(Instant::now());
        if self.check.is_some() || !self.owners.is_empty() {
            delay.min(Duration::from_millis(10))
        } else {
            delay
        }
    }
    pub fn poll(&mut self) -> Option<Request> {
        if Instant::now() >= self.maintenance {
            self.maintain()
        }
        let owners = std::mem::take(&mut self.owners);
        for probe in owners {
            if probe.cancel.cancelled() {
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
            if let Err(error) = self.route_inner(&probe.request, Some(value), probe.cancel) {
                self.reject(&probe.request, error)
            }
        }
        let idle = self.check.as_mut()?.ready()?;
        let check = self.check.take().unwrap();
        if idle && self.processes.idle(check.name.as_deref()) {
            return Some(check.request);
        }
        let detail = if check.name.is_some() {
            "请先结束该服务的任务与录制。"
        } else {
            "仍有任务、录制或对话进行中，请结束后再重启。"
        };
        crate::host::reply(
            &self.proxy,
            &check.request.epoch,
            check.request.id,
            Err(detail.into()),
        );
        None
    }

    pub fn catalog(&mut self, request: &Request) -> Result<Value, String> {
        self.maintain();
        let providers = self.registry.runtimes();
        let describe = |manifest: Option<&Value>| {
            Value::Array(providers.iter().filter(|p|!self.retiring.contains_key(&p.name))
                .filter_map(|p|{
                    let mut info=json!({"name":p.id,"plugin":p.name,"version":p.version,
                        "online":self.workers.get(&p.id).is_some_and(|w|w.online()&&w.provider().stamp==p.stamp)});
                    if let Some(state) = self.background.get(&p.id).filter(|b| b.stamp == p.stamp) {
                        info["background"] = json!(state.status());
                    }
                    if let Some(m)=manifest {
                        if m["requiresServices"][&p.id]!=p.version && m["uses"][&p.id]!=p.version{return None}
                        info["stamp"]=json!(p.stamp);
                        info["operations"]=json!(operations(m,p));
                    }
                    Some(info)
                }).collect())
        };
        if request.params.get("caller").is_none() {
            return Ok(describe(None));
        }
        let caller = request.params["caller"].as_str().ok_or("缺少调用方")?;
        let stamp = request.params["stamp"].as_str().ok_or("缺少实例")?;
        self.registry
            .with_frontend(caller, stamp, |m| describe(Some(m)))
            .ok_or_else(|| "调用方插件已停用或内容发生变化".into())
    }
    pub fn retire(&mut self, name: &Value, stamp: &Value) -> Option<Retirement> {
        let name = name.as_str()?;
        let stamp = stamp.as_str()?;
        let spec = self.registry.runtime_spec(name, stamp)?;
        let service = spec["provides"].as_object()?.keys().next()?.clone();
        let worker = self
            .workers
            .extract_if(|_, w| w.provider().name == name && w.provider().stamp == stamp)
            .next()
            .map(|(_, w)| {
                w.stop();
                w
            });
        let (result, outcome) = mpsc::channel();
        self.retiring.insert(
            name.into(),
            PendingRetirement {
                service,
                stamp: stamp.into(),
                stopped: worker.is_some(),
                resumable: spec["contract"]["resume"] == true,
                outcome,
            },
        );
        Some(Retirement { worker, result })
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
        send(
            &self.proxy,
            json!({"epoch":req.epoch,"id":req.id,"error":{"code":"notDispatched","detail":detail}}),
        );
    }
    pub fn route(&mut self, req: &Request, cancel: Arc<Cancellation>) {
        if let Err(error) = self.route_inner(req, None, cancel) {
            self.reject(req, error)
        }
    }
    fn route_inner(
        &mut self,
        req: &Request,
        resolved_owner: Option<Value>,
        cancel: Arc<Cancellation>,
    ) -> Result<(), String> {
        if cancel.cancelled() {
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
        let provider = self
            .registry
            .runtime(name)
            .ok_or_else(|| format!("服务 {name} 未安装、已停用或存在冲突"))?;
        if self.workers.get(name).is_some_and(Worker::finished)
            || (provider.background
                && self.allow_background
                && !self
                    .background
                    .get(name)
                    .is_some_and(|b| b.stamp == provider.stamp))
        {
            self.maintain();
        }
        if self
            .background
            .get(name)
            .is_some_and(|b| b.stamp == provider.stamp && !b.accepts_calls())
        {
            return Err("后台服务正在恢复或恢复失败，请查看服务状态。".into());
        }
        if provider.version != version {
            return Err(format!("服务 {name} 版本不匹配"));
        }
        if self.busy(&provider.name) {
            return Err("服务正在停用".into());
        }
        if req.params["providerStamp"] != provider.stamp
            || self.workers.get(name).is_some_and(|w| {
                w.provider().stamp != provider.stamp || w.provider().name != provider.name
            })
        {
            return Err("服务已变化，请重试".into());
        }
        let caller = req.params["caller"].as_str().ok_or("缺少调用方")?;
        let stamp = req.params["stamp"].as_str().ok_or("缺少实例")?;
        self.registry
            .with_frontend(caller, stamp, |m| {
                authorize(m, name, version, action, &provider.contract)
            })
            .ok_or("调用方插件已停用或内容发生变化")??;
        let spec = &provider.contract["operations"][action];
        let until = deadline(req, spec)?;
        #[cfg(windows)]
        if let Some(kind) = spec["picker"].as_str() {
            return self
                .proxy
                .send_event(crate::host::Event::FilePicker(
                    req.epoch.clone(),
                    req.id,
                    kind == "image",
                ))
                .map_err(|_| "窗口已关闭".into());
        }
        if resolved_owner.is_none()
            && let Some(authority) = spec["runAuthority"].as_str()
            && let Some(worker) = self.workers.get_mut(authority)
        {
            if self.owners.len() >= 128 {
                return Err("等待服务确认的请求过多".into());
            }
            let probe = worker.probe("runtime.owner", json!({"runId":params["runId"]}))?;
            self.owners.push(OwnerCheck {
                cancel,
                request: req.clone(),
                probe,
                until: until.min(Instant::now() + Duration::from_millis(1200)),
            });
            return Ok(());
        }
        let owner = resolved_owner
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned);
        let initialize = self
            .background
            .get(name)
            .filter(|_| {
                self.registry
                    .initializer(&provider)
                    .is_some_and(|init| init.matches(caller, stamp, action))
            })
            .map(|b| b.attempt.clone());
        let page = Page {
            cancel,
            epoch: req.epoch.clone(),
            id: req.id,
            write: spec["write"] == true,
            caller: caller.into(),
            stamp: stamp.into(),
            initialize,
        };
        self.worker(provider)?.issue(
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
struct PendingRetirement {
    service: String,
    stamp: String,
    stopped: bool,
    resumable: bool,
    outcome: mpsc::Receiver<bool>,
}
impl PendingRetirement {
    fn apply(&self, states: &mut HashMap<String, Background>, now: Instant) -> bool {
        let committed = match self.outcome.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => false,
            Ok(value) => value,
        };
        if let Some(state) = states
            .get_mut(&self.service)
            .filter(|s| s.stamp == self.stamp)
        {
            if committed {
                states.remove(&self.service);
            } else if self.stopped {
                state.disconnected(self.resumable, now);
            }
        }
        true
    }
}

pub struct Retirement {
    worker: Option<Worker>,
    result: mpsc::Sender<bool>,
}
impl Retirement {
    pub fn finish(&mut self) {
        // Called by the reload thread before it publishes a new catalog.
        drop(self.worker.take());
    }
    pub fn complete(self, committed: bool) {
        let _ = self.result.send(committed);
    }
}

fn authorize(
    m: &Value,
    name: &str,
    version: u64,
    method: &str,
    contract: &Value,
) -> Result<(), String> {
    if m["requiresServices"][name] != version && m["uses"][name] != version {
        return Err("未声明服务或版本不匹配".into());
    }
    let has = |scope: &str| {
        m["servicePermissions"][name]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == scope))
    };
    let required = contract["operations"][method]
        .get("requires")
        .unwrap_or(&contract["requires"]);
    if contract.is_null()
        || required.as_array().is_some_and(|scopes| {
            !scopes.is_empty() && scopes.iter().all(|s| s.as_str().is_some_and(has))
        })
    {
        Ok(())
    } else {
        Err("未授权调用该服务方法".into())
    }
}

// Discovery describes declared operations only. The actual request is always
// re-authorized against the installed provider and the current consumer.
fn operations<'a>(manifest: &Value, p: &'a Provider) -> Vec<&'a str> {
    p.contract["operations"]
        .as_object()
        .into_iter()
        .flat_map(|ops| ops.keys())
        .filter(|op| authorize(manifest, &p.id, p.version, op, &p.contract).is_ok())
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(name: &str, spec: Value) -> Provider {
        Provider::from_spec(
            name,
            "grant",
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
            let state = Background::new("s", now);
            state.attempt.dispatched();
            let mut states = HashMap::from([("example".into(), state)]);
            let (tx, outcome) = mpsc::channel();
            let pending = PendingRetirement {
                service: "example".into(),
                stamp: "s".into(),
                stopped: true,
                resumable: true,
                outcome,
            };
            assert!(!pending.apply(&mut states, now));
            tx.send(success).unwrap();
            assert!(pending.apply(&mut states, now));
            if success {
                assert!(states.is_empty());
            } else {
                assert_eq!(states["example"].method(), "runtime.resume");
                assert!(!states["example"].accepts_calls());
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
        assert_eq!(operations(&m, &p), vec!["list"]);
        m["servicePermissions"]["timer"] = json!(["timer.write"]);
        assert_eq!(operations(&m, &p), vec!["start"]);
        m["uses"]["timer"] = json!(2);
        assert!(operations(&m, &p).is_empty());
    }

    #[test]
    fn declared_environment_can_only_narrow_the_legacy_grant() {
        let mut spec =
            json!({"permissions":["service.environment"],"environment":["RMT_AI_MODEL"]});
        assert_eq!(environment(&spec).unwrap(), ["RMT_AI_MODEL"]);
        for invalid in [
            json!(null),
            json!([]),
            json!(["PATH"]),
            json!(["RMT_AI_MODEL", "RMT_AI_MODEL"]),
        ] {
            spec["environment"] = invalid;
            assert!(environment(&spec).is_err());
        }
        assert!(environment(&json!({"environment":["RMT_AI_MODEL"]})).is_err());
        assert_eq!(
            environment(&json!({"permissions":["model.environment"]})).unwrap(),
            legacy::ENVIRONMENT
        );
    }

    #[test]
    fn executable_names_do_not_grant_service_capabilities() {
        let root = Path::new("profile");
        let exe = format!("bin/engine{}", std::env::consts::EXE_SUFFIX);
        let service = provider(
            "rmt-macro-service",
            json!({
                "provides":{"macro":1},"executable":exe
            }),
        );
        let cmd = service.command().unwrap();
        assert_eq!(cmd.get_program(), service.path.join(&exe));
        assert_eq!(cmd.get_args().next().unwrap(), "--serve");
        assert!(cmd.get_envs().all(|(key, _)| key != "RMT_AI_API_KEY"));
        assert_eq!(
            service.hello(root).unwrap(),
            json!({
                "api":1,"service":"macro","version":1,"permissions":[]
            })
        );
        assert!(
            service
                .task(json!({"id":"demo","source":"macro"}))
                .is_none()
        );
    }

    #[test]
    fn script_and_executable_obtain_the_same_declared_grants() {
        let root = Path::new("profile");
        for entry in [
            json!({"script":"server.mjs"}),
            json!({"executable":"bin/custom.exe"}),
        ] {
            let mut spec = json!({"provides":{"ai":1},"taskSource":"chat","background":true,
                "permissions":["data.root","window.session","tools.catalog"]});
            spec.as_object_mut()
                .unwrap()
                .extend(entry.as_object().unwrap().clone());
            let p = provider("alternate-provider", spec);
            let handshake = p.hello(root).unwrap();
            assert_eq!(handshake["root"], json!(root));
            assert!(handshake["window"].is_string());
            assert_eq!(handshake["taskSource"], "chat");
            assert!(p.background);
            assert!(p.task(json!({"id":"a","source":"macro"})).is_none());
            assert!(p.task(json!({"id":"ext:foreign:run"})).is_none());
            assert_eq!(
                p.task(json!({"id":"a","external":true,"timeline":[1],
                "artifacts":["forged"],"count":17,"revision":42}))
                    .unwrap(),
                json!({"id":"a","source":"chat"})
            );
        }
    }
}
