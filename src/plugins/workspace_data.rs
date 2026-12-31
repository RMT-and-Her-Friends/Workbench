//! The desktop's single storage worker is the only writer. An activation
//! authorizes the use of a store. It never chooses a directory or its owner.
mod transfer;

use super::{Plugin, Publication, STALE, check_path, hash, install::package_digest};
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Read, path::Path};
pub(crate) use transfer::Transfer;

const LIMIT: usize = 16 * 1024 * 1024;
const INVALID: &str = "工作区资料无法完整读取或版本不受支持。原文件已保留。";
const DENIED: &str = "工作区已失效或未获相应存储权限。";
const CHANGED: &str = "工作区资料已经变更，请重新打开后核对。";
const TOO_LARGE: &str = "工作区资料超过 16 MiB，未保存更改。";
const KINDS: [&str; 2] = ["storage", "configuration"];
type Entries = BTreeMap<String, Value>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema: u32,
    name: String,
    owner: String,
    stamp: String,
    generation: String,
    storage: Entries,
    configuration: Entries,
    imports: BTreeMap<String, transfer::Receipt>,
}

struct Store {
    document: Document,
    revision: String,
    // Stable across edits, different after a permanent retirement.
    namespace: String,
}

impl Plugin {
    pub(super) fn workspace_storage(&self) -> bool {
        KINDS.iter().any(|kind| self.storage_permission(kind))
    }
    fn storage_permission(&self, kind: &str) -> bool {
        KINDS.contains(&kind)
            && self
                .frontend
                .as_ref()
                .and_then(|m| m["manifest"]["permissions"].as_array())
                .is_some_and(|p| p.iter().any(|v| v == kind))
    }
}

impl Store {
    fn read(path: &Path, name: &str, owner: &str) -> Result<Option<(Document, String)>, String> {
        check_path(path)?;
        let file = path.join("workspace.json");
        let meta = match fs::symlink_metadata(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.is_file() && rmt_local_path::ordinary(&meta) => meta,
            _ => return Err(INVALID.into()),
        };
        if meta.len() > LIMIT as u64 {
            return Err(TOO_LARGE.into());
        }
        check_path(&file)?;
        let input = fs::File::open(&file).map_err(|_| INVALID)?;
        rmt_local_path::identity(&input).map_err(|_| INVALID)?;
        let mut bytes = Vec::new();
        input
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.len() > LIMIT {
            return Err(TOO_LARGE.into());
        }
        let document: Document = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if document.schema != 1
            || document.owner != owner
            || document.name != name
            || !hash(&document.stamp)
            || document.generation.is_empty()
            || document.imports.iter().any(|(key, r)| !r.valid(key))
        {
            return Err(INVALID.into());
        }
        Ok(Some((document, package_digest(&bytes))))
    }

    fn open(p: &Plugin) -> Result<Self, String> {
        let owner = p.source_id();
        // A retirement operation already binds the owner and its preceding
        // generation. Preserve existing import ids for never-cleared stores.
        let namespace = p.owner.prepare()?.unwrap_or_else(|| owner.to_owned());
        let (document, revision) =
            Self::read(p.owner.location(), &p.name, owner)?.unwrap_or_else(|| {
                (
                    Document {
                        schema: 1,
                        name: p.name.clone(),
                        owner: owner.into(),
                        stamp: p.stamp.clone(),
                        generation: String::new(),
                        storage: Entries::new(),
                        configuration: Entries::new(),
                        imports: BTreeMap::new(),
                    },
                    package_digest(namespace.as_bytes()),
                )
            });
        Ok(Self {
            document,
            revision,
            namespace,
        })
    }

    fn entry_scope(&self, p: &Plugin) -> Option<String> {
        let manifest = &p.frontend.as_ref()?["manifest"];
        if manifest["independentStorageKeys"] != true
            || !p.storage_permission("storage")
            || p.storage_permission("configuration")
        {
            return None;
        }
        Some(package_digest(
            &serde_json::to_vec(&(&self.namespace, &p.stamp, &self.document.imports)).ok()?,
        ))
    }

