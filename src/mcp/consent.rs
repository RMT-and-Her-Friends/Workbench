//! Host-owned decisions for exact interactive delegations. The ledger never
//! grants an ambient tool handle and does not contain the request body.
use super::*;
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const LIMIT: usize = 1024 * 1024;
const INVALID: &str = "无法读取能力授权，请核对授权文件。";
const SAVE_ERROR: &str = "无法保存能力授权，未执行本次操作。";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConsentScope {
    pub caller: String,
    pub caller_stamp: String,
    pub provider: String,
    pub provider_stamp: String,
    pub service: String,
    pub version: u64,
    pub method: String,
    pub plugin: String,
    pub stamp: String,
    pub server: String,
    pub raw_name: String,
    pub definition: String,
    pub inputs: BTreeSet<String>,
    pub deliver: BTreeSet<String>,
    pub digest: String,
}

impl ConsentScope {
    fn installed(&self, catalog: &Publication) -> bool {
        [
            (&self.caller, &self.caller_stamp),
            (&self.provider, &self.provider_stamp),
            (&self.plugin, &self.stamp),
        ]
        .into_iter()
        .all(|(name, stamp)| {
            catalog
                .plugins
                .iter()
                .any(|p| &p.name == name && &p.stamp == stamp)
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    records: BTreeMap<String, ConsentScope>,
}

pub(super) struct Ledger {
    path: PathBuf,
    saved: Option<Vec<u8>>,
    file: Option<File>,
}

impl Ledger {
    fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => storage::read(path, LIMIT)
                .map(Some)
                .map_err(|_| INVALID.into()),
            _ => Err(INVALID.into()),
        }
    }
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("tools.consents.json");
        let saved = Self::read(&path);
        let file = match &saved {
            Ok(None) => Some(File {
                version: 1,
                records: BTreeMap::new(),
            }),
            Ok(Some(bytes)) => serde_json::from_slice::<File>(bytes)
                .ok()
                .filter(|f| f.version == 1),
            Err(_) => None,
        };
        Self {
            path,
            saved: saved.ok().flatten(),
            file,
        }
    }
    fn file(&self) -> Result<&File, String> {
        self.file.as_ref().ok_or_else(|| INVALID.to_owned())
    }
    fn commit(&mut self, next: File) -> Result<(), String> {
        let bytes = serde_json::to_vec(&next).map_err(|_| SAVE_ERROR)?;
        if bytes.len() > LIMIT {
            return Err(SAVE_ERROR.into());
        }
        if Self::read(&self.path)? != self.saved {
            return Err(CHANGED.into());
        }
        storage::write(&self.path, &bytes).map_err(|_| SAVE_ERROR)?;
        self.saved = Some(bytes);
        self.file = Some(next);
        Ok(())
    }
    fn find(&self, scope: &ConsentScope) -> Option<&String> {
        self.file
            .as_ref()?
            .records
            .iter()
            .find(|(_, stored)| *stored == scope)
            .map(|(id, _)| id)
    }
    pub(super) fn contains(&self, id: &str) -> bool {
        self.file
            .as_ref()
            .is_some_and(|f| f.records.contains_key(id))
    }
    fn insert(&mut self, scope: ConsentScope) -> Result<String, String> {
        if let Some(id) = self.find(&scope) {
            return Ok(id.clone());
        }
        let mut next = self.file()?.clone();
        // A re-grant must never revive a queued call using a revoked id.
        let id = rmt_workbench::token().map_err(|_| SAVE_ERROR)?;
        next.records.insert(id.clone(), scope);
        self.commit(next)?;
        Ok(id)
    }
    fn revoke(&mut self, id: &str) -> Result<(), String> {
        let mut next = self.file()?.clone();
        next.records.remove(id).ok_or(CHANGED)?;
        self.commit(next)
    }
}

impl Registry {
    pub(crate) fn consents(&self) -> Result<Value, String> {
        let active = self.active.lock().unwrap();
        let mut list = Vec::new();
        for (id, scope) in &active.consents.file()?.records {
            if scope.installed(&active.catalog) {
                let mut entry = json!(scope);
                entry["id"] = json!(id);
                list.push(entry)
            }
        }
        Ok(Value::Array(list))
    }
    pub(crate) fn revoke_consent(&self, selection: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Revoke {
            id: String,
        }
        let Revoke { id } = serde_json::from_value(selection).map_err(|_| CHANGED)?;
        let mut active = self.active.lock().unwrap();
        if !active
            .consents
            .file()?
            .records
            .get(&id)
            .is_some_and(|s| s.installed(&active.catalog))
        {
            return Err(CHANGED.into());
        }
        active.consents.revoke(&id)?;
        drop(active);
        self.policy_updates.send_replace(());
        Ok(Value::Null)
    }
}

impl ActionGrant {
    pub(crate) fn match_consent(&self, scope: &ConsentScope) -> Result<bool, String> {
        let active = self.registry.active.lock().unwrap();
        let Some(id) = active.consents.find(scope) else {
            return Ok(false);
        };
        self.consent.set(id.clone()).map_err(|_| CHANGED)?;
        Ok(true)
    }

    pub(crate) fn remember_consent(&self, scope: ConsentScope) -> Result<(), String> {
        let mut active = self.registry.active.lock().unwrap();
        let server = self.server.upgrade().ok_or(CHANGED)?;
        self.check_locked(&active, &server).map_err(|_| CHANGED)?;
        if self.upstream.is_none() || self.consent.get().is_some() {
            return Err(CHANGED.into());
        }
        let id = active.consents.insert(scope)?;
        self.consent.set(id).map_err(|_| CHANGED.into())
    }
}
