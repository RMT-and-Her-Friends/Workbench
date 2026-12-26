//! One service binding per caller. All tools in the same invocation of the
//! macro engine or agent share it. Entries do not keep retired services alive.
use super::{CHANGED, Server, State};
use crate::plugins::{Instance, ServicePolicy};
use rmt_workbench::storage;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OnceCell, OwnedSemaphorePermit, Semaphore};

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

pub(super) struct Binding {
    server: Weak<Server>,
    private_id: Option<String>,
    owner: OnceCell<OwnedSemaphorePermit>,
}

impl Binding {
    pub fn new(server: &Arc<Server>) -> Arc<Self> {
        Arc::new(Self {
            server: Arc::downgrade(server),
            private_id: (server.launch.policy.instance == Instance::Isolated).then(storage::unique),
            owner: OnceCell::new(),
        })
    }

    // Exclusive ownership spans the caller's whole run, including gaps between
    // steps. The per-call semaphore is independent and never held when idle.
    pub async fn endpoint(&self, server: &Server) -> Result<Arc<Endpoint>, String> {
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
                        .map_err(|_| CHANGED.to_owned())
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
            return Binding::new(server);
        }
        self.bindings.retain(|b| b.server.strong_count() > 0);
        if let Some(b) = self
            .bindings
            .iter()
            .find(|b| b.server.as_ptr() == Arc::as_ptr(server))
        {
            return b.clone();
        }
        let binding = Binding::new(server);
        self.bindings.push(binding.clone());
        binding
    }
}

// The RMCP handler stays alive until transport shutdown. Keep the private
// directory with that handler, not with a single request or caller.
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