    fn snapshot(&self, p: &Plugin) -> Value {
        let mut result = json!({"revision":self.revision,
            "browserImported":self.document.imports.values().any(|receipt|receipt.browser)});
        if let Some(scope) = self.entry_scope(p) {
            result["entryScope"] = json!(scope);
        }
        for kind in KINDS {
            if p.storage_permission(kind) {
                result[kind] = json!(self.document.entries(kind).iter().collect::<Vec<_>>());
            }
        }
        result
    }

    fn commit(mut self, catalog: &Publication, p: &Plugin) -> Result<String, String> {
        self.document.stamp.clone_from(&p.stamp);
        self.document.generation = storage::unique();
        let bytes = serde_json::to_vec(&self.document).map_err(|_| INVALID)?;
        if bytes.len() > LIMIT {
            return Err(TOO_LARGE.into());
        }
        let path = p.owner.location().join("workspace.json");
        // This writer is serialized with all workspace imports and edits. Refuse
        // to overwrite a record changed on disk since reading it for this edit.
        if Self::open(p)?.revision != self.revision {
            return Err(CHANGED.into());
        }
        let mut result = Err(STALE.to_owned());
        catalog.if_current(|| {
            result = storage::write(&path, &bytes)
                .map_err(|_| "工作区保存失败，请检查磁盘空间和写入权限。".to_owned());
        });
        result?;
        Ok(package_digest(&bytes))
    }

    fn change(
        mut self,
        catalog: &Publication,
        p: &Plugin,
        change: &Value,
    ) -> Result<Value, String> {
        let kind = change["kind"]
            .as_str()
            .filter(|k| p.storage_permission(k))
            .ok_or(DENIED)?;
        let key = change["key"].as_str().ok_or(INVALID)?;
        if let Some(entry) = change.get("entry") {
            if kind != "storage" || entry["scope"] != self.entry_scope(p).ok_or(CHANGED)? {
                return Err(CHANGED.into());
            }
            // 同键总要核对。此前另一键的回执可能已经推进了整份资料的修订号。
            let actual = self.document.storage.get(key);
            let before = entry["before"].as_array().ok_or(INVALID)?;
            let same = match before.as_slice() {
                [] => actual.is_none(),
                [value] => actual == Some(value),
                _ => return Err(INVALID.into()),
            };
            if !(same || change["op"] == "delete" && actual.is_none()) {
                return Err(CHANGED.into());
            }
        } else if change["expected"] != self.revision {
            return Err(CHANGED.into());
        }
        let data = self.document.entries_mut(kind);
        let changed = match change["op"].as_str() {
            Some("set") => {
                let value = change.get("value").ok_or(INVALID)?;
                data.insert(key.into(), value.clone()).as_ref() != Some(value)
            }
            Some("delete") => data.remove(key).is_some(),
            _ => return Err(INVALID.into()),
        };
        let revision = if changed {
            self.commit(catalog, p)?
        } else {
            self.revision
        };
        Ok(json!({"revision":revision}))
    }
}

impl Document {
    fn entries(&self, kind: &str) -> &Entries {
        match kind {
            "storage" => &self.storage,
            "configuration" => &self.configuration,
            _ => unreachable!(),
        }
    }
    fn entries_mut(&mut self, kind: &str) -> &mut Entries {
        match kind {
            "storage" => &mut self.storage,
            "configuration" => &mut self.configuration,
            _ => unreachable!(),
        }
    }
}

impl Publication {
    pub(super) fn workspace(&self, method: &str, params: &Value) -> Result<Value, String> {
        let result = match method {
            "plugins.storage" | "plugins.storage.write" => {
                let current = self
                    .caller(params)
                    .filter(|a| params["callerActivation"] == a.id())
                    .ok_or(DENIED)?;
                let p = self
                    .plugins
                    .iter()
                    .find(|p| {
                        p.enabled
                            && p.name == current.name
                            && p.stamp == current.stamp
                            && p.workspace_storage()
                    })
                    .ok_or(DENIED)?;
                let store = Store::open(p)?;
                if method == "plugins.storage.write" {
                    return store.change(self, p, &params["change"]);
                }
                store.snapshot(p)
            }
            "plugins.storage.sources" | "plugins.storage.history" | "plugins.storage.receipt" => {
                transfer::inspect(self, method, params)?
            }
            _ => return Err(DENIED.into()),
        };
        if !self.if_current(|| {}) {
            return Err(STALE.into());
        }
        Ok(result)
    }
}
