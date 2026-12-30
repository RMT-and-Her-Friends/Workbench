//! One service binding per caller. All tools in the same invocation of the
//! service or workspace share it. Entries do not keep retired services alive.
use super::{
    CallError, Connection, Server, State,
    logging::{Call, CallTrace, SessionLog},
};
use crate::plugins::{Instance, ServicePolicy};
use rmcp::{
    RoleClient,
    model::{CallToolRequestParams, ClientRequest, JsonRpcMessage, RequestId},
    service::{RxJsonRpcMessage, TxJsonRpcMessage},
    transport::{TokioChildProcess, Transport},
};
use rmt_workbench::storage;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{OnceCell, OwnedSemaphorePermit, RwLock, Semaphore, oneshot, watch};

pub(super) struct Endpoint {
    pub sync: tokio::sync::Mutex<()>,
    pub state: Mutex<State>,
    pub calls: Option<Arc<Semaphore>>,
    pub busy: RwLock<()>,
}

impl Endpoint {
    pub fn new(policy: ServicePolicy) -> Self {
        let limit = policy
            .concurrency
            .map(|n| n.get())
            .or_else(|| (policy.instance == Instance::Exclusive).then_some(1));
        Self {
            sync: Default::default(),
            state: Default::default(),
            calls: limit.map(|n| Arc::new(Semaphore::new(n))),
            busy: Default::default(),
        }
    }
}

// rmcp's high-level call_tool handles multi-round replies, but hides the
// request ID and stops waiting on cancellation. Pass a local key to our
// transport only. It removes the key before writing to the plugin and binds
// the slot and log attribution to the actual JSON-RPC ID for each round.
const CALL_KEY: &str = "local.rmt/internalCall";
struct ActiveCall {
    trace: CallTrace,
    reply: Option<oneshot::Receiver<()>>,
}

#[derive(Clone, Default)]
pub(super) struct CallTracker(Arc<Mutex<HashMap<u64, ActiveCall>>>);

pub(super) struct PendingCalls {
    tracker: CallTracker,
    calls: HashMap<RequestId, (oneshot::Sender<()>, Call)>,
}

impl CallTracker {
    pub fn pair() -> (Self, PendingCalls) {
        let tracker = Self::default();
        (
            tracker.clone(),
            PendingCalls {
                tracker,
                calls: HashMap::new(),
            },
        )
    }

    pub fn begin(&self, params: &mut CallToolRequestParams, trace: String) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        params
            .meta
            .get_or_insert_default()
            .insert(CALL_KEY.into(), key.into());
        // Transport callbacks run on a different thread. Capture both IDs
        // from the dispatching task, never from plugin-supplied metadata.
        self.0.lock().unwrap().insert(
            key,
            ActiveCall {
                trace: Arc::new((trace, crate::trace::scope())),
                reply: None,
            },
        );
        key
    }

    fn take_pending(&self, key: u64) -> Option<oneshot::Receiver<()>> {
        // Removal and prepare() use the same lock. If cancelled before the
        // transport claims it, this key can never be sent later.
        let mut reply = self.0.lock().unwrap().remove(&key)?.reply?;
        (reply.try_recv() == Err(oneshot::error::TryRecvError::Empty)).then_some(reply)
    }

    pub fn finish(
        &self,
        key: u64,
        permit: Option<OwnedSemaphorePermit>,
        session: &Arc<Connection>,
        endpoint: &Arc<Endpoint>,
    ) {
        let Some(reply) = self.take_pending(key) else {
            return;
        };
        if session.closed() {
            return;
        }
        let endpoint = Arc::downgrade(endpoint);
        let session = Arc::downgrade(session);
        tokio::spawn(async move {
            let _permit = permit;
            // A cooperative plugin may stop silently. After a short grace
            // period, queue a fair writer so new calls cannot keep the old
            // connection alive forever. Let every other active call finish.
            tokio::select! {
                biased;
                _ = reply => (),
                _ = async {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let Some(endpoint) = endpoint.upgrade() else { return };
                    let _idle = endpoint.busy.write().await;
                    let _refresh = endpoint.sync.lock().await;
                    if let Some(session) = session.upgrade() && !session.closed() {
                        session.log.event("warn", "中断的工具调用未返回，正在关闭空闲服务连接");
                        session.service.cancellation_token().cancel();
                    }
                } => (),
            }
        });
    }
}

