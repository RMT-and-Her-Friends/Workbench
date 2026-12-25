//! A window owns one multiplexed connection. Only a normal window can elect
//! a supervisor. The recovery UI never starts an extension.
use crate::{
    Fault, Result,
    config::*,
    manifest::*,
    packages, platform,
    runtime::peer::{Peer, WINDOW_LIMIT, duration},
    session::exclusive,
    storage,
    upload::Upload,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, RwLock},
    time::Instant,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::spawn_local,
    time::timeout,
};
use workbench_sdk::wire;

struct Mount {
    root: PathBuf,
    release: packages::Release,
    cache: std::sync::Mutex<Files>,
}
type AssetsByToken = BTreeMap<String, (String, Arc<Mount>)>;
#[derive(Clone, Default)]
pub struct Assets(Arc<RwLock<AssetsByToken>>);
impl Assets {
    pub fn clear(&self) {
        if let Ok(mut entries) = self.0.write() {
            entries.clear()
        }
    }
    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        let (token, name) = path.strip_prefix('/')?.split_once('/')?;
        if !name.starts_with("ui/") && !name.starts_with("assets/") {
            return None;
        }
        let mount = self.0.read().ok()?.get(token)?.1.clone();
        let mut cache = mount.cache.lock().ok()?;
        if let Some(file) = cache.get(name) {
            return Some(file.clone());
        }
        let data = mount.release.read(&mount.root, name).ok()?;
        if cache.values().map(Vec::len).sum::<usize>() + data.len() <= ASSET_CACHE_LIMIT {
            cache.insert(name.to_owned(), data.clone());
        }
        Some(data)
    }
}
type Output = Arc<dyn Fn(Value) + Send + Sync>;
pub struct Request {
    pub id: u64,
    pub method: String,
    pub params: Value,
}
struct Window {
    root: PathBuf,
    upload: tokio::sync::Mutex<Option<Upload>>,
    identity: String,
    paused: bool,
    assets: Assets,
    output: Output,
    peer: RefCell<Option<Rc<Peer>>>,
    connecting: tokio::sync::Mutex<()>,
    questions: RefCell<BTreeMap<String, oneshot::Sender<bool>>>,
}
pub fn start(root: PathBuf, paused: bool, assets: Assets, output: Output) -> mpsc::Sender<Request> {
    let (tx, rx) = mpsc::channel::<Request>(HOST_QUEUE);
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        if !paused
            && let Ok(lock) = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(root.join("extension-host.lock"))
            && lock.try_lock().is_ok()
            && let Err(e) = packages::recover(&root)
        {
            output(json!({"event":"recovery.failed","data":e}));
        }
        let window = Rc::new(Window {
            upload: Default::default(),
            identity: storage::unique(),
            root,
            paused,
            assets,
            output,
            peer: RefCell::default(),
            connecting: tokio::sync::Mutex::new(()),
            questions: RefCell::default(),
        });
        tokio::task::LocalSet::new().block_on(&rt, window.serve(rx));
    });
    tx
}
impl Window {
    async fn serve(self: Rc<Self>, mut rx: mpsc::Receiver<Request>) {
        let mut poll = tokio::time::interval(duration(POLL_LIMIT));
        let stamp = || {
            fs::metadata(self.root.join("extensions"))
                .and_then(|m| m.modified())
                .ok()
        };
        let mut last = stamp();
        let slots = Arc::new(tokio::sync::Semaphore::new(HOST_QUEUE));
        loop {
            tokio::select! {
                req = rx.recv() => {
                    let Some(req)=req else{break};
                    let w = self.clone();
                    let permit = slots.clone().try_acquire_owned();
                    spawn_local(async move {
                        let id = req.id;
                        let result = match permit {
                            Ok(_guard) => w.handle(req.method,req.params).await,
                            Err(_) => Err("stateBusy".into())
                        };
                        (w.output)(match result {
                            Ok(v) => json!({"id":id,"value":v}),
                            Err(e) => json!({"id":id,"error":e})
                        });
                    });
                }
                _ = poll.tick() => {
                    if rx.is_closed() { break }
                    if self.peer.borrow().is_none() {
                        let current = stamp();
                        if last != current {
                            self.emit("registry.changed", Value::Null);
                            last = current;
                        }
                    }
                }
            }
        }
    }
    fn emit(&self, event: &str, data: Value) {
        (self.output)(json!({"event":event,"data":data}))
    }
    async fn attach(self: &Rc<Self>) -> Result<Rc<Peer>> {
        let bytes = storage::read(&self.root.join("extension-host.json"), MESSAGE_LIMIT)?;
        let info: Value = serde_json::from_slice(&bytes).map_err(|_| "disconnected")?;
        let name = string(&info, "name")?;
        if name.len() != 32
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Err("disconnected".into());
        }
        let mut stream = platform::transport::connect(&self.root, name).await?;
        wire::write(
            &mut stream,
            &wire::request(
                "connect",
                "window.connect",
                json!({"secret":info["secret"],"paused":self.paused,"identity":self.identity}),
            ),
            MESSAGE_LIMIT,
        )
        .await?;
        let reply = wire::read(&mut stream, MESSAGE_LIMIT).await?;
        if !reply["result"]["window"].is_string() {
            return Err("disconnected".into());
        }
        let (mut input, output) = tokio::io::split(stream);
        let peer = Peer::new(output, WINDOW_LIMIT);
        *self.peer.borrow_mut() = Some(peer.clone());
        let w = self.clone();
        let reader = peer.clone();
        spawn_local(async move {
            while let Ok(v) = reader.read(&mut input).await {
                if reader.accept(&v) {
                    continue;
                }
                let method = v["method"].as_str().unwrap_or("");
                if method == "window.prepare" {
                    let (tx, rx) = oneshot::channel();
                    let k = storage::unique();
                    w.questions.borrow_mut().insert(k.clone(), tx);
                    w.emit(method, json!({"key":k,"ids":v["params"]["ids"],"transaction":v["params"]["transaction"]}));
                    let (window, link) = (w.clone(), reader.clone());
                    spawn_local(async move {
                        let ok =
                            matches!(timeout(duration(WORKER_TIMEOUT), rx).await, Ok(Ok(true)));
                        window.questions.borrow_mut().remove(&k);
                        link.reply(v["id"].as_str().unwrap_or(""), Ok(json!(ok)));
                    });
                } else {
                    w.emit(method, v["params"].clone());
                }
            }
            reader.close();
            w.peer.borrow_mut().take();
            w.emit("runtime.disconnected", Value::Null);
            tokio::time::sleep(duration(POLL_LIMIT)).await;
            w.emit("registry.changed", Value::Null);
        });
        Ok(peer)
    }
    async fn connect(self: &Rc<Self>, required: bool) -> Result<Option<Rc<Peer>>> {
        let _sync = self.connecting.lock().await;
        if let Some(peer) = self.peer.borrow().clone() {
            return Ok(Some(peer));
        }
        let start = Instant::now();
        let mut launched = false;
        loop {
            if let Ok(Ok(peer)) = timeout(duration(LOCK_MS), self.attach()).await {
                return Ok(Some(peer));
            }
            if start.elapsed() >= duration(WORKER_TIMEOUT) {
                return Err("disconnected".into());
            }
            if !launched {
                let lock = fs::File::options()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .open(self.root.join("extension-host.lock"))?;
                if lock.try_lock().is_ok() {
                    if self.paused || !required {
                        return Ok(None);
                    }
                    let mut cmd = std::process::Command::new(std::env::current_exe()?);
                    platform::background(&mut cmd);
                    let mut child = cmd
                        .arg("--extension-host")
                        .env("RMT_WORKBENCH_HOME", &self.root)
                        .spawn()?;
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    launched = true;
                }
            }
            tokio::time::sleep(duration(LOCK_RETRY_MS)).await;
        }
    }
    async fn assets(&self, p: &Value) -> Result<Value> {
        let root = self.root.clone();
        let id = string(p, "id")?.to_owned();
        let pkg = tokio::task::spawn_blocking(move || {
            let _lock = exclusive(&root)?;
            packages::lookup(&root, &id)
        })
        .await
        .map_err(|_| "ioError")??;
        if !pkg.live() || pkg.revision != p["revision"] {
            return Err("packageDisabled".into());
        }
        let view = items(pkg.m(), "pages")
            .iter()
            .chain(items(pkg.m(), "views"))
            .find(|d| d["id"] == p["view"])
            .ok_or("permissionDenied")?;
        let path = string(view, "ui")?;
        let existing = self
            .assets
            .0
            .read()
            .map_err(|_| "stateBusy")?
            .values()
            .find(|(revision, _)| revision == &pkg.revision)
            .map(|(_, files)| files.clone());
        let files = existing.unwrap_or_else(|| {
            Arc::new(Mount {
                root: self.root.clone(),
                release: pkg.current.clone(),
                cache: Default::default(),
            })
        });
        let token = packages::token()?;
        self.assets
            .0
            .write()
            .map_err(|_| "stateBusy")?
            .insert(token.clone(), (pkg.revision.clone(), files));
        Ok(json!({"token":token,"path":path}))
    }
    async fn upload(&self, method: &str, p: Value) -> Result<Value> {
        let mut guard = self.upload.lock().await;
        if method == "upload.begin" {
            let folder = p["folder"] == true;
            let root = self.root.clone();
            let upload = tokio::task::spawn_blocking(move || Upload::new(&root, folder))
                .await
                .map_err(|_| "ioError")??;
            let token = upload.token.clone();
            *guard = Some(upload);
            return Ok(json!(token));
        }
        if guard.as_ref().is_none_or(|u| u.token != p["upload"]) {
            return Err("packageChanged".into());
        }
        let mut upload = guard.take().unwrap();
        if method == "upload.abort" {
            return Ok(Value::Null);
        }
        let inspect = method == "upload.inspect";
        let (next, result) = tokio::task::spawn_blocking(move || {
            let v = if inspect {
                upload.inspect()?
            } else {
                upload.chunk(&p)?;
                Value::Null
            };
            Ok::<_, Fault>((upload, v))
        })
        .await
        .map_err(|_| "ioError")??;
        *guard = Some(next);
        Ok(result)
    }
    async fn handle(self: &Rc<Self>, method: String, mut params: Value) -> Result<Value> {
        if method == "disable.next" && self.paused {
            packages::defer_disable(&self.root, &params)?;
            return Ok(Value::Null);
        }
        match method.as_str() {
            "window.answer" => {
                if let Some(tx) = self.questions.borrow_mut().remove(string(&params, "key")?) {
                    let _ = tx.send(params["ok"] == true);
                }
                return Ok(Value::Null);
            }
            "surface.assets" if !self.paused && platform::surface_base().is_some() => {
                return self.assets(&params).await;
            }
            "upload.begin" | "upload.chunk" | "upload.inspect" | "upload.abort" => {
                return self.upload(&method, params).await;
            }
            "surface.release" => {
                self.assets
                    .0
                    .write()
                    .map_err(|_| "stateBusy")?
                    .remove(string(&params, "token")?);
                return Ok(Value::Null);
            }
            "packages" | "changePackage" => {}
            _ if self.paused => return Err("packagePaused".into()),
            _ => {}
        }
        if self.paused
            && method == "changePackage"
            && !matches!(
                params["action"].as_str(),
                Some("remove" | "disable" | "install" | "rollback")
            )
        {
            return Err("packagePaused".into());
        }
        if method == "packages" && self.peer.borrow().is_none() {
            let local = packages::snapshot(&self.root)?;
            if self.paused
                || !items(&local, "items")
                    .iter()
                    .any(|p| p["enabled"] == true && p["blocked"].is_null())
            {
                return Ok(local);
            }
        }
        let mut stage_guard = None;
        if method == "changePackage" && params["action"] == "install" {
            let root = self.root.clone();
            if !params["upload"].is_string() {
                return Err("packageInvalid".into());
            }
            let ready = {
                let mut slot = self.upload.lock().await;
                if slot.as_ref().is_none_or(|u| u.token != params["upload"]) {
                    return Err("packageChanged".into());
                }
                slot.take().and_then(|u| u.ready).ok_or("packageInvalid")?
            };
            let (next, hold) = tokio::task::spawn_blocking(move || {
                let hold = packages::stage(&root, &mut params, ready)?;
                Ok::<_, Fault>((params, hold))
            })
            .await
            .map_err(|_| "ioError")??;
            stage_guard = Some(hold);
            params = next;
        }
        let staged = if params["action"] == "install" {
            serde_json::from_value::<packages::Release>(params["release"].clone()).ok()
        } else {
            None
        };
        let result = self.submit(method, params).await;
        drop(stage_guard);
        if let (Some(release), Err(fault)) = (staged, &result)
            && !matches!(fault.code, "hostTimeout" | "disconnected" | "resultUnknown")
        {
            packages::discard_staged(&self.root, &release);
        }
        result
    }
    async fn submit(self: &Rc<Self>, method: String, params: Value) -> Result<Value> {
        let required = method != "changePackage" || params["action"] == "enable";
        if let Some(peer) = self.connect(required).await? {
            peer.call(
                &method,
                params,
                if method == "changePackage" {
                    CLOSE_TIMEOUT_MS * 2
                } else {
                    WORKER_TIMEOUT * 3
                },
            )
            .await
        } else if method == "changePackage" {
            let lock = fs::File::options()
                .read(true)
                .write(true)
                .open(self.root.join("extension-host.lock"))?;
            lock.try_lock().map_err(|_| "stateBusy")?;
            packages::change(&self.root, &params).map(|(_, v)| v)
        } else {
            Err("disconnected".into())
        }
    }
}
