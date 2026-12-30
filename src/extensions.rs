//! Coordinates package changes and publication. Only scans and changes need
//! the writer lock. Readers never wait for a disk scan or MCP discovery.
mod packages;
use crate::{
    journal,
    mcp::{Bindings, Registry, Retired},
    plugins::{self, Catalog, Change, Directory, Publication, Publisher},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct Open {
    pub tasks: Option<crate::mcp::tasks::Sink>,
    pub defaults: bool,
}

pub(crate) struct Extensions {
    root: PathBuf,
    bundled: PathBuf,
    pub directory: Arc<Directory>,
    pub tools: Arc<Registry>,
    publisher: Publisher,
    loading: Mutex<Retired>,
    discovery: Mutex<()>,
}

impl Extensions {
    pub fn open(root: &Path, options: Open, notify: impl Fn(Value) + Send + 'static) -> Arc<Self> {
        let bundled = std::env::current_exe()
            .expect("workbench path")
            .with_file_name("plugins");
        let mut warnings = if options.defaults {
            plugins::frontend::seed(root, &bundled)
        } else {
            vec![]
        };
        let (directory, publisher) = Directory::open(root);
        let (tools, events) = Registry::new(root, directory.snapshot(), options.tasks);
        let this = Arc::new(Self {
            root: root.to_owned(),
            bundled,
            directory,
            tools,
            publisher,
            loading: Mutex::default(),
            discovery: Mutex::default(),
        });
        {
            let mut retired = this.loading.lock().unwrap();
            if let Err(e) = this.scan(None, &mut retired, &mut warnings) {
                let mut failed = Catalog::clone(&this.directory.snapshot());
                failed.warnings.append(&mut warnings);
                failed.warnings.push(e);
                let _ = this.publish(failed, &mut retired);
            }
        }
        let initial = this.directory.snapshot();
        let weak = Arc::downgrade(&this);
        std::thread::Builder::new()
            .name("tool-discovery".into())
            .spawn(move || {
                // Changes emitted during discovery are coalesced by the channel.
                if !initial.tools_ready()
                    && let Some(owner) = weak.upgrade()
                    && owner.probe(&initial)
                {
                    notify(owner.tools.snapshot());
                }
                drop(initial);
                while events.recv().is_ok() {
                    std::thread::sleep(Duration::from_millis(50));
                    let Some(owner) = weak.upgrade() else { break };
                    if owner.tools.closing() {
                        break;
                    }
                    {
                        let _guard = owner.discovery.lock().unwrap();
                        let catalog = owner.directory.snapshot();
                        if catalog.tools_ready() {
                            owner.tools.refresh_changed();
                        } else {
                            owner.finish(&catalog);
                        }
                    }
                    let snapshot = owner.tools.snapshot();
                    if !owner.tools.closing() {
                        notify(snapshot)
                    }
                }
            })
            .expect("tool discovery");
        this
    }

    #[cfg(test)]
    pub fn wait_limit(&self, limit: Option<Duration>) {
        self.loading.lock().unwrap().wait_limit = limit;
    }

    pub fn reload(&self, change: Option<Change>) -> Result<Value, String> {
        let mut retired = self
            .loading
            .try_lock()
            .map_err(|_| "插件正在刷新，请稍后重试。")?;
        let publication = self.scan(change, &mut retired, &mut vec![])?;
        drop(retired);
        Ok(self.after_scan(publication))
    }

    pub(crate) fn clear_private_data(
        &self,
        catalog: &Publication,
        decision: &plugins::erasure::Erasure,
        page_current: impl FnOnce() -> bool,
    ) -> Result<Value, String> {
        decision.apply_guarded(catalog, || {
            let lock = self
                .loading
                .try_lock()
                .map_err(|_| "插件正在刷新，请稍后重试。".to_owned())?;
            if !page_current() {
                return Err("原工作区页面已关闭。".into());
            }
            Ok(lock)
        })
    }

    pub(crate) fn decide_pending(
        &self,
        proposal: plugins::execution::Proposal,
    ) -> Result<Value, String> {
        let mut retired = self
            .loading
            .try_lock()
            .map_err(|_| "插件正在刷新，请稍后重试。")?;
        for name in proposal.names() {
            self.tools.prepare(&mut retired, Some(name))?;
        }
        proposal.apply(&self.directory.snapshot(), &self.root, &self.bundled)?;
        let publication = self
            .scan(None, &mut retired, &mut vec![])
            .map_err(|_| "选择已写入，刷新插件目录失败。请重新打开插件管理核对状态。")?;
        drop(retired);
        Ok(self.after_scan(publication))
    }

    pub(crate) fn select_provider(
        &self,
        proposal: plugins::service::selection::Proposal,
    ) -> Result<Value, String> {
        let mut retired = self
            .loading
            .try_lock()
            .map_err(|_| "插件正在刷新，请稍后重试。")?;
        self.tools.prepare(&mut retired, None)?;
        let mut catalog = Catalog::load(&self.root, &self.bundled, None)?;
        proposal.apply(&self.directory.snapshot(), &mut catalog, &self.root)?;
        let publication = self
            .publish(catalog, &mut retired)
            .map_err(|_| "选择已写入，发布目录失败。请刷新核对，暂勿启用消费方。")?;
        drop(retired);
        Ok(self.after_scan(publication))
    }

    fn after_scan(&self, publication: Arc<Publication>) -> Value {
        if !publication.tools_ready() {
            self.probe(&publication);
        }
        self.tools.snapshot()
    }
    fn probe(&self, catalog: &Arc<Publication>) -> bool {
        // A pending discovery never owns the writer slot. Coalesce concurrent
        // scans and let the observer probe only the latest visible revision.
        let Ok(_guard) = self.discovery.try_lock() else {
            self.tools.request_discovery();
            return false;
        };
        self.finish(catalog)
    }
    fn finish(&self, catalog: &Arc<Publication>) -> bool {
        self.tools.discover(catalog) && self.publisher.discovered(catalog)
    }

    fn commit(&self, mut catalog: Catalog, bindings: Bindings) -> Result<Arc<Publication>, String> {
        let previous = self.directory.snapshot();
        catalog.reuse_skills(&previous);
        catalog.log_changes(&previous, &crate::trace::current());
        self.publisher
            .commit(catalog, bindings.is_empty(), |revision| {
                self.tools.attach(revision, bindings)
            })
    }

    fn publish(
        &self,
        mut catalog: Catalog,
        retired: &mut Retired,
    ) -> Result<Arc<Publication>, String> {
        let mut bindings = self.tools.plan(&catalog, retired)?;
        // A changed package cannot take over an old process while it is
        // still exiting. Publish the reduced catalog before waiting.
        if catalog
            .plugins
            .iter()
            .any(|p| p.enabled && retired.holds(&p.name))
        {
            let mut reduced = Catalog::clone(&self.directory.snapshot());
            for plugin in &mut reduced.plugins {
                if retired.holds(&plugin.name) {
                    plugin.enabled = false;
                }
            }
            self.commit(reduced, self.tools.retained())?;
            for plugin in &mut catalog.plugins {
                if !plugin.enabled || !retired.holds(&plugin.name) {
                    continue;
                }
                if let Err(reason) = self.tools.prepare(retired, Some(&plugin.name)) {
                    plugin.enabled = false;
                    catalog.warnings.push(reason);
                    bindings.exclude(&plugin.name, retired);
                }
            }
        }
        self.commit(catalog, bindings)
    }

    fn scan(
        &self,
        change: Option<Change>,
        retired: &mut Retired,
        warnings: &mut Vec<String>,
    ) -> Result<Arc<Publication>, String> {
        // A scan persists explicit consent. Check prior transports before
        // writing the enabled revision, even on a retry after a timeout.
        self.tools
            .prepare(retired, change.as_ref().and_then(Change::enabling))?;
        let recovery = plugins::install::recover(&self.root, &self.bundled).err();
        let trace = crate::trace::current();
        let mut catalog =
            Catalog::load(&self.root, &self.bundled, change).inspect_err(|reason| {
                journal::record(
                    "plugin",
                    "error",
                    &trace,
                    "插件列表刷新失败",
                    json!({"reason":reason}),
                );
            })?;
        if let Some(reason) = recovery {
            catalog.warnings.push(format!("插件替换恢复失败。{reason}"));
        }
        catalog.warnings.append(warnings);
        self.publish(catalog, retired)
    }
}
