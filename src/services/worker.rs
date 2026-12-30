//! One supervisor per provider. The host never waits for a cold start or
//! writes to a pipe. A call becomes "sent" only when the pipe writer takes
//! ownership, so cancellation during startup can discard it without replay.
use super::*;
use std::sync::atomic::AtomicU8;
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) struct Page {
    pub delegation: Option<Box<delegation::Lease>>,
    pub cancel: Arc<Cancellation>,
    pub epoch: String,
    pub id: u64,
    pub operation: String,
    pub write: bool,
    pub receipt: Option<String>,
    pub checking: bool,
    pub caller: Activation,
    pub initialize: Option<Arc<startup::Attempt>>,
}
pub(super) enum Destination {
    Page(Page),
    Internal(mpsc::Sender<Value>),
    Background(Arc<startup::Attempt>),
}
impl Destination {
    fn complete(self, output: &Output, mut message: Value) {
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
                output.packet(message);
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
    fn uncertain(&self, monitor: &health::Monitor) {
        if self.sent
            && let Destination::Page(page) = &self.dest
            && page.write
        {
            monitor.uncertain(page.receipt.clone());
        }
    }
    fn settle(&self, monitor: &health::Monitor, message: &Value) {
        if let Destination::Page(page) = &self.dest
            && page.checking
            && let Some(id) = page.receipt.as_deref()
            && matches!(
                message["value"]["state"].as_str(),
                Some("committed" | "failed")
            )
        {
            monitor.resolved(id);
        }
        if message["error"]["code"] == "writeUnknown" {
            self.uncertain(monitor);
        }
    }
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
    fn fail(self, output: &Output, code: &str, detail: &str) {
        let error = self.error(code, detail);
        self.dest.complete(output, error)
    }
}

type Pending = Mutex<HashMap<u64, Flight>>;

// A closed pipe fences new dispatch immediately. Only the supervisor can
// release the provider after the process tree and both I/O threads are gone.
// Publish that transition before any disconnect callback can submit a read
// or a checkpoint against the next connection.
#[derive(Default)]
struct Phase(AtomicU8);

impl Phase {
    const STARTING: u8 = 0;
    const ONLINE: u8 = 1;
    const CLOSING: u8 = 2;
    const RELEASED: u8 = 3;

