//! Store packages and receipts outside both scan trees. A transaction only
//! moves complete directories on one volume. Recovery never trusts absolute
//! paths from disk, and the home journal cannot address the host plugin area.
use super::*;

const PENDING: &str = "上次插件替换未完成，请检查插件目录和备份后刷新。";
const UNCERTAIN: &str = "无法核实上次插件替换的安装身份、资料归属或文件完整性。已保留替换记录，请备份资料，核对原安装回执和程序备份后刷新。";
const BUSY: &str = "另一个窗口正在更新插件，请稍后重试。";
const USER_STATE: &str = ".rmt-plugin-install";
const HOST_STATE: &str = ".rmt-bundled-install";

pub(super) struct Area {
    home: PathBuf,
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
    // Bind the pending operation to the prior receipt (including its absence).
    // Older journals can still be checked against their source and file tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_receipt: Option<String>,
    pub name: String,
    pub folder: String,
    pub revision: String,
    pub current: String,
    pub backup: Option<String>,
    pub version: Option<String>,
}

impl Receipt {
    // A locally edited or renamed installation retains its receipt, but
    // the recorded publisher no longer attests to the tree being replaced.
    pub(super) fn source_for(previous: Option<&Self>, root: &Path, tree: Option<&str>) -> String {
        previous
            .filter(|r| tree.is_some_and(|hash| r.matches_tree(root, hash)))
            .map(|r| r.source.clone())
            .unwrap_or_default()
    }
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
    installed_revision(&state, name, bundled, stamp)
}

fn installed_revision(
    state: &Path,
    name: &str,
    bundled: bool,
    stamp: &mut Sha256,
) -> Result<Option<Receipt>, String> {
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
            home: home.to_owned(),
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

    pub(super) fn receipt_digest(&self, name: &str) -> Result<String, String> {
        let mut stamp = Sha256::new();
        installed_revision(&self.state, name, self.bundled, &mut stamp)?;
        Ok(hex(&stamp.finalize()))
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
        let result = self.parse(&pending).and_then(|r| {
            let version = self.settle(&pending, &r)?;
            Ok(json!({"plugin":r.name, "version":version, "operation":r.revision}))
        });
        match result {
            Ok(detail) => {
                crate::journal::record(
                    "plugin",
                    "info",
                    &crate::trace::current(),
                    "已核对中断的插件替换，保留现有资料",
                    detail,
                );
                Ok(())
            }
            Err(reason) => {
                crate::journal::record(
                    "plugin",
                    "error",
                    &crate::trace::current(),
                    UNCERTAIN,
                    json!({"reason":reason,"bundled":self.bundled}),
                );
                Err(format!("{UNCERTAIN} {reason}"))
            }
        }
    }

    // A pending switch has not allowed the candidate to run. Reconstruct the
    // old owner's identity at the original path, never at the backup path.
    fn verify_original(
        &self,
        r: &Receipt,
        target: &Path,
        original: &Path,
        hash: &str,
    ) -> Result<(), String> {
        let raw = read(&original.join("plugin.json"))?;
        let doc = manifest(&raw, &mut vec![])?;
        if doc["name"] != r.name
            || doc
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or_default()
                != r.version.as_deref().unwrap_or_default()
        {
            return Err(CORRUPT.into());
        }
        let mut stamp = Sha256::new();
        stamp.update(target.to_str().ok_or(UNSAFE)?.as_bytes());
        stamp.update(Sha256::digest(&raw));
        let previous = installed_revision(&self.state, &r.name, self.bundled, &mut stamp)?;
        stamp.update(hash.as_bytes());
        let owner = data::Owner::resolve(
            &r.name,
            target,
            previous.as_ref(),
            hash,
            &hex(&stamp.finalize()),
            &self.home,
        );
        if r.previous_data
            .as_ref()
            .is_some_and(|lineage| lineage != &owner.lineage)
        {
            return Err(CORRUPT.into());
        }
        erasure::last_clear(owner.location())?;
        Ok(())
    }

    fn settle(&self, pending: &Path, r: &Receipt) -> Result<Option<String>, String> {
        let target = self.dir.join(&r.folder);
        let previous = self.receipt(&r.name)?;
        let known = |source: &str| {
            matches!(
                source,
                "" | "local" | "community" | "optional" | "default" | "rollback"
            )
        };
        if !known(&r.source) || !known(&r.previous_source) {
            return Err(CORRUPT.into());
        }
        if previous
            .as_ref()
            .is_some_and(|prior| prior.revision == r.revision)
        {
            return Err(STALE.into());
        }
        if let Some(expected) = &r.previous_receipt {
            if self.receipt_digest(&r.name)? != *expected
                || Receipt::source_for(previous.as_ref(), &target, r.backup.as_deref())
                    != r.previous_source
                || r.backup.is_some() != r.previous_data.is_some()
                || (r.source != "default"
                    && prefs(&self.home)?.get(&r.name).map(String::as_str) != Some("off"))
            {
                return Err(STALE.into());
            }
        } else if let Some(prior) = &previous {
            // A legacy journal cannot prove which stale receipt was present.
            if r.backup.as_ref() != Some(&prior.current)
                || prior.folder != r.folder
                || (!r.previous_source.is_empty() && prior.source != r.previous_source)
            {
                return Err(STALE.into());
            }
        } else if !r.previous_source.is_empty() {
            return Err(STALE.into());
        }
        let present = exists(&target)?;
        let current = present.then(|| tree(&target)).transpose()?;
        let switched = current.as_ref() == Some(&r.current);
        if present && !switched && current != r.backup {
            return Err(CORRUPT.into());
        }
        if let Some(hash) = &r.backup {
            let backup = self.backup(r)?;
            let original = if present && !switched {
                if backup.is_some() {
                    return Err(CORRUPT.into());
                }
                &target
            } else {
                let old = backup.as_ref().ok_or(CORRUPT)?;
                if tree(old)? != *hash {
                    return Err(CORRUPT.into());
                }
                old
            };
            self.verify_original(r, &target, original, hash)?;
            if !present {
                fs::rename(original, &target).map_err(|_| PENDING)?;
                let _ = fs::remove_dir(self.slot(r));
            }
        }
        if switched {
            let doc = manifest(&read(&target.join("plugin.json"))?, &mut vec![])?;
            if doc["name"] != r.name {
                return Err(CORRUPT.into());
            }
            if let Some(previous) = previous {
                self.retire(&previous);
            }
            fs::rename(pending, self.state.join(format!("{}.json", r.name)))
                .map_err(|_| PENDING)?;
            return Ok(doc
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_owned));
        }
        fs::remove_file(pending).map_err(|_| PENDING)?;
        Ok(r.version.clone())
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
