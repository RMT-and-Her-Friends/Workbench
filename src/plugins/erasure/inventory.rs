//! A plan contains opaque fingerprints only. Paths are discovered again from
//! the actual retired directory. A record can never supply a deletion path.
use super::{CHANGED, INVALID, IO, Path, PathBuf, file, fs, hex, metadata};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read};

pub(super) type Keys = BTreeSet<String>;
pub(super) const MAX: usize = 200_000;

struct Entry {
    path: PathBuf,
    directory: bool,
    key: String,
}
#[derive(Default)]
pub(super) struct Inventory {
    pub bytes: u64,
    pub files: usize,
    entries: Vec<Entry>,
}

fn managed(path: &Path, directory: bool) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    match name {
        "tools" | "service" => directory,
        "workspace.json" | "service-storage.lock" | "service-storage.json" => !directory,
        _ => {
            directory
                && name
                    .strip_prefix(".staging-")
                    .is_some_and(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        }
    }
}

fn fingerprint(
    root: &Path,
    path: &Path,
    directory: bool,
    buf: &mut [u8],
) -> Result<(String, u64), String> {
    let name = path
        .strip_prefix(root)
        .map_err(|_| INVALID)?
        .to_str()
        .ok_or(INVALID)?;
    let mut hash = Sha256::new();
    hash.update((name.len() as u64).to_le_bytes());
    hash.update(name.as_bytes());
    hash.update([u8::from(directory)]);
    let mut size = 0u64;
    if !directory {
        let mut src = file(path)?;
        let identity = rmt_local_path::identity(&src)?;
        hash.update(serde_json::to_vec(&identity).map_err(|_| INVALID)?);
        let len = src.metadata().map_err(|_| IO)?.len();
        hash.update(len.to_le_bytes());
        loop {
            let n = src.read(buf).map_err(|_| IO)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            size = size
                .checked_add(n as u64)
                .filter(|n| *n <= len)
                .ok_or(CHANGED)?;
        }
        if size != len {
            return Err(CHANGED.into());
        }
    }
    Ok((hex(&hash.finalize()), size))
}

impl Inventory {
    pub fn scan(root: &Path) -> Result<Self, String> {
        let mut inventory = Self::default();
        let mut buffer = vec![0; 65536];
        let mut stack = vec![(root.to_owned(), 0usize)];
        while let Some((path, depth)) = stack.pop() {
            if depth > 48 || inventory.entries.len() >= MAX {
                return Err(INVALID.into());
            }
            let info = metadata(&path)?.ok_or(CHANGED)?;
            let directory = info.is_dir();
            if depth == 0 && !directory || depth == 1 && !managed(&path, directory) {
                return Err(INVALID.into());
            }
            if directory {
                for item in fs::read_dir(&path).map_err(|_| IO)? {
                    if stack.len() + inventory.entries.len() + 1 >= MAX {
                        return Err(INVALID.into());
                    }
                    stack.push((item.map_err(|_| IO)?.path(), depth + 1));
                }
            } else {
                inventory.files += 1
            }
            let (key, len) = fingerprint(root, &path, directory, &mut buffer)?;
            inventory.bytes = inventory.bytes.checked_add(len).ok_or(INVALID)?;
            inventory.entries.push(Entry {
                path,
                directory,
                key,
            });
        }
        Ok(inventory)
    }
    pub fn keys(&self) -> Keys {
        self.entries.iter().map(|e| e.key.clone()).collect()
    }
    pub fn remove(
        self,
        root: &Path,
        allowed: &Keys,
        after: &impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        if !self.keys().is_subset(allowed) {
            return Err(CHANGED.into());
        }
        let mut buffer = vec![0; 65536];
        for item in self.entries.into_iter().rev() {
            let path = &item.path;
            if metadata(path)?.ok_or(CHANGED)?.is_dir() != item.directory
                || fingerprint(root, path, item.directory, &mut buffer)?.0 != item.key
            {
                return Err(CHANGED.into());
            }
            if item.directory {
                // A new entry prevents removal. Never use recursive removal.
                fs::remove_dir(path).map_err(|_| IO)?;
            } else {
                fs::remove_file(path).map_err(|_| IO)?;
            }
            after()?;
        }
        Ok(())
    }
}
