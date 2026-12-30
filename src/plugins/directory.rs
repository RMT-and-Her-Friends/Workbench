//! A publication is immutable for its entire lifetime. Discovery completes
//! against that exact publication, even if a newer scan has superseded it.
use super::{Catalog, Plugin, service::Provider};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ops::Deref,
    path::Path,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) struct Directory(RwLock<Arc<Publication>>);

/// The sole writer is held by the extension coordinator. All consumers
/// (including the discovery engine) receive read handles only.
pub(crate) struct Publisher(Arc<Directory>);

pub(crate) struct Publication {
    pub revision: u64,
    activations: BTreeMap<String, (String, u64)>,
    catalog: Catalog,
    discovered: AtomicBool,
    current: RwLock<bool>,
}

impl Deref for Publication {
    type Target = Catalog;
    fn deref(&self) -> &Catalog {
        &self.catalog
    }
}

impl Publication {
    /// Preserve a live activation across unrelated scans. Re-enabling even
    /// byte-for-byte identical content must not recover an old approval.
    pub fn activation(&self, name: &str, stamp: &str) -> Option<u64> {
        self.activations
            .get(name)
            .filter(|(s, _)| s == stamp)
            .map(|(_, id)| *id)
    }

    pub fn tools_ready(&self) -> bool {
        self.discovered.load(Ordering::Acquire)
    }
    // Keep the check and the actual result assignment under one read
    // guard. Reuse of a live server across scans must not admit a late list.
    pub fn if_current(&self, commit: impl FnOnce()) -> bool {
        let current = self.current.read().unwrap();
        if !*current {
            return false;
        }
        commit();
        true
    }
}

impl Directory {
    pub fn open(root: &Path) -> (Arc<Self>, Publisher) {
        let directory = Arc::new(Self(RwLock::new(Arc::new(Publication {
            revision: 0,
            activations: BTreeMap::new(),
            catalog: Catalog {
                plugins: vec![],
                dir: root.join("plugins"),
                warnings: vec![],
            },
            discovered: AtomicBool::new(true),
            current: RwLock::new(true),
        }))));
        (directory.clone(), Publisher(directory))
    }

    pub fn snapshot(&self) -> Arc<Publication> {
        self.0.read().unwrap().clone()
    }
}

impl Publisher {
    // Attach the exact revision while transport readers are excluded. All
    // filesystem work and waiting for other processes happens before this.
    pub fn commit<G>(
        &self,
        catalog: Catalog,
        ready: bool,
        attach: impl FnOnce(Arc<Publication>) -> Result<G, String>,
    ) -> Result<Arc<Publication>, String> {
        let previous = self.0.snapshot();
        let revision = previous.revision + 1;
        let activations = catalog
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .map(|p| {
                let activation = previous.activation(&p.name, &p.stamp).unwrap_or(revision);
                (p.name.clone(), (p.stamp.clone(), activation))
            })
            .collect();
        let candidate = Arc::new(Publication {
            revision,
            activations,
            catalog,
            discovered: AtomicBool::new(ready),
            current: RwLock::new(true),
        });
        let _attached = attach(candidate.clone())?;
        let mut current = self.0.0.write().unwrap();
        *current.current.write().unwrap() = false;
        *current = candidate.clone();
        Ok(candidate)
    }

    pub fn discovered(&self, publication: &Arc<Publication>) -> bool {
        let active = self.0.0.read().unwrap();
        Arc::ptr_eq(&active, publication) && !publication.discovered.swap(true, Ordering::AcqRel)
    }
}

impl Catalog {
    fn runtime_plugin(&self, id: &str) -> Option<&Plugin> {
        let mut matches = self.plugins.iter().filter(|p| {
            p.services_ready()
                && p.runtime
                    .as_ref()
                    .is_some_and(|spec| spec["provides"].get(id).is_some())
        });
        let p = matches.next()?;
        matches.next().is_none().then_some(p)
    }
    #[cfg(windows)]
    pub(crate) fn task_windows(&self, last: &mut Vec<String>) -> Option<Vec<Value>> {
        let list: Vec<_> = self
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| {
                let module = p.frontend.as_ref()?;
                let m = &module["manifest"];
                let permissions = m["permissions"].as_array()?;
                let has = |name: &str| permissions.iter().any(|v| v == name);
                (m["window"]["feed"] == "tasks.summary"
                    && has("tasks.summary")
                    && has("windows.overlay")
                    && module["html"].is_string())
                .then_some((&p.stamp, module, has("tasks.control")))
            })
            .take(16)
            .collect();
        if last.iter().eq(list.iter().map(|(stamp, _, _)| *stamp)) {
            return None;
        }
        *last = list.iter().map(|(stamp, _, _)| (*stamp).clone()).collect();
        Some(
            list.into_iter()
                .map(|(stamp, m, control)| {
                    json!({"stamp":stamp,"options":m["manifest"]["window"],
            "html":m["html"],"control":control})
                })
                .collect(),
        )
    }
    // Permission and liveness checks do not read or clone installed UI bytes.
    pub(crate) fn with_frontend<T>(
        &self,
        name: &str,
        stamp: &str,
        read: impl FnOnce(&Value) -> T,
    ) -> Option<T> {
        let module = self
            .plugins
            .iter()
            .find(|p| p.enabled && p.name == name && p.stamp == stamp)?
            .frontend
            .as_ref()?;
        Some(read(&module["manifest"]))
    }
    // An enable prompt uses the discovered revision, even while it is disabled.
    pub(crate) fn runtime_spec(&self, name: &str, stamp: &str) -> Option<Value> {
        self.plugins
            .iter()
            .find(|p| p.name == name && p.stamp == stamp)?
            .runtime
            .clone()
    }
    // Called on the reader path for each message. Never clone the full catalog
    // or keep using a channel after its provider has lost the grant.
    pub(crate) fn runtime_enabled(&self, provider: &Provider) -> bool {
        self.runtime_plugin(&provider.id)
            .is_some_and(|p| p.name == provider.name && p.stamp == provider.stamp)
    }
    /// Ordinary RPCs need a single contract. Do not clone the other providers
    /// or assemble a full catalog on the WebView thread.
    pub(crate) fn runtime(&self, id: &str) -> Option<Provider> {
        let p = self.runtime_plugin(id)?;
        Provider::from_spec(
            &p.name,
            &p.stamp,
            &p.root,
            p.runtime_node(),
            p.runtime.as_ref()?,
        )
    }
    pub(crate) fn runtimes(&self) -> Vec<Provider> {
        self.plugins
            .iter()
            .filter(|p| p.services_ready())
            .filter_map(|p| {
                Provider::from_spec(
                    &p.name,
                    &p.stamp,
                    &p.root,
                    p.runtime_node(),
                    p.runtime.as_ref()?,
                )
            })
            .collect()
    }
    pub fn frontend(&self, name: &str, stamp: &str) -> Result<Value, String> {
        self.plugins
            .iter()
            .find(|p| p.enabled && p.name == name && p.stamp == stamp)
            .and_then(|p| p.frontend.as_ref())
            .cloned()
            .ok_or_else(|| "插件已停用或内容发生变化，请刷新。".to_owned())
    }
}
