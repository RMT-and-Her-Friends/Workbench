#![cfg_attr(windows, windows_subsystem = "windows")]
// Normal updates only run from their private job. The independent recovery
// command uses the current job directory and never launches an executable.
#[path = "updater/moves.rs"]
mod moves;
#[path = "updater/retire.rs"]
mod retire;
#[path = "updater/target.rs"]
mod target;
use aws_lc_rs::digest::{Context, SHA256};
use moves::{Inventory, Moves};
use rmt_workbench::{
    deployment::{Decision, Job, PLAN},
    distribution as dist, storage,
};
use std::{
    collections::BTreeSet,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const EXE: &str = "rmt-workbench.exe";
const BAD: &str = "整包文件或版本不符合要求";
const CORE: [&str; 4 + cfg!(not(target_arch = "x86")) as usize] = [
    EXE,
    "rmt-updater.exe",
    "rmt-version.json",
    "vcruntime140.dll",
    #[cfg(not(target_arch = "x86"))]
    "vcruntime140_1.dll",
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// 仅供既有中断作业核对归档。冻结旧格式，不能随当前发行组合增删路径。
fn legacy_paths() -> (BTreeSet<String>, BTreeSet<String>) {
    #[derive(serde::Deserialize)]
    struct Legacy {
        tools: Vec<String>,
        views: Vec<String>,
        services: Vec<String>,
    }
    let legacy: Legacy =
        serde_json::from_str(include_str!("../../migrations/legacy-windows-bundle.json")).unwrap();
    let mut required = BTreeSet::from(CORE.map(String::from));
    for name in legacy.tools {
        required.insert(format!("plugins/{name}/mcp.json"));
        required.insert(format!("plugins/{name}/plugin.json"));
        required.insert(format!("plugins/{name}/bin/{name}.exe"));
    }
    let mut optional = BTreeSet::new();
    for name in legacy.views {
        optional.insert(format!("plugins/{name}.zip"));
    }
    for name in legacy.services {
        optional.insert(format!("plugins/{name}/plugin.json"));
        optional.insert(format!("plugins/{name}/bin/{name}.exe"));
    }
    (required, optional)
}

enum Purpose<'a> {
    Upgrade(Option<&'a Path>),
    Recovery,
}

fn inventory(stage: Option<&Path>, bytes: &[u8], version: Option<&str>) -> Result<Inventory> {
    inspect(Purpose::Upgrade(stage), bytes, version)
}

fn inspect(purpose: Purpose<'_>, bytes: &[u8], version: Option<&str>) -> Result<Inventory> {
    let stage = match purpose {
        Purpose::Upgrade(path) => path,
        Purpose::Recovery => None,
    };
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    archive.validate_header_consistency()?;
    if archive.len() > 256 {
        return Err(BAD.into());
    }
    let mut raw = Vec::new();
    archive
        .by_name("rmt-version.json")?
        .take(24 * 1024 * 1024 + 1)
        .read_to_end(&mut raw)?;
    if raw.len() > 24 * 1024 * 1024 {
        return Err(BAD.into());
    }
    let meta: serde_json::Value = serde_json::from_slice(&raw)?;
    let declared = meta
        .get("distribution")
        .cloned()
        .map(target::declared)
        .transpose()?;
    let (mut required, mut extensions): (BTreeSet<String>, BTreeSet<String>) = match &declared {
        Some(files) => (
            files
                .keys()
                .cloned()
                .chain(["rmt-version.json".into()])
                .collect(),
            BTreeSet::new(),
        ),
        None if matches!(purpose, Purpose::Recovery) => legacy_paths(),
        None => return Err(BAD.into()),
    };
    let mut outputs = Inventory::new();

    let mut budget = 768 * 1024 * 1024u64;
    if let Some(stage) = stage {
        fs::create_dir(stage)?;
    }
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.to_string();
        if !required.remove(&name)
            && !extensions.remove(&name)
            && (declared.is_some() || !target::document(&name))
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
        let size = entry.size();
        let mut output = if let Some(stage) = stage {
            let path = stage.join(&name);
            fs::create_dir_all(path.parent().unwrap())?;
            Some(fs::File::create_new(path)?)
        } else {
            None
        };
        let metadata = name == "rmt-version.json";
        if metadata && size > 24 * 1024 * 1024 {
            return Err(BAD.into());
        }

        let mut hash = Context::new(&SHA256);
        let mut count = 0u64;
        let mut buffer = [0u8; 65536];
        loop {
            let n = entry.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            if count > size {
                return Err(BAD.into());
            }
            let chunk = &buffer[..n];
            hash.update(chunk);
            if let Some(file) = &mut output {
                file.write_all(chunk)?;
            }
        }
        if count != size {
            return Err(BAD.into());
        }
        if let Some(file) = output {
            file.sync_all()?;
        }
        let digest = hex(hash.finish().as_ref());
        if metadata {
            if digest != hex(aws_lc_rs::digest::digest(&SHA256, &raw).as_ref()) {
                return Err(BAD.into());
            }
        } else if declared
            .as_ref()
            .is_some_and(|map| map.get(&name) != Some(&digest))
        {
            return Err(BAD.into());
        }
        budget -= size;
        if outputs.insert(name, digest).is_some() {
            return Err(BAD.into());
        }
    }
    if !required.is_empty()
        || version.is_some_and(|v| meta["version"] != v)
        || meta["test"] != dist::TEST
        || meta["arch"] != rmt_workbench::platform::Platform::current().arch
    {
        return Err(BAD.into());
    }
    Ok(outputs)
}

fn verified(job: &Job, channel: Option<&str>) -> Result<(dist::Item, Vec<u8>)> {
    let raw = storage::read(&job.dir.join("index.json"), dist::MAX_INDEX).map_err(|_| BAD)?;
    let key = dist::public_key(&job.root)?;
    let verify = |channel| dist::verify_index(key, &raw, "workbench", channel);
    let entries = match channel {
        Some(channel) => verify(channel)?,
        None => verify("stable").or_else(|_| verify("beta"))?,
    };
    let path = job.dir.join("package.zip");
    let (spec, bytes) = if channel.is_some() {
        let environment = rmt_workbench::platform::Environment::default();
        let spec = dist::select(&entries, &environment)
            .into_iter()
            .next()
            .ok_or(BAD)?
            .require()?;
        spec.check_host()?;
        let bytes = storage::read(&path, spec.size).map_err(|_| BAD)?;
        spec.check_bytes(&bytes)?;
        (spec.clone(), bytes)
    } else {
        // Recovery authenticates the original artifact. A runtime disappearing
        // after the first move must not prevent restoration of the old host.
        let limit = entries.iter().map(|i| i.size).max().ok_or(BAD)?;
        let bytes = storage::read(&path, limit).map_err(|_| BAD)?;
        let spec = entries
            .into_iter()
            .find(|i| i.check_bytes(&bytes).is_ok())
            .ok_or(BAD)?;
        (spec, bytes)
    };
    Ok((spec, bytes))
}

fn prepare(job: &Job, channel: &str) -> Result<Moves> {
    let root = &job.root;
    let (spec, bytes) = verified(job, Some(channel))?;
    let files = inventory(Some(&job.dir.join("stage")), &bytes, Some(&spec.version))?;
    // Independently installed bundled plugins own their entire trees and receipts.
    let state = root.join(".rmt-bundled-install");
    if state.join("pending").try_exists()? {
        return Err("请先恢复未完成的插件更新".into());
    }
    // Only MCP packages still use application-side install receipts.
    // New service seeds belong to this host version, even after migration.

    let files_mcp: BTreeSet<String> = files
        .keys()
        .filter_map(|name| {
            name.strip_prefix("plugins/")?
                .strip_suffix("/mcp.json")
                .map(str::to_owned)
        })
        .collect();
    let mut selected = Inventory::new();
    for (name, digest) in files {
        if let Some(id) = name
            .strip_prefix("plugins/")
            .and_then(|s| s.split_once('/').map(|(id, _)| id))
            && state.join(format!("{id}.json")).try_exists()?
        {
            if !files_mcp.contains(id) {
                return Err(format!("目标服务与独立安装目录冲突，已保留 {id}。").into());
            }
            continue;
        }
        selected.insert(name, digest);
    }
    Moves::prepare(job, spec.version, selected)
}

fn trial(root: &Path, job: &Path, version: &str, token: &str) -> Result<Child> {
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
                return Ok(child);
            }
        }
        thread::sleep(Duration::from_millis(150))
    }
    child.kill()?;
    child.wait()?;
    Err("新版界面握手超时".into())
}

