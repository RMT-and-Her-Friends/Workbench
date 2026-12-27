//! Only a matching sidecar authorizes recovery to remove an abandoned slot.
//! The installer holds the area lock through extraction, publication and cleanup.
use super::*;
use archive::Layout;

fn transaction(id: &str) -> bool {
    let mut parts = id.split('-');
    (0..3).all(|_| {
        parts.next().is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    }) && parts.next().is_none()
}

impl Area {
    pub(super) fn stage(&self, name: &str, layout: &Layout) -> Result<PathBuf, String> {
        let id = storage::unique();
        let stage = self.state.join(format!("stage-{id}"));
        if exists(&stage.with_extension("owner"))? {
            return Err(CONFLICT.into());
        }
        fs::create_dir(&stage).map_err(|_| IO)?;
        let owner = serde_json::to_vec(&(&id, name, layout)).unwrap();
        if storage::write(&stage.with_extension("owner"), &owner).is_err() {
            let _ = fs::remove_dir(&stage);
            return Err(IO.into());
        }
        Ok(stage)
    }

    // Record the last proof of ownership before replacing the receipt. A
    // failed receipt swap still points at this backup, so it stays protected.
    pub(super) fn retire(&self, old: &Receipt) {
        if old.backup.is_some() && transaction(&old.revision) {
            let path = self.slot(old).with_extension("owner");
            if matches!(exists(&path), Ok(false)) {
                let _ = storage::write(&path, &serde_json::to_vec(old).unwrap());
            }
        }
    }

    pub(super) fn owners(&self) -> impl Iterator<Item = PathBuf> {
        fs::read_dir(&self.state)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|name| {
                        name.ends_with(".owner")
                            && (name.starts_with("stage-") || name.starts_with("backup-"))
                    })
            })
    }

    pub(super) fn cleanup(&self, owner: &Path) -> Result<(), String> {
        if !exists(owner)? {
            return Ok(());
        }
        check_path(owner)?;
        rmt_local_path::identity(&fs::File::open(owner).map_err(|_| IO)?)?;
        let slot = owner.with_extension("");
        let stem = slot.file_name().and_then(|s| s.to_str()).ok_or(UNSAFE)?;
        let (kind, id) = stem.split_once('-').ok_or(UNSAFE)?;
        if !transaction(id) {
            return Err(UNSAFE.into());
        }
        let (name, layout, backup) = match kind {
            "stage" => {
                // 4096 paths of up to 1024 bytes, allowing for JSON escaping.
                let raw = storage::read(owner, 10 * 1024 * 1024).map_err(|_| IO)?;
                let (revision, name, layout): (String, String, Layout) =
                    serde_json::from_slice(&raw).map_err(|_| CORRUPT)?;
                if revision != id || !component(&name) || bundled_name(&name) != self.bundled {
                    return Err(CORRUPT.into());
                }
                (name, Some(layout), None)
            }
            "backup" => {
                let old = self.parse(owner)?;
                let live = self.receipt(&old.name)?.ok_or(CORRUPT)?;
                if old.revision != id
                    || old.backup.is_none()
                    || live.revision.eq_ignore_ascii_case(id)
                    || live.backup.is_some() && self.backup(&live)?.is_none()
                {
                    return Err(CORRUPT.into());
                }
                (old.name, None, old.backup)
            }
            _ => return Err(UNSAFE.into()),
        };
        if exists(&slot)? {
            check_path(&slot)?;
            let path = slot.join(&name);
            for entry in fs::read_dir(&slot).map_err(|_| IO)? {
                if entry.map_err(|_| IO)?.path() != path {
                    return Err(UNSAFE.into());
                }
            }
            if exists(&path)? {
                let digest = archive::inspect_tree(&path, layout.as_ref())?;
                if backup.is_some_and(|expected| expected != digest) {
                    return Err(CORRUPT.into());
                }
                fs::remove_dir_all(path).map_err(|_| IO)?;
            }
            fs::remove_dir(&slot).map_err(|_| IO)?;
        }
        fs::remove_file(owner).map_err(|_| IO.into())
    }
}