    fn live(&self) -> bool {
        self.0.load(Ordering::Acquire) < Self::CLOSING
    }
    fn online(&self) -> bool {
        self.0.load(Ordering::Acquire) == Self::ONLINE
    }
    fn handshake(&self) -> bool {
        self.0
            .compare_exchange(
                Self::STARTING,
                Self::ONLINE,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }
    fn close(&self) {
        self.0.fetch_max(Self::CLOSING, Ordering::AcqRel);
    }
    fn release(&self) {
        self.0.store(Self::RELEASED, Ordering::Release);
    }
    fn released(&self) -> bool {
        self.0.load(Ordering::Acquire) == Self::RELEASED
    }
}

struct Connection {
    monitor: Arc<health::Monitor>,
    provider: Provider,
    tx: Sender,
    pending: Pending,
    controls: Arc<control::Controls>,
    phase: Phase,
    ping: AtomicBool,
    wake: SyncSender<()>,
    output: Output,
    directory: Arc<Directory>,
    tools: Arc<Registry>,
    epoch: Arc<Mutex<String>>,
}

impl Connection {
    fn wake(&self) {
        let _ = self.wake.try_send(());
    }
    fn stop(&self) {
        self.phase.close();
        self.controls.close();
        self.wake()
    }
    fn report(&self, data: Option<Value>) {
        self.output.task(Report {
            instance: self.monitor.instance.clone(),
            channel: TaskChannel::Service(self.controls.clone()),
            data,
        });
    }
    fn disconnect(&self, detail: &str) {
        self.stop();
        let pending = std::mem::take(&mut *self.pending.lock().unwrap());
        for flight in pending.values() {
            flight.uncertain(&self.monitor);
        }
        if self.provider.task_source.is_some() {
            self.report(None);
        }
        self.phase.release();
        for flight in pending.into_values() {
            flight.fail(
                &self.output,
                "disconnected",
                self.monitor.rejection().unwrap_or(detail),
            );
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
                flight.uncertain(&self.monitor);
                if !flight.cancelled() {
                    self.monitor.timeout(match flight.dest {
                        Destination::Internal(_) => "control",
                        Destination::Background(_) => "initialization",
                        Destination::Page(_) => "response",
                    });
                }
            }
            flight.fail(&self.output, "hostTimeout", "服务调用超时");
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
                Some(Destination::Page(page)) => Some((
                    page.caller.clone(),
                    page.epoch.clone(),
                    page.operation.clone(),
                    page.delegation.as_ref().map(|lease| lease.authority()),
                )),
                Some(_) => None,
            }
        };
        loop {
            let catalog = self.directory.snapshot();
            if !catalog.runtime_enabled(&self.provider) {
                self.stop();
                return false;
            }
            let issue = caller
                .as_ref()
                .and_then(|(activation, epoch, op, authority)| {
                    if !catalog.bound(activation, &self.provider) {
                        return Some("调用方已停用或发生变化。".into());
                    }
                    if authority.as_ref().is_some_and(|grant| !grant.current()) {
                        return Some("委托范围已经变化，未向服务发送参数。".into());
                    }
                    let current = *self.epoch.lock().unwrap() == *epoch;
                    catalog
                        .with_frontend(&activation.name, &activation.stamp, |manifest| {
                            let access =
                                Access::new(manifest, &self.provider, self.monitor.registered());
                            access.required().and_then(|_| access.authorize(op))
                        })
                        .filter(|_| current)
                        .unwrap_or_else(|| Err("调用方已停用或发生变化".into()))
                        .err()
                });
            let mut pending = self.pending.lock().unwrap();
            if !self.phase.live() {
                return false;
            }
            let Some(flight) = pending.get_mut(&id) else {
                return false;
            };
            if flight.cancelled() {
                pending.remove(&id);
                return false;
            }
            if self.monitor.frozen() && matches!(flight.dest, Destination::Page(_)) {
                let flight = pending.remove(&id).unwrap();
                drop(pending);
                flight.fail(
                    &self.output,
                    "notDispatched",
                    "服务持续无响应，已暂停新请求。",
                );
                return false;
            }
            if issue.is_some() || flight.until <= Instant::now() {
                let flight = pending.remove(&id).unwrap();
                drop(pending);
                flight.fail(
                    &self.output,
                    "hostTimeout",
                    issue.as_deref().unwrap_or("服务调用在派发前超时"),
                );
                return false;
            }
            // Linearize ownership of the pipe write against publication.
            // Never hold this guard over I/O. A concurrent rescan retries
            // authorization without consuming or duplicating the request.
            if catalog.if_current(|| {
                match &flight.dest {
                    Destination::Background(attempt) => attempt.dispatched(),
                    Destination::Page(Page {
                        initialize: Some(attempt),
                        ..
                    }) => attempt.dispatched(),
                    _ => {}
                }
                flight.sent = true;
            }) {
                return true;
            }
        }
    }
    fn write(self: Arc<Self>, mut input: std::process::ChildStdin, rx: Receiver<Value>) {
        'writing: for msg in rx {
            if !self.phase.live() && msg["shutdown"] != true {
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

    fn delegated_call(&self, v: &Value) -> bool {
        let Some(rpc) = v["rpc"].as_u64() else {
            return false;
        };
        let execution = (|| {
            if v.as_object()?.len() != 4 {
                return None;
            }
            let id = v["request"].as_u64()?;
            let token = v["token"].as_str()?;
            let epoch = self.epoch.lock().ok()?.clone();
            let mut pending = self.pending.lock().ok()?;
            let flight = pending.get_mut(&id)?;
            if !flight.sent || flight.until <= Instant::now() || flight.cancelled() {
                return None;
            }
            let Destination::Page(page) = &mut flight.dest else {
                return None;
            };
            page.delegation.as_mut()?.claim(token, &epoch)
        })();
        let Some(job) = execution else {
            return self
                .tx
                .try_send(json!({"rpc":rpc,"error":"本次委托已失效或被使用。"}))
                .is_ok();
        };
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("delegated-tool".into())
            .spawn(move || {
                let reply = match job.run() {
                    Ok(()) => json!({"rpc":rpc,"result":null}),
                    Err(error) => json!({"rpc":rpc,"error":error}),
                };
                let _ = tx.send(reply);
            })
            .is_ok()
    }
    fn read(self: Arc<Self>, output: std::process::ChildStdout) {
        let p = &self.provider;
        let mut reader = BufReader::new(output);
        let mut broker = (!crate::plugins::service::delegation::enabled(&p.contract))
            .then(|| broker::Broker::new(p));
        let review = p.contract["operations"]
            .as_object()
            .is_some_and(|ops| ops.values().any(|rule| rule["approval"].is_object()));
        while self.phase.live() {
            let mut buf = Vec::new();
            if reader
                .by_ref()
                .take(96 * 1024 * 1024)
                .read_until(b'\n', &mut buf)
                .is_err()
                || buf.last() != Some(&b'\n')
            {
                if self.phase.live() {
                    self.monitor.failed(if self.phase.online() {
                        "transportClosed"
                    } else {
                        "handshakeClosed"
                    });
                }
                break;
            }
            let Ok(v) = serde_json::from_slice::<Value>(&buf) else {
                self.monitor.failed("invalidFrame");
                break;
            };
            let catalog = self.directory.snapshot();
            if !self.phase.live() || !catalog.runtime_enabled(p) {
                break;
            }
            if !self.phase.online() {
                let negotiated = rmt_service_contract::negotiate(&p.id, p.version, &p.contract, &v);
                let rejected = negotiated.is_err();
                if self.monitor.registration.set(negotiated).is_err() || rejected {
                    self.monitor.failed("handshakeRejected");
                    break;
                }
                self.ping.store(v["ping"] == true, Ordering::Release);
                self.monitor.responded();
                if !self.phase.handshake() {
                    break;
                }
                self.wake();
                continue;
            }
            if v["op"].is_string() {
                let Some(broker) = &mut broker else {
                    // This connection has no ambient broker, task, logging
                    // or approval channel. Cancellation follows the Page.
                    if v["op"] == "delegate" {
                        if !self.delegated_call(&v) {
                            break;
                        }
                    } else if let Some(rpc) = v["rpc"].as_u64()
                        && self
                            .tx
                            .try_send(
                                json!({"rpc":rpc,"error":"委托服务只能执行当前请求已确认的操作。"}),
                            )
                            .is_err()
                    {
                        break;
                    }
                    continue;
                };
                if v["op"] == "task" {
                    if let Some(data) = p.task(v) {
                        self.report(Some(data));
                    }
                } else {
                    if !broker.handle(&self.tools, &self.tx, &self.controls, v) {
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
                    flight.uncertain(&self.monitor);
                    continue;
                }
                if flight.until <= Instant::now() {
                    flight.uncertain(&self.monitor);
                    self.monitor.timeout("response");
                    flight.fail(&self.output, "hostTimeout", "服务调用超时");
                    continue;
                }
                if let Destination::Page(page) = &flight.dest
                    && (!catalog.bound(&page.caller, p)
                        || *self.epoch.lock().unwrap() != page.epoch)
                {
                    flight.uncertain(&self.monitor);
                    flight.fail(
                        &self.output,
                        "callerChanged",
                        "调用方已停用或发生变化，请核对先前操作。",
                    );
                    continue;
                }
                let Some(mut msg) = service_reply(v) else {
                    flight.uncertain(&self.monitor);
                    flight.fail(&self.output, "serviceProtocol", "服务未返回有效的调用结果");
                    continue;
                };
                if let Destination::Page(page) = &flight.dest
                    && let Some(lease) = &page.delegation
                {
                    let epoch = self.epoch.lock().unwrap().clone();
                    match lease.deliver(&msg, &self.directory.snapshot(), &epoch) {
                        Ok(value) => msg = json!({"value":value}),
                        Err(detail) => {
                            flight.uncertain(&self.monitor);
                            flight.fail(&self.output, "delegationUnresolved", detail);
                            continue;
                        }
                    }
                }
                if let Destination::Page(page) = &flight.dest
                    && p.contract["contractId"].is_string()
                    && let Some(value) = msg.get("value")
                    && let Err(reason) = rmt_service_contract::check(
                        &p.contract["operations"][&page.operation]["result"],
                        value,
                    )
                {
                    self.monitor.failed("invalidResult");
                    flight.uncertain(&self.monitor);
                    let detail =
                        format!("{}.{} 返回结果不符合契约，{reason}。", p.id, page.operation);
                    flight.fail(&self.output, "serviceProtocol", &detail);
                    continue;
                }
                self.monitor.responded();
                flight.settle(&self.monitor, &msg);
                if review {
                    self.output.review(&p.activation.stamp, &msg["value"]);
                }
                flight.dest.complete(&self.output, msg);
            } else if broker.is_some()
                && let Some(event) = v["event"].as_str()
                && event.starts_with(&format!("{}.", p.id))
                && event.len() < 128
            {
                if p.contract["contractId"].is_string()
                    && rmt_service_contract::check(
                        &p.contract["events"][&event[p.id.len() + 1..]],
                        &v["data"],
                    )
                    .is_err()
                {
                    self.monitor.failed("invalidEvent");
                    continue;
                }
                if review {
                    self.output.review(&p.activation.stamp, &v["data"]);
                }
                self.output.packet(json!({"epoch":*self.epoch.lock().unwrap(),
                    "event":format!("services.event.{event}"),"providerStamp":p.activation.stamp,"providerActivation":p.activation.id(),"data":v["data"]}),
                );
            }
        }
        self.stop();
    }

    fn supervise(
        self: &Arc<Self>,
        root: &Path,
        rx: Receiver<Value>,
        wake: Receiver<()>,
    ) -> Result<(), String> {
        let p = &self.provider;
        crate::plugins::validate_runtime_entry(
            &p.path,
            &p.activation.name,
            &p.activation.stamp,
            root,
        )?;
        if !self.phase.live() || !self.directory.snapshot().runtime_enabled(p) {
            return Err("服务已停用或提供方冲突".into());
        }
        let hello = p.hello(root)?;
        let mut tree = tree::Tree::spawn(
            p.command()?
                .current_dir(&p.path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .map_err(|e| format!("无法启动服务 {}，{e}", p.activation.name))?;
        let stderr = tree.child.stderr.take().unwrap();
        let monitor = self.monitor.clone();
        let errors = thread::spawn(move || monitor.drain(stderr));
        let mut input = tree.child.stdin.take().unwrap();
        let output = tree.child.stdout.take().unwrap();
        // The supervisor must own the deadline before the first potentially
        // blocking write. Only start accepting frames after hello was flushed.
        // The queue stays closed until the reader verifies the registration.
        let deadline = Instant::now() + Duration::from_secs(5);
        let (permit, admitted) = mpsc::sync_channel(1);
        let mut gate = Some(permit);
        let pipe = self.clone();
        let io = thread::spawn(move || {
            if writeln!(input, "{hello}")
                .and_then(|_| input.flush())
                .is_err()
            {
                pipe.monitor.failed("handshakeClosed");
                pipe.stop();
                return Err("服务启动失败".to_owned());
            }
            let peer = pipe.clone();
            let reader = thread::spawn(move || peer.read(output));
            if admitted.recv().is_ok() {
                pipe.write(input, rx);
            }
            reader.join().map_err(|_| "服务读取线程中断".to_owned())
        });
        let mut result = Ok(());
        while self.phase.live() {
            let now = Instant::now();
            let mut delay = self.expire(now);
            if let Some(permit) = gate.take() {
                if self.phase.online() {
                    if permit.send(()).is_err() {
                        break;
                    }
                } else {
                    gate = Some(permit);
                    if now >= deadline {
                        self.monitor.failed("handshakeTimeout");
                        result = Err(format!("{} 握手超时", p.activation.name));
                        break;
                    }
                    delay = delay.min(deadline - now);
                }
            }
            let _ = wake.recv_timeout(delay);
        }
        self.stop();
        let connected = gate.is_none();
        drop(gate);
        if connected && self.tx.try_send(json!({"shutdown":true})).is_ok() {
            let deadline = Instant::now() + Duration::from_millis(600);
            while Instant::now() < deadline {
                if matches!(tree.child.try_wait(), Ok(Some(_))) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        if !tree.reap() {
            self.monitor.unconfirmed.store(true, Ordering::Release);
        }
        let transport = io
            .join()
            .unwrap_or_else(|_| Err("服务写入线程中断".to_owned()));
        let _ = errors.join();
        result.and(transport)
    }
}

pub(super) struct Worker {
    connection: Arc<Connection>,
    supervisor: Option<thread::JoinHandle<()>>,
    next: u64,
    health_probe: Option<(u64, Receiver<Value>)>,
}
impl Worker {
    pub fn instance(&self) -> &str {
        &self.connection.monitor.instance
    }
    pub fn idle(&self) -> bool {
        self.connection.controls.runs.load(Ordering::Acquire) == 0
            && self
                .connection
                .pending
                .lock()
                .unwrap()
                .values()
                .all(|flight| matches!(flight.dest, Destination::Internal(_)))
    }
    pub fn frozen(&self) -> bool {
        self.connection.monitor.frozen()
    }
    pub fn diagnostics(&self) -> Value {
        let phase = if self.finished() {
            "terminated"
        } else if !self.live() {
            "disconnected"
        } else if self.online() {
            "online"
        } else {
            "starting"
        };
        let calls = self
            .connection
            .pending
            .lock()
            .unwrap()
            .values()
            .filter(|f| !matches!(f.dest, Destination::Internal(_)))
            .count();
        self.connection.monitor.view(
            phase,
            calls,
            self.connection.controls.runs.load(Ordering::Acquire),
        )
    }
    pub fn poll_health(&mut self) {
        if !self.online() {
            return;
        }
        if let Some((seq, rx)) = self.health_probe.take() {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.health_probe = Some((seq, rx));
                    return;
                }
                Ok(reply) if reply.get("value").is_some() => (),
                _ => self.connection.monitor.missed(seq),
            }
        }
        if let Some(seq) = self.connection.monitor.due() {
            let method = if self.connection.ping.load(Ordering::Acquire) {
                "runtime.ping"
            } else {
                "runtime.idle"
            };
            match self.probe(method, Value::Null) {
                Ok(rx) => self.health_probe = Some((seq, rx)),
                Err(_) => self.connection.monitor.missed(seq),
            }
        }
    }
    pub fn provider(&self) -> &Provider {
        &self.connection.provider
    }
    pub fn live(&self) -> bool {
        self.connection.phase.live()
    }
    pub fn online(&self) -> bool {
        self.connection.phase.online()
    }
    pub fn finished(&self) -> bool {
        self.connection.phase.released() || self.supervisor.as_ref().is_none_or(|t| t.is_finished())
    }
    pub fn stop(&self) {
        self.connection.stop()
    }
    pub fn start(
        provider: Provider,
        context: &Hub,
        monitor: Arc<health::Monitor>,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(256);
        let (wake, signal) = mpsc::sync_channel(1);
        let root = context.root.clone();
        let connection = Arc::new(Connection {
            provider,
            controls: Arc::new(control::Controls::new(tx.clone())),
            tx,
            wake,
            pending: Pending::default(),
            monitor,
            phase: Phase::default(),
            ping: AtomicBool::new(false),
            output: context.output.clone(),
            directory: context.directory.clone(),
            tools: context.tools.clone(),
            epoch: context.epoch.clone(),
        });
        let runner = connection.clone();
        let supervisor = thread::Builder::new()
            .name(format!("service-{}", runner.provider.id))
            .spawn(move || {
                let result = runner.supervise(&root, rx, signal);
                if result.is_err() {
                    runner.monitor.failed("startupFailed");
                }
                runner.disconnect(
                    result
                        .as_ref()
                        .err()
                        .map(String::as_str)
                        .unwrap_or("服务已断开"),
                );
                if let Err(error) = result {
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
            health_probe: None,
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
            if c.monitor.frozen() {
                return Err("服务持续无响应，请在插件中心检查并恢复。".into());
            }
            let _ = page.cancel.wake.set(c.wake.clone());
            if page.cancel.cancelled() {
                return Ok(());
            }
        }
        let mut msg =
            json!({"epoch":"runtime","id":id,"method":method,"params":params,"owner":owner});
        if let Destination::Page(page) = &dest
            && let Some(lease) = &page.delegation
        {
            msg["delegation"] = json!(lease.token);
        }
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
    pub fn prepare(&mut self) -> Result<IdleProbe, String> {
        let reserve = self.provider().contract["quiesce"] == true;
        let id = self.next;
        let method = if reserve {
            "runtime.quiesce"
        } else {
            "runtime.idle"
        };
        let reply = self.probe(method, Value::Null)?;
        Ok(IdleProbe {
            connection: self.connection.clone(),
            reply: Some(reply),
            hold: reserve.then_some(id),
        })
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
// A positive quiesce reply is a reservation on this exact connection.
// Dropping an uncommitted change releases it via the priority cancellation
// queue. A committed change closes the worker with the reservation held.
pub(crate) struct IdleProbe {
    connection: Arc<Connection>,
    reply: Option<Receiver<Value>>,
    hold: Option<u64>,
}

impl IdleProbe {
    pub(super) fn poll(&mut self) -> Option<bool> {
        if !self.connection.phase.live() {
            return Some(false);
        }
        let Some(reply) = &self.reply else {
            return Some(true);
        };
        match reply.try_recv() {
            Ok(message) if message["value"] == true => {
                self.reply = None;
                Some(true)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            _ => Some(false),
        }
    }
}

impl Drop for IdleProbe {
    fn drop(&mut self) {
        let Some(id) = self.hold else { return };
        let connection = &self.connection;
        if !connection.phase.live() {
            return;
        }
        // If still queued, remove it before a cancellation can overtake it.
        let flight = connection.pending.lock().unwrap().remove(&id);
        if flight.is_none_or(|f| f.sent) {
            connection.controls.cancel(id);
        }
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
    fn a_pipe_closing_is_not_a_reusable_provider() {
        for established in [false, true] {
            let phase = Phase::default();
            assert!(phase.live());
            if established {
                assert!(phase.handshake());
                assert!(phase.online());
            }
            phase.close();
            assert!(!phase.live() && !phase.online() && !phase.released());
            assert!(!phase.handshake());
            phase.release();
            phase.close();
            assert!(phase.released());
            assert!(!phase.handshake() && !phase.live());
        }
    }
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
        for code in ["disconnected", "hostTimeout", "callerChanged"] {
            for write in [true, false] {
                for sent in [true, false] {
                    let flight = Flight {
                        dest: Destination::Page(Page {
                            delegation: None,
                            cancel: Default::default(),
                            epoch: "test".into(),
                            id: 1,
                            operation: "save".into(),
                            write,
                            receipt: None,
                            checking: false,
                            caller: Activation::sample("consumer", "a"),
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
