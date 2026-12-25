//! One session slot per live window. Global preferences use optimistic concurrency
//! under a short file lock. The layout record stores only shell and page state.
use crate::{Fault, Result, config, platform, storage};
use serde_json::{Value, json};
use std::{
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
};

const STATE_VERSION: u64 = 2;
const SETTINGS_VERSION: u64 = 1;

fn valid_preferences(value: &Value) -> bool {
    use std::sync::LazyLock;
    static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../resources/settings.json")).expect("settings schema")
    });
    let bindings = value.get("bindings");
    let settings = value.get("settings");
    if bindings.is_none() && settings.is_none() {
        return false;
    }
    if bindings.is_some_and(|v| {
        !v.as_object()
            .is_some_and(|b| b.values().all(Value::is_string))
    }) {
        return false;
    }
    settings.is_none_or(|v| {
        v.as_object().is_some_and(|fields| {
            fields.iter().all(|(id, field)| {
                // Only the owning module knows how to validate its dormant settings.
                let Some(def) = SCHEMA.get(id) else {
                    return true;
                };
                match def["kind"].as_str() {
                    Some("boolean") => field.is_boolean(),
                    Some("enum") => def["values"]
                        .as_array()
                        .is_some_and(|options| options.contains(field)),
                    Some("integer") => field.as_i64().is_some_and(|n| {
                        def["min"].as_i64().is_some_and(|min| n >= min)
                            && def["max"].as_i64().is_some_and(|max| n <= max)
                    }),
                    _ => false,
                }
            })
        })
    })
}

fn open_lock(path: &Path) -> Result<File> {
    Ok(File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}
pub fn exclusive(root: &Path) -> Result<File> {
    let lock = open_lock(&root.join("writer.lock"))?;
    let start = std::time::Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock)
                if start.elapsed().as_millis() < config::LOCK_MS as u128 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(
                    config::LOCK_RETRY_MS as u64,
                ))
            }
            Err(TryLockError::WouldBlock) => return Err("stateBusy".into()),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Desktop,
    Snapshots,
    Preferences,
}

struct Record {
    kind: Kind,
    path: PathBuf,
    version: u64,
    revision: Option<String>,
    blocked: Option<Fault>,
}

impl Record {
    fn new(path: PathBuf, kind: Kind) -> Self {
        let version = match kind {
            Kind::Desktop => STATE_VERSION,
            Kind::Preferences | Kind::Snapshots => SETTINGS_VERSION,
        };
        Self {
            kind,
            path,
            version,
            revision: None,
            blocked: Some("invalidState".into()),
        }
    }
    fn parse(&self, bytes: &[u8]) -> Result<Value> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| "invalidState")?;
        if !value.is_object() {
            return Err("invalidState".into());
        }
        if value["version"].as_u64().is_some_and(|v| v > self.version) {
            return Err("newerState".into());
        }
        if value.get("version").is_some() && value["version"].as_u64().is_none() {
            return Err("invalidState".into());
        }
        self.validate(&value)?;
        Ok(value)
    }
    fn validate(&self, value: &Value) -> Result<()> {
        let valid = match self.kind {
            Kind::Desktop => crate::layout_record::valid(value),
            Kind::Preferences => valid_preferences(value),
            Kind::Snapshots => value["owners"].as_object().is_some_and(|owners| {
                owners.iter().all(|(id, bank)| {
                    crate::manifest::id_ok(id)
                        && bank.is_object()
                        && serde_json::to_vec(bank).is_ok_and(|b| b.len() <= config::SNAPSHOT_OWNER)
                }) && serde_json::to_vec(owners).is_ok_and(|b| b.len() <= config::SNAPSHOT_TOTAL)
            }),
        };
        if !valid {
            return Err("invalidState".into());
        }
        Ok(())
    }
    fn backup(&self) -> PathBuf {
        self.path.with_extension("json.bak")
    }
    fn quarantine(path: &Path) -> Result<Fault> {
        let target = path.with_extension(format!("{}.damaged", storage::unique()));
        platform::move_new(path, &target)?;
        Ok(Fault {
            code: "damagedState",
            detail: Some(target.display().to_string()),
        })
    }
    // Only called with a validated primary. Never replace an unreadable or newer backup.
    fn check_backup(&self) -> Result<Option<Fault>> {
        let path = self.backup();
        if path.try_exists()? {
            match self.parse(&storage::read(&path, config::STATE_LIMIT)?) {
                Err(e) if e.code == "invalidState" => return Self::quarantine(&path).map(Some),
                Err(e) => return Err(e),
                Ok(_) => {}
            }
        }
        Ok(None)
    }
    fn load(&mut self, warnings: &mut Vec<Fault>) -> Result<Value> {
        self.blocked = Some("invalidState".into());
        self.revision = None;
        if self.path.try_exists()? {
            let data = storage::read(&self.path, config::STATE_LIMIT)?;
            match self.parse(&data) {
                Ok(v) => {
                    self.revision = Some(storage::revision(&data));
                    self.blocked = None;
                    match self.check_backup() {
                        Ok(Some(warning)) => {
                            warnings.push(warning);
                            if let Err(e) = storage::write(&self.backup(), &data) {
                                warnings.push(e);
                            }
                        }
                        Err(e) => warnings.push(e),
                        Ok(None) => {}
                    }
                    return Ok(v);
                }
                Err(e) if e.code == "invalidState" => {
                    warnings.push(Self::quarantine(&self.path)?);
                }
                Err(e) => return Err(e),
            }
        }
        let backup = self.backup();
        let mut value = json!({});
        if backup.try_exists()? {
            match self.parse(&storage::read(&backup, config::STATE_LIMIT)?) {
                Ok(v) => {
                    value = v;
                    warnings.push("backupRestored".into());
                }
                Err(e) if e.code == "invalidState" => warnings.push(Self::quarantine(&backup)?),
                Err(e) => return Err(e),
            }
        }
        self.blocked = None;
        Ok(value)
    }
    fn save(&mut self, mut value: Value) -> Result<()> {
        if let Some(fault) = &self.blocked {
            return Err(fault.clone());
        }
        if !value.is_object() {
            return Err("invalidState".into());
        }
        value["version"] = json!(self.version);
        self.validate(&value)?;
        let data = serde_json::to_vec(&value).map_err(|_| "invalidState")?;
        if data.len() > config::STATE_LIMIT {
            return Err("stateTooLarge".into());
        }
        let hash = storage::revision(&data);
        let previous = if self.path.try_exists()? {
            Some(storage::read(&self.path, config::STATE_LIMIT)?)
        } else {
            None
        };
        let disk = previous.as_deref().map(storage::revision);
        if disk.as_ref() == Some(&hash) {
            self.revision = disk;
            return Ok(());
        }
        if disk != self.revision {
            return Err(match self.kind {
                Kind::Desktop | Kind::Snapshots => "layoutConflict",
                Kind::Preferences => "settingsConflict",
            }
            .into());
        }
        if let Some(raw) = previous {
            self.check_backup()?;
            storage::write(&self.backup(), &raw)?
        }
        storage::write(&self.path, &data)?;
        self.revision = Some(hash);
        Ok(())
    }
}

