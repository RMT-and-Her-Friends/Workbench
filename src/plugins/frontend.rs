//! Isolated UI plugin modules. Read once during discovery, bind the actual
//! bytes to the grant, and never accept a path from a WebView.
use super::*;
use std::io::{Cursor, Read, Write};

// Publish only the edges needed for scheduling. Script bytes stay behind
// plugins.frontend and the caller's current stamp.
pub(super) fn activation(module: &Value) -> Value {
    let manifest = &module["manifest"];
    let ids = |field: &str, key: Option<&str>| {
        manifest[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| key.map_or(entry, |k| &entry[k]).as_str())
            .collect::<Vec<_>>()
    };
    json!({"uses":manifest["uses"],"provides":manifest["provides"],
        "commands":ids("commands", Some("id")), "calls":ids("calls", None)})
}

// Bound service contracts are resolved separately in the provider picker.
pub(super) fn ui_uses(manifest: &Value) -> Map<String, Value> {
    manifest["uses"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, version)| {
            manifest["serviceContracts"].get(id.as_str()).is_none() && version.is_u64()
        })
        .map(|(id, version)| (id.clone(), version.clone()))
        .collect()
}

fn validate_required_operations(manifest: &Value) -> Result<(), String> {
    let Some(required) = manifest.get("requiredOperations") else {
        return Ok(());
    };
    let invalid = "必需方法必须属于 requiresServices，且方法名有效、非空、不重复。";
    for (service, methods) in required.as_object().ok_or(invalid)? {
        let methods = methods.as_array().ok_or(invalid)?;
        let mut seen = std::collections::HashSet::new();
        if !crate::domain::valid_tool_id(service)
            || !matches!(manifest["requiresServices"][service].as_u64(), Some(1..))
            || methods.is_empty()
            || !methods.iter().all(|op| {
                op.as_str()
                    .is_some_and(|id| crate::domain::valid_tool_id(id) && seen.insert(id))
            })
        {
            return Err(invalid.into());
        }
    }
    Ok(())
}

