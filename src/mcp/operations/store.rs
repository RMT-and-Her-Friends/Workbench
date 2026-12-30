//! The index, not the presence of a data file, determines which snapshot
//! was published. One session owns the data home and Ledger serializes
//! transactions. The external call happens between two such transactions.
use super::{MISSING, UNAVAILABLE, fingerprint};
use rmt_tool_contract::policy::digest;
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) const MAX_SPENT: usize = 16 * 1024 * 1024;
const MAX_DETAILS: usize = 1024 * 1024;
const MAX_INDEX: usize = 64 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    details: String,
    archive: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    version: u8,
    shards: BTreeMap<String, Head>,
    checksum: String,
}

fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    match storage::read(path, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.code == "notFound" => Ok(None),
        _ => Err(UNAVAILABLE),
    }
}

impl Index {
    fn open(root: &Path, create: bool) -> Result<Self> {
        let folder = match fs::symlink_metadata(root) {
            Ok(meta) if meta.is_dir() && rmt_local_path::ordinary(&meta) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            _ => return Err(UNAVAILABLE),
        };
        let index = if let Some(bytes) = read(&root.with_extension("index"), MAX_INDEX)? {
            let data: Self = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
            if data.version != 1
                || data.shards.len() > 256
                || data.checksum != fingerprint(&(data.version, &data.shards))
                || (!folder && !data.shards.is_empty())
            {
                return Err(UNAVAILABLE);
            }
            data
        } else {
            // A directory without its index could contain history. Never
            // rebuild a clean index by scanning whatever survived.
            if folder {
                return Err(UNAVAILABLE);
            }
            if !create {
                return Err(MISSING);
            }
            fs::create_dir_all(root.parent().ok_or(UNAVAILABLE)?).map_err(|_| UNAVAILABLE)?;
            let mut empty = Self {
                version: 1,
                shards: BTreeMap::new(),
                checksum: String::new(),
            };
            empty.publish(root)?;
            empty
        };
        if !folder {
            if !create {
                return Err(MISSING);
            }
            fs::create_dir(root).map_err(|_| UNAVAILABLE)?;
        }
        Ok(index)
    }

    fn publish(&mut self, root: &Path) -> Result<()> {
        self.checksum = fingerprint(&(self.version, &self.shards));
        let bytes = serde_json::to_vec(self).map_err(|_| UNAVAILABLE)?;
        if bytes.len() > MAX_INDEX {
            return Err(UNAVAILABLE);
        }
        storage::write(&root.with_extension("index"), &bytes).map_err(|_| UNAVAILABLE)
    }
}

fn pending(path: &Path) -> PathBuf {
    path.with_added_extension("pending")
}

fn install(path: &Path) -> Result<()> {
    fs::rename(pending(path), path).map_err(|_| UNAVAILABLE)
}

// A crash before the index switch leaves an uncommitted pending file.
// A crash after it leaves the committed file under its pending name.
// A query never changes disk. A writer finishes the previous publication
// before reusing its staging name.
fn selected(
    path: &Path,
    expected: Option<&str>,
    limit: usize,
    writing: bool,
) -> Result<Option<Vec<u8>>> {
    let stable = read(path, limit)?;
    let Some(expected) = expected else {
        return if stable.is_none() {
            Ok(None)
        } else {
            Err(UNAVAILABLE)
        };
    };
    if stable.as_ref().is_some_and(|b| digest(b) == expected) {
        return Ok(stable);
    }
    let bytes = read(&pending(path), limit)?
        .filter(|b| digest(b) == expected)
        .ok_or(UNAVAILABLE)?;
    if writing {
        install(path)?;
    }
    Ok(Some(bytes))
}

pub(super) struct Shard<'a> {
    path: &'a Path,
    key: &'a str,
    index: Index,
    next_archive: Option<Vec<u8>>,
}

impl<'a> Shard<'a> {
    fn open(path: &'a Path, create: bool) -> Result<Self> {
        let key = path
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or(UNAVAILABLE)?;
        let index = Index::open(path.parent().ok_or(UNAVAILABLE)?, create)?;
        Ok(Self {
            path,
            key,
            index,
            next_archive: None,
        })
    }

    pub fn inspect(path: &'a Path) -> Result<Option<Vec<u8>>> {
        Self::open(path, false)?.details(false)
    }

    pub fn begin(path: &'a Path, create: bool) -> Result<(Self, Option<Vec<u8>>)> {
        let shard = Self::open(path, create)?;
        let bytes = shard.details(true)?;
        Ok((shard, bytes))
    }

    fn details(&self, writing: bool) -> Result<Option<Vec<u8>>> {
        let expected = self.index.shards.get(self.key).map(|h| h.details.as_str());
        selected(self.path, expected, MAX_DETAILS, writing)
    }

    pub fn archive(&self) -> Result<Vec<u8>> {
        let expected = self
            .index
            .shards
            .get(self.key)
            .and_then(|h| h.archive.as_deref());
        Ok(selected(
            &self.path.with_extension("spent"),
            expected,
            MAX_SPENT,
            true,
        )?
        .unwrap_or_default())
    }

    pub fn replace_archive(&mut self, bytes: Vec<u8>) {
        self.next_archive = Some(bytes);
    }

    // The only commit point is replacement of the small, bounded index.
    // No new external action is permitted until the intent is published.
    pub fn commit(mut self, details: &[u8]) -> Result<()> {
        if details.len() > MAX_DETAILS {
            return Err(UNAVAILABLE);
        }
        let spent = self.path.with_extension("spent");
        let mut archive = self
            .index
            .shards
            .get(self.key)
            .and_then(|h| h.archive.clone());
        if let Some(bytes) = &self.next_archive {
            if bytes.len() > MAX_SPENT {
                return Err(UNAVAILABLE);
            }
            storage::write(&pending(&spent), bytes).map_err(|_| UNAVAILABLE)?;
            archive = Some(digest(bytes));
        }
        storage::write(&pending(self.path), details).map_err(|_| UNAVAILABLE)?;
        self.index.shards.insert(
            self.key.into(),
            Head {
                details: digest(details),
                archive,
            },
        );
        self.index.publish(self.path.parent().ok_or(UNAVAILABLE)?)?;
        if self.next_archive.is_some() {
            install(&spent)?;
        }
        install(self.path)
    }
}
