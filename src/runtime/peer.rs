use super::*;
use std::collections::HashMap;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot},
    time::timeout,
};
use workbench_sdk::wire;

pub const WINDOW_LIMIT: usize = MANIFEST_LIMIT * (PACKAGE_COUNT + 8);
pub fn duration(ms: usize) -> Duration {
    Duration::from_millis(ms as u64)
}

pub struct Peer {
    tx: mpsc::Sender<Value>,
    control: mpsc::Sender<Value>,
    pending: RefCell<HashMap<String, oneshot::Sender<Value>>>,
    pub closed: Cell<bool>,
    shutdown: tokio::sync::Notify,
    limit: usize,
    trace: Option<RefCell<std::collections::VecDeque<String>>>,
}
impl Peer {
    pub fn new<W: AsyncWrite + Unpin + 'static>(mut output: W, limit: usize) -> Rc<Self> {
        let (tx, mut rx) = mpsc::channel(WORKER_QUEUE);
        let (control, mut priority) = mpsc::channel(WORKER_QUEUE);
        let link = Rc::new(Self {
            tx,
            control,
            pending: RefCell::default(),
            closed: Cell::new(false),
            shutdown: tokio::sync::Notify::new(),
            limit,
            trace: (limit == MESSAGE_LIMIT
                && std::env::var_os("RMT_WORKBENCH_TRACE").is_some_and(|s| s == "1"))
            .then(RefCell::default),
        });
        let weak = Rc::downgrade(&link);
        tokio::task::spawn_local(async move {
            loop {
                let msg = tokio::select! {biased;msg=priority.recv()=>msg,msg=rx.recv()=>msg};
                let Some(msg) = msg else { break };
                if !matches!(
                    timeout(
                        duration(WORKER_TIMEOUT),
                        wire::write(&mut output, &msg, limit)
                    )
                    .await,
                    Ok(Ok(()))
                ) {
                    if let Some(peer) = weak.upgrade() {
                        peer.close()
                    }
                    break;
                }
            }
        });
        link
    }
    pub fn diagnostics(&self) -> Vec<String> {
        self.trace
            .as_ref()
            .map(|trace| trace.borrow().iter().cloned().collect())
            .unwrap_or_default()
    }
    fn record(&self, direction: &str, v: &Value) {
        let Some(trace) = &self.trace else { return };
        let mut rows = trace.borrow_mut();
        if rows.len() >= WORKER_QUEUE {
            rows.pop_front();
        }
        let method = v["method"].as_str().unwrap_or(if v.get("error").is_some() {
            "error"
        } else {
            "result"
        });
        let name: String = method
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '$' | '/' | '_'))
            .take(64)
            .collect();
        rows.push_back(format!("{direction} {name}"));
    }
    pub fn close(&self) {
        self.closed.set(true);
        self.shutdown.notify_one();
        self.pending.borrow_mut().clear()
    }
    fn send(&self, msg: Value, priority: bool) -> Result<()> {
        if self.closed.get() {
            return Err("disconnected".into());
        }
        if serde_json::to_vec(&msg).unwrap().len() > self.limit {
            return Err("stateTooLarge".into());
        }
        self.record("→", &msg);
        (if priority { &self.control } else { &self.tx })
            .try_send(msg)
            .map_err(|_| "stateBusy".into())
    }
    pub async fn read<R: AsyncRead + Unpin>(&self, input: &mut R) -> std::io::Result<Value> {
        if self.closed.get() {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        tokio::select! {
            _=self.shutdown.notified()=>Err(std::io::ErrorKind::BrokenPipe.into()),
            result=wire::read(input,self.limit)=>result
        }
    }
    pub fn notify(&self, method: &str, p: Value) -> Result<()> {
        let control = matches!(
            method,
            "registry.changed"
                | "window.resume"
                | "task.finish"
                | "task.unknown"
                | "runtime.crash"
                | "runtime.stopped"
                | "runtime.retry"
                | "service.invalidated"
                | "surface.close"
                | "settings.committed"
                | "settings.changed"
                | "window.freeze"
        );
        let result = self.send(wire::notify(method, p), control);
        if result.is_err()
            && (control
                || self.limit == WINDOW_LIMIT
                || method == "service.event"
                || method == "surface.update")
        {
            self.close()
        }
        result
    }
    pub fn reply(&self, id: &str, out: Result<Value>) {
        let response = match out {
            Ok(v) => wire::result(id, v),
            Err(e) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":e.code,"data":e.detail}})
            }
        };
        if self.send(response, true).is_err()
            && self.send(wire::error(id, "resultUnknown"), true).is_err()
        {
            self.close()
        }
    }
    pub fn accept(&self, v: &Value) -> bool {
        self.record("←", v);
        if v.get("method").is_some() {
            return false;
        }
        if let Some(ch) = self
            .pending
            .borrow_mut()
            .remove(v["id"].as_str().unwrap_or(""))
        {
            let _ = ch.send(v.clone());
        }
        true
    }
    pub async fn call(&self, method: &str, p: Value, ms: usize) -> Result<Value> {
        if self.pending.borrow().len() >= WORKER_QUEUE {
            return Err("stateBusy".into());
        }
        let id = storage::unique();
        let (tx, rx) = oneshot::channel();
        self.send(
            wire::request(&id, method, p),
            matches!(method, "deactivate" | "window.prepare"),
        )?;
        self.pending.borrow_mut().insert(id.clone(), tx);
        let wait = timeout(duration(ms), rx).await;
        self.pending.borrow_mut().remove(&id);
        let v = match wait {
            Ok(Ok(v)) => v,
            Ok(Err(_)) => return Err("resultUnknown".into()),
            Err(_) => {
                let _ = self.send(wire::notify("$/cancelRequest", json!({"id":id})), true);
                return Err("hostTimeout".into());
            }
        };
        if let Some(key) = v["error"]["message"].as_str() {
            // Do not let a peer invent host diagnostics or silently erase a known fault.
            let code = [
                "resultUnknown",
                "taskLimit",
                "taskConflict",
                "serviceUnavailable",
                "snapshotQuota",
                "packageDirty",
                "packageChanged",
                "packageConflict",
                "packageInvalid",
                "packageProtocol",
                "packageDisabled",
                "packageDamaged",
                "packageMismatch",
                "packagePaused",
                "packageTooLarge",
                "packagePlatform",
                "packageLimit",
                "permissionDenied",
                "permissionInvalid",
                "activationCycle",
                "extensionMissing",
                "cancelled",
                "stateBusy",
                "hostTimeout",
                "stateTooLarge",
                "workerCount",
                "packageFailed",
                "runtimeEntry",
                "ioError",
                "denied",
                "notFound",
                "diskFull",
                "invalid",
                "disconnected",
            ]
            .into_iter()
            .find(|s| *s == key);
            let detail = if code.is_some() {
                v["error"]["data"].as_str()
            } else {
                Some(key)
            };
            return Err(Fault {
                code: code.unwrap_or("extensionError"),
                detail: detail.map(|s| s.chars().take(256).collect()),
            });
        }
        Ok(v["result"].clone())
    }
    pub(super) async fn serve<R: AsyncRead + Unpin>(
        self: Rc<Self>,
        mut input: R,
        hub: Rc<Hub>,
        owner: Owner,
    ) {
        let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(WORKER_QUEUE));
        while let Ok(v) = self.read(&mut input).await {
            if self.closed.get() {
                break;
            }
            if self.accept(&v) {
                continue;
            }
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                if let Some(id) = v["id"].as_str() {
                    self.reply(id, Err("stateBusy".into()))
                }
                continue;
            };
            let (hub, peer, owner) = (hub.clone(), self.clone(), owner.clone());
            tokio::task::spawn_local(async move {
                let _permit = permit;
                let outcome = hub
                    .dispatch(
                        &owner,
                        v["method"].as_str().unwrap_or(""),
                        v["params"].clone(),
                    )
                    .await;
                if let Some(id) = v["id"].as_str() {
                    peer.reply(id, outcome)
                }
            });
        }
        self.close();
    }
}
