//! Compiled only for the dedicated, pinned development distribution.
use crate::plugins::{Catalog, Change, install};
use rmt_workbench::session::Session;
use std::{fs, path::Path};

fn prepare(home: &Path, bundled: &Path, bytes: &[u8]) -> Result<String, String> {
    let archive = install::Package::open(bytes)?;
    let doc = &archive.doc;
    let ext = &doc.get("extensions").ok_or("缺少 extensions")?["local.rmt.workbench"];
    let ui = &ext["frontend"];
    if doc.contains_key("hooks")
        || doc.contains_key("mcpServers")
        || ext.get("runtimeService").is_some()
        || ext.get("workbench").is_some()
        || ext.get("contributes").is_some()
        || ui.get("window").is_some()
        || ext["requires"].get("runtime").is_some()
        || ui["api"] != 1
    {
        return Err("只允许普通界面，不自动启动本机程序或准备外部运行环境。".into());
    }
    let permissions = ui["permissions"]
        .as_array()
        .ok_or("请检查 frontend.permissions")?;
    if !permissions
        .iter()
        .all(|p| matches!(p.as_str(), Some("workspace" | "storage" | "tasks.summary")))
    {
        return Err("权限超出试运行范围，请另行确认。仍可检查和导出。".into());
    }
    let mut files = vec!["main.js", "plugin.json"];
    if ui["layout"] == true {
        files.extend(["layout.html", "style.css"]);
    }
    if let Some(modules) = ui["modules"].as_array() {
        for module in modules {
            let name = module.as_str().ok_or("frontend.modules 需要文件名")?;
            if !name.ends_with(".js") || name.contains(['/', '\\']) {
                return Err("仅允许同级 JS 模块".into());
            }
            files.push(name);
        }
    }
    if archive.size > 5 * 1024 * 1024
        || archive
            .layout
            .keys()
            .any(|f| !files.contains(&f.to_str().unwrap_or_default()))
    {
        return Err("包过大或含未声明文件，请核对交付清单。".into());
    }
    let preview = install::inspect(home, bundled, bytes, false)?;
    install::install(home, bundled, bytes, false, &preview)?;
    Ok(preview["name"].as_str().unwrap().to_owned())
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let dir = dunce::canonicalize(std::env::current_exe()?)?
        .parent()
        .unwrap()
        .to_owned();
    let bundled = dir.join("plugins");
    let home = dir.join("profile");
    let count = std::env::args()
        .nth(1)
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| (1..=8).contains(n))
        .ok_or("请从开发工具启动试运行")?;
    if fs::read_dir(&bundled)?.count() != 1
        || std::env::vars_os().any(|(k, _)| {
            k.to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("WEBVIEW2_")
        })
    {
        return Err("无法确认独立运行环境".into());
    }
    crate::frontend::Frontend::trial()?;
    fs::create_dir(&home)?;
    let owner = crate::wake::acquire(home.join("instance"), false)?.ok_or("临时资料已被占用")?;
    let session = Session::acquire(home.clone()).map_err(crate::startup_fault)?;
    let mut ids = std::collections::HashSet::new();
    for index in 0..count {
        let bytes = fs::read(dir.join(format!("{index}.zip")))?;
        if !ids.insert(prepare(&home, &bundled, &bytes)?) {
            return Err("重复的测试依赖".into());
        }
    }
    let catalog = Catalog::load(&home, &bundled, None)?;
    if catalog.plugins.len() != count
        || catalog.plugins.iter().any(|p| {
            !ids.contains(&p.name)
                || p.frontend.is_none()
                || p.runtime.is_some()
                || !p.launches.is_empty()
        })
    {
        return Err("无法加载界面，请检查 main.js、清单和依赖。".into());
    }
    for plugin in catalog.plugins {
        Catalog::load(&home, &bundled, Some(Change::trial(plugin)))?;
    }
    crate::webview_runtime::discover();
    crate::window::run(session, owner)
}
