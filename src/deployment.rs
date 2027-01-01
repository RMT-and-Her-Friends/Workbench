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
    pub const TOKEN_LEN: usize = 32;

    /// 只检查作业标识格式。目录、租约与升级决定仍须分别核实。
    pub fn valid_token(token: &str) -> bool {
        token.len() == Self::TOKEN_LEN
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    }

    pub fn at(root: &Path, token: &str) -> Result<Self, String> {
        if !Self::valid_token(token) {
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
        let raw = storage::read(&path, Self::TOKEN_LEN).map_err(|_| BAD)?;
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

    // A missing or stale decision must not reopen rollback after publication.
    fn ensure_uncommitted(&self) -> Result<(), String> {
        for marker in ["commit-started", "retirement.json"] {
            match fs::symlink_metadata(self.dir.join(marker)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                _ => {
                    return Err(
                        "提交记录不一致，新版可能已接管资料。请保留作业和资料，不要回退。".into(),
                    );
                }
            }
        }
        if storage::read(&self.root.join(".rmt-installed-job"), Self::TOKEN_LEN)
            .is_ok_and(|v| v == self.token.as_bytes())
        {
            return Err(BAD.into());
        }
        Ok(())
    }

    // 只有本次作业和目标版本对应的决定有效，界面提示和就绪记录不能替代它。
    pub fn decision(&self, version: &str) -> Result<Option<Decision>, String> {
        let path = self.dir.join("decision.json");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.ensure_uncommitted()?;
                return Ok(None);
            }
            Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => {}
            _ => return Err(BAD.into()),
        }
        let raw = storage::read(&path, 2048).map_err(|_| BAD)?;
        let (id, target, decision): (String, String, Decision) =
            serde_json::from_slice(&raw).map_err(|_| BAD)?;
        if id != self.token || target != version {
            return Err(BAD.into());
        }
        if decision == Decision::Rollback {
            self.ensure_uncommitted()?;
        }
        Ok(Some(decision))
    }

    pub fn decide(&self, version: &str, decision: Decision) -> Result<(), String> {
        match self.decision(version)? {
            Some(previous) if previous == decision => Ok(()),
            Some(_) => Err(BAD.into()),
            None => {
                // Once the updater starts publishing Commit, losing its
                // decision must never reopen the pre-commit rollback path.
                if decision == Decision::Commit {
                    self.publish(&self.dir.join("commit-started"), self.token.as_bytes())?;
                }
                self.publish(
                    &self.dir.join("decision.json"),
                    &serde_json::to_vec(&(&self.token, version, decision)).map_err(|_| BAD)?,
                )
            }
        }
    }
}
