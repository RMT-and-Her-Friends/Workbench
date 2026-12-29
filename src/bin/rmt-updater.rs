#![cfg_attr(windows, windows_subsystem = "windows")]
// Run from a fresh, private child of the installation. No caller-supplied
// destination, executable, download URL, key, or archive path is accepted.
use rmt_workbench::{distribution as dist, storage};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Cursor, Read},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const EXE: &str = "rmt-workbench.exe";
const BAD: &str = "整包文件或版本不符合要求";
const CORE: [&str; 5] = [
    EXE,
    "rmt-updater.exe",
    "rmt-version.json",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];

fn expected() -> BTreeSet<String> {
    let mut files = CORE.map(String::from).into_iter().collect::<BTreeSet<_>>();
    let packs: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../packs/bundled.json")).unwrap();
    for pack in packs {
        if !matches!(pack["platform"].as_str(), Some("windows" | "all")) {
            continue;
        }
        let name = pack["name"].as_str().unwrap();
        for file in [
            "mcp.json".into(),
            "plugin.json".into(),
            format!("bin/{name}.exe"),
        ] {
            files.insert(format!("plugins/{name}/{file}"));
        }
    }
    files
}

fn unpack(stage: &Path, bytes: &[u8], version: &str) -> Result<Vec<String>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    archive.validate_header_consistency()?;
    if archive.len() > 256 {
        return Err(BAD.into());
    }
    let mut required = expected();
    let mut extensions = serde_json::from_str::<std::collections::BTreeMap<String, Vec<String>>>(
        include_str!("../../packs/frontend.json"),
    )?
    .into_keys()
    .map(|name| format!("plugins/{name}.zip"))
    .collect::<BTreeSet<_>>();
    for name in serde_json::from_str::<Vec<String>>(include_str!("../../packs/services.json"))? {
        extensions.insert(format!("plugins/{name}/plugin.json"));
        extensions.insert(format!("plugins/{name}/bin/{name}.exe"));
    }
    for file in ["plugin.json", "index.html", "shell.js"] {
        extensions.insert(format!("plugins/rmt-workbench-ui/{file}"));
    }
    let mut outputs = vec![];
    let mut budget = 768 * 1024 * 1024u64;
    fs::create_dir(stage)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.to_string();
        if !required.remove(&name)
            && !extensions.remove(&name)
            && !matches!(
                name.as_str(),
                "README.md"
                    | "packs/README.md"
                    | "docs/工作台架构.md"
                    | "docs/宏设计.md"
                    | "docs/插件开发.md"
                    | "docs/版本交付.md"
                    | "docs/在线分发.md"
            )
        {
            return Err(BAD.into());
        }
        if entry.is_dir()
            || entry.is_symlink()
            || entry.encrypted()
            || entry.size() > budget
            || entry.size() == 0
        {
            return Err(BAD.into());
        }
        let path = stage.join(&name);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = fs::File::create_new(path)?;
        let size = entry.size();
        if io::copy(&mut entry.by_ref().take(size + 1), &mut file)? != size {
            return Err(BAD.into());
        }
        file.sync_all()?;
        budget -= size;
        outputs.push(name)
    }
    let meta: serde_json::Value =
        serde_json::from_slice(&fs::read(stage.join("rmt-version.json"))?)?;
    if !required.is_empty()
        || meta["version"] != version
        || meta["test"] != dist::TEST
        || meta["arch"] != "x64"
    {
        return Err(BAD.into());
    }
    Ok(outputs)
}

