//! One local supervisor per canonical data root. All routing state belongs to
//! this event loop. A pending request never holds a registry or process borrow.
use crate::{
    Fault, Result, capabilities,
    config::*,
    manifest::*,
    packages::{self, Package, Registry},
    platform,
    session::exclusive,
    storage,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
use tokio::{task::spawn_local, time::timeout};
use workbench_sdk::wire;
const _: () = assert!(EXTENSION_PROTOCOL == workbench_sdk::PROTOCOL as usize);
pub(crate) mod peer;
mod process;
mod registry;
mod routes;
mod tasks;
use peer::{Peer, WINDOW_LIMIT, duration};
use process::Worker;
use tasks::{Finished, Flow, Task};

#[derive(Clone)]
enum Owner {
    Window(String),
    Native(String, String),
}
struct Window {
    peer: Rc<Peer>,
    paused: bool,
}
struct Failure {
    count: usize,
    at: Instant,
    key: String,
}
#[derive(Default)]
struct Hub {
    root: PathBuf,
    registry: RefCell<Registry>,
    windows: RefCell<BTreeMap<String, Window>>,
    starts: RefCell<BTreeMap<String, Rc<tokio::sync::Mutex<()>>>>,
    started: RefCell<BTreeSet<String>>,
    workers: RefCell<BTreeMap<String, Rc<Worker>>>,
    failures: RefCell<BTreeMap<String, Failure>>,
    surfaces: RefCell<BTreeMap<String, (String, String, String, String)>>,
    history: RefCell<std::collections::VecDeque<Finished>>,
    flows: RefCell<BTreeMap<String, Flow>>,
    catalog: RefCell<registry::Catalog>,
    storage_gates: RefCell<BTreeMap<String, Rc<tokio::sync::Mutex<()>>>>,
    settings_gate: tokio::sync::Mutex<()>,
    settings_revision: Cell<u64>,
    warnings: RefCell<Vec<Fault>>,
    tasks: RefCell<BTreeMap<String, Task>>,
    edges: RefCell<BTreeMap<(String, String), usize>>,
    service_sequences: RefCell<BTreeMap<(String, String), u64>>,
    progress_pending: Cell<bool>,
    progress: RefCell<BTreeSet<String>>,
    updating: Cell<bool>,
    frozen: RefCell<BTreeSet<String>>,
    manual: RefCell<BTreeSet<String>>,
    registry_revision: Cell<u64>,
    status_revision: Cell<u64>,
    shutting: Cell<bool>,
}

impl Hub {
    fn broadcast(&self, method: &str, p: Value) {
        for w in self.windows.borrow().values() {
            if !w.paused || method == "registry.changed" {
                let _ = w.peer.notify(method, p.clone());
            }
        }
    }
    fn status(&self, win: &str) -> Value {
        let mut result = json!({});
        for (k, f) in self.failures.borrow().iter() {
            result[k] = json!({"state":"packageFailed","count":f.count,"error":f.key,"suspended":f.count>=FAILURES_LIMIT});
        }
        for (id, w) in self.workers.borrow().iter() {
            result[id] = json!({"state":if w.ready.get(){"packageActive"}else{"packageLoading"},"pid":w.pid,"reason":w.reason,"diagnostics":w.diagnostics.borrow().clone(),"trace":w.peer.diagnostics()});
        }
        for (handle, t) in self.tasks.borrow().iter() {
            if !t.visible(win) || !result[&t.owner].is_object() {
                continue;
            }
            result[&t.owner]["tasks"][handle] = t.summary();
        }
        result
    }
    fn report(&self) {
        let rev = self.status_revision.get() + 1;
        self.status_revision.set(rev);
        for (win, w) in self.windows.borrow().iter().filter(|(_, w)| !w.paused) {
            let _ = w.peer.notify(
                "runtime.status",
                json!({"revision":rev,"status":self.status(win)}),
            );
        }
    }
    fn report_progress(self: &Rc<Self>, owner: &str) {
        self.progress.borrow_mut().insert(owner.into());
        if self.progress_pending.replace(true) {
            return;
        }
        let hub = self.clone();
        spawn_local(async move {
            tokio::time::sleep(duration(PROGRESS_MS)).await;
            hub.progress_pending.set(false);
            let owners = hub.progress.take();
            let revision = hub.status_revision.get() + 1;
            hub.status_revision.set(revision);
            for (win, w) in hub.windows.borrow().iter().filter(|(_, w)| !w.paused) {
                let mut changes = json!({});
                for id in &owners {
                    changes[id] = json!({});
                }
                for (key, t) in hub.tasks.borrow().iter() {
                    if owners.contains(&t.owner) && t.visible(win) {
                        changes[&t.owner][key] = t.summary();
                    }
                }
                let _ = w.peer.notify(
                    "runtime.progress",
                    json!({"revision":revision,"changes":changes}),
                );
            }
        });
    }
    fn snapshot(&self, win: &str) -> Result<Value> {
        let mut v = packages::describe(&self.registry.borrow(), &self.warnings.borrow());
        v["registryRevision"] = json!(self.registry_revision.get());
        v["statusRevision"] = json!(self.status_revision.get());
        v["status"] = self.status(win);
        Ok(v)
    }
    fn auto(self: &Rc<Self>) {
        if !self.windows.borrow().values().any(|w| !w.paused) {
            return;
        }
        let ids: Vec<_> = self
            .registry
            .borrow()
            .iter()
            .filter(|(id, p)| {
                p.live()
                    && p.allows("startup")
                    && !self.workers.borrow().contains_key(*id)
                    && !self.started.borrow().contains(*id)
                    && !self.manual.borrow().contains(*id)
                    && !self.failures.borrow().contains_key(*id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.started.borrow_mut().insert(id.clone());
            let hub = self.clone();
            spawn_local(async move {
                let _ = hub.worker(&id, "startup").await;
            });
        }
    }
    async fn update(self: &Rc<Self>, p: &Value) -> Result<Value> {
        let id = string(p, "id")?;
        if self.updating.replace(true) {
            return Err("stateBusy".into());
        }
        let affected = packages::affect(&self.registry.borrow(), id);
        let tx = storage::unique();
        let mut stopped = BTreeSet::new();
        let result = self.commit(p, &tx, &affected, &mut stopped).await;
        for target in &stopped {
            self.started.borrow_mut().remove(target);
        }
        self.frozen.borrow_mut().clear();
        self.updating.set(false);
        let revision = self.registry_revision.get() + 1;
        self.registry_revision.set(revision);
        self.broadcast("window.resume",json!({"transaction":tx,"stopped":stopped,"revision":revision,"committed":result.is_ok()}));
        self.broadcast("registry.changed", json!({"revision":revision}));
        self.auto();
        result
    }
    async fn prepare(&self, affected: &BTreeSet<String>, transaction: &str) -> Result<()> {
        let mut pending = vec![];
        for window in self.windows.borrow().values().filter(|w| !w.paused) {
            let peer = window.peer.clone();
            let ids = affected.clone();
            let tx = transaction.to_owned();
            pending.push(spawn_local(async move {
                peer.call(
                    "window.prepare",
                    json!({"ids":ids,"transaction":tx}),
                    WORKER_TIMEOUT,
                )
                .await
            }));
        }
        let mut result = Ok(());
        for answer in pending {
            match answer.await {
                Ok(Ok(Value::Bool(true))) => {}
                Ok(Ok(_)) => result = Err("packageDirty".into()),
                Ok(Err(e)) => result = Err(e),
                Err(_) => result = Err("disconnected".into()),
            }
        }
        result
    }
    async fn commit(
        self: &Rc<Self>,
        p: &Value,
        transaction: &str,
        affected: &BTreeSet<String>,
        stopped: &mut BTreeSet<String>,
    ) -> Result<Value> {
        let id = string(p, "id")?;

        if self
            .registry
            .borrow()
            .get(id)
            .map(|pkg| pkg.revision.as_str())
            != p["revision"].as_str()
        {
            return Err("packageChanged".into());
        }
        if p["action"] == "install" {
            let release: packages::Release =
                serde_json::from_value(p["release"].clone()).map_err(|_| "packageInvalid")?;
            let root = self.root.clone();
            tokio::task::spawn_blocking(move || release.verify(&root))
                .await
                .map_err(|_| "ioError")??;
        }
        self.preflight(id, p).await?;
        if self.registry.borrow().get(id).is_some_and(|pkg| pkg.live()) {
            *self.frozen.borrow_mut() = affected.clone();
            self.prepare(affected, transaction).await?;
            stopped.extend(affected.iter().cloned());
            let mut stopping = vec![];
            for target in affected {
                let target = target.clone();
                let hub = self.clone();
                stopping.push(spawn_local(
                    async move { hub.stop(&target, "change").await },
                ));
            }
            let mut outcome = Ok(());
            for stop in stopping {
                if let Err(e) = stop.await.unwrap_or_else(|_| Err("disconnected".into())) {
                    outcome = Err(e)
                }
            }
            outcome?;
        }
        let gate = self.storage_gate(id);
        let _drain = gate.lock().await;
        let root = self.root.clone();
        let data = p.clone();
        let (registry, result) =
            tokio::task::spawn_blocking(move || packages::change(&root, &data))
                .await
                .map_err(|_| "ioError")??;
        self.catalog
            .borrow_mut()
            .update(&self.registry.borrow(), &registry);
        *self.registry.borrow_mut() = registry;
        for target in affected {
            self.failures.borrow_mut().remove(target);
            self.started.borrow_mut().remove(target);
            self.starts.borrow_mut().remove(target);
        }
        if p["action"] == "remove" || p["action"] == "enable" {
            self.manual.borrow_mut().remove(id);
        }
        for w in self.workers.borrow().values() {
            let _ = w
                .peer
                .notify("registry.changed", json!({"affected":affected}));
        }
        self.report();
        Ok(result)
    }
    async fn session<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + 'static>(
        self: Rc<Self>,
        mut stream: S,
        secret: String,
    ) {
        let Ok(Ok(hello)) = timeout(
            duration(WORKER_TIMEOUT),
            wire::read(&mut stream, MESSAGE_LIMIT),
        )
        .await
        else {
            return;
        };
        if hello["method"] != "window.connect"
            || hello["params"]["secret"] != secret
            || self.shutting.get()
        {
            return;
        }
        let paused = hello["params"]["paused"] != false;
        let Some(id) = hello["params"]["identity"].as_str().map(str::to_owned) else {
            return;
        };
        if self.windows.borrow().contains_key(&id) || id.len() > 128 || id.is_empty() {
            return;
        }
        if wire::write(
            &mut stream,
            &wire::result("connect", json!({"window":id})),
            MESSAGE_LIMIT,
        )
        .await
        .is_err()
        {
            return;
        }
        let (rx, tx) = tokio::io::split(stream);
        let peer = Peer::new(tx, WINDOW_LIMIT);
        self.windows.borrow_mut().insert(
            id.clone(),
            Window {
                peer: peer.clone(),
                paused,
            },
        );
        if !paused {
            let _ = peer.notify("window.freeze", json!({"ids":self.frozen.borrow().clone()}));
            self.auto()
        }
        peer.serve(rx, self.clone(), Owner::Window(id.clone()))
            .await;
        self.windows.borrow_mut().remove(&id);
        let surfaces: Vec<_> = self
            .surfaces
            .borrow()
            .iter()
            .filter(|(_, (_, win, _, _))| win == &id)
            .map(|(k, _)| k.clone())
            .collect();
        for s in surfaces {
            self.unmount(&id, &s);
        }
        let tasks: Vec<_> = self
            .tasks
            .borrow()
            .iter()
            .filter(|(_, t)| t.window.as_ref() == Some(&id) && !t.shared)
            .map(|(k, _)| k.clone())
            .collect();
        for t in tasks {
            let hub = self.clone();
            spawn_local(async move {
                hub.orphan(t).await;
            });
        }
    }
}
pub fn serve(root: &Path) -> Result<()> {
    let root = dunce::canonicalize(root)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("extension-host.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    packages::recover(&root)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    tokio::task::LocalSet::new().block_on(&runtime, run(root))
}
async fn run(root: PathBuf) -> Result<()> {
    let name = packages::token()?;
    let secret = packages::token()?;
    let mut listener = platform::transport::Listener::bind(&root, &name)?;
    let endpoint = root.join("extension-host.json");
    let hub = {
        let _lock = exclusive(&root)?;
        let (registry, warnings) = packages::discover(&root)?;
        let catalog = registry::Catalog::new(&registry);
        storage::write(
            &endpoint,
            &serde_json::to_vec(&json!({"name":name,"secret":secret})).unwrap(),
        )?;
        Rc::new(Hub {
            root,
            registry: RefCell::new(registry),
            catalog: RefCell::new(catalog),
            warnings: RefCell::new(warnings),
            ..Default::default()
        })
    };
    let mut tick = tokio::time::interval(duration(POLL_LIMIT));
    let mut alive = Instant::now();
    let mut connected = false;
    loop {
        tokio::select! {
            Ok(socket) = listener.accept() => {
                spawn_local(hub.clone().session(socket,secret.clone()));
            },
            _ = tick.tick() => {
                hub.trim_history();
                let active = hub.windows.borrow().values().any(|w| !w.paused);
                if active && hub.registry.borrow().values().any(Package::live) {
                    alive = Instant::now();
                    connected = true;
                }
                if hub.updating.get() {continue}
                let grace = if connected {POLL_LIMIT} else {WORKER_TIMEOUT};
                if alive.elapsed() >= duration(grace) {break}
                hub.expire();
            }
        }
    }
    hub.shutting.set(true);
    let ids: Vec<_> = hub.workers.borrow().keys().cloned().collect();
    let mut stops = vec![];
    for id in ids {
        let h = hub.clone();
        stops.push(spawn_local(async move {
            let _ = h.stop(&id, "exit").await;
        }))
    }
    for t in stops {
        let _ = t.await;
    }
    let _ = fs::remove_file(endpoint);
    Ok(())
}