impl PendingCalls {
    fn prepare(
        &mut self,
        message: &mut TxJsonRpcMessage<RoleClient>,
        log: &Arc<SessionLog>,
    ) -> bool {
        if let JsonRpcMessage::Request(r) = message
            && let ClientRequest::CallToolRequest(call) = &mut r.request
        {
            let Some(key) = call
                .params
                .meta
                .as_mut()
                .and_then(|meta| meta.remove(CALL_KEY))
                .and_then(|value| value.as_u64())
            else {
                return false;
            };
            let mut active = self.tracker.0.lock().unwrap();
            let Some(slot) = active.get_mut(&key) else {
                return false;
            };
            let (done, reply) = oneshot::channel();
            slot.reply = Some(reply);
            // Hold the log guard in the transport, even when a caller stops
            // waiting. Drop it in wire order on response, error or disconnect.
            self.calls
                .insert(r.id.clone(), (done, log.calling(&slot.trace)));
        }
        true
    }

    fn received(&mut self, message: &RxJsonRpcMessage<RoleClient>) {
        let id = match message {
            JsonRpcMessage::Response(r) => Some(&r.id),
            JsonRpcMessage::Error(e) => e.id.as_ref(),
            _ => None,
        };
        if let Some(id) = id {
            // Dropping the sender also wakes the waiter on disconnect.
            self.calls.remove(id);
        }
    }
}