fn validate_initializers(manifest: &Value) -> Result<(), String> {
    let Some(initializers) = manifest.get("initializesServices") else {
        return Ok(());
    };
    let invalid = "只有工作区可以通过已声明的必需服务方法接管后台初始化。";
    if manifest["layout"] != true
        || !manifest["permissions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|s| s == "workspace"))
    {
        return Err(invalid.into());
    }
    for (id, op) in initializers.as_object().ok_or(invalid)? {
        if !crate::domain::valid_tool_id(id)
            || !op.as_str().is_some_and(crate::domain::valid_tool_id)
            || !matches!(manifest["requiresServices"][id].as_u64(), Some(1..))
        {
            return Err(invalid.into());
        }
    }
    Ok(())
}

pub(super) fn read_module(
    root: &Path,
    settings: &Value,
    bundled: bool,
    stamp: &mut Sha256,
    inventory_only: bool,
) -> Result<Option<Value>, String> {
    let Some(manifest) = settings.get("frontend") else {
        return Ok(None);
    };
    let invalid = "界面插件清单无效或 SDK 版本不支持。";
    if bundled || manifest["api"] != rmt_workbench::platform::FRONTEND_API {
        return Err(invalid.into());
    }
    let permissions = manifest["permissions"].as_array().ok_or(invalid)?;
    validate_required_operations(manifest)?;
    validate_initializers(manifest)?;
    if permissions.iter().any(|p| p == "tasks.indicator")
        && (manifest["window"]["feed"] != "tasks.summary"
            || !["tasks.summary", "windows.overlay"]
                .iter()
                .all(|key| permissions.iter().any(|p| p == *key)))
    {
        return Err("持续提示需要独立的任务摘要窗口。".into());
    }
    if permissions.iter().any(|p| p == "tasks.render")
        && !permissions.iter().any(|p| p == "tasks.read")
    {
        return Err("展示任务交互需要任务详情权限。".into());
    }
    if permissions.iter().any(|p| p == "tasks.service") {
        let service = manifest["taskService"].as_str().ok_or(invalid)?;
        if !crate::domain::valid_tool_id(service)
            || !matches!(manifest["requiresServices"][service].as_u64(), Some(1..))
            || !manifest["taskSource"]
                .as_str()
                .is_some_and(crate::domain::valid_tool_id)
        {
            return Err("服务任务展示须指定必需的任务服务和来源。".into());
        }
    } else if manifest.get("taskService").is_some() {
        return Err("任务服务声明需要 tasks.service 权限。".into());
    }
    if !inventory_only
        && !permissions.iter().all(|p| {
            matches!(
                p.as_str(),
                Some(
                    "tasks.read"
                        | "tasks.own"
                        | "tasks.service"
                        | "tasks.render"
                        | "tasks.indicator"
                        | "tasks.summary"
                        | "tasks.control"
                        | "tasks.handover"
                        | "windows.overlay"
                        | "configuration"
                        | "storage"
                        | "workspace"
                        | "tools.catalog"
                        | "skills.catalog"
                        | "skills.discover"
                        | "skills.read"
                        | "skills.manual"
                        | "skills.automatic"
                        | "tools.manage"
                        | "clipboard.write"
                        | "tasks.provide"
                        | "process.run"
                )
            )
        })
    {
        return Err("界面插件声明了未知权限。".into());
    }
    if let Some(grants) = manifest.get("servicePermissions") {
        for (service, names) in grants.as_object().ok_or(invalid)? {
            if !crate::domain::valid_tool_id(service)
                || !(manifest["requiresServices"][service].is_u64()
                    || manifest["uses"][service].is_u64())
                || !super::valid_scopes(names)
            {
                return Err("服务权限必须绑定到已声明的依赖。".into());
            }
        }
    }
    if !inventory_only {
        if manifest.get("execution").is_some() {
            return Err("界面插件只能使用隔离 SDK，请移除 execution 声明。".into());
        }
        if manifest["layout"] == true && !permissions.iter().any(|p| p == "workspace") {
            return Err("布局需要声明 workspace。".into());
        }
    }
    let mut module = json!({"manifest":manifest,"scripts":{}});
    let mut budget = 4 * 1024 * 1024usize;
    let mut resources = vec![("scripts", "main.js")];
    if let Some(names) = manifest.get("modules") {
        for name in names.as_array().ok_or(invalid)? {
            let file = name.as_str().ok_or(invalid)?;
            let stem = file.strip_suffix(".js").ok_or(invalid)?;
            if stem.is_empty()
                || stem.len() > 80
                || !stem
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || resources.contains(&("scripts", file))
            {
                return Err(invalid.into());
            }
            resources.push(("scripts", file));
        }
    }
    // Workspace code is always one of this plugin's declared, hashed modules.
    // The SDK supplies the runtime only. A plain layout needs neither module.
    for key in ["theme", "setup"] {
        if let Some(value) = manifest["workspace"].get(key) {
            let file = value.as_str().ok_or(invalid)?;
            if manifest["layout"] != true
                || file == "main.js"
                || !resources.contains(&("scripts", file))
            {
                return Err("工作区模块必须在 frontend.modules 中声明。".into());
            }
        }
    }
    for (key, file, needed) in [
        ("layout", "layout.html", manifest["layout"] == true),
        (
            "style",
            "style.css",
            root.join("style.css").try_exists().map_err(|_| UNSAFE)?,
        ),
        ("html", "window.html", manifest.get("window").is_some()),
    ] {
        if !needed {
            continue;
        }
        resources.push((key, file));
    }
    for (key, file) in resources {
        let bytes = read(&root.join(file))?;
        budget = budget.checked_sub(bytes.len()).ok_or(invalid)?;
        stamp.update(file.as_bytes());
        stamp.update(Sha256::digest(&bytes));
        let text = Value::String(String::from_utf8(bytes).map_err(|_| invalid)?);
        if key == "scripts" {
            module[key][file] = text;
        } else {
            module[key] = text;
        }
    }
    module["isolated"] = json!(true);
    Ok(Some(module))
}

type Files = BTreeMap<String, String>;
fn verified(bytes: &[u8], expected: &Files) -> bool {
    let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        return false;
    };
    if zip.len() != expected.len() {
        return false;
    }
    let mut remaining = expected.clone();
    for i in 0..zip.len() {
        let Ok(file) = zip.by_index(i) else {
            return false;
        };
        let Ok(name) = file.name() else { return false };
        let Some(hash) = remaining.remove(name.as_ref()) else {
            return false;
        };
        let mut buf = vec![];
        if file.take(1024 * 1024 + 1).read_to_end(&mut buf).is_err()
            || buf.len() > 1024 * 1024
            || digest(&buf) != hash
        {
            return false;
        }
    }
    remaining.is_empty()
}

#[derive(Deserialize)]
struct DefaultPackage {
    version: String,
    files: Files,
    #[serde(default)]
    service: bool,
}

// Older updaters require the application package to ship the executable
// and manifest separately. Turn just the verified files into an ordinary
// installation package, without trusting or executing the source directory.
pub(super) fn service_package(root: &Path, expected: &Files) -> Result<Vec<u8>, String> {
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
    let invalid = "默认服务校验失败，已跳过。";
    let mut writer = ZipWriter::new(Cursor::new(vec![]));
    let mut remaining = 256 * 1024 * 1024;
    for (file, hash) in expected {
        let path = root.join(file);
        check_path(&path)?;
        let bytes = storage::read(&path, remaining).map_err(|_| invalid)?;
        if install::package_digest(&bytes) != *hash {
            return Err(invalid.into());
        }
        remaining -= bytes.len();
        let method = if bytes.len() > 120 * 1024 * 1024 {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        let mode = if file.starts_with("bin/") {
            0o700
        } else {
            0o600
        };
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(mode);
        writer.start_file(file, options).map_err(|_| invalid)?;
        writer.write_all(&bytes).map_err(|_| invalid)?;
    }
    Ok(writer.finish().map_err(|_| invalid)?.into_inner())
}

pub(crate) struct Defaults<'a> {
    bundled: &'a Path,
    packages: BTreeMap<String, DefaultPackage>,
}

