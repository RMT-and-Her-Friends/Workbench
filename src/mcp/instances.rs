//! One service binding per caller. All tools in the same invocation of the
//! macro engine or agent share it. Entries do not keep retired services alive.
use super::{CallError, Server, State, logging::SessionLog};
use crate::plugins::{Instance, ServicePolicy};
use rmcp::{
    RoleClient,
    service::{RxJsonRpcMessage, TxJsonRpcMessage},
    transport::{TokioChildProcess, Transport},
};
use rmt_workbench::storage;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OnceCell, OwnedSemaphorePermit, Semaphore, watch};

pub(super) struct Endpoint {
    pub sync: tokio::sync::Mutex<()>,
    pub state: Mutex<State>,
    pub calls: Option<Semaphore>,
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
            calls: limit.map(Semaphore::new),
        }
    }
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
    pub fn new(server: &Arc<Server>, monitoring: bool) -> Arc<Self> {
        let policy = server.launch.policy;
        Arc::new(Self {
            server: Arc::downgrade(server),
            private_id: (policy.instance == Instance::Isolated).then(|| {
                if !monitoring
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
            return Binding::new(server, true);
        }
        self.bindings.retain(|b| b.server.strong_count() > 0);
        if let Some(b) = self
            .bindings
            .iter()
            .find(|b| b.server.as_ptr() == Arc::as_ptr(server))
        {
            return b.clone();
        }
        let binding = Binding::new(server, true);
        self.bindings.push(binding.clone());
        binding
    }
}

// Keep these resources with the transport. A service can report cancellation
// while the child is still exiting, and an old snapshot may outlive the child.
struct Child {
    transport: TokioChildProcess,
    log: Arc<SessionLog>,
    _data: InstanceData,
    slot: Option<OwnedSemaphorePermit>,
    closing: watch::Receiver<bool>,
}

pub(super) struct ManagedChild(Option<Child>);

impl ManagedChild {
    pub fn new(
        transport: TokioChildProcess,
        data: InstanceData,
        slot: Option<OwnedSemaphorePermit>,
        closing: watch::Receiver<bool>,
        log: Arc<SessionLog>,
    ) -> Self {
        Self(Some(Child {
            transport,
            log,
            _data: data,
            slot,
            closing,
        }))
    }
}

impl Transport<RoleClient> for ManagedChild {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.0.as_mut().unwrap().transport.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        let child = self.0.as_mut()?;
        tokio::select! {
            biased;
            _ = child.closing.wait_for(|closing| *closing) => None,
            message = child.transport.receive() => {
                match &message {
                    Some(message) => child.log.observe(message),
                    None => child.log.event("warn", "MCP 服务连接断开"),
                }
                message
            },
        }
    }

    async fn close(&mut self) -> std::io::Result<()> {
        if let Some(child) = &mut self.0 {
            child.transport.graceful_shutdown().await.inspect_err(|_| {
                child.log.event("warn", "MCP 服务未能正常退出");
            })?;
            child.log.event("debug", "MCP 服务连接已关闭");
            self.0.take();
        }
        Ok(())
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        // A cancelled handshake or failed close skips normal shutdown. Await
        // the process tree even here, and fail closed if exit can't be proven.
        if let Some(child) = self.0.take() {
            tokio::spawn(async move {
                if let Some(mut process) = child.transport.into_inner() {
                    let _ = process.start_kill();
                    if process.wait().await.is_err()
                        && let Some(slot) = &child.slot
                    {
                        slot.semaphore().close();
                    }
                }
                drop(child._data);
                drop(child.slot);
                drop(child.closing);
            });
        }
    }
}

pub(super) struct InstanceData {
    pub id: String,
    pub dir: PathBuf,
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
        Ok(Self { id, dir })
    }
}

impl Drop for InstanceData {
    fn drop(&mut self) {
        if dunce::canonicalize(&self.dir).as_ref().ok() == Some(&self.dir) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}
