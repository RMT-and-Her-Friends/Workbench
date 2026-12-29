//! The updater owns the application decision. Only the host holding the
//! profile session may consume that decision and publish managed packages.
//! The only locator persisted outside the job is a single validated token.
use crate::storage;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const ACTIVE: &str = ".rmt-upgrade";
pub const PLAN: &str = "moves.json";
pub const BAD: &str = "升级记录不完整，请保留备份并使用独立恢复程序检查。";

#[derive(Debug, Clone)]
pub struct Job {
    pub root: PathBuf,
    pub dir: PathBuf,
    pub token: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone, Copy)]
pub enum Decision {
    Commit,
    Rollback,
}

impl Job {
    pub fn at(root: &Path, token: &str) -> Result<Self, String> {
        if token.len() != 32
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(BAD.into());
        }
        let dir = root.join(format!(".rmt-update-{token}"));
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir() && rmt_local_path::ordinary(&m))
            || dunce::canonicalize(&dir).as_ref().ok() != Some(&dir)
        {
            return Err(BAD.into());
        }
        Ok(Self {
            root: root.to_owned(),
            dir,
            token: token.to_owned(),
        })
    }

    pub fn from_directory(dir: &Path) -> Result<Self, String> {
        let token = dir
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix(".rmt-update-"))
            .ok_or(BAD)?;
        Self::at(dir.parent().ok_or(BAD)?, token)
    }

    pub fn active(root: &Path) -> Result<Option<Self>, String> {
        let path = root.join(ACTIVE);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => (),
            _ => return Err(BAD.into()),
        }
        let raw = storage::read(&path, 32).map_err(|_| BAD)?;
        Self::at(root, std::str::from_utf8(&raw).map_err(|_| BAD)?).map(Some)
    }

    pub fn begin(&self) -> Result<(), String> {
        if let Some(previous) = Self::active(&self.root)? {
            if previous.token == self.token {
                return Ok(());
            }
            return Err(previous.recovery_hint());
        }
        self.publish(&self.root.join(ACTIVE), self.token.as_bytes())
    }

    // Neither locator nor decision may be partially visible, or replace a
    // competing job. A crash while preparing leaves only an unreferenced file
    // in this job. Both paths are on the same filesystem.
    fn publish(&self, path: &Path, value: &[u8]) -> Result<(), String> {
        let temp = self.dir.join(format!("pending-{}", storage::unique()));
        storage::write(&temp, value).map_err(|_| BAD)?;
        #[cfg(windows)]
        let result = {
            use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
            // SAFETY: both paths are owned, null-terminated Windows strings.
            // MoveFileW does not replace an existing destination.
            unsafe {
                MoveFileW(
                    &HSTRING::from(temp.as_os_str()),
                    &HSTRING::from(path.as_os_str()),
                )
            }
            .map_err(|_| BAD.to_owned())
        };
        #[cfg(not(windows))]
        let result = fs::hard_link(&temp, path).map_err(|_| BAD.to_owned());
        let _ = fs::remove_file(temp);
        result
    }

    pub fn finish(&self) -> Result<(), String> {
        if let Some(active) = Self::active(&self.root)? {
            if active.token != self.token {
                return Err(BAD.into());
            }
            fs::remove_file(self.root.join(ACTIVE)).map_err(|_| BAD)?;
        }
        Ok(())
    }

    pub fn recovery_hint(&self) -> String {
        format!(
            "升级尚未完成。请关闭工作台，在 {} 目录用完整新版解压包中的 rmt-updater.exe --recover 恢复。",
            self.dir.display()
        )
    }

    pub fn lease(&self) -> Result<fs::File, String> {
        let path = self.dir.join("lease");
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && rmt_local_path::ordinary(&m)) {
            return Err(BAD.into());
        }
        let file = fs::File::options()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|_| BAD)?;
        rmt_local_path::identity(&file)?;
        Ok(file)
    }

    pub fn success(&self, version: &str) -> String {
        format!(
            "已更新到 {version}，上一版保存在 {}。",
            self.dir.join("backup").display()
        )
    }

    pub fn legacy_committed(&self, version: &str) -> bool {
        // 0.9.7 writes this exact message, including the unique backup path,
        // only after the post-ready liveness check. The caller owns the lease.
        storage::read(&self.root.join(".rmt-update-result"), 32768)
            .is_ok_and(|bytes| bytes == self.success(version).as_bytes())
    }

    // Called while holding this job's lease. Once an old updater has
    // committed, preserve the result before changing anything in the profile.
    // A later job can overwrite the human-readable status in the program root.
    pub fn committed(&self, version: &str) -> Result<bool, String> {
        if let Some(decision) = self.decision(version)? {
            return Ok(decision == Decision::Commit);
        }
        if self.dir.join(PLAN).try_exists().map_err(|_| BAD)? || !self.legacy_committed(version) {
            return Ok(false);
        }
        self.decide(version, Decision::Commit)?;
        Ok(true)
    }

    pub fn decision(&self, version: &str) -> Result<Option<Decision>, String> {
        let path = self.dir.join("decision.json");
        if !path.try_exists().map_err(|_| BAD)? {
            return Ok(None);
        }
        let raw = storage::read(&path, 2048).map_err(|_| BAD)?;
        let (id, target, decision): (String, String, Decision) =
            serde_json::from_slice(&raw).map_err(|_| BAD)?;
        if id != self.token || target != version {
            return Err(BAD.into());
        }
        Ok(Some(decision))
    }

    pub fn decide(&self, version: &str, decision: Decision) -> Result<(), String> {
        match self.decision(version)? {
            Some(previous) if previous == decision => Ok(()),
            Some(_) => Err(BAD.into()),
            None => self.publish(
                &self.dir.join("decision.json"),
                &serde_json::to_vec(&(&self.token, version, decision)).map_err(|_| BAD)?,
            ),
        }
    }
}
