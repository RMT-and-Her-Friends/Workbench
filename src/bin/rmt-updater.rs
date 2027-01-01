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

// 安装、恢复和核对直接来源必须使用同一份已验签的目标清单。
fn inventory(stage: Option<&Path>, bytes: &[u8], version: &str) -> Result<Inventory> {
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
    let mut meta: serde_json::Value = serde_json::from_slice(&raw)?;
    if meta["version"] != version
        || meta["test"] != dist::TEST
        || meta["arch"] != rmt_workbench::platform::Platform::current().arch
        || meta.get("workbenchZip").is_some()
    {
        return Err(BAD.into());
    }
    let mut required = target::declared(meta.get_mut("distribution").ok_or(BAD)?.take())?;
    required.insert(
        "rmt-version.json".into(),
        hex(aws_lc_rs::digest::digest(&SHA256, &raw).as_ref()),
    );
    let mut outputs = Inventory::new();

    let mut budget = 768 * 1024 * 1024u64;
    if let Some(stage) = stage {
        fs::create_dir(stage)?;
    }
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.to_string();
        let expected = required.remove(&name).ok_or(BAD)?;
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
        if digest != expected {
            return Err(BAD.into());
        }
        budget -= size;
        outputs.insert(name, digest);
    }
    if !required.is_empty() {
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
    let files = inventory(Some(&job.dir.join("stage")), &bytes, &spec.version)?;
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

enum Outcome {
    Updated(String),
    Restored(String),
}

// The trial never publishes business data before Commit. Also check the
// original profile for an unfinished managed operation or a newer writer.
// Read only platform records; no business files are copied or replayed.
fn check_profile(home: &Path) -> Result<()> {
    use rmt_workbench::data_home::{LEGACY_TASK_HISTORY_VERSION, TASK_HISTORY_VERSION};
    for path in [
        ".rmt-plugin-install/defaults.json",
        ".rmt-plugin-install/pending",
    ] {
        if home.join(path).try_exists()? {
            return Err("资料目录还有未完成的插件安装，请保留原件并核对安装记录。".into());
        }
    }
    let history = home.join("task-history.json");
    if history.try_exists()? {
        let incompatible = "任务历史格式与旧版不兼容或无法核实，请保留原资料并使用匹配的版本。";
        #[derive(serde::Deserialize)]
        struct Header {
            #[serde(default = "legacy")]
            version: u8,
            #[serde(rename = "revision")]
            _revision: u64,
            #[serde(rename = "active")]
            _active: Vec<serde::de::IgnoredAny>,
            #[serde(rename = "recent")]
            _recent: Vec<serde::de::IgnoredAny>,
            #[serde(rename = "failures")]
            _failures: Vec<serde::de::IgnoredAny>,
        }
        fn legacy() -> u8 {
            LEGACY_TASK_HISTORY_VERSION
        }
        let bytes = storage::read(&history, 64 * 1024 * 1024).map_err(|_| incompatible)?;
        let header: Header = serde_json::from_slice(&bytes).map_err(|_| incompatible)?;
        if !matches!(
            header.version,
            LEGACY_TASK_HISTORY_VERSION | TASK_HISTORY_VERSION
        ) {
            return Err(incompatible.into());
        }
    }
    Ok(())
}

fn profile_lease(root: &Path) -> Result<fs::File> {
    use rmt_workbench::data_home;
    if dist::TEST && std::env::var_os("RMT_WORKBENCH_HOME").is_none_or(|s| s.is_empty()) {
        return Err("缺少隔离的测试资料目录。".into());
    }
    let home = data_home::private(root).map_or_else(data_home::resolve, Ok)?;
    let lock = fs::File::open(home.join("session.lock"))
        .map_err(|_| "无法核实原资料目录，请先核对路径。")?;
    lock.try_lock()
        .map_err(|_| "资料正在使用，请先退出工作台。")?;
    check_profile(&home)?;
    Ok(lock)
}

fn replace(job: &Job, channel: &str) -> Result<Outcome> {
    let plan = prepare(job, channel)?;
    if plan.previous(job)? != dist::HOST {
        return Err("原版本与更新器不匹配，请核对原安装。".into());
    }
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
        let restore = || -> Result<()> {
            let _lock = profile_lease(&job.root)?;
            if plan.previous(job)? != dist::HOST {
                return Err(BAD.into());
            }
            plan.restore(job)?;
            if job.decision(&plan.version)? != Some(Decision::Rollback)
                || Job::active(&job.root)?.is_some()
                || plan.previous(job)? != dist::HOST
            {
                return Err(BAD.into());
            }
            Ok(())
        };
        restore().map_err(|e| format!("{error} 恢复中止。{e}"))?;
        return Ok(Outcome::Restored(format!(
            "更新到 {} 失败，已恢复 {}。{error}",
            plan.version,
            dist::HOST
        )));
    }
    Ok(Outcome::Updated(job.success(&plan.version)))
}