fn prepare(root: &Path, job: &Path, channel: &str) -> Result<(String, Vec<String>)> {
    let raw = storage::read(&job.join("index.json"), dist::MAX_INDEX).map_err(|_| BAD)?;
    let entries = dist::verify_index(dist::public_key(root)?, &raw, "workbench", channel)?;
    let spec = entries.first().ok_or(BAD)?;
    spec.check_host()?;
    let bytes = storage::read(&job.join("package.zip"), spec.size).map_err(|_| BAD)?;
    spec.check_bytes(&bytes)?;
    let mut files = unpack(&job.join("stage"), &bytes, &spec.version)?;
    // Independently installed bundled plugins own their entire trees and receipts.
    let state = root.join(".rmt-bundled-install");
    if state.join("pending").try_exists()? {
        return Err("请先恢复未完成的插件更新".into());
    }
    // Only MCP packages still use application-side install receipts.
    // New service seeds belong to this host version, even after migration.
    let managed = expected();
    let mut selected = vec![];
    for name in files.drain(..) {
        if let Some(id) = name
            .strip_prefix("plugins/")
            .and_then(|s| s.split('/').next())
            && managed.contains(&name)
            && state.join(format!("{id}.json")).try_exists()?
        {
            continue;
        }
        let target = root.join(&name);
        for dir in target.ancestors().skip(1).take_while(|p| *p != root) {
            if dir.try_exists()?
                && (!rmt_local_path::ordinary(&fs::symlink_metadata(dir)?)
                    || dunce::canonicalize(dir)? != dir)
            {
                return Err(BAD.into());
            }
        }
        match fs::symlink_metadata(&target) {
            Ok(m) if !m.is_file() || !rmt_local_path::ordinary(&m) => return Err(BAD.into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
        selected.push(name);
    }
    Ok((spec.version.clone(), selected))
}

fn trial(root: &Path, job: &Path, version: &str, token: &str) -> Result<()> {
    let mut child = Command::new(root.join(EXE))
        .current_dir(root)
        .arg(format!("--updated={token}"))
        .arg(version)
        .spawn()?;
    let ready = format!("{}:{version}", child.id());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(75) {
        if child.try_wait()?.is_some() {
            return Err("新版提前退出".into());
        }
        if fs::read_to_string(job.join("ready")).is_ok_and(|s| s == ready) {
            thread::sleep(Duration::from_millis(750));
            if child.try_wait()?.is_none() {
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(150))
    }
    child.kill()?;
    child.wait()?;
    Err("新版界面握手超时".into())
}

fn replace(root: &Path, job: &Path, token: &str, channel: &str) -> Result<String> {
    let (version, files) = prepare(root, job, channel)?;
    let backup = job.join("backup");
    let stage = job.join("stage");
    fs::create_dir(&backup)?;
    let mut changed = Vec::new();
    let apply = || -> Result<()> {
        for name in files {
            let target = root.join(&name);
            let old = backup.join(&name);
            fs::create_dir_all(old.parent().unwrap())?;
            fs::create_dir_all(target.parent().unwrap())?;
            if target.try_exists()? {
                fs::rename(&target, &old)?
            }
            let next = stage.join(&name);
            changed.push((target.clone(), old, next.clone()));
            fs::rename(next, target)?;
        }
        trial(root, job, &version, token)
    };
    if let Err(error) = apply() {
        let mut failed = false;
        for (target, old, next) in changed.into_iter().rev() {
            let restore = || -> io::Result<()> {
                if target.try_exists()? {
                    fs::rename(&target, &next)?
                }
                if old.try_exists()? {
                    fs::rename(&old, &target)?
                }
                Ok(())
            };
            failed |= restore().is_err();
        }
        if failed {
            return Ok(format!("恢复未完成，请从 {} 手动还原。", backup.display()));
        }
        return Err(error);
    }
    Ok(format!(
        "已更新到 {version}，上一版保存在 {}。",
        backup.display()
    ))
}
fn main() -> Result<()> {
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    let job = exe.parent().ok_or(BAD)?;
    let token = job
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(".rmt-update-"))
        .filter(|s| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        .ok_or(BAD)?;
    let root = job.parent().ok_or(BAD)?;
    let channel = std::env::args().nth(1).ok_or(BAD)?;
    let lease = fs::File::options()
        .read(true)
        .write(true)
        .open(job.join("lease"))?;
    let start = Instant::now();
    while lease.try_lock().is_err() {
        if start.elapsed() > Duration::from_secs(90) {
            return Err("等待旧工作台退出超时".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
    thread::sleep(Duration::from_millis(350));
    let result = replace(root, job, token, &channel);
    let message = match &result {
        Ok(text) => text.clone(),
        Err(e) => format!("更新失败，已恢复 {}。{e}", dist::HOST),
    };
    let _ = storage::write(&root.join(".rmt-update-result"), message.as_bytes());
    if result.is_err() {
        Command::new(root.join(EXE)).current_dir(root).spawn()?;
    }
    Ok(())
}
