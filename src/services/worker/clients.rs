//! Calls between services use the existing worker queue. Only the hub can
//! start or select a target. Pipe readers enqueue a bounded request and return.
//! Routes keep weak references to the original connections, never a process.
use super::*;
use crate::plugins::AdmissionWindow;
use std::sync::Weak;

const UNAVAILABLE: &str = "原服务调用或提供方已失效，请重新发现服务。";
const DENIED: &str = "服务依赖、授权、注册或请求范围不匹配。";
const BUSY: &str = "服务间调用已达上限，请稍后再试。";
const MAX_DEPTH: usize = 6;
const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_PENDING: usize = 64 * 1024 * 1024;
// Count the original wire size until the downstream request is retired.
// A few cold targets must not fill the inbox with large pending requests.
struct Reservation(Arc<Mutex<usize>>, usize);
impl Reservation {
    fn reserve(counter: &Arc<Mutex<usize>>, bytes: usize) -> Result<Self, &'static str> {
        if bytes > MAX_FRAME {
            return Err("服务间调用超出单条消息限制。");
        }
        let mut used = counter.lock().unwrap();
        *used = used
            .checked_add(bytes)
            .filter(|total| *total <= MAX_PENDING)
            .ok_or(BUSY)?;
        Ok(Self(counter.clone(), bytes))
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        *self.0.lock().unwrap() -= self.1;
    }
}

#[derive(Default)]
pub(super) struct Children(Vec<Weak<Cancellation>>);
impl Drop for Children {
    fn drop(&mut self) {
        for child in self.0.iter().filter_map(Weak::upgrade) {
            child.cancel();
        }
    }
}

#[derive(Clone)]
struct Hop {
    source: Weak<Connection>,
    activation: Activation,
    window: AdmissionWindow,
    cancel: Arc<Cancellation>,
}

#[derive(Clone)]
struct Trace {
    caller: Activation,
    epoch: String,
    sources: Vec<Hop>,
}
impl Trace {
    fn extend(origin: &Arc<Connection>, flight: &Flight) -> Result<Self, &'static str> {
        if !flight.sent || flight.cancelled() || flight.until <= Instant::now() {
            return Err(UNAVAILABLE);
        }
        let (mut chain, window, cancel) = match &flight.dest {
            Destination::Page(p) if p.delegation.is_none() => (
                Self {
                    caller: p.caller.clone(),
                    epoch: p.epoch.clone(),
                    sources: vec![],
                },
                &p.generation,
                &p.cancel,
            ),
            Destination::Peer(call) => (
                call.reply.trace.clone(),
                &call.generation,
                &call.reply.cancel,
            ),
            _ => return Err(DENIED),
        };
        if chain.sources.len() >= MAX_DEPTH {
            return Err(DENIED);
        }
        chain.sources.push(Hop {
            source: Arc::downgrade(origin),
            activation: origin.provider.activation.clone(),
            window: window.clone(),
            cancel: cancel.clone(),
        });
        Ok(chain)
    }
    fn origin(&self) -> Option<Arc<Connection>> {
        self.sources.last()?.source.upgrade()
    }
    fn cancelled(&self) -> bool {
        self.sources.iter().any(|s| s.cancel.cancelled())
    }
    fn current(&self, catalog: &Publication) -> Option<Arc<Connection>> {
        if self.cancelled() {
            return None;
        }
        let mut prev: Option<Arc<Connection>> = None;
        for hop in &self.sources {
            let source = hop.source.upgrade()?;
            if !source.phase.online() || !catalog.runtime_enabled(&source.provider) {
                return None;
            }
            if let Some(prior) = prev {
                catalog.linked_operations(
                    &prior.provider,
                    &source.provider,
                    source.monitor.registered(),
                )?;
            } else if !catalog.bound(&self.caller, &source.provider)
                || *source.epoch.lock().unwrap() != self.epoch
            {
                return None;
            }
            prev = Some(source)
        }
        prev
    }
    fn gates(&self) -> Vec<(&Activation, &AdmissionWindow)> {
        self.sources
            .iter()
            .map(|p| (&p.activation, &p.window))
            .collect()
    }
}