fn commit(job: &Job, plan: &Moves) -> Result<()> {
    job.decide(&plan.version, Decision::Commit)?;
    // 此后不再回退。下一版在本作业释放租约后才启动受管插件。
    retire::complete(job, plan);
    Ok(())
}

fn replace(job: &Job, channel: &str) -> Result<String> {
    let plan = prepare(job, channel)?;
    let apply = || -> Result<()> {
        plan.apply(job)?;
        let mut child = trial(&job.root, &job.dir, &plan.version, &job.token)?;
        let mut decision = || -> Result<()> {
            plan.installed(job)?;
            if child.try_wait()?.is_some() {
                return Err("新版在确认前退出".into());
            }
            commit(job, &plan)?;
            Ok(())
        };
        if let Err(error) = decision() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(())
    };
    if let Err(error) = apply() {
        plan.restore(job)?;
        return Err(error);
    }
    Ok(job.success(&plan.version))
}

fn recover(job: &Job, previous: Option<&Path>) -> Result<String> {
    let (spec, bytes) = verified(job, None)?;
    let signed = inspect(Purpose::Recovery, &bytes, Some(&spec.version))?;
    let plan = if job.dir.join(PLAN).try_exists()? {
        Moves::read(job, &spec.version, &signed)?
    } else {
        let archive = previous
            .ok_or("旧版更新器没有文件日志，请在 --recover 后提供升级前同一份整包 ZIP 供核对。")?;
        let original = storage::read(archive, 256 * 1024 * 1024).map_err(|_| BAD)?;
        Moves::legacy(
            job,
            &spec.version,
            &signed,
            &inspect(Purpose::Recovery, &original, None)?,
        )?
    };
    if job.decision(&plan.version)? == Some(Decision::Commit) {
        plan.installed(job)?;
        return Ok(job.success(&plan.version));
    }
    plan.restore(job)?;
    Ok("已恢复升级前的程序文件，请重新启动工作台。".into())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().ok_or(BAD)?;
    let recovery = mode == "--recover";
    let job = if recovery {
        Job::from_directory(&dunce::canonicalize(std::env::current_dir()?)?)?
    } else {
        let exe = dunce::canonicalize(std::env::current_exe()?)?;
        Job::from_directory(exe.parent().ok_or(BAD)?)?
    };
    let root = &job.root;
    let lease = job.lease()?;
    let start = Instant::now();
    while let Err(error) = lease.try_lock() {
        if recovery || start.elapsed() > Duration::from_secs(90) {
            return Err(format!("无法独占升级目录。{error}").into());
        }
        thread::sleep(Duration::from_millis(100));
    }
    if recovery {
        let previous = args.next();
        let result = recover(&job, previous.as_deref().map(Path::new));
        let message = match &result {
            Ok(s) => s.clone(),
            Err(e) => format!("恢复未完成。{e}"),
        };
        storage::write(&job.dir.join("recovery-result.txt"), message.as_bytes())
            .map_err(|_| BAD)?;
        return result.map(|_| ());
    }
    thread::sleep(Duration::from_millis(350));
    let result = replace(&job, mode.to_str().ok_or(BAD)?);
    let restored = matches!(Job::active(root), Ok(None));
    let message = match &result {
        Ok(text) => text.clone(),
        Err(e) if restored => format!("更新失败，已恢复 {}。{e}", dist::HOST),
        Err(e) => format!("恢复未完成。{e} {}", job.recovery_hint()),
    };
    let _ = storage::write(&root.join(".rmt-update-result"), message.as_bytes());
    if result.is_err() && restored {
        Command::new(root.join(EXE)).current_dir(root).spawn()?;
    }
    if !restored {
        result?;
    }
    Ok(())
}

