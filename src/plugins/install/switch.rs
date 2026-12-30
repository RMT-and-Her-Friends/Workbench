//! Store packages and receipts outside both scan trees. A transaction only
//! moves complete directories on one volume. Recovery never trusts absolute
//! paths from disk, and the home journal cannot address the host plugin area.
use super::*;

const PENDING: &str = "上次插件替换未完成，请检查插件目录和备份后刷新。";
const BUSY: &str = "另一个窗口正在更新插件，请稍后重试。";
const USER_STATE: &str = ".rmt-plugin-install";
const HOST_STATE: &str = ".rmt-bundled-install";

pub(super) struct Area {
    pub dir: PathBuf,
    pub state: PathBuf,
    pub bundled: bool,
}

#[derive(serde::Serialize, Deserialize)]
pub(in crate::plugins) struct Receipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<data::Lineage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_data: Option<data::Lineage>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub previous_source: String,
    pub name: String,
    pub folder: String,
    pub revision: String,
    pub current: String,
    pub backup: Option<String>,
    pub version: Option<String>,
}

fn state_dir(base: &Path, bundled: bool) -> PathBuf {
    base.join(if bundled { HOST_STATE } else { USER_STATE })
}

// A managed publication has a fresh receipt. A manual copy uses the last
// workbench removal of this name as its installation boundary.
pub(in crate::plugins) fn revision(
    root: &Path,
    name: &str,
    bundled: bool,
    stamp: &mut Sha256,
) -> Result<Option<Receipt>, String> {
    let Some(base) = root.parent().and_then(Path::parent) else {
        return Ok(None);
    };
    let state = state_dir(base, bundled);
    let pending = state.join("pending");
    if pending.exists()
        && let Ok(raw) = read(&pending)
        && let Ok(receipt) = serde_json::from_slice::<Receipt>(&raw)
        && receipt.name == name
    {
        return Err(PENDING.into());
    }
    let receipt = state.join(format!("{name}.json"));
    if !exists(&receipt)? {
        let removal = state.join(format!("{name}.removed"));
        if !bundled && exists(&removal)? {
            let raw = read(&removal)?;
            // Before installation generations, "1" only suppressed reseeding.
            if raw != b"1" {
                if !std::str::from_utf8(&raw).is_ok_and(hash) {
                    return Err(CORRUPT.into());
                }
                stamp.update(b"manual-after-removal/");
                stamp.update(raw);
            }
        }
        return Ok(None);
    }
    let raw = read(&receipt)?;
    let parsed: Receipt = serde_json::from_slice(&raw).map_err(|_| CORRUPT)?;
    if parsed.name != name || !hash(&parsed.current) || !parsed.validate_ownership() {
        return Err(CORRUPT.into());
    }
    stamp.update(Sha256::digest(&raw));
    Ok(Some(parsed))
}

impl Area {
    pub fn new(home: &Path, bundled: &Path, official: bool) -> Result<Self, String> {
        let user = home.join("plugins");
        if user.starts_with(bundled) || bundled.starts_with(&user) || home.starts_with(bundled) {
            return Err(CONFLICT.into());
        }
        let dir = if official { bundled.to_owned() } else { user };
        let state = state_dir(dir.parent().ok_or(UNSAFE)?, official);
        Ok(Self {
            dir,
            state,
            bundled: official,
        })
    }