#[test]
fn only_the_active_wire_request_can_release_a_slot() {
    use oneshot::error::TryRecvError;
    use rmcp::model::CallToolRequest;
    use serde_json::json;

    let (tracker, mut pending) = CallTracker::pair();
    let request = |id| {
        let mut params = CallToolRequestParams::new("probe");
        params
            .meta
            .get_or_insert_default()
            .insert("progressToken".into(), json!(id));
        let key = tracker.begin(&mut params, format!("trace-{id}"));
        let request = ClientRequest::CallToolRequest(CallToolRequest::new(params));
        (
            key,
            TxJsonRpcMessage::<RoleClient>::request(request, RequestId::Number(id)),
        )
    };
    let log = Arc::new(SessionLog::new("probe", "probe/worker", 42));
    let (unsent, mut stale) = request(1);
    assert!(tracker.take_pending(unsent).is_none());
    assert!(!pending.prepare(&mut stale, &log));

    let (first, mut a) = request(2);
    let (second, mut b) = request(3);
    assert!(pending.prepare(&mut a, &log));
    assert!(pending.prepare(&mut b, &log));
    assert_eq!(log.trace(), Default::default());
    assert_eq!(
        serde_json::to_value(a).unwrap()["params"],
        json!({"name":"probe","_meta":{"progressToken":2}})
    );
    // A response can beat the cancellation of a different, still-running call.
    pending.received(
        &serde_json::from_value(json!({
            "jsonrpc":"2.0","id":3,"result":{"content":[]}
        }))
        .unwrap(),
    );
    assert!(tracker.take_pending(second).is_none());
    let mut waiting = tracker.take_pending(first).unwrap();
    assert_eq!(waiting.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(log.trace().0, "trace-2");
    pending.received(
        &serde_json::from_value(json!({
            "jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"failed"}
        }))
        .unwrap(),
    );
    assert_eq!(waiting.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(log.trace(), Default::default());
    assert!(pending.calls.is_empty());

    let (third, mut c) = request(4);
    assert!(pending.prepare(&mut c, &log));
    let mut waiting = tracker.take_pending(third).unwrap();
    assert_eq!(log.trace().0, "trace-4");
    drop(pending);
    assert_eq!(waiting.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(log.trace(), Default::default());
}

// Keep internal identifiers out of the namespace accepted by the UI, even
// when creating a cryptographically random preview identifier fails.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PrivateId {
    Internal(String),
    Preview(String),
}

pub(super) struct Binding {
    server: Weak<Server>,
    private_id: Option<PrivateId>,
    owner: OnceCell<OwnedSemaphorePermit>,
}

impl Binding {
    pub fn new(server: &Arc<Server>, allow_preview: bool) -> Arc<Self> {
        let policy = server.launch.policy;
        Arc::new(Self {
            server: Arc::downgrade(server),
            private_id: (policy.instance == Instance::Isolated).then(|| {
                if allow_preview
                    && policy.session_preview
                    && let Ok(id) = rmt_workbench::token()
                {
                    return PrivateId::Preview(id);
                }
                PrivateId::Internal(storage::unique())
            }),
            owner: OnceCell::new(),
        })
    }

    pub fn preview_id(&self) -> Option<&str> {
        match &self.private_id {
            Some(PrivateId::Preview(id)) => Some(id),
            _ => None,
        }
    }

    // Exclusive ownership spans the caller's whole run, including gaps between
    // steps. The per-call semaphore is independent and never held when idle.
    pub async fn endpoint(&self, server: &Server) -> Result<Arc<Endpoint>, CallError> {
        if let Some(id) = &self.private_id {
            let mut private = server.private.lock().unwrap();
            return Ok(private
                .entry(id.clone())
                .or_insert_with(|| Arc::new(Endpoint::new(server.launch.policy)))
                .clone());
        }
        if server.launch.policy.instance == Instance::Exclusive {
            self.owner
                .get_or_try_init(|| async {
                    server
                        .owners
                        .clone()
                        .acquire_owned()
                        .await
                        .map_err(|_| CallError::Changed)
                })
                .await?;
        }
        Ok(server.catalog.clone())
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        if let Some(id) = &self.private_id
            && let Some(server) = self.server.upgrade()
        {
            server.private.lock().unwrap().remove(id);
        }
    }
}

// A polling rule has a longer lifetime than a single probe. Retain only its
// isolated instances. Never reserve exclusive hardware between samples.
#[derive(Default)]
pub(crate) struct Monitor {
    bindings: Vec<Arc<Binding>>,
}

impl Monitor {
    pub(super) fn binding(&mut self, server: &Arc<Server>) -> Arc<Binding> {
        if server.launch.policy.instance != Instance::Isolated {
            return Binding::new(server, false);
        }
        self.bindings.retain(|b| b.server.strong_count() > 0);
        if let Some(b) = self
            .bindings
            .iter()
            .find(|b| b.server.as_ptr() == Arc::as_ptr(server))
        {
            return b.clone();
        }
        let binding = Binding::new(server, false);
        self.bindings.push(binding.clone());
        binding
    }
}

// Every transport subscribes before it may spawn, including discovery and
// handshakes. A late subscriber sees retirement and cannot start a process.
// Unlike a Server or Connection reference, the receiver lives exactly until
// the child exits and its instance data has been cleaned up.
#[derive(Clone, Default)]
pub(super) struct Processes {
    retired: watch::Sender<bool>,
    failed: Arc<AtomicBool>,
}

impl Processes {
    pub fn retire(&self) {
        self.retired.send_replace(true);
    }

    pub fn retired(&self) -> bool {
        *self.retired.borrow()
    }

    pub fn start(
        &self,
        closing: watch::Receiver<bool>,
        slot: Option<OwnedSemaphorePermit>,
    ) -> Result<Process, CallError> {
        let retired = self.retired.subscribe();
        if *closing.borrow() || *retired.borrow() {
            return Err(CallError::Changed);
        }
        if self.failed.load(Ordering::Acquire) {
            return Err("无法确认旧服务已退出并清理实例目录。".into());
        }
        Ok(Process {
            closing,
            retired,
            slot,
            failed: self.failed.clone(),
        })
    }

    pub fn finished(&self) -> bool {
        self.retired.receiver_count() == 0 && !self.failed.load(Ordering::Acquire)
    }

    pub async fn wait(&self) -> Result<(), String> {
        self.retired.closed().await;
        if self.failed.load(Ordering::Acquire) {
            return Err("无法确认旧服务已退出并清理实例目录，请重启工作台后重试。".into());
        }
        Ok(())
    }
}

pub(super) struct Process {
    closing: watch::Receiver<bool>,
    retired: watch::Receiver<bool>,
    slot: Option<OwnedSemaphorePermit>,
    failed: Arc<AtomicBool>,
}

impl Process {
    // Never remove a directory a child may still be using. Also keep the
    // barrier closed if the owned directory cannot be cleaned up safely.
    fn finish(self, mut data: InstanceData, exited: bool) {
        data.preserve = !exited;
        let dir = data.dir.clone();
        drop(data);
        if !exited
            || !matches!(fs::symlink_metadata(dir), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            self.failed.store(true, Ordering::Release);
            if let Some(slot) = &self.slot {
                slot.semaphore().close();
            }
        }
    }
}

struct Child {
    tasks: Option<super::tasks::Pipe>,
    transport: TokioChildProcess,
    pending: PendingCalls,
    log: Arc<SessionLog>,
    data: InstanceData,
    process: Process,
}

pub(super) struct ManagedChild(Option<Child>);

impl ManagedChild {
    pub fn new(
        transport: TokioChildProcess,
        data: InstanceData,
        process: Process,
        log: Arc<SessionLog>,
        pending: PendingCalls,
        tasks: Option<super::tasks::Pipe>,
    ) -> Self {
        Self(Some(Child {
            tasks,
            transport,
            pending,
            log,
            data,
            process,
        }))
    }
}

impl Transport<RoleClient> for ManagedChild {
    type Error = std::io::Error;

    fn send(
        &mut self,
        mut item: TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        let child = self.0.as_mut().unwrap();
        let ready = !*child.process.retired.borrow()
            && !*child.process.closing.borrow()
            && child.pending.prepare(&mut item, &child.log);
        let send = ready.then(|| child.transport.send(item));
        async move { send.ok_or(std::io::ErrorKind::Interrupted)?.await }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        let child = self.0.as_mut()?;
        tokio::select! {
            biased;
            _ = child.process.closing.wait_for(|closing| *closing) => None,
            _ = child.process.retired.wait_for(|retired| *retired) => None,
            message = child.transport.receive() => {
                match &message {
                    Some(message) => {
                        child.pending.received(message);
                        child.log.observe(message);
                        if let Some(tasks) = &child.tasks { tasks.observe(message); }
                    }
                    None => child.log.event("warn", "MCP 服务连接断开"),
                }
                message
            },
        }
    }

    async fn close(&mut self) -> std::io::Result<()> {
        if let Some(child) = &mut self.0 {
            child.tasks.take();
            child.transport.graceful_shutdown().await.inspect_err(|_| {
                child.log.event("warn", "MCP 服务未能正常退出");
            })?;
            child.log.event("debug", "MCP 服务连接已关闭");
            let child = self.0.take().unwrap();
            child.process.finish(child.data, true);
        }
        Ok(())
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        // A cancelled handshake or failed close skips normal shutdown. Await
        // the process tree even here, and fail closed if exit can't be proven.
        if let Some(mut child) = self.0.take() {
            child.tasks.take();
            tokio::spawn(async move {
                if *child.process.retired.borrow() {
                    // Even a service interrupted during initialize may have
                    // opened its data files. Allow its EOF handler to finish.
                    let _ = child.transport.graceful_shutdown().await;
                }
                let exited = if let Some(mut process) = child.transport.into_inner() {
                    let _ = process.start_kill();
                    process.wait().await.is_ok()
                } else {
                    true
                };
                child.process.finish(child.data, exited);
            });
        }
    }
}

pub(super) struct InstanceData {
    pub id: String,
    pub dir: PathBuf,
    preserve: bool,
}

impl InstanceData {
    pub fn create(runtime: &Path) -> Result<Self, String> {
        let fail = "无法创建插件实例目录。";
        fs::create_dir_all(runtime).map_err(|_| fail)?;
        if dunce::canonicalize(runtime).as_deref().ok() != Some(runtime) {
            return Err("插件运行目录不能重定向。".into());
        }
        let id = storage::unique();
        let dir = runtime.join(&id);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(false).create(&dir).map_err(|_| fail)?;
        Ok(Self {
            id,
            dir,
            preserve: false,
        })
    }
}

impl Drop for InstanceData {
    fn drop(&mut self) {
        if !self.preserve && dunce::canonicalize(&self.dir).as_ref().ok() == Some(&self.dir) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

#[test]
fn an_unconfirmed_exit_keeps_the_directory_and_blocks_replacement() {
    let home = super::instance_tests::Home(
        dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rmt-exit-{}", storage::unique())),
    );
    let data = InstanceData::create(&home.0).unwrap();
    let marker = data.dir.join("still-live");
    fs::write(&marker, "pending").unwrap();
    let group = Processes::default();
    let (closing, receiver) = watch::channel(false);
    let process = group.start(receiver, None).unwrap();
    process.finish(data, false);
    assert_eq!(fs::read_to_string(marker).unwrap(), "pending");
    assert!(group.start(closing.subscribe(), None).is_err());
    group.retire();
    assert!(!group.finished());
}
