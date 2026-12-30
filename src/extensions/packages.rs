//! Keep filesystem replacement and registry reload within a single loading lock.
//! Plugin startup and grants still go through the normal discovery path.
use super::{Extensions, Value, json};
use crate::plugins::install;

impl Extensions {
    pub(crate) fn package_list(&self) -> Value {
        let mut plugins = {
            let catalog = self.directory.snapshot();
            catalog
                .plugins
                .iter()
                .map(|p| {
                    let mut view = p.package_view();
                    view["serviceRequirements"] = p.service_requirements(&catalog);
                    view["services"] = Value::Array(
                        p.launches
                            .iter()
                            .map(|(key, _)| {
                                let id = p.server_id(key);
                                self.tools
                                    .status(p, &id)
                                    .unwrap_or_else(|| json!({"id":id, "online":false}))
                            })
                            .collect(),
                    );
                    view
                })
                .collect::<Vec<_>>()
        };
        for plugin in &mut plugins {
            let name = plugin["name"].as_str().unwrap_or_default();
            plugin["origin"] = json!(if plugin["bundled"] == true {
                "bundled"
            } else {
                install::origin(&self.root, &self.bundled, name)
            });
            let name = plugin["name"].as_str().unwrap_or_default();
            let previous = install::previous(&self.root, &self.bundled, name);
            plugin["previousVersion"] = json!(previous);
        }
        Value::Array(plugins)
    }

    pub(crate) fn inspect_plugin(&self, bytes: &[u8], signed: bool) -> Result<Value, String> {
        let _loading = self
            .loading
            .try_lock()
            .map_err(|_| "插件正在刷新，请稍后重试。")?;
        let mut report = install::inspect(&self.root, &self.bundled, bytes, signed)?;
        let catalog = self.directory.snapshot();
        if catalog
            .plugins
            .iter()
            .any(|p| p.name == report["name"] && p.enabled)
        {
            report["enabled"] = json!(true);
        }
        Ok(report)
    }

    pub(crate) fn change_package(
        &self,
        name: &str,
        stamp: &str,
        package: Option<(&[u8], bool, &Value)>,
    ) -> Result<Value, String> {
        self.modify(name, stamp, package, false, false)
    }
    pub(crate) fn uninstall(&self, name: &str, stamp: &str) -> Result<Value, String> {
        self.modify(name, stamp, None, true, false)
    }
    pub(crate) fn community(
        &self,
        name: &str,
        bytes: &[u8],
        info: &Value,
    ) -> Result<Value, String> {
        self.modify(name, "", Some((bytes, false, info)), false, true)
    }
    fn modify(
        &self,
        name: &str,
        stamp: &str,
        package: Option<(&[u8], bool, &Value)>,
        remove: bool,
        community: bool,
    ) -> Result<Value, String> {
        let mut retired = self
            .loading
            .try_lock()
            .map_err(|_| "插件正在刷新，请稍后重试。")?;
        {
            let catalog = self.directory.snapshot();
            if self.tools.closing() {
                return Err("工作台正在关闭。".into());
            }
            if catalog.plugins.iter().any(|p| p.name == name && p.enabled)
                || self.tools.serving(name)
            {
                return Err("请先停用插件，再更新或回退。".into());
            }
        }
        if package.is_some_and(|(_, _, preview)| preview["name"] != name) {
            return Err("插件包名称已变更，请重新检查。".into());
        }
        self.tools.prepare(&mut retired, Some(name))?;
        let result = match package {
            None if remove => install::uninstall(&self.root, &self.bundled, name, stamp)?,
            Some((bytes, false, report)) if community => {
                install::install_from(&self.root, &self.bundled, bytes, false, report, true)?
            }
            Some((bytes, signed, report)) => {
                install::install(&self.root, &self.bundled, bytes, signed, report)?
            }
            None => install::rollback(&self.root, &self.bundled, name, stamp)?,
        };
        let scan = self.scan(None, &mut retired, &mut vec![]);
        drop(retired);
        match scan {
            Ok(publication) => Ok(json!({"result":result,"catalog":self.after_scan(publication)})),
            Err(error) => Ok(
                json!({"result":result,"warning":format!("文件已更换，插件列表刷新失败。{error}")}),
            ),
        }
    }
}