impl<'a> Defaults<'a> {
    pub fn new(bundled: &'a Path) -> Self {
        let packages =
            serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/defaults.json"))).unwrap();
        Self { bundled, packages }
    }
    // The archive transport does not determine storage ownership. A local
    // reinstall can independently prove the exact distributed frontend by
    // verifying every file against the compiled distribution inventory.
    pub(super) fn identifies_frontend(&self, name: &str, bytes: &[u8]) -> bool {
        self.packages
            .get(name)
            .is_some_and(|spec| !spec.service && verified(bytes, &spec.files))
    }

    fn path(&self, name: &str, spec: &DefaultPackage) -> std::path::PathBuf {
        if !spec.service {
            return self.bundled.join(format!("{name}.zip"));
        }
        self.bundled.join(name)
    }
    pub fn package(&self, name: &str) -> Result<Vec<u8>, String> {
        let spec = self.packages.get(name).ok_or("默认插件不属于当前宿主。")?;
        let path = self.path(name, spec);
        if spec.service {
            return service_package(&path, &spec.files);
        }
        let bytes = read(&path)?;
        if !verified(&bytes, &spec.files) {
            return Err("默认插件校验失败，已跳过。".into());
        }
        Ok(bytes)
    }
    pub fn prepare(
        &self,
        home: &Path,
        id: String,
    ) -> Result<(install::defaults::Batch, Vec<String>), String> {
        let settings = prefs(home)?;
        let mut warnings = vec![];
        let mut batch = install::defaults::Batch::new(id);
        for (name, spec) in &self.packages {
            if !cfg!(windows) && spec.files.contains_key("window.html") {
                continue;
            }
            let path = self.path(name, spec);
            if !path.exists() {
                continue;
            }
            if settings.contains_key(name) {
                let manifest_path = home.join("plugins").join(name).join("plugin.json");
                if let Ok(raw) = read(&manifest_path) {
                    let Ok(doc) = manifest(&raw, &mut vec![]) else {
                        continue;
                    };
                    let Some(installed) = doc.get("version").and_then(Value::as_str) else {
                        continue;
                    };
                    if !install::newer_default(&spec.version, installed) {
                        continue;
                    }
                } else {
                    continue;
                }
            }
            if let Err(e) = self
                .package(name)
                .and_then(|bytes| batch.offer(home, self.bundled, name, &bytes))
            {
                warnings.push(format!("{name} · {e}"));
            }
        }
        Ok((batch, warnings))
    }
}

pub(crate) fn seed(home: &Path, bundled: &Path) -> Vec<String> {
    let defaults = Defaults::new(bundled);
    let seed = || -> Result<Vec<String>, String> {
        if let Some(previous) = install::defaults::Batch::pending(home, bundled)? {
            previous.commit(home, bundled, |name| defaults.package(name))?;
        }
        let (batch, warnings) = defaults.prepare(home, storage::unique())?;
        batch.commit(home, bundled, |name| defaults.package(name))?;
        Ok(warnings)
    };
    seed().unwrap_or_else(|reason| vec![reason])
}

#[cfg(test)]
mod manifest_tests {
    use super::*;

    #[test]
    fn required_operations_bind_only_to_declared_hard_dependencies() {
        let mut manifest = json!({"requiresServices":{"test":1},"uses":{"extra":1}});
        assert!(validate_required_operations(&manifest).is_ok());
        for invalid in [
            json!({"extra":["save"]}),
            json!({"missing":["read"]}),
            json!({"test":[]}),
            json!({"test":["read","read"]}),
            json!({"test":["bad.name"]}),
            json!({"test":[42]}),
            json!(null),
        ] {
            manifest["requiredOperations"] = invalid;
            assert!(validate_required_operations(&manifest).is_err());
        }
        manifest["requiredOperations"] = json!({"test":["read","save"]});
        assert!(validate_required_operations(&manifest).is_ok());
    }

    #[test]
    fn activation_catalog_exposes_only_dependency_edges() {
        let module = json!({"manifest":{"commands":[{"id":"open","label":"private"}],
            "calls":["go"],"provides":{"demo":1},"uses":{"example":2},"permissions":["storage"]},
            "scripts":{"main.js":"not for catalog"}});
        assert_eq!(
            activation(&module),
            json!({"commands":["open"],"calls":["go"],
            "provides":{"demo":1},"uses":{"example":2}})
        );
    }
}
