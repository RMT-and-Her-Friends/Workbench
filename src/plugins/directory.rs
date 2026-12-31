//! A publication is immutable for its entire lifetime. Discovery completes
//! against that exact publication, even if a newer scan has superseded it.
use super::{
    Activation, Catalog, Plugin,
    service::{Declaration, Provider},
};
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
    /// The storage worker serializes requests for a single profile. A new
    /// import or retirement can only enter through its typed native approval.
    pub(crate) fn storage_request(&self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "plugins.storage.resumeErase" => super::erasure::resume(self, params),
            "plugins.storage.retained"
            | "plugins.storage.erasePreview"
            | "plugins.storage.eraseReceipt" => {
                let result = super::erasure::inspect(self, method, params)?;
                if !self.if_current(|| {}) {
                    return Err(super::STALE.into());
                }
                Ok(result)
            }
            _ => self.workspace(method, params),
        }
    }

    #[cfg(windows)]
    pub(crate) fn task_window_active(&self, id: &str) -> bool {
        self.activations.values().any(|a| a.id() == id)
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
                let id = self.activation(&p.name, &p.stamp)?.id();
                (m["window"]["feed"] == "tasks.summary"
                    && has("tasks.summary")
                    && has("windows.overlay")
                    && module["html"].is_string())
                .then_some((
                    id,
                    &p.stamp,
                    module,
                    has("tasks.control"),
                    has("tasks.indicator"),
                ))
            })
            .take(16)
            .collect();
        if last
            .iter()
            .map(String::as_str)
            .eq(list.iter().map(|row| row.0))
        {
            return None;
        }
        *last = list.iter().map(|row| row.0.to_owned()).collect();
        Some(
            list.into_iter()
                .map(|(id, stamp, m, control, indicator)| {
                    json!({"activation":id,"stamp":stamp,"options":m["manifest"]["window"],
              "html":m["html"],"control":control,"indicator":indicator})
                })
                .collect(),
        )
    }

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
            .map(|p| {
                (
                    &p.name,
                    (&p.selections, p.runtime.as_ref().map(|r| &r["provides"])),
                )
            })
            .collect();
        let activations = catalog
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .map(|p| {
                let activation = previous
                    .activation(&p.name, &p.stamp)
                    .filter(|_| {
                        prior_choices.get(&p.name).copied()
                            == Some((&p.selections, p.runtime.as_ref().map(|r| &r["provides"])))
                    })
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
        accepts: impl Fn(&Plugin, Declaration<'_>) -> bool,
    ) -> Option<(&Plugin, Declaration<'_>)> {
        let mut matches = self
            .plugins
            .iter()
            .filter(|p| p.services_ready())
            .filter_map(|p| {
                let entry = Declaration::get(p.runtime.as_ref()?, id)?;
                accepts(p, entry).then_some((p, entry))
            });
        let p = matches.next()?;
        matches.next().is_none().then_some(p)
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
    // Validate before any idle probe or retirement. A missing installation
    // cannot be treated as a package with no runtime permissions.
    pub(crate) fn review_change(&self, params: &Value) -> Result<Value, String> {
        let change: super::Change =
            serde_json::from_value(params.clone()).map_err(|_| "插件操作无效。".to_owned())?;
        let plugin = self
            .plugins
            .iter()
            .find(|p| p.name == change.name)
            .ok_or(super::STALE)?;
        let grant = change.grant(plugin)?;
        if !change.enabled {
            return Ok(Value::Null);
        }
        let mut runtime = plugin.runtime.clone().unwrap_or(Value::Null);
        if let Some(grant) = &grant {
            grant.project(&mut runtime);
        }
        let ui=plugin.frontend.as_ref().filter(|_|grant.as_ref().is_none_or(|g|g.frontend)).map(|module| {
            let manifest=&module["manifest"];
            json!({"permissions":manifest["permissions"],"taskService":manifest["taskService"],"taskSource":manifest["taskSource"],"servicePermissions":manifest["servicePermissions"]})
        });
        let mut execution = plugin.execution_context.clone();
        if plugin.mixed() {
            execution.push_str(match (ui.is_some(), runtime.is_null()) {
                (true, true) => "\n仅启用界面，不启动本机服务。",
                (false, _) => "\n仅启用所选服务，不加载界面。",
                _ => "\n启用界面和所选服务。",
            });
        }
        Ok(json!({"runtime":runtime,"frontend":ui,"execution":execution}))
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
    fn provider(&self, (p, entry): (&Plugin, Declaration<'_>)) -> Option<Provider> {
        Provider::from_declaration(
            self.activation(&p.name, &p.stamp)?.clone(),
            &p.root,
            p.runtime_node(),
            entry,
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
                        && spec.version == provider.version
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
            consumer.routes_to(id, &p.name, &p.stamp, spec.contract())
        })?;
        self.provider(plugin)
    }
    fn client_plugin(&self, source: &Provider) -> Option<&Plugin> {
        if !self.active(&source.activation) {
            return None;
        }
        let (p, entry) = self.runtime_plugin(&source.id, |p, entry| {
            p.name == source.activation.name
                && p.stamp == source.activation.stamp
                && entry.version == source.version
        })?;
        entry.policy.get("links").map(|_| p)
    }

    pub(crate) fn service_client(&self, source: &Provider) -> bool {
        self.client_plugin(source).is_some()
    }

    pub(crate) fn linked(&self, source: &Provider, service: &str) -> Option<Provider> {
        let plugin = self.client_plugin(source)?;
        let choice = plugin.linked_installation(&source.id, service)?;
        let target = self.installed_service(service, &choice.stamp)?;
        plugin.link_access(&source.id, &target, None)?;
        Some(target)
    }

    pub(crate) fn linked_operations(
        &self,
        source: &Provider,
        target: &Provider,
        registration: Option<&rmt_service_contract::Registration>,
    ) -> Option<Vec<String>> {
        if !self.runtime_enabled(target) {
            return None;
        }
        self.client_plugin(source)?
            .link_access(&source.id, target, registration)
    }

    pub(crate) fn service_for(&self, params: &Value, id: &str) -> Option<Provider> {
        self.serving(self.caller(params)?, id)
    }

    pub(crate) fn installed_service(&self, id: &str, stamp: &str) -> Option<Provider> {
        self.provider(self.runtime_plugin(id, |p, _| p.stamp == stamp)?)
    }
    /// Old single-provider test fixtures have no publisher or binding.
    #[cfg(test)]
    pub(crate) fn legacy_runtime(&self, id: &str) -> Option<Provider> {
        self.provider(
            self.runtime_plugin(id, |_, spec| spec.contract().get("publisher").is_none())?,
        )
    }
    pub(crate) fn runtimes(&self) -> Vec<Provider> {
        self.plugins
            .iter()
            .filter(|p| p.services_ready())
            .flat_map(|p| {
                p.runtime
                    .as_ref()
                    .into_iter()
                    .flat_map(Declaration::all)
                    .filter_map(move |entry| self.provider((p, entry)))
            })
            .collect()
    }
}