pub struct Session {
    pub root: PathBuf,
    pub slot: PathBuf,
    pub number: usize,
    _lease: File,
    desktop: Record,
    snapshots: Record,
    settings: Record,
    settings_epoch: u64,
}

impl Session {
    pub fn acquire(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)?;
        let root = dunce::canonicalize(root)?;
        for n in 1..=config::PROFILES {
            let slot = if n == 1 {
                root.clone()
            } else {
                root.join(format!("window-{n}"))
            };
            fs::create_dir_all(&slot)?;
            let lease = open_lock(&slot.join("session.lock"))?;
            match lease.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
            return Ok(Self {
                snapshots: Record::new(slot.join("snapshots.json"), Kind::Snapshots),
                desktop: Record::new(slot.join("layout.json"), Kind::Desktop),
                settings: Record::new(root.join("preferences.json"), Kind::Preferences),
                number: n,
                settings_epoch: 0,
                _lease: lease,
                root,
                slot,
            });
        }
        Err("tooManyWindows".into())
    }
    pub fn start(&mut self) -> Result<Value> {
        let mut warnings = vec![];
        let desktop = self.desktop.load(&mut warnings).unwrap_or_else(|e| {
            self.desktop.blocked = Some(e.clone());
            warnings.push(e);
            json!({})
        });
        let snapshots = self.snapshots.load(&mut warnings).unwrap_or_else(|e| {
            self.snapshots.blocked = Some(e.clone());
            warnings.push(e);
            json!({})
        });
        let settings = exclusive(&self.root)
            .and_then(|_guard| self.settings.load(&mut warnings))
            .unwrap_or_else(|e| {
                self.settings.blocked = Some(e.clone());
                warnings.push(e);
                json!({})
            });
        Ok(
            json!({"desktop":desktop,"snapshots":snapshots["owners"],"settings":settings,"settingsEpoch":self.settings_epoch,"warnings":warnings}),
        )
    }
    pub fn save_snapshots(&mut self, owners: Value) -> Result<()> {
        self.snapshots.save(json!({"owners":owners}))
    }
    pub fn persist(&mut self, state: Value) -> Result<()> {
        self.desktop.save(state)
    }
    pub fn configure(&mut self, mut state: Value) -> Result<()> {
        // A reload reply may have timed out. Do not let stale UI values overwrite a newer snapshot.
        if state["epoch"].as_u64() != Some(self.settings_epoch) {
            return Err("settingsConflict".into());
        }
        state.as_object_mut().ok_or("invalid")?.remove("epoch");
        let _lock = exclusive(&self.root)?;
        self.settings.save(state)
    }
    pub fn reload_settings(&mut self) -> Result<Value> {
        let _lock = exclusive(&self.root)?;
        let mut warnings = vec![];
        let mut next = Record::new(self.settings.path.clone(), Kind::Preferences);
        let settings = next.load(&mut warnings)?;
        self.settings = next;
        self.settings_epoch += 1;
        Ok(json!({"settings":settings,"epoch":self.settings_epoch,"warnings":warnings}))
    }
}
