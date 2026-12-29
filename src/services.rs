//! Versioned stdio services. Plugin identity is assigned at discovery. No
//! capability from a previous connection is reused after a restart.
mod broker;
mod legacy;
mod process;
mod shortcuts;
mod tree;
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
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Debug)]
pub struct Report {
    pub instance: String,
    pub channel: mpsc::SyncSender<Value>,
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
enum Destination {
    Page(String, u64),
    Internal(mpsc::Sender<Value>),
}
impl Destination {
    fn complete(self, proxy: &Proxy, mut v: Value) {
        match self {
            Self::Page(epoch, id) => {
                v["epoch"] = epoch.into();
                v["id"] = id.into();
                send(proxy, v);
            }
            Self::Internal(tx) => {
                let _ = tx.send(v);
            }
        }
    }
}
type Pending = Arc<Mutex<HashMap<u64, (Destination, Instant)>>>;
struct Worker {
    provider: Provider,
    tree: tree::Tree,
    tx: Sender,
    pending: Pending,
    live: Arc<AtomicBool>,
    next: u64,
    proxy: Proxy,
}
impl Worker {
    fn start(p: Provider, context: &Hub) -> Result<Self, String> {
        crate::plugins::validate_runtime_entry(&p.path, &p.name, &p.stamp, &context.root)?;
        if !context.registry.runtime_enabled(&p) {
            return Err("服务已停用或提供方冲突".into());
        }
        let mut cmd = p.command()?;
        let hello = p.hello(&context.root)?;
        let mut tree = tree::Tree::new(
            cmd.current_dir(&p.path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("无法启动服务 {}，{e}", p.name))?,
        )?;
        let mut input = tree.child.stdin.take().unwrap();
        let output = tree.child.stdout.take().unwrap();
        let (tx, rx) = mpsc::sync_channel::<Value>(256);
        thread::spawn(move || {
            for msg in rx {
                if writeln!(input, "{msg}")
                    .and_then(|_| input.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        tx.send(hello).map_err(|_| "服务启动失败")?;
        let live = Arc::new(AtomicBool::new(true));
        let pending = Pending::default();
        let worker = Self {
            provider: p.clone(),
            tree,
            tx: tx.clone(),
            pending: pending.clone(),
            live: live.clone(),
            next: 1,
            proxy: context.proxy.clone(),
        };
        let proxy = context.proxy.clone();
        let epoch = context.epoch.clone();
        let registry = context.registry.clone();
        let (ready, ack) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            let mut broker = broker::Broker::new(&p);
            let review = p.contract["operations"]
                .as_object()
                .is_some_and(|ops| ops.values().any(|rule| rule["approval"].is_string()));
            let instance = rmt_workbench::storage::unique();
            let report = |data| {
                let _ = proxy.send_event(crate::host::Event::ServiceTask(Report {
                    instance: instance.clone(),
                    channel: tx.clone(),
                    data,
                }));
            };
            let mut initialized = false;
            while live.load(Ordering::Acquire) {
                let mut buf = Vec::new();
                let limit = 96 * 1024 * 1024;
                if reader
                    .by_ref()
                    .take(limit)
                    .read_until(b'\n', &mut buf)
                    .is_err()
                    || buf.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok(mut v) = serde_json::from_slice::<Value>(&buf) else {
                    break;
                };
                if !live.load(Ordering::Acquire) || !registry.runtime_enabled(&p) {
                    break;
                }
                if !initialized {
                    if v["op"] != "ready" || v["api"] != 1 || v["service"] != p.id {
                        break;
                    }
                    initialized = true;
                    let _ = ready.send(());
                    continue;
                }
                if v["op"].is_string() {
                    if v["op"] == "task" {
                        if let Some(data) = p.task(v) {
                            report(Some(data));
                        }
                    } else {
                        broker.handle(&registry, &tx, v)
                    }
                } else if let Some(id) = v["id"].as_u64() {
                    let dest = pending.lock().unwrap().remove(&id);
                    if let Some((dest, _)) = dest {
                        let msg = if let Some(err) = v["error"].as_object() {
                            json!({"error":err})
                        } else {
                            json!({"value":v["value"].take()})
                        };
                        if review {
                            crate::review::remember(&p.stamp, &msg["value"]);
                        }
                        dest.complete(&proxy, msg);
                    }
                } else if let Some(event) = v["event"].as_str()
                    && event.starts_with(&format!("{}.", p.id))
                    && event.len() < 128
                {
                    if review {
                        crate::review::remember(&p.stamp, &v["data"]);
                    }
                    let key = format!("services.event.{event}");
                    send(
                        &proxy,
                        json!({"epoch":*epoch.lock().unwrap(),"event":key,"data":v["data"]}),
                    );
                }
            }
            if p.task_source.is_some() {
                report(None)
            }
            live.store(false, Ordering::Release);
            drain(&pending, &proxy);
        });
        ack.recv_timeout(Duration::from_secs(5))
            .map_err(|_| format!("{} 握手失败", worker.provider.name))?;
        Ok(worker)
    }
    fn issue(
        &mut self,
        method: &str,
        params: Value,
        owner: Option<String>,
        dest: Destination,
        timeout: Duration,
    ) -> Result<(), String> {
        let id = self.next;
        self.next += 1;
        let mut pending = self.pending.lock().unwrap();
        if !self.live.load(Ordering::Acquire) || pending.len() >= 256 {
            return Err("服务繁忙或已断开".into());
        }
        pending.insert(id, (dest, Instant::now() + timeout));
        if self
            .tx
            .try_send(
                json!({"epoch":"runtime","id":id,"method":method,"params":params,"owner":owner}),
            )
            .is_err()
        {
            pending.remove(&id);
            return Err("服务队列已满或已断开".into());
        }
        Ok(())
    }
    fn probe(&mut self, method: &str, params: Value) -> Option<Value> {
        let (tx, rx) = mpsc::channel();
        let timeout = Duration::from_millis(1200);
        self.issue(method, params, None, Destination::Internal(tx), timeout)
            .ok()?;
        rx.recv_timeout(timeout).ok().map(|mut v| v["value"].take())
    }
    fn expire(&mut self) {
        self.pending.lock().unwrap().retain(|&id, (dest, until)| {
            if *until > Instant::now() {
                return true;
            }
            if let Destination::Page(epoch, key) = dest {
                crate::host::reply(&self.proxy, epoch, *key, Err("服务调用超时".into()));
            }
            let _ = self.tx.try_send(json!({"cancel":id}));
            false
        })
    }
}
fn drain(pending: &Pending, proxy: &Proxy) {
    for (_, (dest, _)) in pending.lock().unwrap().drain() {
        dest.complete(
            proxy,
            json!({"error":{"code":"disconnected","detail":"服务已断开"}}),
        );
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
        drain(&self.pending, &self.proxy);
        if self.tx.try_send(json!({"shutdown":true})).is_ok() {
            let deadline = Instant::now() + Duration::from_millis(600);
            while Instant::now() < deadline {
                if matches!(self.tree.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        let _ = self.tree.child.kill();
    }
}
pub struct Hub {
    processes: process::Pool,
    root: PathBuf,
    registry: Arc<Registry>,
    proxy: Proxy,
    epoch: Arc<Mutex<String>>,
    workers: HashMap<String, Worker>,
    // Background launches happen once per enabled revision. A crash must not
    // loop or replay work. A subsequent explicit call can still reconnect.
    background: HashMap<String, String>,
    allow_background: bool,
    retiring: HashMap<String, Weak<()>>,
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
        };
        hub.maintain();
        hub
    }
    pub fn process(&mut self, req: &Request) -> Result<Value, String> {
        self.processes
            .handle(&self.registry, &self.proxy, &self.root, req)
    }
    pub fn maintain(&mut self) {
        self.processes.sweep(&self.registry);
        self.retiring
            .retain(|_, pending| pending.strong_count() > 0);
        let all = self.registry.runtimes();
        self.workers.retain(|_, w| {
            w.expire();
            w.live.load(Ordering::Acquire) && self.registry.runtime_enabled(&w.provider)
        });
        if !self.allow_background {
            return;
        }
        self.background.retain(|key, stamp| {
            all.iter()
                .any(|p| p.background && p.id == *key && p.stamp == *stamp)
        });
        for p in all {
            if !p.background
                || self.retiring.contains_key(&p.name)
                || self.background.get(&p.id) == Some(&p.stamp)
                || self.registry.has_workspace(&p.id)
            {
                continue;
            }
            let key = p.id.clone();
            self.background.insert(key.clone(), p.stamp.clone());
            if self.workers.contains_key(&key) {
                continue;
            }
            match Worker::start(p, self) {
                Ok(mut worker) => {
                    let _ = worker.probe("runtime.background", Value::Null);
                    self.workers.insert(key, worker);
                }
                Err(e) => crate::journal::record(
                    "app",
                    "error",
                    "",
                    "后台服务启动失败",
                    json!({"service":key,"error":e}),
                ),
            }
        }
    }
    pub fn idle(&mut self, name: Option<&str>) -> bool {
        self.processes.idle(name)
            && self
                .workers
                .values_mut()
                // A request-only provider can be cancelled on disable. Services
                // with ongoing runs or listeners first confirm it is safe to stop.
                .filter(|w| {
                    name.is_none_or(|n| {
                        w.provider.name == n
                            && (w.provider.task_source.is_some() || w.provider.background)
                    })
                })
                .all(|w| {
                    !w.live.load(Ordering::Acquire)
                        || w.probe("runtime.idle", Value::Null) == Some(Value::Bool(true))
                })
    }
    pub fn catalog(&mut self) -> Value {
        self.maintain();
        json!(self.registry.runtimes().iter().filter(|p| !self.retiring.contains_key(&p.name)).map(|p|json!({"name":p.id,"plugin":p.name,"version":p.version,"online":self.workers.contains_key(&p.id)})).collect::<Vec<_>>())
    }
    // Hold a guard until the asynchronous catalog update has completed. During
    // that interval a late call must not relaunch the process being disabled.
    pub fn retire(&mut self, name: &Value, stamp: &Value) -> Option<Arc<()>> {
        let name = name.as_str()?;
        let stamp = stamp.as_str()?;
        self.registry.runtime_spec(name, stamp)?;
        let guard = self
            .retiring
            .get(name)
            .and_then(Weak::upgrade)
            .unwrap_or_default();
        self.retiring
            .insert(name.to_owned(), Arc::downgrade(&guard));
        self.workers.retain(|id, worker| {
            if worker.provider.name == name && worker.provider.stamp == stamp {
                self.background.remove(id);
                false
            } else {
                true
            }
        });
        Some(guard)
    }
    pub fn hide(&mut self) {
        for w in self.workers.values_mut().filter(|w| w.provider.background) {
            let _ = w.probe("runtime.hide", Value::Null);
        }
    }
    pub fn cancel(&mut self, req: &Request) {
        for w in self.workers.values_mut() {
            let mut pending = w.pending.lock().unwrap();
            pending.retain(|id, (dest, _)| {
                let Destination::Page(epoch, key) = dest else {
                    return true;
                };
                if epoch != &req.epoch || req.params["id"] != *key {
                    return true;
                }
                let _ = w.tx.try_send(json!({"cancel":id}));
                false
            });
        }
    }
    fn authorize(
        &self,
        req: &Request,
        name: &str,
        version: u64,
        method: &str,
        contract: &Value,
    ) -> Result<(), String> {
        let manifest = self.registry.frontend(
            req.params["caller"].as_str().ok_or("缺少调用方")?,
            req.params["stamp"].as_str().ok_or("缺少实例")?,
        )?;
        let m = &manifest["manifest"];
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
        let allowed = contract.is_null()
            || required.as_array().is_some_and(|scopes| {
                !scopes.is_empty() && scopes.iter().all(|s| s.as_str().is_some_and(has))
            });
        if allowed {
            Ok(())
        } else {
            Err("未授权调用该服务方法".into())
        }
    }
    pub fn route(&mut self, req: &Request) -> Result<(), String> {
        self.maintain();
        let name = req.params["service"].as_str().ok_or("缺少服务名")?;
        let action = req.params["operation"]
            .as_str()
            .filter(|s| crate::domain::valid_tool_id(s))
            .ok_or("无效服务方法")?;
        let version = req.params["version"].as_u64().ok_or("缺少服务版本")?;
        let method = format!("{name}.{action}");
        let params = &req.params["params"];
        let mut list = self
            .registry
            .runtimes()
            .into_iter()
            .filter(|p| p.id == name);
        let provider = list
            .next()
            .ok_or_else(|| format!("服务 {name} 未安装、已停用或版本不匹配"))?;
        if list.next().is_some() {
            return Err("服务名称冲突".into());
        }
        if provider.version != version {
            return Err(format!("服务 {name} 版本不匹配"));
        }
        if self.retiring.contains_key(&provider.name) {
            return Err("服务正在停用".into());
        }
        if req.params["providerStamp"] != provider.stamp
            || self
                .workers
                .get(name)
                .is_some_and(|worker| worker.provider.stamp != provider.stamp)
        {
            return Err("服务已变化，请重试".into());
        }
        self.authorize(req, name, version, action, &provider.contract)?;
        let spec = &provider.contract["operations"][action];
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
        let owner = if let Some(authority) = spec["runAuthority"].as_str() {
            self.workers
                .get_mut(authority)
                .and_then(|w| w.probe("runtime.owner", json!({"runId":params["runId"]})))
                .and_then(|v| v.as_str().map(str::to_owned))
        } else {
            None
        };
        let default_timeout = spec["timeout"].as_u64().unwrap_or(30000);
        if !self.workers.contains_key(name) {
            let w = Worker::start(provider, self)?;
            self.workers.insert(name.to_owned(), w);
        }
        let timeout = req.params["timeout"]
            .as_u64()
            .unwrap_or(default_timeout)
            .clamp(100, 1_800_000);
        self.workers.get_mut(name).unwrap().issue(
            &method,
            params.clone(),
            owner,
            Destination::Page(req.epoch.clone(), req.id),
            Duration::from_millis(timeout),
        )
    }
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
