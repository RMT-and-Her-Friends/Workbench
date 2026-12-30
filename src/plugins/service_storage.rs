//! The installed service receives only a private directory. Source paths
//! come exclusively from a frozen release inventory and are never exposed
//! through the service protocol. Conversions belong to the owning service.
mod copy;
#[cfg(test)]
mod tests;

use super::{
    check_path, ensure_dir, hash,
    install::{
        data::{Lineage, Owner},
        package_digest,
    },
};
use copy::{Snapshot, capture, metadata};
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};

const IO: &str = "服务资料无法读写，请检查磁盘空间、占用和权限。";
const INVALID: &str = "服务资料路径或迁移回执无法核对，已保留原件。";
const CHANGED: &str = "迁移期间资料发生变化，未启用副本。请关闭旧版后重试。";
const BUSY: &str = "服务资料正在迁移，请等待原操作完成。";

fn history() -> &'static BTreeMap<String, Vec<String>> {
    static HISTORY: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../migrations/service-storage.json"))
            .expect("frozen service storage inventory")
    });
    &HISTORY
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Grant {
    owner: Owner,
    home: PathBuf,
    name: String,
    entries: Vec<String>,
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Publication {
    schema: u32,
    owner: String,
    name: String,
    id: String,
    source: Snapshot,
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
            directory: std::env::temp_dir().join("service-copy"),
            exchange: None,
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Checkpoint {
    Reserved,
    Copied,
    Published,
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let mut bytes = Vec::new();
    copy::file(path)?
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
        let entries = match owner.lineage {
            Lineage::Distribution => history().get(name).cloned().unwrap_or_default(),
            Lineage::Copy(_) => vec![],
        };
        Self {
            owner: owner.clone(),
            name: name.into(),
            home: home.to_path_buf(),
            entries,
            exchange,
        }
    }

    fn key(&self) -> &str {
        self.owner.location().file_name().unwrap().to_str().unwrap()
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
        let dir = bucket.join(self.key());
        ensure_dir(&dir)?;
        Ok(Some(dir))
    }

    fn resume(&self, entries: &[String]) -> Result<Option<String>, String> {
        let state = self.state();
        let live = self.live();
        let exists = metadata(&live)?.is_some();
        if metadata(&state)?.is_none() {
            if exists {
                return Err(INVALID.into());
            }
            return Ok(None);
        }
        let mut journal: Journal = read(&state)?;
        let p = &journal.publication;
        if p.schema != 1
            || p.name != self.name
            || p.owner != self.key()
            || !hash(&p.id)
            || !hash(&p.source.digest)
        {
            return Err(INVALID.into());
        }
        if !exists {
            if journal.committed {
                return Err(INVALID.into());
            }
            copy::discard(&self.stage(&p.id))?;
            return Ok(None);
        }
        let marker = live.join("receipt.json");
        if !metadata(&live.join("data"))?.is_some_and(|m| m.is_dir())
            || !metadata(&marker)?.is_some_and(|m| m.is_file())
            || read::<Publication>(&marker)? != *p
        {
            return Err(INVALID.into());
        }
        if !journal.committed {
            // The stage rename was the commit. No service has received this
            // directory yet. Check that the complete copy is present.
            copy::verify_copy(&live.join("data"), entries, &p.source)?;
            journal.committed = true;
            write(&state, &journal)?;
        }
        Ok(Some(p.id.clone()))
    }

    fn first(
        &self,
        entries: &[String],
        available: impl FnOnce(&Path) -> Result<u64, String>,
        check: impl Fn(Checkpoint) -> Result<(), String>,
    ) -> Result<String, String> {
        let source = capture(&self.home, entries, None)?;
        let space = source
            .bytes
            .saturating_add(source.entries.saturating_mul(4096))
            .saturating_add(65536);
        if available(self.owner.location())? < space {
            return Err(format!(
                "迁移服务资料至少需要 {space} 字节可用空间，原件未变。"
            ));
        }
        let id = package_digest(storage::unique().as_bytes());
        let mut journal = Journal {
            committed: false,
            publication: Publication {
                schema: 1,
                name: self.name.clone(),
                owner: self.key().into(),
                id: id.clone(),
                source,
            },
        };
        write(&self.state(), &journal)?;
        check(Checkpoint::Reserved)?;
        let stage = self.stage(&id);
        fs::create_dir(&stage).map_err(|_| IO)?;
        check_path(&stage)?;
        let data = stage.join("data");
        fs::create_dir(&data).map_err(|_| IO)?;
        check_path(&data)?;
        let copied = capture(&self.home, entries, Some(&data))?;
        check(Checkpoint::Copied)?;
        copy::verify_copy(&data, entries, &journal.publication.source)?;
        if copied != journal.publication.source || capture(&self.home, entries, None)? != copied {
            return Err(CHANGED.into());
        }
        write(&stage.join("receipt.json"), &journal.publication)?;
        if metadata(&self.live())?.is_some() {
            return Err(CHANGED.into());
        }
        fs::rename(&stage, self.live()).map_err(|_| IO)?;
        check(Checkpoint::Published)?;
        journal.committed = true;
        write(&self.state(), &journal)?;
        Ok(id)
    }

    fn provision(
        &self,
        available: impl FnOnce(&Path) -> Result<u64, String>,
        check: impl Fn(Checkpoint) -> Result<(), String>,
    ) -> Result<Storage, String> {
        let cleared = self.owner.prepare()?.is_some();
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
        // A rollback profile can contain originals. An empty post-clear
        // generation must never bootstrap itself from those files.
        let entries: &[String] = if cleared { &[] } else { &self.entries };
        let id = match self.resume(entries)? {
            Some(id) => id,
            None => self.first(entries, available, check)?,
        };
        Ok(Storage {
            version: 1,
            id,
            directory: self.live().join("data"),
            exchange: self.exchange()?,
        })
    }

    pub(crate) fn open(&self) -> Result<Storage, String> {
        self.provision(copy::available, |_| Ok(()))
    }
}
