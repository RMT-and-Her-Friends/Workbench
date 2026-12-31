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

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    old: Option<String>,
    new: String,
    // 历史日志没有暂存文件身份，仍可回退，但不能据此转移退出发行的文件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<Identity>,
}

#[derive(Debug, Serialize, Deserialize)]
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
            if entry.source.is_none()
                || fingerprint(&stage, name)?.is_some()
                || fingerprint(&backup, name)? != entry.old
            {
                return Err(BAD.into());
            }
        }
        Ok(())
    }

    pub(super) fn check_origin(&self, base: &Path, name: &str) -> Result<()> {
        let entry = self.files.get(name).ok_or(BAD)?;
        let (digest, identity) = inspect_file(base, name)?.ok_or(BAD)?;
        if entry.source != Some(identity) || entry.new != digest {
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
            let source = Some(rmt_local_path::identity(&fs::File::open(
                stage.join(&name),
            )?)?);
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
        job.begin()?;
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

    // 0.9.7 has no log. The old, matching archive is evidence only. Never
    // extract or execute its bytes. Unaccounted local changes stop recovery.
    pub fn legacy(
        job: &Job,
        version: &str,
        signed: &Inventory,
        previous: &Inventory,
    ) -> Result<Self> {
        if job.committed(version)? {
            return Err("旧更新器已经提交，请启动新版完成迁移。".into());
        }
        let mut files = BTreeMap::new();
        for (name, new) in signed {
            // A package with an independent receipt was skipped by 0.9.7.
            if let Some(id) = name
                .strip_prefix("plugins/")
                .and_then(|n| n.split_once('/'))
                .map(|(id, _)| id)
                && job
                    .root
                    .join(".rmt-bundled-install")
                    .join(format!("{id}.json"))
                    .try_exists()?
                && !job.dir.join("backup").join(name).try_exists()?
                && fingerprint(&job.dir.join("stage"), name)?.as_ref() == Some(new)
            {
                continue;
            }
            let entry = Entry {
                old: previous.get(name).cloned(),
                new: new.clone(),
                source: None,
            };
            if CORE.contains(&name.as_str()) && entry.old.is_none() {
                return Err(BAD.into());
            }
            entry.locate(job, name)?;
            files.insert(name.clone(), entry);
        }
        let plan = Self {
            schema: 1,
            token: job.token.clone(),
            version: version.into(),
            files,
        };
        plan.persist(job)?;
        job.begin()?;
        Ok(plan)
    }

    pub fn apply(&self, job: &Job) -> Result<()> {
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
        let decision = job.decision(&self.version)?;
        if decision == Some(Decision::Commit) {
            return Err(BAD.into());
        }
        // Catch conflicts before making any more changes. Inspect again at
        // each move, including after a previous interrupted reverse pass.
        for (name, entry) in &self.files {
            let at = entry.locate(job, name)?;
            if decision == Some(Decision::Rollback) && at.position != Position::Original {
                return Err(BAD.into());
            }
        }
        if decision == Some(Decision::Rollback) {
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
            for (name, entry) in f.prepare().files {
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
        assert!(!job.legacy_committed("2.0.0"));
        fs::write(job.root.join(".rmt-update-result"), job.success("2.0.0")).unwrap();
        assert!(job.legacy_committed("2.0.0"));
        assert!(!job.legacy_committed("1.0.0"));
        job.decide("2.0.0", Decision::Commit).unwrap();
        assert!(job.decide("2.0.0", Decision::Rollback).is_err());
        assert!(f.load().restore(job).is_err());
        f.load().installed(job).unwrap();
    }

    #[test]
    fn an_old_updaters_commit_survives_later_status_changes() {
        let f = Fixture::new();
        let job = &f.0;
        fs::write(job.root.join(".rmt-update-result"), job.success("2.0.0")).unwrap();
        assert!(!job.committed("1.0.0").unwrap());
        assert!(job.committed("2.0.0").unwrap());
        fs::write(job.root.join(".rmt-update-result"), "another upgrade").unwrap();
        assert!(job.committed("2.0.0").unwrap());
        assert!(Moves::legacy(job, "2.0.0", &f.1, &Inventory::new()).is_err());
        assert!(job.decide("2.0.0", Decision::Rollback).is_err());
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
        plan.restore(job).unwrap();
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
