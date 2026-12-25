use super::*;
use std::process::Stdio;
use tokio::{io::AsyncReadExt, process::Command, sync::Notify};
pub(super) struct Worker {
    pub peer: Rc<Peer>,
    pub generation: String,
    pub ready: Cell<bool>,
    pub stopping: Cell<bool>,
    pub reason: String,
    pub pid: u32,
    pub seen: Cell<Instant>,
    pub subscriptions: RefCell<BTreeSet<String>>,
    pub diagnostics: RefCell<Vec<String>>,
    pub busy: Cell<usize>,
    wake: Notify,
    kill: Notify,
    done: Cell<bool>,
}
impl Worker {
    pub async fn request(&self, method: &str, p: Value) -> Result<Value> {
        if !self.ready.get() || self.stopping.get() {
            return Err("cancelled".into());
        }
        self.busy.set(self.busy.get() + 1);
        let result = self.peer.call(method, p, WORKER_TIMEOUT).await;
        self.busy.set(self.busy.get() - 1);
        self.seen.set(Instant::now());
        result
    }
}
impl Hub {
    fn failed(&self, id: &str, reason: &str) {
        let mut f = self.failures.borrow_mut();
        let n = f.get(id).map_or(1, |f| f.count + 1);
        f.insert(
            id.into(),
            Failure {
                count: n,
                at: Instant::now(),
                key: reason.to_owned(),
            },
        );
        drop(f);
        self.report()
    }
    fn launch(self: &Rc<Self>, id: &str, reason: &str) -> Result<Rc<Worker>> {
        let reg = self.registry.borrow();
        let pkg = reg.get(id).filter(|p| p.live()).ok_or("packageDisabled")?;
        let path = string(&pkg.m()["runtime"]["entries"], &target())?;

        let dir = pkg.current.location(&self.root)?;
        let mut cmd = Command::new(dir.join(path));
        platform::extension_child(cmd.as_std_mut());
        let mut child = cmd
            .kill_on_drop(true)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let tree = platform::transport::protect(&child)?;
        let stdout = child.stdout.take().ok_or("runtimeEntry")?;
        let mut stderr = child.stderr.take().ok_or("runtimeEntry")?;
        let peer = Peer::new(child.stdin.take().ok_or("runtimeEntry")?, MESSAGE_LIMIT);
        let w = Rc::new(Worker {
            peer: peer.clone(),
            generation: packages::token()?,
            reason: reason.to_owned(),
            pid: child.id().ok_or("runtimeEntry")?,
            ready: Cell::new(false),
            stopping: Cell::new(false),
            seen: Cell::new(Instant::now()),
            wake: Notify::new(),
            kill: Notify::new(),
            done: Cell::new(false),
            subscriptions: RefCell::default(),
            diagnostics: RefCell::default(),
            busy: Cell::new(0),
        });
        self.workers.borrow_mut().insert(id.into(), w.clone());
        let hub = self.clone();
        let id = id.to_owned();
        let run = w.clone();
        let init = json!({"protocol":EXTENSION_PROTOCOL,"hostApi":workbench_sdk::HOST_API,"id":id,"version":pkg.m()["version"],"grants":pkg.grants,"reason":reason,"messageLimit":MESSAGE_LIMIT,"queue":WORKER_QUEUE,"timeout":WORKER_TIMEOUT});
        spawn_local(async move {
            let diagnostics = run.clone();
            let logs = spawn_local(async move {
                let mut buffer = [0; 4096];
                while let Ok(n) = stderr.read(&mut buffer).await {
                    if n == 0 {
                        break;
                    }
                    // Diagnostics expose counts only. Arbitrary stderr may contain user data.
                    let mut d = diagnostics.diagnostics.borrow_mut();
                    if d.len() >= WORKER_QUEUE {
                        d.remove(0);
                    }
                    d.push(format!("stderr {n} B"));
                }
            });
            let owner = Owner::Native(id.clone(), run.generation.clone());
            let read_hub = hub.clone();
            let reader = peer.clone();
            let mut input = spawn_local(async move { reader.serve(stdout, read_hub, owner).await });
            let handshake = async {
                let v = peer.call("initialize", init, WORKER_TIMEOUT).await?;
                if v["protocol"] != EXTENSION_PROTOCOL || v["id"] != id {
                    return Err(Fault::from("packageProtocol"));
                }
                peer.call("activate", json!({}), WORKER_TIMEOUT).await?;
                Ok(())
            };
            let mut failure = "disconnected";
            tokio::select! {
                result = handshake => match result {
                    Ok(()) => {
                        run.ready.set(true);
                        run.wake.notify_waiters();
                        hub.report();
                        tokio::select! {
                            _ = child.wait() => {},
                            _ = &mut input => {},
                            _ = run.kill.notified() => {}
                        }
                    }
                    Err(e) => failure = e.code
                },
                _ = run.kill.notified() => {}
            }
            peer.close();
            input.abort();
            logs.abort();
            let _ = child.kill().await;
            let _ = child.wait().await;
            drop(tree);
            run.done.set(true);
            run.wake.notify_waiters();
            hub.workers.borrow_mut().remove(&id);
            hub.surfaces
                .borrow_mut()
                .retain(|_, (ext, _, _, _)| ext != &id);
            let lost: Vec<_> = hub
                .tasks
                .borrow()
                .iter()
                .filter(|(_, t)| t.owner == id)
                .map(|(k, _)| k.clone())
                .collect();
            for key in lost {
                hub.end_task(&key, "unknown")
            }
            hub.catalog.borrow().invalidate(&hub, &id, &run.generation);

            if !run.stopping.get() {
                if run.seen.get().elapsed() >= duration(IDLE_LIMIT) {
                    hub.failures.borrow_mut().remove(&id);
                }
                hub.failed(&id, failure);
                hub.broadcast("runtime.crash", json!({"id":id,"reason":failure}));
            } else {
                hub.report()
            }
            hub.service_sequences
                .borrow_mut()
                .retain(|(owner, _), _| owner != &id);
        });
        self.report();
        Ok(w)
    }
    pub(super) async fn worker(self: &Rc<Self>, id: &str, reason: &str) -> Result<Rc<Worker>> {
        if self.manual.borrow().contains(id) && matches!(reason, "startup" | "recovery") {
            return Err("cancelled".into());
        }
        if self.shutting.get() || self.frozen.borrow().contains(id) {
            return Err("stateBusy".into());
        }
        let gate = self
            .starts
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .clone();
        let _guard = gate.lock().await;
        if self.shutting.get() || self.frozen.borrow().contains(id) {
            return Err("stateBusy".into());
        }
        let active = self.workers.borrow().get(id).cloned();
        let w = if let Some(w) = active {
            w
        } else {
            if self.workers.borrow().len() >= MAX_WORKERS {
                return Err("workerCount".into());
            }
            if self.failures.borrow().get(id).is_some_and(|f| {
                f.count >= FAILURES_LIMIT || f.at.elapsed() < duration(BACKOFF_LIMIT * f.count)
            }) {
                return Err("packageFailed".into());
            }
            // Verify only the selected executable, off the router thread. Re-check
            // the generation after yielding so an update cannot activate an old entry.
            let (root, package) = (
                self.root.clone(),
                self.registry
                    .borrow()
                    .get(id)
                    .filter(|p| p.live())
                    .cloned()
                    .ok_or("packageDisabled")?,
            );
            let revision = package.revision.clone();
            let checked = tokio::task::spawn_blocking(move || {
                let path = string(&package.m()["runtime"]["entries"], &target())?;
                package.current.read(&root, path).map(|_| ())
            })
            .await
            .map_err(|_| "ioError")?;
            if self.shutting.get()
                || self.frozen.borrow().contains(id)
                || !self
                    .registry
                    .borrow()
                    .get(id)
                    .is_some_and(|p| p.live() && p.revision == revision)
            {
                return Err("packageChanged".into());
            }
            if let Err(e) = checked {
                self.failed(id, e.code);
                return Err(e);
            }
            if self.workers.borrow().len() >= MAX_WORKERS {
                return Err("workerCount".into());
            }
            match self.launch(id, reason) {
                Ok(w) => w,
                Err(e) => {
                    self.failed(id, e.code);
                    return Err(e);
                }
            }
        };
        drop(_guard);
        if !w.ready.get() {
            timeout(duration(WORKER_TIMEOUT * 2), w.wake.notified())
                .await
                .map_err(|_| "hostTimeout")?;
        }
        if self.frozen.borrow().contains(id) {
            return Err("stateBusy".into());
        }
        if !w.ready.get() || w.done.get() || w.stopping.get() {
            return Err("packageFailed".into());
        }
        Ok(w)
    }
    pub(super) async fn stop(self: &Rc<Self>, id: &str, reason: &str) -> Result<()> {
        let running = self.workers.borrow().get(id).cloned();
        if let Some(w) = running {
            if !w.stopping.replace(true) {
                if w.ready.get() {
                    let _ = w
                        .peer
                        .call("deactivate", json!({"reason":reason}), STOP_LIMIT)
                        .await;
                }
                w.kill.notify_one();
            }
            timeout(duration(STOP_LIMIT * 2), async {
                while !w.done.get() {
                    w.wake.notified().await
                }
            })
            .await
            .map_err(|_| "hostTimeout")?;
        }
        Ok(())
    }
    pub(super) fn expire(self: &Rc<Self>) {
        let retry: Vec<_> =
            self.failures
                .borrow()
                .iter()
                .filter(|(id, f)| {
                    !self.manual.borrow().contains(*id)
                        && f.count < FAILURES_LIMIT
                        && f.at.elapsed() >= duration(BACKOFF_LIMIT * f.count)
                        && !self.workers.borrow().contains_key(*id)
                        && self.registry.borrow().get(*id).is_some_and(|p| {
                            p.live() && p.allows("startup") && p.allows("resident")
                        })
                })
                .map(|(id, _)| id.clone())
                .collect();
        if self.windows.borrow().values().any(|w| !w.paused) {
            for id in retry {
                let h = self.clone();
                spawn_local(async move {
                    let _ = h.worker(&id, "recovery").await;
                });
            }
        }
        for (id, w) in self.workers.borrow().iter() {
            if !w.ready.get()
                || w.stopping.get()
                || w.busy.get() != 0
                || w.seen.get().elapsed() < duration(IDLE_LIMIT)
                || self
                    .registry
                    .borrow()
                    .get(id)
                    .is_some_and(|p| p.allows("resident"))
            {
                continue;
            }
            if self.tasks.borrow().values().any(|t| t.owner == *id)
                || self
                    .surfaces
                    .borrow()
                    .values()
                    .any(|(owner, _, _, _)| owner == id)
            {
                continue;
            }
            let h = self.clone();
            let id = id.clone();
            spawn_local(async move {
                let _ = h.stop(&id, "idle").await;
            });
        }
    }
}
