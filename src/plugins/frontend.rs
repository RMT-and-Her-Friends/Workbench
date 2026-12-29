//! Isolated UI plugin modules. Read once during discovery, bind the actual
//! bytes to the grant, and never accept a path from a WebView.
use super::*;
use std::io::{Cursor, Read, Write};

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
    if bundled || manifest["api"] != 1 {
        return Err(invalid.into());
    }
    let permissions = manifest["permissions"].as_array().ok_or(invalid)?;
    if !inventory_only
        && !permissions.iter().all(|p| {
            matches!(
                p.as_str(),
                Some(
                    "tasks.read"
                        | "tasks.summary"
                        | "tasks.control"
                        | "windows.overlay"
                        | "configuration"
                        | "storage"
                        | "workspace"
                        | "tools.catalog"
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
            .unix_permissions(mode);
        writer.start_file(file, options).map_err(|_| invalid)?;
        writer.write_all(&bytes).map_err(|_| invalid)?;
    }
    Ok(writer.finish().map_err(|_| invalid)?.into_inner())
}

pub(crate) fn seed(home: &Path, bundled: &Path) -> Vec<String> {
    let defaults: BTreeMap<String, DefaultPackage> =
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/defaults.json"))).unwrap();
    seed_packages(home, bundled, defaults)
}

fn seed_packages(
    home: &Path,
    bundled: &Path,
    defaults: BTreeMap<String, DefaultPackage>,
) -> Vec<String> {
    let Ok(settings) = prefs(home) else {
        return vec![];
    };
    let mut warnings = vec![];
    // An older updater skips service folders with independent install
    // receipts. The staged copy must pass the same embedded hash checks.
    let staged = crate::updates::trial_directory().map(|dir| dir.join("stage/plugins"));
    for (
        name,
        DefaultPackage {
            version,
            files,
            service,
        },
    ) in defaults
    {
        if !cfg!(windows) && files.contains_key("window.html") {
            continue;
        }
        let path = if service {
            staged
                .as_ref()
                .map(|dir| dir.join(&name))
                .filter(|path| path.join("plugin.json").is_file())
                .unwrap_or_else(|| bundled.join(&name))
        } else {
            bundled.join(format!("{name}.zip"))
        };
        if !path.exists() {
            continue;
        }
        // Most launches only need one small manifest read per installed plugin.
        if settings.contains_key(&name) {
            let manifest_path = home.join("plugins").join(&name).join("plugin.json");
            if let Ok(raw) = read(&manifest_path) {
                let Ok(doc) = manifest(&raw, &mut vec![]) else {
                    continue;
                };
                let Some(installed) = doc.get("version").and_then(Value::as_str) else {
                    continue;
                };
                if !install::newer_default(&version, installed) {
                    continue;
                }
            } else if !service
                || !install::can_migrate_service(home, bundled, &name).unwrap_or(false)
            {
                continue;
            }
        }
        let sync = || -> Result<(), String> {
            if service {
                let bytes = service_package(&path, &files)?;
                return install::sync_default(home, bundled, &name, &bytes);
            }
            let bytes = read(&path)?;
            if !verified(&bytes, &files) {
                return Err("默认插件校验失败，已跳过。".into());
            }
            install::sync_default(home, bundled, &name, &bytes)
        };
        if let Err(e) = sync() {
            warnings.push(format!("{name} · {e}"));
        }
    }
    warnings
}
