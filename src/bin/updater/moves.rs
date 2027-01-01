//! A write-ahead plan covers *all* renames, including the interval between
//! moving out an old file and installing its replacement. Recovery derives
//! progress from the three locations, never from an in-memory move counter.
use super::{BAD, CORE, Result};
use aws_lc_rs::digest::{Context, SHA256};
use rmt_workbench::{
    deployment::{Decision, Job, PLAN},
    storage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) type Inventory = BTreeMap<String, String>;

#[cfg(windows)]
type Identity = (u32, u32, u32);
#[cfg(unix)]
type Identity = (u64, u64);

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    old: Option<String>,
    new: String,
    // 暂存时的文件身份用于核对下一次升级的直接安装来源。
    source: Identity,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Moves {
    schema: u8,
    token: String,
    pub version: String,
    files: BTreeMap<String, Entry>,
}

#[derive(Debug, PartialEq, Eq)]
enum Position {
    Original,
    Between,
    Installed,
}

pub(super) fn directory(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && rmt_local_path::ordinary(&m))
        || dunce::canonicalize(path)? != path
    {
        return Err(BAD.into());
    }
    Ok(())
}

fn fingerprint(base: &Path, name: &str) -> Result<Option<String>> {
    Ok(inspect_file(base, name)?.map(|(digest, _)| digest))
}