struct Reply {
    _reservation: Reservation,
    trace: Trace,
    rpc: u64,
    cancel: Arc<Cancellation>,
}
fn send(source: &Connection, rpc: u64, result: Value) {
    if source.phase.online()
        && source
            .tx
            .try_send(json!({"rpc":rpc,"result":result}))
            .is_err()
    {
        // A full return queue cannot be worked around by sending to a new instance.
        source.stop()
    }
}
fn refused(reason: &str) -> Value {
    json!({"error":{"code":"notDispatched","detail":reason}})
}
impl Reply {
    fn complete(&self, result: Value) {
        if let Some(origin) = self.trace.origin() {
            send(&origin, self.rpc, result)
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.cancelled() || self.trace.cancelled()
    }
}

pub(in crate::services) struct Peer {
    reply: Arc<Reply>,
    generation: AdmissionWindow,
    pub(super) operation: String,
}
impl Peer {
    pub(super) fn current(&self, catalog: &Publication, target: &Connection) -> bool {
        if self.cancelled() {
            return false;
        }
        self.reply
            .trace
            .current(catalog)
            .and_then(|source| {
                catalog.linked_operations(
                    &source.provider,
                    &target.provider,
                    target.monitor.registered(),
                )
            })
            .is_some_and(|ops| ops.contains(&self.operation))
    }
    pub(super) fn accept(&self, activation: &Activation, commit: impl FnOnce()) -> bool {
        let mut gates = self.reply.trace.gates();
        gates.push((activation, &self.generation));
        Activation::accept_chain(gates, commit)
    }
    pub(super) fn cancelled(&self) -> bool {
        self.reply.cancelled()
    }
    pub(super) fn attach(&self, wake: &SyncSender<()>) {
        let _ = self.reply.cancel.wake.set(wake.clone());
    }
    pub(super) fn complete(self, msg: Value) {
        self.reply.complete(msg)
    }
}

pub(super) struct Port {
    bytes: Arc<Mutex<usize>>,
    tx: SyncSender<Job>,
    active: Mutex<HashMap<u64, Weak<Cancellation>>>,
}

struct Job {
    reply: Arc<Reply>,
    started: Instant,
    until: Instant,
    service: String,
    version: u64,
    operation: Option<String>,
    instance: Option<String>,
    params: Value,
    target: Option<(Activation, AdmissionWindow, String)>,
}

impl Port {
    pub(super) fn cancel(&self, rpc: u64) -> bool {
        let Some(flag) = self
            .active
            .lock()
            .unwrap()
            .get(&rpc)
            .and_then(Weak::upgrade)
        else {
            return false;
        };
        flag.cancel();
        true
    }
    fn submit(
        &self,
        origin: &Arc<Connection>,
        rpc: u64,
        mut v: Value,
        bytes: usize,
    ) -> Result<(), &'static str> {
        let reservation = Reservation::reserve(&self.bytes, bytes)?;
        let parent = v["request"].as_u64().ok_or(DENIED)?;
        let service = v["service"]
            .as_str()
            .filter(|s| crate::domain::valid_tool_id(s))
            .ok_or(DENIED)?
            .to_owned();
        let version = v["version"].as_u64().ok_or(DENIED)?;
        let (operation, instance) = if v.get("operation").is_some() {
            if v.as_object().is_none_or(|obj| obj.len() != 8) || v.get("params").is_none() {
                return Err(DENIED);
            }
            (
                Some(
                    v["operation"]
                        .as_str()
                        .filter(|s| crate::domain::valid_tool_id(s))
                        .ok_or(DENIED)?
                        .to_owned(),
                ),
                Some(
                    v["instance"]
                        .as_str()
                        .filter(|s| s.len() <= 256)
                        .ok_or(DENIED)?
                        .to_owned(),
                ),
            )
        } else {
            if v.as_object().is_none_or(|obj| obj.len() != 5) {
                return Err(DENIED);
            }
            (None, None)
        };
        let cancel = Arc::new(Cancellation::default());
        {
            let mut live = self.active.lock().unwrap();
            live.retain(|_, v| v.strong_count() > 0);
            if live.len() >= 16 || live.contains_key(&rpc) {
                return Err(BUSY);
            }
            live.insert(rpc, Arc::downgrade(&cancel));
        }
        let (trace, until) = {
            let mut pending = origin.pending.lock().unwrap();
            let flight = pending.get_mut(&parent).ok_or(UNAVAILABLE)?;
            let trace = Trace::extend(origin, flight)?;
            flight.children.0.retain(|c| c.strong_count() > 0);
            flight.children.0.push(Arc::downgrade(&cancel));
            (trace, flight.until)
        };
        let reply = Arc::new(Reply {
            trace,
            rpc,
            cancel,
            _reservation: reservation,
        });
        self.tx
            .try_send(Job {
                reply,
                started: Instant::now(),
                until,
                service,
                version,
                operation,
                instance,
                params: v["params"].take(),
                target: None,
            })
            .map_err(|_| BUSY)
    }
}

