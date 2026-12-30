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

/// An enabled interval of one installed package. A catalog revision alone
/// cannot identify it: multiple packages may become active together, and
/// unrelated rescans must leave an existing connection intact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Activation {
    pub name: String,
    pub stamp: String,
    id: String,
}

impl Activation {
    fn new(name: &str, stamp: &str) -> Self {
        Self {
            name: name.into(),
            stamp: stamp.into(),
            // An opaque correlation label. Its only use on the wire is
            // to reject stale clients, never to confer permission.
            id: rmt_workbench::storage::unique(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn matches_hint(&self, expected: Option<&Value>) -> bool {
        expected.is_none_or(|v| v == self.id())
    }

    #[cfg(test)]
    pub(crate) fn sample(name: &str, stamp: &str) -> Self {
        Self::new(name, stamp)
    }
}

pub(crate) struct Publication {
    pub revision: u64,
    activations: BTreeMap<String, Activation>,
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
    pub fn activation(&self, name: &str, stamp: &str) -> Option<&Activation> {
        self.activations.get(name).filter(|id| id.stamp == stamp)
    }

    pub fn caller(&self, params: &Value) -> Option<&Activation> {
        self.activation(params["caller"].as_str()?, params["stamp"].as_str()?)
            .filter(|a| a.matches_hint(params.get("callerActivation")))
    }

    pub fn active(&self, expected: &Activation) -> bool {
        self.activations.get(&expected.name) == Some(expected)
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
        let prior_choices: BTreeMap<_, _> = previous
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .map(|p| (&p.name, &p.selections))
            .collect();
        let activations = catalog
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .map(|p| {
                let activation = previous
                    .activation(&p.name, &p.stamp)
                    .filter(|_| prior_choices.get(&p.name).copied() == Some(&p.selections))
                    .cloned()
                    .unwrap_or_else(|| Activation::new(&p.name, &p.stamp));
                (p.name.clone(), activation)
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
    fn runtime_plugin(
        &self,
        id: &str,
        accepts: impl Fn(&Plugin, &Value) -> bool,
    ) -> Option<&Plugin> {
        let mut matches = self.plugins.iter().filter(|p| {
            p.services_ready()
                && p.runtime
                    .as_ref()
                    .is_some_and(|spec| spec["provides"].get(id).is_some() && accepts(p, spec))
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
    pub fn frontend(&self, name: &str, stamp: &str) -> Result<Value, String> {
        self.plugins
            .iter()
            .find(|p| p.enabled && p.name == name && p.stamp == stamp)
            .and_then(|p| p.frontend.as_ref())
            .cloned()
            .ok_or_else(|| "插件已停用或内容发生变化，请刷新。".to_owned())
    }
}

impl Publication {
    fn provider(&self, p: &Plugin) -> Option<Provider> {
        Provider::from_spec(
            self.activation(&p.name, &p.stamp)?.clone(),
            &p.root,
            p.runtime_node(),
            p.runtime.as_ref()?,
        )
    }
    // Called on the reader path for each message. Never clone the full catalog
    // or keep using a channel after its provider has lost the grant.
    pub(crate) fn runtime_enabled(&self, provider: &Provider) -> bool {
        self.active(&provider.activation)
            && self
                .runtime_plugin(&provider.id, |p, spec| {
                    p.name == provider.activation.name
                        && p.stamp == provider.activation.stamp
                        && spec["provides"][&provider.id] == provider.version
                })
                .is_some()
    }

    fn consumer(&self, caller: &Activation) -> Option<&Plugin> {
        if !self.active(caller) {
            return None;
        }
        self.plugins
            .iter()
            .find(|p| p.name == caller.name && p.frontend.is_some())
    }

    pub(crate) fn bound(&self, caller: &Activation, provider: &Provider) -> bool {
        self.consumer(caller).is_some_and(|p| p.bound_to(provider))
    }

    pub(crate) fn serving(&self, caller: &Activation, id: &str) -> Option<Provider> {
        let consumer = self.consumer(caller)?;
        let plugin = self.runtime_plugin(id, |p, spec| {
            consumer.routes_to(id, &p.name, &p.stamp, &spec["contract"])
        })?;
        self.provider(plugin)
    }

    pub(crate) fn service_for(&self, params: &Value, id: &str) -> Option<Provider> {
        self.serving(self.caller(params)?, id)
    }

    pub(crate) fn installed_service(&self, id: &str, stamp: &str) -> Option<Provider> {
        self.provider(self.runtime_plugin(id, |p, _| p.stamp == stamp)?)
    }
    /// Legacy runAuthority has no publisher, version or binding. A newly
    /// installed published contract must never answer one of its probes.
    pub(crate) fn legacy_runtime(&self, id: &str) -> Option<Provider> {
        self.provider(
            self.runtime_plugin(id, |_, spec| spec["contract"].get("publisher").is_none())?,
        )
    }
    pub(crate) fn runtimes(&self) -> Vec<Provider> {
        self.plugins
            .iter()
            .filter(|p| p.services_ready())
            .filter_map(|p| self.provider(p))
            .collect()
    }
}