fn recover(job: &Job, inspect: bool) -> Result<String> {
    let (spec, bytes) = verified(job, None)?;
    let signed = inventory(None, &bytes, &spec.version)?;
    let plan = Moves::read(job, &spec.version, &signed)?;
    if job.decision(&plan.version)? == Some(Decision::Commit) {
        plan.installed(job)?;
        return Ok(job.success(&plan.version));
    }
    plan.check_recovery(job)?;
    let previous = plan.previous(job)?;
    if inspect {
        return Ok(
            if job.decision(&plan.version)? == Some(Decision::Rollback) {
                format!("已回退至 {previous}。请核对配套资料后启动。")
            } else {
                format!(
                    "目标 {} 未提交。旧版 {previous} 的启动文件完整。请核对配套资料后运行 --recover。",
                    plan.version
                )
            },
        );
    }
    plan.restore(job)?;
    Ok(format!(
        "已恢复升级前的程序文件 {previous}。请核对配套资料后启动工作台。"
    ))
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().ok_or(BAD)?;
    let inspect = mode == "--status";
    let recovery = mode == "--recover" || inspect;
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
        let result = if args.next().is_some() {
            Err("请在升级作业目录中单独使用 --status 或 --recover，恢复依据为本次作业的清单和移动日志。".into())
        } else {
            recover(&job, inspect)
        };
        let message = match &result {
            Ok(s) => s.clone(),
            Err(e) => format!(
                "无法确认可用版本。{e} 请保留程序、资料和作业日志，核对提交决定及完整备份。"
            ),
        };
        storage::write(
            &job.dir.join(if inspect {
                "recovery-status.txt"
            } else {
                "recovery-result.txt"
            }),
            message.as_bytes(),
        )
        .map_err(|_| BAD)?;
        return result.map(|_| ());
    }
    thread::sleep(Duration::from_millis(350));
    let result = replace(&job, mode.to_str().ok_or(BAD)?);
    let message = match &result {
        Ok(Outcome::Updated(text) | Outcome::Restored(text)) => text.clone(),
        Err(e) => format!(
            "无法确认可用版本。{e} 请保留程序和资料，在 {} 用可信的外部 rmt-updater.exe --status 检查。",
            job.dir.display()
        ),
    };
    let _ = storage::write(&job.dir.join("update-result.txt"), message.as_bytes());
    let _ = storage::write(&root.join(".rmt-update-result"), message.as_bytes());
    if matches!(result?, Outcome::Restored(_)) {
        Command::new(root.join(EXE)).current_dir(root).spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod target_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn incompatible_history_or_incomplete_profile_publication_prevents_automatic_restart() {
        let home = std::env::temp_dir().join(format!("rmt-profile-{}", storage::unique()));
        fs::create_dir(&home).unwrap();
        let path = home.join("task-history.json");
        fs::write(&path, b"{}").unwrap();
        assert!(check_profile(&home).is_err());
        let newer = br#"{"version":99,"recent":[{"id":"original"}],"active":[],"failures":[],"revision":1}"#;
        fs::write(&path, newer).unwrap();
        assert!(check_profile(&home).is_err());
        assert_eq!(fs::read(&path).unwrap(), newer);
        fs::write(
            &path,
            br#"{"version":2,"active":[],"recent":[],"failures":[],"revision":1}"#,
        )
        .unwrap();
        check_profile(&home).unwrap();
        fs::create_dir(home.join(".rmt-plugin-install")).unwrap();
        fs::write(
            home.join(".rmt-plugin-install/defaults.json"),
            "in progress",
        )
        .unwrap();
        assert!(check_profile(&home).is_err());
        fs::remove_dir_all(home).unwrap();
    }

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
            let files = inventory(None, &bytes, dist::HOST).unwrap();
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
    fn package_without_distribution_is_rejected_before_staging() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let marker = json!({"version":"2.0.0","arch":rmt_workbench::platform::Platform::current().arch,"test":dist::TEST});
        for name in CORE {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            if name == "rmt-version.json" {
                serde_json::to_writer(&mut zip, &marker).unwrap();
            } else {
                zip.write_all(name.as_bytes()).unwrap();
            }
        }
        let bytes = zip.finish().unwrap().into_inner();
        let stage = std::env::temp_dir().join(format!("rmt-stage-{}", storage::unique()));
        assert!(inventory(Some(&stage), &bytes, "2.0.0").is_err());
        assert!(!stage.exists());
        assert!(inventory(None, &bytes, "2.0.0").is_err());
    }

    #[test]
    fn target_selects_its_own_components() {
        for shell in [None, Some("alternative")] {
            assert!(inventory(None, &package(shell, false), "2.0.0").is_ok());
        }
        assert!(inventory(None, &package(Some("alternative"), true), "2.0.0").is_err());
    }
}

#[cfg(all(test, feature = "distribution-test"))]
#[path = "updater/retire_tests.rs"]
mod retire_tests;