#[cfg(test)]
mod target_tests {
    use super::*;
    use serde_json::json;
    fn package(shell: Option<&str>, omit: bool) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut files = vec![];
        let mut put = |name: &str, bytes: &[u8]| {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        };
        for name in CORE
            .into_iter()
            .filter(|n| *n != "rmt-version.json")
            .chain(shell.map(|_| "plugins/alternative.zip"))
        {
            let owner = if name.starts_with("plugins/") {
                "plugin/alternative"
            } else {
                "host"
            };
            files.push(json!({"path":name,"owner":owner,"sha256":hex(aws_lc_rs::digest::digest(&SHA256,name.as_bytes()).as_ref())}));
            if !omit || owner == "host" {
                put(name, name.as_bytes());
            }
        }
        let marker = json!({"version":"2.0.0","arch":rmt_workbench::platform::Platform::current().arch,"test":dist::TEST,
        "distribution":{"schema":1,"shell":shell,"files":files}});
        put("rmt-version.json", &serde_json::to_vec(&marker).unwrap());
        zip.finish().unwrap().into_inner()
    }
    #[test]
    #[ignore = "需指定本地打包生成的两份 Windows 测试包"]
    fn staged_distributions() {
        let root = std::path::PathBuf::from(std::env::var_os("RMT_PACKAGE_PAIR").unwrap());
        for (dir, minimal) in [(root.join("minimal"), true), (root, false)] {
            let bytes = fs::read(dir.join(format!(
                "rmt-workbench-{}-windows-{}.zip",
                dist::HOST,
                rmt_workbench::platform::Platform::current().arch
            )))
            .unwrap();
            let files = inventory(None, &bytes, Some(dist::HOST)).unwrap();
            assert_eq!(
                files.keys().any(|name| name.starts_with("plugins/")),
                !minimal
            );
            let raw = fs::read(dir.join("rmt-version.json")).unwrap();
            assert_eq!(
                files["rmt-version.json"],
                hex(aws_lc_rs::digest::digest(&SHA256, &raw).as_ref())
            );
            let doc: serde_json::Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(doc["distribution"]["shell"].is_null(), minimal);
        }
    }

    #[test]
    fn legacy_archive_is_not_a_new_upgrade_target() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let marker = json!({"version":"2.0.0","arch":rmt_workbench::platform::Platform::current().arch,"test":dist::TEST});
        for name in legacy_paths()
            .0
            .into_iter()
            .chain(["plugins/rmt-chat.zip".into()])
        {
            zip.start_file(&name, zip::write::SimpleFileOptions::default())
                .unwrap();
            if name == "rmt-version.json" {
                serde_json::to_writer(&mut zip, &marker).unwrap();
            } else {
                zip.write_all(name.as_bytes()).unwrap();
            }
        }
        let bytes = zip.finish().unwrap().into_inner();
        assert!(inventory(None, &bytes, Some("2.0.0")).is_err());
        let previous = inspect(Purpose::Recovery, &bytes, Some("2.0.0")).unwrap();
        assert!(previous.contains_key("plugins/rmt-chat.zip"));
    }

    #[test]
    fn target_selects_its_own_components() {
        for shell in [None, Some("alternative")] {
            assert!(inventory(None, &package(shell, false), Some("2.0.0")).is_ok());
        }
        assert!(inventory(None, &package(Some("alternative"), true), None).is_err());
    }
}

#[cfg(all(test, feature = "distribution-test"))]
#[path = "updater/retire_tests.rs"]
mod retire_tests;