fn inspect_file(base: &Path, name: &str) -> Result<Option<(String, Identity)>> {
    let path = base.join(name);
    for parent in path.ancestors().skip(1).take_while(|p| *p != base) {
        if parent.try_exists()? {
            directory(parent)?;
        }
    }
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) && m.len() <= 768 * 1024 * 1024 => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(BAD.into()),
    }
    let mut file = fs::File::open(&path)?;
    let identity = rmt_local_path::identity(&file)?;
    let mut hash = Context::new(&SHA256);
    let mut buffer = [0u8; 65536];
    loop {
        let count = io::Read::read(&mut file, &mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(Some((super::hex(hash.finish().as_ref()), identity)))
}

pub(super) fn relocate(from: &Path, to: &Path) -> Result<()> {
    let parent = to.parent().ok_or(BAD)?;
    fs::create_dir_all(parent)?;
    directory(parent)?;
    if to.try_exists()? {
        return Err(BAD.into());
    }
    #[cfg(windows)]
    {
        use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
        // SAFETY: 路径来自已核验的本机安装，临时字符串覆盖整个调用。目标已存在时不覆盖。
        unsafe {
            MoveFileW(
                &HSTRING::from(from.as_os_str()),
                &HSTRING::from(to.as_os_str()),
            )?;
        }
    }
    #[cfg(not(windows))]
    fs::rename(from, to)?;
    Ok(())
}

struct Paths {
    target: PathBuf,
    old: PathBuf,
    stage: PathBuf,
    position: Position,
}

impl Entry {
    fn locate(&self, job: &Job, name: &str) -> Result<Paths> {
        let backup = job.dir.join("backup");
        let stage = job.dir.join("stage");
        directory(&backup)?;
        directory(&stage)?;
        let target = fingerprint(&job.root, name)?;
        let old = fingerprint(&backup, name)?;
        let next = fingerprint(&stage, name)?;
        let incoming = Some(&self.new);
        let position = if old.is_none() && target == self.old && next.as_ref() == incoming {
            Position::Original
        } else if self.old.is_some()
            && old == self.old
            && target.is_none()
            && next.as_ref() == incoming
        {
            Position::Between
        } else if old == self.old && target.as_ref() == incoming && next.is_none() {
            Position::Installed
        } else {
            return Err(format!("升级文件有外部改动，已保留现场。请核对 {name} 和备份。").into());
        };
        Ok(Paths {
            target: job.root.join(name),
            old: backup.join(name),
            stage: stage.join(name),
            position,
        })
    }
}

impl Moves {
    pub(super) fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    pub(super) fn check_log(&self, job: &Job) -> Result<()> {
        let stage = job.dir.join("stage");
        let backup = job.dir.join("backup");
        directory(&stage)?;
        directory(&backup)?;
        for (name, entry) in &self.files {
            if fingerprint(&stage, name)?.is_some() || fingerprint(&backup, name)? != entry.old {
                return Err(BAD.into());
            }
        }
        Ok(())
    }

    pub(super) fn check_origin(&self, base: &Path, name: &str) -> Result<()> {
        let entry = self.files.get(name).ok_or(BAD)?;
        let (digest, identity) = inspect_file(base, name)?.ok_or(BAD)?;
        if entry.source != identity || entry.new != digest {
            return Err("文件内容或安装身份已经变化".into());
        }
        Ok(())
    }

    fn file(job: &Job) -> PathBuf {
        job.dir.join(PLAN)
    }

    pub fn prepare(job: &Job, version: String, files: Inventory) -> Result<Self> {
        fs::create_dir(job.dir.join("backup"))?;
        let stage = job.dir.join("stage");
        directory(&stage)?;
        let mut entries = BTreeMap::new();
        for (name, new) in files {
            let old = fingerprint(&job.root, &name)?;
            let source = rmt_local_path::identity(&fs::File::open(stage.join(&name))?)?;
            if entries.insert(name, Entry { old, new, source }).is_some() {
                return Err(BAD.into());
            }
        }
        let plan = Self {
            schema: 1,
            token: job.token.clone(),
            version,
            files: entries,
        };
        plan.persist(job)?;
        Ok(plan)
    }

    fn persist(&self, job: &Job) -> Result<()> {
        if Self::file(job).try_exists()? || job.decision(&self.version)?.is_some() {
            return Err(BAD.into());
        }
        storage::write(&Self::file(job), &serde_json::to_vec(self)?).map_err(|_| BAD)?;
        Ok(())
    }

    pub fn read(job: &Job, version: &str, signed: &Inventory) -> Result<Self> {
        let bytes = storage::read(&Self::file(job), 256 * 1024).map_err(|_| BAD)?;
        let plan: Self = serde_json::from_slice(&bytes)?;
        if plan.schema != 1
            || plan.token != job.token
            || plan.version != version
            || !CORE.iter().all(|name| plan.files.contains_key(*name))
            || plan.files.iter().any(|(name, entry)| {
                signed.get(name) != Some(&entry.new)
                    || entry
                        .old
                        .as_ref()
                        .is_some_and(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
            })
        {
            return Err(BAD.into());
        }
        // Missing entries are only valid for untouched, independently
        // installed package directories. Never accept a truncated plan.
        for (name, expected) in signed {
            if plan.files.contains_key(name) {
                continue;
            }
            let id = name
                .strip_prefix("plugins/")
                .and_then(|n| n.split_once('/'))
                .map(|(id, _)| id)
                .ok_or(BAD)?;
            if !job
                .root
                .join(".rmt-bundled-install")
                .join(format!("{id}.json"))
                .try_exists()?
                || job.dir.join("backup").join(name).try_exists()?
                || fingerprint(&job.dir.join("stage"), name)?.as_ref() != Some(expected)
            {
                return Err(BAD.into());
            }
        }
        Ok(plan)
    }

    // Resolve the old release in place. Never move the first file until
    // the version marker and every required startup file have been checked.
    pub fn previous(&self, job: &Job) -> Result<String> {
        const INVALID: &str = "旧版程序不完整或版本清单不匹配，已保留现场。";
        let old = |name: &str| -> Result<PathBuf> {
            if let Some(entry) = self.files.get(name) {
                if entry.old.is_none() {
                    return Err(INVALID.into());
                }
                let paths = entry.locate(job, name)?;
                return Ok(if paths.position == Position::Original {
                    job.root.clone()
                } else {
                    job.dir.join("backup")
                });
            }
            Ok(job.root.clone())
        };
        let marker = old("rmt-version.json")?.join("rmt-version.json");
        let raw = storage::read(&marker, 24 * 1024 * 1024).map_err(|_| INVALID)?;
        let mut meta: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
        let version = meta["version"].as_str().ok_or(INVALID)?.to_owned();
        if semver::Version::parse(&version).is_err()
            || !super::dist::newer(&self.version, &version)
            || meta["test"] != super::dist::TEST
            || meta["arch"] != rmt_workbench::platform::Platform::current().arch
        {
            return Err(INVALID.into());
        }
        let shell = meta["distribution"]["shell"]
            .as_str()
            .map(|id| format!("plugins/{id}.zip"));
        let files = super::target::declared(meta["distribution"].take()).map_err(|_| INVALID)?;
        for name in CORE
            .into_iter()
            .filter(|n| *n != "rmt-version.json")
            .chain(shell.as_deref())
        {
            let expected = files.get(name).ok_or(INVALID)?;
            let base = old(name)?;
            if fingerprint(&base, name)?.as_ref() != Some(expected) {
                return Err(format!("{INVALID} 请核对 {name}。").into());
            }
        }
        Ok(version)
    }

    pub fn check_recovery(&self, job: &Job) -> Result<()> {
        let bytes = storage::read(&Self::file(job), 256 * 1024).map_err(|_| BAD)?;
        if serde_json::from_slice::<Self>(&bytes)? != *self {
            return Err("移动日志与原计划不一致，请保留现场。".into());
        }
        let decision = job.decision(&self.version)?;
        if decision == Some(Decision::Commit) {
            return Err(BAD.into());
        }
        let active = Job::active(&job.root)?;
        if active.as_ref().is_some_and(|a| a.token != job.token) {
            return Err(BAD.into());
        }
        for (name, entry) in &self.files {
            let at = entry.locate(job, name)?;
            if at.position != Position::Original
                && (active.is_none() || decision == Some(Decision::Rollback))
            {
                return Err("移动现场与作业标记不一致，不能确定提交状态。".into());
            }
        }
        Ok(())
    }

    pub fn apply(&self, job: &Job) -> Result<()> {
        job.begin()?;
        for (name, entry) in &self.files {
            let paths = entry.locate(job, name)?;
            if paths.position != Position::Original {
                return Err(BAD.into());
            }
            if entry.old.is_some() {
                relocate(&paths.target, &paths.old)?;
                interrupt("old-moved", name);
            }
            relocate(&paths.stage, &paths.target)?;
            interrupt("new-installed", name);
        }
        Ok(())
    }

    pub fn restore(&self, job: &Job) -> Result<()> {
        self.check_recovery(job)?;
        if job.decision(&self.version)? == Some(Decision::Rollback) {
            job.finish()?;
            return Ok(());
        }
        // The journal can exist before its locator, including after a
        // recovery crash. Never undo files on behalf of a different job.
        job.begin()?;
        for (name, entry) in self.files.iter().rev() {
            let paths = entry.locate(job, name)?;
            if paths.position == Position::Original {
                continue;
            }
            if paths.position == Position::Installed {
                relocate(&paths.target, &paths.stage)?;
                interrupt("undo", name);
            }
            if entry.old.is_some() {
                relocate(&paths.old, &paths.target)?;
            }
        }
        for (name, entry) in &self.files {
            if entry.locate(job, name)?.position != Position::Original {
                return Err(BAD.into());
            }
        }
        job.decide(&self.version, Decision::Rollback)?;
        job.finish()?;
        Ok(())
    }

    pub fn installed(&self, job: &Job) -> Result<()> {
        for (name, entry) in &self.files {
            if entry.locate(job, name)?.position != Position::Installed {
                return Err(BAD.into());
            }
        }
        Ok(())
    }
}

fn interrupt(_point: &str, _name: &str) {
    #[cfg(all(feature = "architecture-e2e", debug_assertions, windows))]
    if _name == super::EXE
        && std::env::var("RMT_TEST_UPDATER_EXIT").as_deref() == Ok(_point)
        && std::env::var_os("RMT_ARCHITECTURE_DESKTOP").is_some()
        && std::env::current_exe().is_ok_and(|p| p.starts_with(std::env::temp_dir()))
    {
        std::process::exit(78);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(Job, Inventory);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("rmt-move-{}", storage::unique()));
            fs::create_dir(&root).unwrap();
            let root = dunce::canonicalize(root).unwrap();
            let id = "a".repeat(32);
            let dir = root.join(format!(".rmt-update-{id}"));
            let stage = dir.join("stage");
            fs::create_dir_all(&stage).unwrap();
            let mut inventory = Inventory::new();
            for name in CORE.into_iter().chain(["README.md"]) {
                if name != "README.md" {
                    fs::write(root.join(name), format!("old {name}")).unwrap();
                }
                fs::write(stage.join(name), format!("new {name}")).unwrap();
                inventory.insert(name.into(), fingerprint(&stage, name).unwrap().unwrap());
            }
            fs::write(root.join("keep"), "untouched").unwrap();
            Self(Job::at(&root, &id).unwrap(), inventory)
        }
        fn prepare(&self) -> Moves {
            Moves::prepare(&self.0, "2.0.0".into(), self.1.clone()).unwrap()
        }
        fn load(&self) -> Moves {
            Moves::read(&self.0, "2.0.0", &self.1).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            assert_eq!(fs::read(self.0.root.join("keep")).unwrap(), b"untouched");
            fs::remove_dir_all(&self.0.root).unwrap();
        }
    }

    #[test]
    fn journal_covers_all_rename_gaps_and_idempotent_undo() {
        for cut in 0..=CORE.len() * 2 + 1 {
            let f = Fixture::new();
            let job = &f.0;
            let mut n = 0;
            let plan = f.prepare();
            job.begin().unwrap();
            for (name, entry) in plan.files {
                if cut == n {
                    break;
                }
                let p = entry.locate(job, &name).unwrap();
                if entry.old.is_some() {
                    relocate(&p.target, &p.old).unwrap();
                    n += 1;
                    if cut == n {
                        break;
                    }
                }
                relocate(&p.stage, &p.target).unwrap();
                n += 1;
            }
            for _ in 0..2 {
                f.load().restore(job).unwrap();
                assert!(Job::active(&job.root).unwrap().is_none());
                assert_eq!(job.decision("2.0.0").unwrap(), Some(Decision::Rollback));
                for name in CORE {
                    assert_eq!(
                        fs::read_to_string(job.root.join(name)).unwrap(),
                        format!("old {name}")
                    );
                }
                assert!(!job.root.join("README.md").exists());
            }
        }
    }

    #[test]
    fn committed_decisions_cannot_be_reversed_or_inferred_from_ready() {
        let f = Fixture::new();
        let job = &f.0;
        f.prepare().apply(job).unwrap();
        fs::write(job.dir.join("ready"), "1234:2.0.0").unwrap();
        assert_eq!(job.decision("2.0.0").unwrap(), None);
        fs::write(job.root.join(".rmt-update-result"), job.success("2.0.0")).unwrap();
        assert_eq!(job.decision("2.0.0").unwrap(), None);
        job.decide("2.0.0", Decision::Commit).unwrap();
        fs::write(job.root.join(".rmt-update-result"), "另一次升级").unwrap();
        assert_eq!(job.decision("2.0.0").unwrap(), Some(Decision::Commit));
        assert!(job.decision("1.0.0").is_err());
        assert!(job.decide("2.0.0", Decision::Rollback).is_err());
        assert!(f.load().restore(job).is_err());
        f.load().installed(job).unwrap();
    }

    #[test]
    fn missing_commit_decision_is_not_proof_of_an_unpublished_profile() {
        let f = Fixture::new();
        let job = &f.0;
        let plan = f.prepare();
        plan.apply(job).unwrap();
        job.decide(&plan.version, Decision::Commit).unwrap();
        fs::remove_file(job.dir.join("decision.json")).unwrap();
        assert!(plan.restore(job).is_err());
        plan.installed(job).unwrap();
        assert!(job.dir.join("commit-started").exists());
        assert!(Job::active(&job.root).unwrap().is_some());
    }

    #[test]
    fn changed_log_or_lost_job_pointer_stops_automatic_recovery_before_any_move() {
        let f = Fixture::new();
        let job = &f.0;
        let plan = f.prepare();
        plan.apply(job).unwrap();
        let mut changed = f.load();
        changed.files.remove("README.md");
        fs::write(Moves::file(job), serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(plan.restore(job).is_err());
        plan.installed(job).unwrap();
        fs::write(Moves::file(job), serde_json::to_vec(&plan).unwrap()).unwrap();
        job.finish().unwrap();
        assert!(plan.restore(job).is_err());
        plan.installed(job).unwrap();
        assert!(job.decision(&plan.version).unwrap().is_none());
    }

    #[test]
    fn incomplete_original_core_cannot_be_reported_as_runnable() {
        let f = Fixture::new();
        let job = &f.0;
        let files = CORE.into_iter()
            .filter(|name| *name != "rmt-version.json")
            .map(|name| serde_json::json!({
                "path":name,"owner":"host","sha256":fingerprint(&job.root,name).unwrap().unwrap()
            }))
            .collect::<Vec<_>>();
        let marker = serde_json::json!({"version":"1.0.0","arch":rmt_workbench::platform::Platform::current().arch,
            "test":super::super::dist::TEST,"distribution":{"schema":1,"shell":null,"files":files}});
        fs::write(job.root.join("rmt-version.json"), marker.to_string()).unwrap();
        let plan = f.prepare();
        assert_eq!(plan.previous(job).unwrap(), "1.0.0");
        plan.apply(job).unwrap();
        assert_eq!(plan.previous(job).unwrap(), "1.0.0");
        fs::remove_file(job.dir.join("backup/vcruntime140.dll")).unwrap();
        assert!(plan.previous(job).is_err());
        assert!(plan.restore(job).is_err());
        assert!(job.root.join("rmt-workbench.exe").exists());
        assert!(job.dir.join("backup/rmt-workbench.exe").exists());
    }

    #[test]
    fn missing_journal_cannot_be_reconstructed_from_status() {
        let f = Fixture::new();
        let job = &f.0;
        let plan = f.prepare();
        plan.apply(job).unwrap();
        fs::remove_file(Moves::file(job)).unwrap();
        fs::write(job.root.join(".rmt-update-result"), job.success("2.0.0")).unwrap();
        assert!(Moves::read(job, "2.0.0", &f.1).is_err());
        assert_eq!(job.decision("2.0.0").unwrap(), None);
        assert!(!Moves::file(job).exists());
        plan.installed(job).unwrap();
    }

    #[test]
    fn a_competing_upgrade_blocks_restoration_before_any_move() {
        let f = Fixture::new();
        let job = &f.0;
        let plan = f.prepare();
        plan.apply(job).unwrap();
        job.finish().unwrap();
        let other = "b".repeat(32);
        fs::create_dir(job.root.join(format!(".rmt-update-{other}"))).unwrap();
        let next = Job::at(&job.root, &other).unwrap();
        next.begin().unwrap();
        assert!(plan.restore(job).is_err());
        plan.installed(job).unwrap();
        assert_eq!(Job::active(&job.root).unwrap().unwrap().token, other);
        assert_eq!(job.decision("2.0.0").unwrap(), None);
        next.finish().unwrap();
        // Completing a competing job does not authorize a stale rollback.
        assert!(plan.restore(job).is_err());
        plan.installed(job).unwrap();
        assert!(Job::active(&job.root).unwrap().is_none());
    }

    #[test]
    fn conflicting_changes_and_incomplete_logs_stop_without_touching_other_files() {
        let f = Fixture::new();
        let job = &f.0;
        f.prepare().apply(job).unwrap();
        let changed = job.root.join("README.md");
        fs::write(&changed, "changed").unwrap();
        assert!(f.load().restore(job).is_err());
        assert_eq!(fs::read(&changed).unwrap(), b"changed");
        assert_eq!(
            fs::read(job.root.join(CORE[0])).unwrap(),
            format!("new {}", CORE[0]).as_bytes()
        );
        let mut plan = f.load();
        plan.files.remove("README.md");
        fs::write(Moves::file(job), serde_json::to_vec(&plan).unwrap()).unwrap();
        assert!(Moves::read(job, "2.0.0", &f.1).is_err());
        assert!(Job::from_directory(&job.root).is_err());
        assert!(Job::at(&job.root, "../bad").is_err());
    }
}