    pub fn lock(&self) -> Result<fs::File, String> {
        check_path(self.state.parent().ok_or(UNSAFE)?)?;
        ensure_dir(&self.state)?;
        let path = self.state.join("lock");
        if exists(&path)? {
            check_path(&path)?;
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
        self.recover()?;
        for owner in self.owners().collect::<Vec<_>>() {
            let _ = self.cleanup(&owner);
        }
        Ok(lock)
    }

    pub(super) fn parse(&self, path: &Path) -> Result<Receipt, String> {
        check_path(&self.state)?;
        let r: Receipt = serde_json::from_slice(&read(path)?).map_err(|_| CORRUPT)?;
        if !r.validate_ownership()
            || !component(&r.name)
            || !component(&r.revision)
            || !component(&r.folder)
            || self.bundled != bundled_name(&r.name)
            || self.bundled && r.name != r.folder
            || !hash(&r.current)
            || r.backup
                .as_deref()
                .is_some_and(|s| !hash(s) || s == r.current)
            || r.backup.is_some() != r.version.is_some()
        {
            return Err(CORRUPT.into());
        }
        Ok(r)
    }

    pub fn receipt(&self, name: &str) -> Result<Option<Receipt>, String> {
        let path = self.state.join(format!("{name}.json"));
        if !exists(&path)? {
            return Ok(None);
        }
        let receipt = self.parse(&path)?;
        if receipt.name != name {
            return Err(CORRUPT.into());
        }
        Ok(Some(receipt))
    }

    // A manual restore can make the active tree identical to an existing
    // backup. Allocate per transaction, use the tree hash only for validation.
    pub(super) fn slot(&self, r: &Receipt) -> PathBuf {
        self.state.join(format!("backup-{}", r.revision))
    }

    pub fn backup(&self, r: &Receipt) -> Result<Option<PathBuf>, String> {
        if r.backup.is_none() {
            return Ok(None);
        }
        // A missing old backup leaves nothing to clean up during an upgrade.
        // Rollback and journal recovery still require the directory. Never
        // treat an unreadable path or a redirected slot as a missing backup.
        let slot = self.slot(r);
        let path = slot.join(&r.name);
        for dir in [&slot, &path] {
            if !exists(dir)? {
                return Ok(None);
            }
            check_path(dir)?;
            if !dir.is_dir() {
                return Err(CORRUPT.into());
            }
        }
        Ok(Some(path))
    }

    fn recover(&self) -> Result<(), String> {
        let pending = self.state.join("pending");
        if !exists(&pending)? {
            return Ok(());
        }
        check_path(&self.dir)?;
        let r = self.parse(&pending)?;
        let target = self.dir.join(&r.folder);
        if exists(&target)? {
            let current = tree(&target)?;
            if current == r.current {
                // The new directory is already in place. Finish the receipt.
                if let Ok(Some(previous)) = self.receipt(&r.name) {
                    self.retire(&previous);
                }
                return fs::rename(&pending, self.state.join(format!("{}.json", r.name)))
                    .map_err(|_| PENDING.into());
            }
            if r.backup.as_ref() != Some(&current) {
                return Err(PENDING.into());
            }
        } else if let Some(hash) = &r.backup {
            let old = self.backup(&r)?.ok_or(PENDING)?;
            if tree(&old)? != *hash
                || manifest(&read(&old.join("plugin.json"))?, &mut vec![])?["name"] != r.name
            {
                return Err(PENDING.into());
            }
            fs::rename(&old, &target).map_err(|_| PENDING)?;
            let _ = fs::remove_dir(self.slot(&r));
        }
        fs::remove_file(pending).map_err(|_| PENDING.into())
    }

    pub fn publish(&self, home: &Path, incoming: &Path, r: &Receipt) -> Result<(), String> {
        if !component(&r.folder) {
            return Err(UNSAFE.into());
        }
        ensure_dir(&self.dir)?;
        let target = self.dir.join(&r.folder);
        let previous = self.receipt(&r.name)?;
        if let Some(previous) = &previous
            && let Some(dir) = self.backup(previous)?
            && dir != incoming
            && previous.backup.as_ref() != Some(&tree(&dir)?)
        {
            return Err(CORRUPT.into());
        }
        let backup = if r.backup.is_some() {
            let slot = self.slot(r);
            ensure_dir(&slot)?;
            let path = slot.join(&r.name);
            if exists(&path)? {
                return Err(CONFLICT.into());
            }
            Some(path)
        } else {
            if exists(&target)? {
                return Err(CONFLICT.into());
            }
            None
        };
        // A managed replacement invalidates the old stamp through its new
        // receipt. Its coordinator publishes all new grants in one write.
        // Manual switches always revoke the grant before changing files.
        if r.source != "default" {
            let mut settings = prefs(home)?;
            settings.insert(r.name.clone(), "off".into());
            save_prefs(home, &settings)?;
        }
        let pending = self.state.join("pending");
        storage::write(&pending, &serde_json::to_vec(r).unwrap()).map_err(|_| IO)?;
        let publish = (|| {
            if let Some(backup) = &backup {
                fs::rename(&target, backup)?;
            }
            fs::rename(incoming, &target)
        })();
        if publish.is_err() {
            self.recover()?;
            return Err(IO.into());
        }
        if let Some(previous) = &previous {
            self.retire(previous);
        }
        if fs::rename(&pending, self.state.join(format!("{}.json", r.name))).is_err() {
            // A locked receipt must not leave a half-published version. If the
            // directory is now locked too, preserve the journal for recovery.
            fs::rename(&target, incoming).map_err(|_| PENDING)?;
            self.recover()?;
            return Err(IO.into());
        }
        if let Some(previous) = &previous
            && previous.backup.is_some()
        {
            let _ = self.cleanup(&self.slot(previous).with_extension("owner"));
        }
        Ok(())
    }
}

pub(crate) fn recover(home: &Path, bundled: &Path) -> Result<(), String> {
    let recover_area = |official| -> Result<(), String> {
        let area = Area::new(home, bundled, official)?;
        if !exists(&area.state)? {
            return Ok(());
        }
        check_path(&area.state)?;
        if exists(&area.state.join("pending"))? {
            let _lock = area.lock()?;
        } else if area.owners().next().is_some() {
            // Cleanup alone must not prevent loading the current catalog.
            let _ = area.lock();
        }
        Ok(())
    };
    recover_area(false).and(recover_area(true))
}