impl Connection {
    pub(super) fn service(self: &Arc<Self>, v: Value, bytes: usize) -> bool {
        let Some(rpc) = v["rpc"].as_u64().filter(|n| *n > 0) else {
            return false;
        };
        let result = self
            .client
            .as_ref()
            .ok_or(DENIED)
            .and_then(|port| port.submit(self, rpc, v, bytes));
        if let Err(reason) = result {
            send(self, rpc, refused(reason))
        }
        true
    }
}

pub(in crate::services) struct Router {
    bytes: Arc<Mutex<usize>>,
    tx: SyncSender<Job>,
    rx: Receiver<Job>,
    waiting: Vec<Job>,
}

impl Default for Router {
    fn default() -> Self {
        let (tx, rx) = mpsc::sync_channel(48);
        Self {
            bytes: Default::default(),
            tx,
            rx,
            waiting: vec![],
        }
    }
}
impl Router {
    pub(super) fn port(&self) -> Port {
        Port {
            bytes: self.bytes.clone(),
            tx: self.tx.clone(),
            active: Mutex::default(),
        }
    }
}

impl Job {
    fn step(&mut self, hub: &mut Hub) -> Result<bool, String> {
        if self.until <= Instant::now() || self.reply.cancelled() {
            return Err(UNAVAILABLE.into());
        }
        let catalog = hub.directory.snapshot();
        let origin = self.reply.trace.current(&catalog).ok_or(UNAVAILABLE)?;
        let Some(provider) = catalog
            .linked(&origin.provider, &self.service)
            .filter(|p| p.version == self.version)
        else {
            if self.operation.is_none() && self.target.is_none() {
                self.reply.complete(json!({"value":null}));
                return Ok(true);
            }
            return Err(UNAVAILABLE.into());
        };
        let slot = provider.slot();
        if self
            .reply
            .trace
            .sources
            .iter()
            .any(|hop| hop.activation == provider.activation)
        {
            return Err("服务依赖不能递归调用同一安装。".into());
        }
        if hub.busy(&provider.activation.name)
            || hub
                .background
                .get(&slot)
                .is_some_and(|b| !b.accepts_calls())
        {
            return Err(UNAVAILABLE.into());
        }
        if !Activation::accept_chain(self.reply.trace.gates(), || {}) {
            return Err(UNAVAILABLE.into());
        }
        if let Some(operation) = &self.operation {
            // A call can only address the exact online instance returned by
            // discovery. Only a new discovery is allowed to start a process.
            let generation = provider.activation.admission()?;
            let worker = hub
                .workers
                .get_mut(&slot)
                .filter(|w| {
                    w.online()
                        && !w.frozen()
                        && w.provider().same_endpoint(&provider)
                        && Some(w.instance()) == self.instance.as_deref()
                })
                .ok_or(UNAVAILABLE)?;
            let methods = catalog
                .linked_operations(
                    &origin.provider,
                    &provider,
                    worker.connection.monitor.registered(),
                )
                .ok_or(DENIED)?;
            if !methods.contains(operation) {
                return Err(DENIED.into());
            }
            let rule = &provider.contract["operations"][operation];
            rmt_service_contract::check(&rule["params"], &self.params)
                .map_err(|e| format!("服务参数无效，{e}"))?;
            let until = self.until.min(
                self.started
                    + Duration::from_millis(
                        rule["timeout"]
                            .as_u64()
                            .unwrap_or(30_000)
                            .clamp(100, 1_800_000),
                    ),
            );
            let peer = Peer {
                reply: self.reply.clone(),
                generation,
                operation: operation.clone(),
            };
            worker.issue(
                &format!("{}.{operation}", self.service),
                self.params.take(),
                None,
                Destination::Peer(Box::new(peer)),
                until,
            )?;
            return Ok(true);
        }
        if self.target.is_none() {
            if let Some(reason) = provider.startup_issue(&catalog, &hub.tools) {
                return Err(reason);
            }
            let generation = provider.activation.admission()?;
            let worker = hub.worker(provider.clone())?;
            self.target = Some((
                provider.activation.clone(),
                generation,
                worker.instance().to_owned(),
            ));
            self.until = self.until.min(self.started + Duration::from_secs(10));
        }
        let (activation, generation, instance) = self.target.as_ref().ok_or(UNAVAILABLE)?;
        let worker = hub
            .workers
            .get(&slot)
            .filter(|w| {
                w.live()
                    && !w.frozen()
                    && w.instance() == instance
                    && w.provider().same_endpoint(&provider)
            })
            .ok_or(UNAVAILABLE)?;
        if activation != &provider.activation || !activation.accept(generation, || {}) {
            return Err(UNAVAILABLE.into());
        }
        if !worker.online() {
            return Ok(false);
        }
        let ops = catalog
            .linked_operations(
                &origin.provider,
                &provider,
                worker.connection.monitor.registered(),
            )
            .ok_or(DENIED)?;
        let reference = json!({"service":self.service,"version":self.version,"instance":instance,"operations":ops,
            "plugin":activation.name,"stamp":activation.stamp,"activation":activation.id()});
        if !catalog.if_current(|| {}) || self.reply.cancelled() {
            return Err(UNAVAILABLE.into());
        }
        self.reply.complete(json!({"value":reference}));
        Ok(true)
    }
}

