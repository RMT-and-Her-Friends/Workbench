//! One supervisor per provider. The host never waits for a cold start or
//! writes to a pipe. A call becomes "sent" only when the pipe writer takes
//! ownership, so cancellation during startup can discard it without replay.
use super::*;
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) struct Page {
    pub cancel: Arc<Cancellation>,
    pub epoch: String,
    pub id: u64,
    pub write: bool,
    pub caller: String,
    pub stamp: String,
    pub initialize: Option<Arc<startup::Attempt>>,
}
pub(super) enum Destination {
    Page(Page),
    Internal(mpsc::Sender<Value>),
    Background(Arc<startup::Attempt>),
}
impl Destination {
    fn complete(self, proxy: &Proxy, mut message: Value) {
        match self {
            Self::Page(page) => {
                if page.cancel.cancelled() {
                    return;
                }
                if message.get("error").is_none()
                    && let Some(marker) = page.initialize
                {
                    marker.complete(&message);
                }
                message["epoch"] = page.epoch.into();
                message["id"] = page.id.into();
                send(proxy, message);
            }
            Self::Internal(tx) => {
                let _ = tx.send(message);
            }
            Self::Background(attempt) => {
                attempt.complete(&message);
                if let Some(error) = message.get("error") {
                    crate::journal::record(
                        "app",
                        "error",
                        "",
                        "后台服务初始化失败",
                        json!({"code":error["code"]}),
                    );
                }
            }
        }
    }
}
// A missing result is ambiguous, even for a method that normally returns
// null. Only the host can attest that a request never entered the pipe.
fn service_reply(mut message: Value) -> Option<Value> {
    let fields = message.as_object_mut()?;
    if let Some(error) = fields.remove("error").filter(|e| !e.is_null()) {
        let code = error.get("code")?.as_str()?;
        if code.is_empty()
            || code == "notDispatched"
            || fields.get("value").is_some_and(|v| !v.is_null())
        {
            return None;
        }
        fields.clear();
        fields.insert("error".into(), error);
    } else {
        fields.get("value")?;
        fields.retain(|key, _| key == "value");
    }
    Some(message)
}

struct Flight {
    dest: Destination,
    until: Instant,
    sent: bool,
}
impl Flight {
    fn cancelled(&self) -> bool {
        matches!(&self.dest,Destination::Page(page) if page.cancel.cancelled())
    }
    fn error(&self, code: &str, detail: &str) -> Value {
        let code = if !self.sent {
            "notDispatched"
        } else if matches!(&self.dest,Destination::Page(p) if p.write) {
            "writeUnknown"
        } else {
            code
        };
        json!({"error":{"code":code,"detail":detail}})
    }
    fn fail(self, proxy: &Proxy, code: &str, detail: &str) {
        let error = self.error(code, detail);
        self.dest.complete(proxy, error)
    }
}

type Pending = Mutex<HashMap<u64, Flight>>;
struct Connection {
    provider: Provider,
    tx: Sender,
    pending: Pending,
    controls: Arc<control::Controls>,
    live: AtomicBool,
    online: AtomicBool,
    wake: SyncSender<()>,
    proxy: Proxy,
    registry: Arc<Registry>,
    epoch: Arc<Mutex<String>>,
}

