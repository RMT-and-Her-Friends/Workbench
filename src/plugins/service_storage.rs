//! 服务只接收当前安装来源的私有目录。首次发布空目录，后续按归属和回执接续原实例。
#[cfg(test)]
mod tests;

use super::{
    ensure_dir, hash,
    install::{data::Owner, package_digest},
    private_files::{file, metadata},
};
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const IO: &str = "服务资料无法读写，请检查磁盘空间、占用和权限。";
const INVALID: &str = "服务资料目录、归属或存储回执无法核对，已保留原件。";
const BUSY: &str = "服务资料正在初始化，请等待原操作完成。";

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Grant {
    owner: Owner,
    home: PathBuf,
    name: String,
    exchange: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub(crate) struct Storage {
    version: u32,
    id: String,
    directory: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    exchange: Option<PathBuf>,
}

// 保持存储回执 v1 的字段和含义，已发布实例的初始摘要不随业务写入变化。
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct InitialContents {
    digest: String,
    entries: u64,
    bytes: u64,
}

impl InitialContents {
    fn empty() -> Self {
        Self {
            digest: package_digest(&[]),
            entries: 0,
            bytes: 0,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Publication {
    schema: u32,
    owner: String,
    name: String,
    id: String,
    source: InitialContents,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    committed: bool,
    publication: Publication,
}

impl Storage {
    pub(crate) fn has_exchange(&self) -> bool {
        self.exchange.is_some()
    }
    #[cfg(test)]
    pub(crate) fn sample() -> Self {
        Self {
            version: 1,
            id: "a".repeat(64),
            directory: std::env::temp_dir().join("service-data"),
            exchange: None,
        }
    }
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let mut bytes = Vec::new();
    file(path)?
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| IO)?;
    if bytes.len() > 4096 {
        return Err(INVALID.into());
    }
    serde_json::from_slice(&bytes).map_err(|_| INVALID.into())
}
fn write(path: &Path, value: &impl Serialize) -> Result<(), String> {
    storage::write(path, &serde_json::to_vec(value).map_err(|_| INVALID)?).map_err(|_| IO.into())
}

impl Grant {
    pub(super) fn new(name: &str, home: &Path, owner: &Owner, exchange: bool) -> Self {
        Self {
            owner: owner.clone(),
            name: name.into(),
            home: home.to_path_buf(),
            exchange,
        }
    }

    fn live(&self) -> PathBuf {
        self.owner.location().join("service")
    }
    fn state(&self) -> PathBuf {
        self.owner.location().join("service-storage.json")
    }
    fn stage(&self, id: &str) -> PathBuf {
        self.owner
            .location()
            .join(format!(".staging-{}", &id[..24]))
    }

    fn exchange(&self) -> Result<Option<PathBuf>, String> {
        if !self.exchange {
            return Ok(None);
        }
        // User-facing files must be usable by other local tools. Do not
        // expose the profile or reuse an unverified name-only directory.
        let files = if self.home.file_name().is_some_and(|name| name == ".rmt") {
            self.home.with_file_name("若梦兔文件")
        } else {
            self.home.join("plugin-files")
        };
        ensure_dir(&files)?;
        let bucket = files.join(format!("v1-{}", self.name));
        ensure_dir(&bucket)?;
        let dir = bucket.join(self.owner.key());
        ensure_dir(&dir)?;
        Ok(Some(dir))
    }

    fn journal(&self) -> Result<Journal, String> {
        let state = self.state();
        if let Some(meta) = metadata(&state)? {
            if !meta.is_file() {
                return Err(INVALID.into());
            }
            let journal: Journal = read(&state)?;
            let p = &journal.publication;
            if p.schema != 1
                || p.name != self.name
                || p.owner != self.owner.key()
                || !hash(&p.id)
                || !hash(&p.source.digest)
                || (!journal.committed && p.source != InitialContents::empty())
            {
                return Err(INVALID.into());
            }
            return Ok(journal);
        }
        // 缺少回执的现有目录不能被认作新实例。
        if metadata(&self.live())?.is_some() {
            return Err(INVALID.into());
        }
        let journal = Journal {
            committed: false,
            publication: Publication {
                schema: 1,
                name: self.name.clone(),
                owner: self.owner.key().into(),
                id: package_digest(storage::unique().as_bytes()),
                source: InitialContents::empty(),
            },
        };
        write(&state, &journal)?;
        Ok(journal)
    }

    fn verify(root: &Path, journal: &Journal) -> Result<(), String> {
        let data = root.join("data");
        let marker = root.join("receipt.json");
        if !metadata(root)?.is_some_and(|m| m.is_dir())
            || !metadata(&data)?.is_some_and(|m| m.is_dir())
            || !metadata(&marker)?.is_some_and(|m| m.is_file())
            || read::<Publication>(&marker)? != journal.publication
            || (!journal.committed && fs::read_dir(data).map_err(|_| IO)?.next().is_some())
        {
            return Err(INVALID.into());
        }
        Ok(())
    }

    fn publish(&self, journal: &Journal) -> Result<(), String> {
        // 中断后只继续原回执指定的空目录。保留无法核对的内容，不递归清理。
        let stage = self.stage(&journal.publication.id);
        ensure_dir(&stage)?;
        ensure_dir(&stage.join("data"))?;
        let marker = stage.join("receipt.json");
        if metadata(&marker)?.is_none() {
            write(&marker, &journal.publication)?;
        }
        Self::verify(&stage, journal)?;
        if metadata(&self.live())?.is_some() {
            return Err(INVALID.into());
        }
        fs::rename(stage, self.live()).map_err(|_| IO.into())
    }

    pub(crate) fn open(&self) -> Result<Storage, String> {
        self.owner.prepare()?;
        let path = self.owner.location().join("service-storage.lock");
        if metadata(&path)?.is_some_and(|m| !m.is_file()) {
            return Err(INVALID.into());
        }
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|_| IO)?;
        rmt_local_path::identity(&lock)?;
        lock.try_lock().map_err(|_| BUSY)?;
        let mut journal = self.journal()?;
        let live = self.live();
        if !journal.committed && metadata(&live)?.is_none() {
            self.publish(&journal)?;
        }
        // 重命名已成功而最后写回失败时，核对同一份目录后完成提交。
        Self::verify(&live, &journal)?;
        if !journal.committed {
            journal.committed = true;
            write(&self.state(), &journal)?;
        }
        Ok(Storage {
            version: 1,
            id: journal.publication.id,
            directory: live.join("data"),
            exchange: self.exchange()?,
        })
    }
}