impl Hub {
    pub(in crate::services) fn clients_pending(&self) -> bool {
        !self.clients.waiting.is_empty()
            || self.workers.values().any(|w| {
                let c = &w.connection;
                c.client.is_some() && !c.pending.lock().unwrap().is_empty()
            })
    }
    pub(in crate::services) fn poll_clients(&mut self) {
        let mut jobs = std::mem::take(&mut self.clients.waiting);
        jobs.extend(self.clients.rx.try_iter().take(24));
        for mut job in jobs {
            match job.step(self) {
                Ok(true) => {}
                Ok(false) if self.clients.waiting.len() < 64 => self.clients.waiting.push(job),
                Ok(false) => job.reply.complete(refused(BUSY)),
                Err(reason) => job.reply.complete(refused(&reason)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completion_and_disconnection_release_the_budget_and_cancel_children() {
        let count = Arc::new(Mutex::new(0));
        assert!(Reservation::reserve(&count, MAX_FRAME + 1).is_err());
        let mut reserved = vec![];
        for _ in 0..MAX_PENDING / MAX_FRAME {
            reserved.push(Reservation::reserve(&count, MAX_FRAME).unwrap());
        }
        assert!(Reservation::reserve(&count, 1).is_err());
        reserved.pop();
        drop(Reservation::reserve(&count, 500).unwrap());
        drop(reserved);
        assert_eq!(*count.lock().unwrap(), 0);
        let child = Arc::new(Cancellation::default());
        let pending = Children(vec![Arc::downgrade(&child)]);
        assert!(!child.cancelled());
        drop(pending);
        assert!(child.cancelled());
    }
}