impl Connection {
    fn wake(&self) {
        let _ = self.wake.try_send(());
    }
    fn stop(&self) {
        self.controls.close();
        self.live.store(false, Ordering::Release);
        self.wake()
    }
    fn drain(&self, detail: &str) {
        self.stop();
        let mut pending = std::mem::take(&mut *self.pending.lock().unwrap());
        for (_, flight) in pending.drain() {
            flight.fail(&self.proxy, "disconnected", detail);
        }
    }
    fn expire(&self, now: Instant) -> Duration {
        let mut wait = Duration::from_secs(30);
        let expired = {
            let mut pending = self.pending.lock().unwrap();
            pending
                .extract_if(|_, flight| {
                    if flight.cancelled() || flight.until <= now {
                        return true;
                    }
                    wait = wait.min(flight.until - now);
                    false
                })
                .collect::<Vec<_>>()
        };
        for (id, flight) in expired {
            if flight.sent {
                self.controls.cancel(id);
            }
            flight.fail(&self.proxy, "hostTimeout", "服务调用超时");
        }
        wait
    }
    fn dispatchable(&self, id: u64) -> bool {
        // Never hold the pending lock across a catalog lookup. Cancellation
        // and expiration must still be able to remove this call during reload.
        let caller = {
            let pending = self.pending.lock().unwrap();
            match pending.get(&id).map(|f| &f.dest) {
                None => return false,
                Some(Destination::Page(page)) => {
                    Some((page.caller.clone(), page.stamp.clone(), page.epoch.clone()))
                }
                Some(_) => None,
            }
        };
        if !self.registry.runtime_enabled(&self.provider) {
            self.stop();
            return false;
        }
        let stale = caller.is_some_and(|(name, stamp, epoch)| {
            self.registry.with_frontend(&name, &stamp, |_| ()).is_none()
                || *self.epoch.lock().unwrap() != epoch
        });
        let mut pending = self.pending.lock().unwrap();
        if !self.live.load(Ordering::Acquire) {
            return false;
        }
        let Some(flight) = pending.get_mut(&id) else {
            return false;
        };
        if flight.cancelled() {
            pending.remove(&id);
            return false;
        }
        if stale || flight.until <= Instant::now() {
            let flight = pending.remove(&id).unwrap();
            drop(pending);
            flight.fail(
                &self.proxy,
                "hostTimeout",
                if stale {
                    "调用方已停用或发生变化"
                } else {
                    "服务调用在派发前超时"
                },
            );
            return false;
        }
        match &flight.dest {
            Destination::Background(attempt) => attempt.dispatched(),
            Destination::Page(Page {
                initialize: Some(attempt),
                ..
            }) => attempt.dispatched(),
            _ => {}
        }
        flight.sent = true;
        true
    }
    fn write(self: Arc<Self>, mut input: std::process::ChildStdin, rx: Receiver<Value>) {
        'writing: for msg in rx {
            if !self.live.load(Ordering::Acquire) && msg["shutdown"] != true {
                break;
            }
            while let Some(control) = self.controls.next() {
                if writeln!(input, "{control}")
                    .and_then(|_| input.flush())
                    .is_err()
                {
                    break 'writing;
                }
            }
            if msg.is_null() {
                continue;
            }
            if msg["epoch"] == "runtime"
                && let Some(id) = msg["id"].as_u64()
                && !self.dispatchable(id)
            {
                continue;
            }
            if writeln!(input, "{msg}")
                .and_then(|_| input.flush())
                .is_err()
                || msg["shutdown"] == true
            {
                break;
            }
        }
        self.stop();
    }

    fn read(self: Arc<Self>, output: std::process::ChildStdout) {
        let p = &self.provider;
        let mut reader = BufReader::new(output);
        let mut broker = broker::Broker::new(p);
        let review = p.contract["operations"]
            .as_object()
            .is_some_and(|ops| ops.values().any(|rule| rule["approval"].is_string()));
        let instance = rmt_workbench::storage::unique();
        let report = |data| {
            let _ = self
                .proxy
                .send_event(crate::host::Event::ServiceTask(Report {
                    instance: instance.clone(),
                    channel: TaskChannel::Service(self.controls.clone()),
                    data,
                }));
        };
        while self.live.load(Ordering::Acquire) {
            let mut buf = Vec::new();
            if reader
                .by_ref()
                .take(96 * 1024 * 1024)
                .read_until(b'\n', &mut buf)
                .is_err()
                || buf.last() != Some(&b'\n')
            {
                break;
            }
            let Ok(v) = serde_json::from_slice::<Value>(&buf) else {
                break;
            };
            if !self.live.load(Ordering::Acquire) || !self.registry.runtime_enabled(p) {
                break;
            }
            if !self.online.load(Ordering::Acquire) {
                if v["op"] != "ready" || v["api"] != 1 || v["service"] != p.id {
                    break;
                }
                self.online.store(true, Ordering::Release);
                self.wake();
                continue;
            }
            if v["op"].is_string() {
                if v["op"] == "task" {
                    if let Some(data) = p.task(v) {
                        report(Some(data));
                    }
                } else {
                    if !broker.handle(&self.registry, &self.tx, &self.controls, v) {
                        break;
                    }
                }
            } else if let Some(id) = v["id"].as_u64() {
                let flight = {
                    let mut pending = self.pending.lock().unwrap();
                    if !pending.get(&id).is_some_and(|f| f.sent) {
                        continue;
                    }
                    pending.remove(&id).unwrap()
                };
                if flight.cancelled() {
                    continue;
                }
                if flight.until <= Instant::now() {
                    flight.fail(&self.proxy, "hostTimeout", "服务调用超时");
                    continue;
                }
                let Some(msg) = service_reply(v) else {
                    flight.fail(&self.proxy, "serviceProtocol", "服务未返回有效的调用结果");
                    continue;
                };
                if review {
                    crate::review::remember(&p.stamp, &msg["value"]);
                }
                flight.dest.complete(&self.proxy, msg);
            } else if let Some(event) = v["event"].as_str()
                && event.starts_with(&format!("{}.", p.id))
                && event.len() < 128
            {
                if review {
                    crate::review::remember(&p.stamp, &v["data"]);
                }
                send(
                    &self.proxy,
                    json!({"epoch":*self.epoch.lock().unwrap(),
                    "event":format!("services.event.{event}"),"providerStamp":p.stamp,"data":v["data"]}),
                );
            }
        }
        self.stop();
        if p.task_source.is_some() {
            report(None)
        }
    }

    fn supervise(
        self: &Arc<Self>,
        root: &Path,
        rx: Receiver<Value>,
        wake: Receiver<()>,
    ) -> Result<(), String> {
        let p = &self.provider;
        crate::plugins::validate_runtime_entry(&p.path, &p.name, &p.stamp, root)?;
        if !self.live.load(Ordering::Acquire) || !self.registry.runtime_enabled(p) {
            return Err("服务已停用或提供方冲突".into());
        }
        let hello = p.hello(root)?;
        let mut tree = tree::Tree::new(
            p.command()?
                .current_dir(&p.path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("无法启动服务 {}，{e}", p.name))?,
        )?;
        let mut input = tree.child.stdin.take().unwrap();
        let output = tree.child.stdout.take().unwrap();
        writeln!(input, "{hello}")
            .and_then(|_| input.flush())
            .map_err(|_| "服务启动失败")?;
        let reader = self.clone();
        let reader = thread::spawn(move || reader.read(output));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut pipes = Some((input, rx));
        let mut writer = None;
        let mut result = Ok(());
        while self.live.load(Ordering::Acquire) {
            let now = Instant::now();
            let mut delay = self.expire(now);
            if let Some((input, rx)) = pipes.take() {
                if self.online.load(Ordering::Acquire) {
                    let connection = self.clone();
                    writer = Some(thread::spawn(move || connection.write(input, rx)));
                } else if now >= deadline {
                    result = Err(format!("{} 握手超时", p.name));
                    break;
                } else {
                    pipes = Some((input, rx));
                    delay = delay.min(deadline - now);
                }
            }
            let _ = wake.recv_timeout(delay);
        }
        self.drain(
            result
                .as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or("服务已断开"),
        );
        if writer.is_some() && self.tx.try_send(json!({"shutdown":true})).is_ok() {
            let deadline = Instant::now() + Duration::from_millis(600);
            while Instant::now() < deadline {
                if matches!(tree.child.try_wait(), Ok(Some(_))) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        drop(tree);
        drop(pipes);
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        let _ = reader.join();
        result
    }
}

pub(super) struct Worker {
    connection: Arc<Connection>,
    supervisor: Option<thread::JoinHandle<()>>,
    next: u64,
}
impl Worker {
    pub fn provider(&self) -> &Provider {
        &self.connection.provider
    }
    pub fn live(&self) -> bool {
        self.connection.live.load(Ordering::Acquire)
    }
    pub fn online(&self) -> bool {
        self.live() && self.connection.online.load(Ordering::Acquire)
    }
    pub fn finished(&self) -> bool {
        self.supervisor.as_ref().is_none_or(|t| t.is_finished())
    }
    pub fn stop(&self) {
        self.connection.stop()
    }
    pub fn start(provider: Provider, context: &Hub) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(256);
        let (wake, signal) = mpsc::sync_channel(1);
        let root = context.root.clone();
        let connection = Arc::new(Connection {
            provider,
            controls: Arc::new(control::Controls::new(tx.clone())),
            tx,
            wake,
            pending: Pending::default(),
            live: AtomicBool::new(true),
            online: AtomicBool::new(false),
            proxy: context.proxy.clone(),
            registry: context.registry.clone(),
            epoch: context.epoch.clone(),
        });
        let runner = connection.clone();
        let supervisor = thread::Builder::new()
            .name(format!("service-{}", runner.provider.id))
            .spawn(move || {
                if let Err(error) = runner.supervise(&root, rx, signal) {
                    runner.drain(&error);
                    crate::journal::record(
                        "app",
                        "error",
                        "",
                        "服务连接失败",
                        json!({"service":runner.provider.id,"error":error}),
                    );
                }
            })
            .map_err(|_| "无法启动服务管理线程")?;
        Ok(Self {
            connection,
            supervisor: Some(supervisor),
            next: 1,
        })
    }
    pub fn issue(
        &mut self,
        method: &str,
        params: Value,
        owner: Option<String>,
        dest: Destination,
        until: Instant,
    ) -> Result<(), String> {
        let id = self.next;
        self.next += 1;
        let c = &self.connection;
        if until <= Instant::now() {
            return Err("请求已超时，未派发到服务".into());
        }
        if let Destination::Page(page) = &dest {
            let _ = page.cancel.wake.set(c.wake.clone());
            if page.cancel.cancelled() {
                return Ok(());
            }
        }
        let msg = json!({"epoch":"runtime","id":id,"method":method,"params":params,"owner":owner});
        let mut pending = c.pending.lock().unwrap();
        if !self.live() || pending.len() >= 256 {
            return Err("服务繁忙或已断开".into());
        }
        pending.insert(
            id,
            Flight {
                dest,
                until,
                sent: false,
            },
        );
        if c.tx.try_send(msg).is_err() {
            pending.remove(&id);
            return Err("服务队列已满或已断开".into());
        }
        c.wake();
        Ok(())
    }
    pub fn probe(&mut self, method: &str, params: Value) -> Result<Receiver<Value>, String> {
        let (tx, rx) = mpsc::channel();
        self.issue(
            method,
            params,
            None,
            Destination::Internal(tx),
            Instant::now() + Duration::from_millis(1200),
        )?;
        Ok(rx)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
        if let Some(job) = self.supervisor.take() {
            let _ = job.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_explicit_result_can_acknowledge_initialization_or_a_commit() {
        for invalid in [
            json!({"id":1}),
            json!({"id":1,"error":"bad"}),
            json!({"id":1,"error":{}}),
            json!({"id":1,"value":true,"error":{"code":"bad"}}),
            json!({"id":1,"error":{"code":"notDispatched"}}),
        ] {
            assert!(service_reply(invalid).is_none());
        }
        assert_eq!(
            service_reply(json!({"id":1,"value":null})),
            Some(json!({"value":null}))
        );
        assert_eq!(
            service_reply(json!({"id":1,"error":{"code":"macroConflict"}})).unwrap()["error"]["code"],
            "macroConflict"
        );
    }
    #[test]
    fn only_dispatched_writes_are_unknown_on_transport_loss() {
        for code in ["disconnected", "hostTimeout"] {
            for write in [true, false] {
                for sent in [true, false] {
                    let flight = Flight {
                        dest: Destination::Page(Page {
                            cancel: Default::default(),
                            epoch: "test".into(),
                            id: 1,
                            write,
                            caller: "consumer".into(),
                            stamp: "a".into(),
                            initialize: None,
                        }),
                        until: Instant::now(),
                        sent,
                    };
                    assert_eq!(
                        flight.error(code, "lost")["error"]["code"],
                        if !sent {
                            "notDispatched"
                        } else if write {
                            "writeUnknown"
                        } else {
                            code
                        }
                    );
                }
            }
        }
    }
}
