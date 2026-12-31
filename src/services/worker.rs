//! Each logical connection has one provider. The host never waits for a cold start or
//! writes to a pipe. A call becomes "sent" only when the pipe writer takes
//! ownership, so cancellation during startup can discard it without replay.
pub(super) mod clients;
mod impact;
mod transport;
use super::*;
pub(super) use impact::Impact;
use std::sync::atomic::AtomicU8;
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) struct Page {
    pub skills: Option<Arc<skills::Lease>>,
    pub delegation: Option<Box<delegation::Lease>>,
    pub continuation: Option<Box<Continuation>>,
    pub generation: crate::plugins::AdmissionWindow,
    pub cancel: Arc<Cancellation>,
    pub epoch: String,
    pub id: u64,
    pub operation: String,
    pub caller: Activation,
    pub initialize: Option<Arc<startup::Attempt>>,
}
impl Page {
    // A page may correlate a preview with its follow-up on this receiving
    // channel only. This opaque value never authorizes a call by itself.
    fn scope(&self, provider: &Activation, channel: &str) -> String {
        prepared::scope(&self.caller, &self.epoch, provider, channel)
    }
}
pub(super) enum Destination {
    Page(Page),
    Peer(Box<clients::Peer>),
    // 直接回复本地管理会话，不产生页面身份、委托凭证或业务交互资格。
    Query {
        operation: String,
        generation: crate::plugins::AdmissionWindow,
        reply: mpsc::Sender<Value>,
    },
    Internal(mpsc::Sender<Value>),
    Background(Arc<startup::Attempt>, crate::plugins::AdmissionWindow),
}
impl Destination {
    fn operation(&self) -> Option<&str> {
        match self {
            Self::Page(p) => Some(&p.operation),
            Self::Peer(p) => Some(&p.operation),
            Self::Query { operation, .. } => Some(operation),
            _ => None,
        }
    }
    fn complete(self, output: &Output, mut message: Value) {
        match self {
            Self::Peer(peer) => peer.complete(message),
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
                // Release the per-task flight before the caller can act
                // on this reply, including a business refusal.
                drop(page.continuation);
                output.packet(message);
            }
            Self::Internal(tx) | Self::Query { reply: tx, .. } => {
                let _ = tx.send(message);
            }
            Self::Background(attempt, _) => {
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

// The pipe writer and the receipt ledger must see the same declaration
// regardless of whether the request arrived from a page or another service.
enum Effect {
    Plain,
    Write(Option<String>),
    Status(String),
}
impl Effect {
    fn capture(dest: &Destination, provider: &Provider, params: &Value) -> Self {
        let Some(op) = dest.operation() else {
            return Self::Plain;
        };
        let rule = &provider.contract["operations"][op];
        let id = || {
            params["operationId"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .map(str::to_owned)
        };
        if rule["write"] == true {
            Self::Write(id())
        } else if rule["receipt"] == "status" {
            id().map_or(Self::Plain, Self::Status)
        } else {
            Self::Plain
        }
    }
}

struct Flight {
    effect: Effect,
    children: clients::Children,
    dest: Destination,
    until: Instant,
    sent: bool,
}
impl Flight {
    fn dispatch(&mut self, activation: &Activation) -> bool {
        let mut commit = || {
            match &self.dest {
                Destination::Background(attempt, _) => attempt.dispatched(),
                Destination::Page(Page {
                    initialize: Some(attempt),
                    ..
                }) => attempt.dispatched(),
                _ => {}
            }
            self.sent = true;
        };
        let allowed = || match &self.dest {
            Destination::Page(page) => activation.accept(&page.generation, commit),
            Destination::Peer(peer) => peer.accept(activation, commit),
            Destination::Background(_, window)
            | Destination::Query {
                generation: window, ..
            } => activation.accept(window, commit),
            Destination::Internal(_) => {
                // Lifecycle and health probes stay on the original connection.
                commit();
                true
            }
        };
        if let Destination::Page(page) = &self.dest
            && let Some(scope) = &page.continuation
        {
            return scope.dispatch(allowed);
        }
        allowed()
    }

    fn uncertain(&self, monitor: &health::Monitor) {
        if self.sent
            && let Effect::Write(id) = &self.effect
        {
            monitor.uncertain(id.clone());
        }
    }
    fn settle(&self, monitor: &health::Monitor, message: &Value) {
        if let Effect::Status(id) = &self.effect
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
        match &self.dest {
            Destination::Page(p) => p.cancel.cancelled(),
            Destination::Peer(p) => p.cancelled(),
            _ => false,
        }
    }
    fn error(&self, code: &str, detail: &str) -> Value {
        let code = if !self.sent {
            "notDispatched"
        } else if matches!(&self.effect, Effect::Write(_)) {
            "writeUnknown"
        } else {
            code
        };
        json!({"error":{"code":code,"detail":detail}})
    }
    // Record the same outcome that will reach the caller. Disconnects must
    // settle the whole batch before a replacement connection becomes visible.
    fn failure(self, monitor: &health::Monitor, code: &str, detail: &str) -> (Destination, Value) {
        let error = self.error(code, detail);
        self.settle(monitor, &error);
        (self.dest, error)
    }
    fn fail(self, connection: &Connection, code: &str, detail: &str) {
        let (dest, error) = self.failure(&connection.monitor, code, detail);
        dest.complete(&connection.output, error)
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
    prepared: PreparedReviews,
    client: Option<clients::Port>,
    monitor: Arc<health::Monitor>,
    provider: Provider,
    tx: control::Mailbox,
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
    fn origin(&self, data: &Value) -> Option<TaskOrigin> {
        if data["start"] != true || data["activity"] == true {
            return None;
        }
        let call = data.get("fromCall")?.as_u64()?;
        let pending = self.pending.lock().unwrap();
        let flight = pending.get(&call)?;
        let Destination::Page(ref page) = flight.dest else {
            return None;
        };
        if !flight.sent || flight.cancelled() || flight.until <= Instant::now() {
            return None;
        }
        TaskOrigin::opened(
            &self.provider,
            &self.monitor,
            page,
            data,
            &self.directory,
            flight.until,
        )
    }
    fn report(&self, data: Option<Value>) {
        let origin = data.as_ref().and_then(|v| self.origin(v));
        self.output.task(Report {
            instance: self.monitor.instance.clone(),
            channel: TaskChannel::Service(self.controls.clone(), origin),
            data,
        });
    }
    // A rejected channel was never eligible for dispatch. Keep the
    // rejection until its process exits so it cannot trigger a second spawn.
    fn reject(&self) {
        self.stop();
        self.tx.wake();
        let pending = std::mem::take(&mut *self.pending.lock().unwrap());
        for flight in pending.into_values() {
            debug_assert!(!flight.sent);
            flight.fail(
                self,
                "notDispatched",
                self.monitor.rejection().unwrap_or("服务未注册"),
            );
        }
    }
    fn disconnect(&self, detail: &str) {
        self.stop();
        let pending = std::mem::take(&mut *self.pending.lock().unwrap());
        let failures = pending
            .into_values()
            .map(|flight| {
                flight.failure(
                    &self.monitor,
                    "disconnected",
                    self.monitor.rejection().unwrap_or(detail),
                )
            })
            .collect::<Vec<_>>();
        if self.provider.task_source.is_some() {
            self.report(None);
        }
        self.phase.release();
        for (dest, error) in failures {
            dest.complete(&self.output, error);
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
                if !flight.cancelled() {
                    self.monitor.timeout(match flight.dest {
                        Destination::Internal(_) => "control",
                        Destination::Background(..) => "initialization",
                        Destination::Page(_) | Destination::Peer(_) | Destination::Query { .. } => {
                            "response"
                        }
                    });
                }
            }
            if flight.cancelled() {
                flight.fail(self, "cancelled", "原调用已取消。");
            } else {
                flight.fail(self, "hostTimeout", "服务调用超时");
            }
        }
        wait
    }
    fn dispatchable(&self, id: u64, frame: &mut Value) -> bool {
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
                    page.skills.clone(),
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
                .and_then(|(activation, epoch, op, authority, _)| {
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
            // No catalog, pending or review lock is held while reading files.
            let issue = issue.or_else(|| {
                let (activation, _, _, _, Some(skills)) = caller.as_ref()? else {
                    return None;
                };
                match skills.load(&catalog, &self.tools, activation, &self.provider) {
                    Ok(data) => {
                        frame["skills"] = data;
                        None
                    }
                    Err(error) => Some(error),
                }
            });
            let mut pending = self.pending.lock().unwrap();
            if !self.phase.live() {
                return false;
            }
            let Some(flight) = pending.get_mut(&id) else {
                return false;
            };
            if flight.cancelled() {
                let flight = pending.remove(&id).unwrap();
                drop(pending);
                flight.fail(self, "cancelled", "调用方已取消等待。");
                return false;
            }
            if self.monitor.frozen() && flight.dest.operation().is_some() {
                let flight = pending.remove(&id).unwrap();
                drop(pending);
                flight.fail(self, "notDispatched", "服务持续无响应，已暂停新请求。");
                return false;
            }
            let issue = issue.or_else(|| match &flight.dest {
                Destination::Peer(peer) if !peer.current(&catalog, self) => {
                    Some("服务调用链已发生变化。".into())
                }
                _ => None,
            });
            if issue.is_some() || flight.until <= Instant::now() {
                let flight = pending.remove(&id).unwrap();
                drop(pending);
                flight.fail(
                    self,
                    if issue.is_some() {
                        "notDispatched"
                    } else {
                        "hostTimeout"
                    },
                    issue.as_deref().unwrap_or("服务调用在派发前超时"),
                );
                return false;
            }
            // Linearize ownership of the pipe write against publication.
            // Never hold this guard over I/O. A concurrent rescan retries
            // authorization without consuming or duplicating the request.
            let mut dispatched = false;
            if catalog.if_current(|| {
                if let Destination::Page(page) = &flight.dest
                    && (page
                        .continuation
                        .as_ref()
                        .is_some_and(|scope| !scope.same_participants(&catalog))
                        || page
                            .skills
                            .as_ref()
                            .is_some_and(|selection| !selection.current(&catalog)))
                {
                    return;
                }
                dispatched = flight.dispatch(&self.provider.activation)
            }) {
                if !dispatched {
                    let stale = pending.remove(&id).unwrap();
                    drop(pending);
                    stale.fail(self, "notDispatched", "服务已暂停接收新工作。");
                }
                return dispatched;
            }
        }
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
    fn receive(
        self: &Arc<Self>,
        v: Value,
        broker: &mut Option<broker::Broker>,
        review: bool,
        bytes: usize,
    ) -> bool {
        let p = &self.provider;
        let catalog = self.directory.snapshot();
        if !self.phase.live() || !catalog.runtime_enabled(p) {
            return false;
        }
        if !self.phase.online() {
            let negotiated = rmt_service_contract::negotiate(&p.id, p.version, &p.contract, &v);
            let rejected = negotiated.is_err();
            if self.monitor.registration.set(negotiated).is_err() || rejected {
                self.monitor.failed("handshakeRejected");
                return false;
            }
            self.controls
                .receipts(p.contract["shortcuts"] == true && v["emergencyReceipts"] == true);
            self.ping.store(v["ping"] == true, Ordering::Release);
            self.monitor.responded();
            if !self.phase.handshake() {
                return false;
            }
            self.wake();
            self.tx.wake();
            return true;
        }
        if let Some(id) = v["emergencyReceipt"].as_str() {
            self.controls.acknowledge(id, v["accepted"] == true);
            return true;
        }
        if v["op"].is_string() {
            let Some(broker) = broker else {
                // This connection has no ambient broker, task, logging
                // or approval channel. Cancellation follows the Page.
                if v["op"] == "delegate" {
                    if !self.delegated_call(&v) {
                        return false;
                    }
                } else if let Some(rpc) = v["rpc"].as_u64()
                    && self
                        .tx
                        .try_send(
                            json!({"rpc":rpc,"error":"委托服务只能执行当前请求已确认的操作。"}),
                        )
                        .is_err()
                {
                    return false;
                }
                return true;
            };
            if v["op"] == "service" {
                return self.service(v, bytes);
            }
            if v["op"] == "cancel"
                && let Some(rpc) = v["rpc"].as_u64()
                && self.client.as_ref().is_some_and(|port| port.cancel(rpc))
            {
                return true;
            }
            if v["op"] == "task" {
                if let Some(data) = p.task(v) {
                    self.report(Some(data));
                }
            } else {
                if !broker.handle(&self.tools, &self.tx, &self.controls, v) {
                    return false;
                }
            }
        } else if let Some(id) = v["id"].as_u64() {
            let flight = {
                let mut pending = self.pending.lock().unwrap();
                if !pending.get(&id).is_some_and(|f| f.sent) {
                    return true;
                }
                pending.remove(&id).unwrap()
            };
            if flight.cancelled() {
                // Destination drops the cancelled page. The transport still
                // records a possibly dispatched write.
                flight.fail(self, "cancelled", "调用方已取消等待。");
                return true;
            }
            if flight.until <= Instant::now() {
                self.monitor.timeout("response");
                flight.fail(self, "hostTimeout", "服务调用超时");
                return true;
            }
            if let Destination::Page(page) = &flight.dest
                && (!catalog.bound(&page.caller, p) || *self.epoch.lock().unwrap() != page.epoch)
            {
                flight.fail(
                    self,
                    "callerChanged",
                    "调用方已停用或发生变化，请核对先前操作。",
                );
                return true;
            }
            if let Destination::Peer(peer) = &flight.dest
                && !peer.current(&catalog, self)
            {
                flight.fail(self, "callerChanged", "原调用链已变化，请核对先前操作。");
                return true;
            }
            let accepted = v["acceptedHandover"]
                .as_str()
                .filter(|s| s.len() <= 256)
                .map(str::to_owned);
            let Some(mut msg) = service_reply(v) else {
                flight.fail(self, "serviceProtocol", "服务未返回有效的调用结果");
                return true;
            };
            if let Destination::Page(page) = &flight.dest
                && let Some(lease) = &page.delegation
            {
                let epoch = self.epoch.lock().unwrap().clone();
                match lease.deliver(&msg, &self.directory.snapshot(), &epoch) {
                    Ok(value) => msg = json!({"value":value}),
                    Err(detail) => {
                        flight.fail(self, "delegationUnresolved", detail);
                        return true;
                    }
                }
            }
            if let Some(operation) = flight.dest.operation()
                && p.contract["contractId"].is_string()
                && let Some(value) = msg.get("value")
                && let Err(reason) = rmt_service_contract::check(
                    &p.contract["operations"][operation]["result"],
                    value,
                )
            {
                self.monitor.failed("invalidResult");
                let detail = format!("{}.{operation} 返回结果不符合契约，{reason}。", p.id);
                flight.fail(self, "serviceProtocol", &detail);
                return true;
            }
            let handover = if let Destination::Page(page) = &flight.dest
                && let Some(scope) = &page.continuation
                && scope.is_handover()
            {
                if let Some(credential) = msg.get("value")
                    && (credential.is_null()
                        || !scope.accept(&catalog, page, flight.until, accepted.as_deref()))
                {
                    flight.fail(
                        self,
                        "serviceProtocol",
                        "未确认原任务的交互接管，请重新核对当前工作区。",
                    );
                    return true;
                }
                true
            } else {
                false
            };
            self.monitor.responded();
            flight.settle(&self.monitor, &msg);
            if review
                && !handover
                && let Destination::Page(page) = &flight.dest
                && let Some(ops) = p.contract["operations"].as_object()
                && let Some((method, _)) = ops.iter().find(|(_, rule)| {
                    rule["approval"]["kind"] == "prepared"
                        && rule["approval"]["from"] == page.operation
                })
            {
                self.prepared.remember(
                    page.scope(&p.activation, &p.id),
                    &self.monitor.instance,
                    method,
                    &msg["value"]["review"],
                );
            } else if review && !handover && matches!(flight.dest, Destination::Page(_)) {
                // Legacy optional action previews have a different scope.
                // Never duplicate a page-bound proposal into that cache.
                self.output.review(p, &msg["value"]);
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
                return true;
            }
            if review {
                self.output.review(p, &v["data"]);
            }
            self.output.packet(json!({"epoch":*self.epoch.lock().unwrap(),
                    "event":format!("services.event.{event}"),"providerStamp":p.activation.stamp,"providerActivation":p.activation.id(),"data":v["data"]}),
                );
        }

        true
    }
}

pub(super) struct Worker {
    connection: Arc<Connection>,
    supervisor: Arc<transport::Supervisor>,
    next: u64,
    health_probe: Option<(u64, Receiver<Value>)>,
}
impl Worker {
    pub fn instance(&self) -> &str {
        &self.connection.monitor.instance
    }
    pub fn frozen(&self) -> bool {
        self.connection.monitor.frozen()
    }
    pub fn diagnostics(&self, with_tasks: bool) -> Value {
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
        let runs = self.connection.controls.runs.lock().unwrap();
        let mut view =
            self.connection
                .monitor
                .view(phase, calls + runs.tools.len(), runs.active.len());
        if let Some(state) = self.connection.controls.priority_state() {
            view["priorityStop"] = json!(state);
        }
        if with_tasks {
            view["tasks"] = Impact::tasks(&runs.active);
        }
        view
    }
    pub fn report_priority(&self) {
        let c = &self.connection;
        let Some(status) = c.controls.report_priority(!self.live() || self.finished()) else {
            return;
        };
        let data = json!({"plugin":c.provider.activation.name,"service":c.provider.id,"instance":self.instance(),"status":status});
        if status != "received" {
            crate::journal::record(
                "app",
                "warn",
                "",
                "服务未确认优先停止，请核对任务和设备状态。",
                data.clone(),
            );
        }
        let epoch = c.epoch.lock().unwrap().clone();
        c.output
            .packet(json!({"epoch":epoch,"event":"services.priorityStop","data":data}));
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
        self.connection.phase.released() || self.supervisor.finished()
    }
    pub fn stop(&self) {
        self.supervisor.stop()
    }
    pub fn start(
        launch: Provider,
        endpoints: Vec<(Provider, Arc<health::Monitor>)>,
        context: &Hub,
        diagnostics: health::Diagnostics,
    ) -> Result<Vec<Self>, String> {
        transport::Supervisor::start(launch, endpoints, context, diagnostics)
    }
    pub fn issue(
        &mut self,
        method: &str,
        params: Value,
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
        let effect = Effect::capture(&dest, &c.provider, &params);
        let mut msg = json!({"epoch":"runtime","id":id,"method":method,"params":params});
        if let Destination::Peer(peer) = &dest {
            peer.attach(&c.wake);
            if peer.cancelled() || c.monitor.frozen() {
                return Err("原服务请求已取消或目标未响应。".into());
            }
        }
        if c.client.is_some() && matches!(dest, Destination::Page(_) | Destination::Peer(_)) {
            msg["serviceClient"] = json!(true);
        }
        if let Destination::Page(page) = &dest
            && let Some(lease) = &page.delegation
        {
            msg["delegation"] = json!(lease.token);
        }
        if let Destination::Page(page) = &dest {
            msg["callerScope"] = json!(page.scope(&c.provider.activation, &c.provider.id));
            if let Some(scope) = &page.continuation {
                if !scope.original(self) {
                    return Err("原任务所在的服务连接已关闭。".into());
                }
                msg["continuation"] = scope.frame();
                if let Some(offer) = scope.handover_frame() {
                    msg["handover"] = offer;
                }
            } else if matches!(
                rmt_service_contract::task_role(
                    &c.provider.contract["operations"][&page.operation]
                ),
                Some(rmt_service_contract::TaskRole::Opens(_))
            ) {
                msg["taskOrigin"] = json!(true);
            }
        }
        let mut pending = c.pending.lock().unwrap();
        if !self.live() || pending.len() >= 256 {
            return Err("服务繁忙或已断开".into());
        }
        pending.insert(
            id,
            Flight {
                effect,
                children: Default::default(),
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
            admission: None,
        })
    }

    pub(super) fn begin_drain(&mut self) -> Result<IdleProbe, String> {
        if !self.online() || self.provider().contract["drain"] != true {
            return Err("服务尚未注册或不支持停用等待。".into());
        }
        let admission = self
            .connection
            .controls
            .begin_drain()
            .ok_or("任务登记正在变更。")?;
        let id = self.next;
        let reply = self.probe("runtime.drain", Value::Null)?;
        Ok(IdleProbe {
            connection: self.connection.clone(),
            reply: Some(reply),
            hold: Some(id),
            admission: Some(admission),
        })
    }

    pub(super) fn check_drained(&mut self, original: &IdleProbe) -> Result<IdleProbe, String> {
        if !self.online()
            || !Arc::ptr_eq(&self.connection, &original.connection)
            || original.reply.is_some()
            || original.admission.is_none()
        {
            return Err("等待停用的服务连接已变化。".into());
        }
        let id = original.hold.ok_or("缺少服务暂停回执。")?;
        let reply = self.probe("runtime.drained", json!({"reservation":id}))?;
        Ok(IdleProbe {
            connection: self.connection.clone(),
            reply: Some(reply),
            hold: None,
            admission: None,
        })
    }

    pub fn probe(&mut self, method: &str, params: Value) -> Result<Receiver<Value>, String> {
        let (tx, rx) = mpsc::channel();
        self.issue(
            method,
            params,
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
    admission: Option<control::Hold>,
}

impl IdleProbe {
    pub(super) fn settled(&self) -> bool {
        self.connection.phase.released() && self.connection.controls.runs.lock().unwrap().empty()
    }
    pub(super) fn unconfirmed(&self) -> bool {
        self.connection.monitor.unconfirmed.load(Ordering::Acquire)
    }
    pub(super) fn reserve_admission(&mut self) -> bool {
        self.admission = self.connection.controls.reserve();
        self.admission.is_some()
    }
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
    fn page_flight(provider: &Activation, write: bool, sent: bool) -> Flight {
        Flight {
            effect: if write {
                Effect::Write(None)
            } else {
                Effect::Plain
            },
            children: Default::default(),
            dest: Destination::Page(Page {
                delegation: None,
                skills: None,
                continuation: None,
                generation: provider.admission().unwrap(),
                cancel: Default::default(),
                epoch: "test".into(),
                id: 1,
                operation: "save".into(),
                caller: Activation::sample("consumer", "a"),
                initialize: None,
            }),
            until: Instant::now(),
            sent,
        }
    }

    #[test]
    fn scope_only_correlates_the_same_caller_page_and_receiving_activation() {
        let provider = Activation::sample("provider", "a");
        let Destination::Page(mut page) = page_flight(&provider, false, false).dest else {
            unreachable!()
        };
        let first = page.scope(&provider, "meter");
        page.id += 1;
        page.operation = "commit".into();
        assert_eq!(page.scope(&provider, "meter"), first);
        assert_ne!(page.scope(&provider, "other"), first);
        assert_ne!(
            page.scope(&Activation::sample("provider", "a"), "meter"),
            first
        );
        page.epoch = "reloaded".into();
        assert_ne!(page.scope(&provider, "meter"), first);
        page.epoch = "test".into();
        page.caller = Activation::sample("consumer", "a");
        assert_ne!(page.scope(&provider, "meter"), first);
    }

    #[test]
    fn the_writer_cannot_dispatch_queued_work_after_a_pause_even_if_reopened() {
        let provider = Activation::sample("source", "a");
        let mut earlier = page_flight(&provider, true, false);
        let pause = provider.pause_admission().unwrap();
        assert!(!earlier.dispatch(&provider));
        drop(pause);
        assert!(!earlier.dispatch(&provider));
        assert_eq!(
            earlier.error("cancelled", "")["error"]["code"],
            "notDispatched"
        );
        let mut fresh = page_flight(&provider, true, false);
        assert!(fresh.dispatch(&provider));
        assert!(fresh.sent);
    }

    #[test]
    fn only_dispatched_writes_are_unknown_on_transport_loss() {
        for code in ["disconnected", "hostTimeout", "callerChanged"] {
            for write in [true, false] {
                for sent in [true, false] {
                    let provider = Activation::sample("source", "a");
                    let flight = page_flight(&provider, write, sent);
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
