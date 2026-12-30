//! Retire one platform-owned store, including its managed copies. The
//! installation directory, old profile and user-facing exports are outside
//! the allowlist. No paths and no decisions are taken from a shell.
mod inventory;
mod journal;
#[cfg(test)]
mod tests;
use super::{
    Path, PathBuf, Publication, Value, ensure_dir, fs, hash, hex,
    install::package_digest,
    json, package_name,
    private_files::{file, metadata},
    storage,
};
use inventory::{Inventory, Keys};
use journal::{Entry, Ledger, State};
use serde::{Deserialize, Serialize};

const INVALID: &str = "无法核对留存资料的来源、目录或回执。已停止清理。";
const CHANGED: &str = "资料或安装状态发生变化。请重新核对，未扩大清理范围。";
const IO: &str = "暂时无法读写留存资料。请检查占用、权限及磁盘空间后查询原操作。";
const BUSY: &str = "这份资料已提交清除，仍有清理待完成。请在插件管理的留存资料中继续原操作。";
const ENABLED: &str = "请先停用该插件，再处理留存资料。";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Target {
    name: String,
    owner: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Query {
    name: String,
    owner: String,
    operation: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    name: String,
    owner: String,
    stamp: Option<String>,
    previous: Option<String>,
    files: usize,
    bytes: u64,
    digest: String,
    operation: String,
}

fn key(value: &str) -> bool {
    hash(value) && !value.bytes().any(|b| b.is_ascii_uppercase())
}
impl Target {
    fn new(name: &str, owner: &str) -> Result<Self, String> {
        if !package_name(name) || !key(owner) {
            return Err(INVALID.into());
        }
        Ok(Self {
            name: name.to_owned(),
            owner: owner.to_owned(),
        })
    }
    fn location(&self, catalog: &Publication) -> Result<PathBuf, String> {
        Ok(catalog
            .dir
            .parent()
            .ok_or(INVALID)?
            .join("plugin-data")
            .join(format!("v1-{}", self.name))
            .join(&self.owner))
    }
    fn inactive(&self, catalog: &Publication) -> Result<Option<String>, String> {
        match catalog.plugins.iter().find(|p| p.name == self.name) {
            Some(p) if p.enabled => Err(ENABLED.into()),
            Some(p) => Ok(Some(p.stamp.clone())),
            None => Ok(None),
        }
    }
    fn plan(&self, catalog: &Publication) -> Result<(Offer, Keys), String> {
        let stamp = self.inactive(catalog)?;
        let location = self.location(catalog)?;
        let ledger = Ledger::at(&location)?;
        let previous = ledger.last()?;
        let scan = Inventory::scan(&location)?;
        let keys = scan.keys();
        let mut offer = Offer {
            name: self.name.clone(),
            owner: self.owner.clone(),
            stamp,
            previous,
            files: scan.files,
            bytes: scan.bytes,
            digest: digest(&keys)?,
            operation: String::new(),
        };
        offer.operation = offer.id()?;
        Ok((offer, keys))
    }
}

fn digest(value: &impl Serialize) -> Result<String, String> {
    Ok(package_digest(
        &serde_json::to_vec(value).map_err(|_| INVALID)?,
    ))
}

impl Offer {
    fn id(&self) -> Result<String, String> {
        digest(&(
            "plugins.storage.erase.v1",
            &self.name,
            &self.owner,
            &self.stamp,
            &self.previous,
            self.files,
            self.bytes,
            &self.digest,
        ))
    }
    fn target(&self) -> Result<Target, String> {
        if self.files > inventory::MAX
            || !key(&self.digest)
            || self.stamp.as_deref().is_some_and(|s| !key(s))
            || self.previous.as_deref().is_some_and(|s| !key(s))
            || self.operation != self.id()?
        {
            return Err(INVALID.into());
        }
        Target::new(&self.name, &self.owner)
    }
}

// A pending retirement blocks both in-place opening and migrations from
// that owner. A completed retirement prevents seeding the next installation
// from the legacy profile, without modifying rollback originals.
pub(super) fn last_clear(location: &Path) -> Result<Option<String>, String> {
    Ledger::at(location)?.last()
}

#[derive(Debug)]
pub(crate) struct Erasure(Offer, &'static str);

impl Erasure {
    pub(crate) fn review(catalog: &Publication, params: &Value) -> Result<Box<Self>, String> {
        let offer: Offer = serde_json::from_value(params.clone()).map_err(|_| INVALID)?;
        let target = offer.target()?;
        if target.inactive(catalog)? != offer.stamp {
            return Err(CHANGED.into());
        }
        let location = target.location(catalog)?;
        let source = match catalog.plugins.iter().find(|p| p.name == target.name) {
            Some(plugin) if plugin.owner.location() == location => "当前安装",
            Some(_) => "其他安装",
            None => "已卸载",
        };
        Ok(Box::new(Self(offer, source)))
    }
    pub(crate) fn text(&self) -> String {
        let o = &self.0;
        format!(
            "永久清除这一份插件私有资料？\n插件　{}\n资料来源　{}\n资料归属　{}\n当前安装指纹　{}\n范围　{} 个文件，共 {} 字节\n操作　{}\n\n将移除这份资料下的工具数据、工作区配置和草稿、服务记录及受管副本。\n保留其他来源、旧版原件、独立导出及用户文件。清除后不会从旧版自动导回。\n确认后无法撤销。若中断，只能继续这一批清理。",
            o.name,
            self.1,
            o.owner,
            o.stamp.as_deref().unwrap_or("未安装"),
            o.files,
            o.bytes,
            o.operation
        )
    }
    #[cfg(test)]
    pub(crate) fn apply(&self, catalog: &Publication) -> Result<Value, String> {
        self.apply_guarded(catalog, || Ok(()))
    }
    pub(crate) fn apply_guarded<T>(
        &self,
        catalog: &Publication,
        guard: impl FnOnce() -> Result<T, String>,
    ) -> Result<Value, String> {
        self.commit(catalog, guard, |_| Ok(()))
    }
    fn commit<T>(
        &self,
        catalog: &Publication,
        guard: impl FnOnce() -> Result<T, String>,
        check: impl Fn(Checkpoint) -> Result<(), String>,
    ) -> Result<Value, String> {
        let offer = &self.0;
        let target = offer.target()?;
        let location = target.location(catalog)?;
        let ledger = Ledger::at(&location)?;
        if let Some(receipt) = ledger.receipt(&offer.operation)? {
            return Ok(receipt);
        }
        let (fresh, keys) = target.plan(catalog)?;
        if &fresh != offer {
            return Err(CHANGED.into());
        }
        let entry = Entry::new(offer.clone(), keys);
        // This publication must still be current at the commit boundary.
        let mut decision = Err(CHANGED.to_owned());
        let writer = guard()?;
        catalog.if_current(|| decision = ledger.commit(&entry));
        drop(writer);
        decision?;
        check(Checkpoint::Committed)?;
        ledger.finish(entry, check)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Checkpoint {
    Committed,
    Renamed,
    Detached,
    Removed,
    Receipt,
}

pub(super) fn resume(catalog: &Publication, params: &Value) -> Result<Value, String> {
    let Query {
        name,
        owner,
        operation,
    } = serde_json::from_value(params.clone()).map_err(|_| INVALID)?;
    let target = Target::new(&name, &owner)?;
    if !key(&operation) {
        return Err(INVALID.into());
    }
    let ledger = Ledger::at(&target.location(catalog)?)?;
    let Some(entry) = ledger.current()? else {
        return Err(INVALID.into());
    };
    if entry.offer.operation != operation || entry.state == State::Complete {
        return ledger.receipt(&operation)?.ok_or(INVALID.into());
    }
    target.inactive(catalog)?;
    if !catalog.if_current(|| {}) {
        return Err(CHANGED.into());
    }
    ledger.finish(entry, |_| Ok(()))
}

pub(super) fn inspect(
    catalog: &Publication,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    match method {
        "plugins.storage.retained" => list(catalog),
        "plugins.storage.erasePreview" => {
            let item: Target = serde_json::from_value(params.clone()).map_err(|_| INVALID)?;
            let (offer, _) = Target::new(&item.name, &item.owner)?.plan(catalog)?;
            Ok(json!(offer))
        }
        "plugins.storage.eraseReceipt" => {
            let Query {
                name,
                owner,
                operation,
            } = serde_json::from_value(params.clone()).map_err(|_| INVALID)?;
            let target = Target::new(&name, &owner)?;
            if !key(&operation) {
                return Err(INVALID.into());
            }
            Ok(Ledger::at(&target.location(catalog)?)?
                .receipt(&operation)?
                .unwrap_or(Value::Null))
        }
        _ => Err(INVALID.into()),
    }
}

fn list(catalog: &Publication) -> Result<Value, String> {
    use std::collections::BTreeSet;
    let path = catalog.dir.parent().ok_or(INVALID)?.join("plugin-data");
    let mut items = vec![];
    let mut unavailable = 0usize;
    if metadata(&path)?.is_some() {
        for entry in fs::read_dir(&path).map_err(|_| IO)? {
            let bucket = entry.map_err(|_| IO)?.path();
            let Some(name) = bucket
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|s| s.strip_prefix("v1-"))
                .filter(|n| package_name(n))
            else {
                continue;
            };
            let Ok(Some(info)) = metadata(&bucket) else {
                unavailable += 1;
                continue;
            };
            if !info.is_dir() {
                unavailable += 1;
                continue;
            }
            let mut owners = BTreeSet::new();
            let Ok(dir) = fs::read_dir(&bucket) else {
                unavailable += 1;
                continue;
            };
            for item in dir {
                let item = item.map_err(|_| IO)?;
                let Some(id) = item.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                let id = id.strip_prefix(journal::PREFIX).unwrap_or(&id);
                if key(id) {
                    owners.insert(id.to_owned());
                }
                if owners.len() + items.len() > 4096 {
                    return Err("留存资料数量超出可核对范围。".into());
                }
            }
            let installed = catalog.plugins.iter().find(|p| p.name == name);
            for id in owners {
                let path = bucket.join(&id);
                let Ok(ledger) = Ledger::at(&path) else {
                    unavailable += 1;
                    continue;
                };
                let Ok(record) = ledger.current() else {
                    unavailable += 1;
                    continue;
                };
                let exists = match metadata(&path) {
                    Ok(Some(m)) if m.is_dir() => true,
                    Ok(None) => false,
                    _ => {
                        unavailable += 1;
                        continue;
                    }
                };
                if !exists && record.is_none() {
                    continue;
                }
                items.push(json!({"name":name,"owner":id,"exists":exists,
                    "installed":installed.is_some(),"enabled":installed.is_some_and(|p|p.enabled),
                    "current":installed.is_some_and(|p|p.owner.location()==path),
                    "last":record.as_ref().map(Entry::view)}))
            }
        }
    }
    items.sort_by(|a, b| {
        a["name"]
            .as_str()
            .cmp(&b["name"].as_str())
            .then_with(|| a["owner"].as_str().cmp(&b["owner"].as_str()))
    });
    Ok(json!({"items":items,"unavailable":unavailable}))
}
