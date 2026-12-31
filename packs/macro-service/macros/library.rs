//! The editor can send only the edited macros. The on-disk file remains
//! self-contained and is published by a single atomic replacement.
use super::{CONFLICT, DAMAGED, key, references, triggers::Binding, validate};
use crate::{
    native::receipts::{self, Write},
    plugins::digest,
    receipts::Library,
};
use rmt_runtime::storage;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const BACKUP: &str = "无法保存宏库历史版本，原宏库未更改。请检查目录权限和可用空间。";
const WRITE_ERROR: &str = "无法写入宏库，请检查目录权限和可用空间。";
const UNAVAILABLE: &str = "此历史版本已损坏或不再可用，请重新打开版本列表。";
const MAX_COPIES: usize = 20;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const PERIOD: Duration = Duration::from_secs(5 * 60);

pub(crate) fn directory(path: PathBuf) -> Result<PathBuf, String> {
    if !path.try_exists().map_err(|_| DAMAGED)? {
        fs::create_dir(&path).map_err(|_| "无法创建本地宏库目录。")?;
    }
    if dunce::canonicalize(&path).as_deref().ok() != Some(path.as_path()) {
        return Err(DAMAGED.into());
    }
    Ok(path)
}

struct Disk {
    dir: PathBuf,
    bytes: Vec<u8>,
    revision: String,
}

struct Snapshot {
    path: PathBuf,
    expired: Vec<PathBuf>,
}

fn remove_version(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        crate::journal::record(
            "macro",
            "warn",
            "",
            "未能清理多余的宏库历史版本，下次备份时会重新检查。",
            Value::Null,
        );
    }
}

fn decode(bytes: &[u8]) -> Result<Value, String> {
    // Windows 旧编辑器可能写入 UTF-8 BOM。只在解析时跳过，修订和历史仍使用原字节。
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    serde_json::from_slice(json).map_err(|_| DAMAGED.into())
}

impl Disk {
    fn read(root: &Path, expected: Option<&str>) -> Result<Self, String> {
        let dir = directory(root.join("macros"))?;
        let path = dir.join("library.json");
        let (bytes, revision) = if path.try_exists().map_err(|_| DAMAGED)? {
            let bytes = storage::read(&path, usize::MAX).map_err(|_| DAMAGED)?;
            let revision = digest(&bytes);
            (bytes, revision)
        } else {
            (vec![], String::new())
        };
        if expected.is_some_and(|s| s != revision) {
            return Err(CONFLICT.into());
        }
        Ok(Self {
            dir,
            bytes,
            revision,
        })
    }

    fn parse(&self) -> Result<Value, String> {
        if self.revision.is_empty() {
            references::decode(json!({"version":1,"items":[]}), "")
        } else {
            references::decode(decode(&self.bytes)?, &self.revision)
        }
    }

    fn snapshot(&self, reason: &str) -> Result<Snapshot, String> {
        let dir = directory(self.dir.join("versions")).map_err(|_| BACKUP)?;
        // Reserve the new copy even if the clock moved backwards. The oldest
        // version may be the one being restored, so only plan its removal.
        let mut count = 1;
        let mut used = self.bytes.len() as u64;
        let mut expired = Vec::new();
        for v in versions(&dir)? {
            used = used.saturating_add(v.bytes);
            count += 1;
            if count > MAX_COPIES || used > MAX_BYTES {
                expired.push(dir.join(v.id));
            }
        }
        let path = dir.join(format!(
            "{}-{reason}-{}.json",
            storage::unique(),
            self.revision
        ));
        storage::write(&path, &self.bytes).map_err(|_| BACKUP)?;
        Ok(Snapshot { path, expired })
    }
}

struct Version {
    id: String,
    time: u128,
    reason: String,
    hash: String,
    bytes: u64,
}

impl Version {
    fn parse(id: &str, bytes: u64) -> Option<Self> {
        let mut parts = id.strip_suffix(".json")?.split('-');
        let time = u128::from_str_radix(parts.next()?, 16).ok()?;
        if time / 1_000_000 > u64::MAX as u128 {
            return None;
        }
        u32::from_str_radix(parts.next()?, 16).ok()?;
        u64::from_str_radix(parts.next()?, 16).ok()?;
        let reason = parts.next()?;
        let hash = parts.next()?;
        if !matches!(reason, "auto" | "delete" | "bulk" | "restore" | "draft")
            || parts.next().is_some()
            || hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Self {
            id: id.into(),
            time,
            reason: reason.into(),
            hash: hash.into(),
            bytes,
        })
    }
}

fn versions(dir: &Path) -> Result<Vec<Version>, String> {
    let mut result = vec![];
    for entry in fs::read_dir(dir).map_err(|_| BACKUP)? {
        let entry = entry.map_err(|_| BACKUP)?;
        if !entry.file_type().map_err(|_| BACKUP)?.is_file() {
            continue;
        }
        if let Some(v) = Version::parse(
            &entry.file_name().to_string_lossy(),
            entry.metadata().map_err(|_| BACKUP)?.len(),
        ) {
            result.push(v);
        }
    }
    result.sort_by_key(|v| std::cmp::Reverse(v.time));
    Ok(result)
}

// A conflict backup is a recoverable history entry, never a publication.
// It must work even if the competing library is no longer readable.
pub(super) fn backup_draft(root: &Path, lib: &Value, shared: &Value) -> Result<Value, String> {
    validate(lib)?;
    let bytes = references::draft(lib, shared)?;
    let draft = Disk {
        dir: directory(root.join("macros"))?,
        revision: digest(&bytes),
        bytes,
    };
    let dir = directory(draft.dir.join("versions")).map_err(|_| BACKUP)?;
    // A lost reply or an unreadable external file may lead to a retry.
    // Reuse an identical, intact copy instead of rotating history again.
    if let Some(last) = versions(&dir)?.first()
        && last.reason == "draft"
        && last.hash == draft.revision
        && storage::read(&dir.join(&last.id), draft.bytes.len()).is_ok_and(|b| b == draft.bytes)
    {
        return Ok(json!({"id":last.id}));
    }
    let snapshot = draft.snapshot("draft")?;
    for path in snapshot.expired {
        remove_version(&path);
    }
    Ok(json!({"id":snapshot.path.file_name().unwrap().to_string_lossy()}))
}

// A conflict probe must not change the active book, permissions, startup
// state or scheduler while the editor still owns an unsaved revision.
pub(super) fn revision(root: &Path) -> Result<Value, String> {
    let disk = Disk::read(root, None)?;
    Ok(json!({"revision":disk.revision}))
}

/// Read the reviewed revision without changing the live book, permissions
/// or startup gate. Only the local editor needs access to the original.
pub(crate) fn assistance_item(
    root: &Path,
    working: &Value,
    adopting: bool,
) -> Result<Value, String> {
    let disk = Disk::read(root, Some(working["revision"].as_str().ok_or(CONFLICT)?))?;
    let lib = disk.parse()?;
    validate(&lib)?;
    let mut lib = references::projection(lib);
    let items = lib["items"].as_array_mut().ok_or(DAMAGED)?;
    let current: HashMap<_, _> = items
        .iter()
        .enumerate()
        .filter(|(_, m)| m["kind"] == "macro")
        .map(|(i, m)| (m["id"].as_str().unwrap().to_owned(), i))
        .collect();
    let index = *current
        .get(working["macroId"].as_str().ok_or(CONFLICT)?)
        .ok_or(CONFLICT)?;
    if adopting
        && (triggered(&items[index]) || !triggered_callers(items, &current, vec![index]).is_empty())
    {
        return Err("请先关闭本宏和调用方的自动触发，再应用建议。".into());
    }
    Ok(items.swap_remove(index))
}

pub(super) fn list(root: &Path) -> Result<Value, String> {
    let disk = Disk::read(root, None)?;
    let dir = directory(disk.dir.join("versions"))?;
    let entries: Vec<_> = versions(&dir)?
        .into_iter()
        .take(MAX_COPIES)
        .map(|v| json!({"id":v.id,"time":v.time/1_000_000,"reason":v.reason,"bytes":v.bytes}))
        .collect();
    Ok(json!({"revision":disk.revision,"versions":entries}))
}

// 每次只解码一份保留版本。超过正常留存预算或有一份无法核对时，
// 调用方仍可报告当前用量，但不能把其余文件推断成可清理。
pub(super) fn visit_history(
    root: &Path,
    mut visit: impl FnMut(&Value, bool),
) -> Result<(), String> {
    let dir = directory(directory(root.join("macros"))?.join("versions"))?;
    let entries = versions(&dir)?;
    if entries.len() > MAX_COPIES {
        return Err(UNAVAILABLE.into());
    }
    let mut budget = MAX_BYTES;
    for entry in entries {
        budget = budget.checked_sub(entry.bytes).ok_or(UNAVAILABLE)?;
        let copy = version(root, &json!({"id":entry.id}))?;
        visit(&copy, entry.reason == "draft");
    }
    Ok(())
}

fn version(root: &Path, params: &Value) -> Result<Value, String> {
    let dir = directory(directory(root.join("macros"))?.join("versions"))?;
    let id = params["id"].as_str().ok_or(UNAVAILABLE)?;
    let v = Version::parse(id, 0).ok_or(UNAVAILABLE)?;
    let bytes = storage::read(&dir.join(id), usize::MAX).map_err(|_| UNAVAILABLE)?;
    if digest(&bytes) != v.hash {
        return Err(UNAVAILABLE.into());
    }
    let lib = decode(&bytes)
        .and_then(|lib| references::decode(lib, &v.hash))
        .map_err(|_| UNAVAILABLE)?;
    validate(&lib).map_err(|_| UNAVAILABLE)?;
    Ok(lib)
}

pub(super) fn preview(root: &Path, params: &Value) -> Result<Value, String> {
    let copy = version(root, params)?;
    if params.get("item").is_none() {
        return Ok(references::projection(copy));
    }
    let disk = Disk::read(root, Some(params["revision"].as_str().ok_or(CONFLICT)?))?;
    let mut lib = disk.parse()?;
    validate(&lib)?;
    let plan = recover(&mut lib, &copy, params)?;
    validate(&lib)?;
    Ok(plan)
}

// Only executable steps are edges. A disabled group, a tool's JSON arguments
// and the source ID on an expanded inline action are not live dependencies.
fn calls(steps: &Value) -> Vec<String> {
    let mut ids = vec![];
    references::calls(steps, false, &mut |node, disabled| {
        if !disabled {
            ids.push(node["macroId"].as_str().unwrap().to_owned());
        }
    });
    ids
}

// Preview and publication use the same merge. Both inputs were validated.
fn recover(lib: &mut Value, copy: &Value, params: &Value) -> Result<Value, String> {
    let id = key(&params["item"])?;
    let original = lib.clone();
    let mut renamed = HashMap::new();
    let items = lib["items"].as_array_mut().unwrap();
    let index = |items: &[Value]| -> HashMap<String, usize> {
        items
            .iter()
            .enumerate()
            .map(|(i, m)| (m["id"].as_str().unwrap().into(), i))
            .collect()
    };
    let mut current = index(items);
    let prior = copy["items"].as_array().unwrap();
    let backup = index(prior);
    let mut item = prior[*backup.get(id).ok_or(UNAVAILABLE)?].clone();
    let replace = params["replace"] == true;
    if replace != current.contains_key(id) {
        return Err("项目已存在或已移除，请重新选择找回或回退。".into());
    }
    if let Some(&i) = current.get(id) {
        if items[i]["kind"] != "macro" || item["kind"] != "macro" {
            return Err("只能单独回退同一标识的宏。".into());
        }
        // Keep the current placement, even if the old folder still exists.
        if let Some(parent) = items[i].get("parent") {
            item["parent"] = parent.clone();
        } else {
            item.as_object_mut().unwrap().remove("parent");
        }
        items[i] = item;
    } else {
        current.insert(id.into(), items.len());
        items.push(item);
    }

    // Follow existing callees in their present form. Fill gaps only, including
    // nested dependencies. A missing target in both versions remains a draft.
    let target = current[id];
    let mut restored = vec![target];
    let mut pending = vec![target];
    let mut seen = HashSet::from([id.to_owned()]);
    let mut missing = vec![];
    let mut reused = vec![];
    while let Some(i) = pending.pop() {
        if items[i]["kind"] != "macro" {
            continue;
        }
        for child in calls(&items[i]["steps"]) {
            if !seen.insert(child.clone()) {
                continue;
            }
            if let Some(&j) = current.get(&child) {
                if items[j]["kind"] == "macro" {
                    pending.push(j);
                    reused.push(child);
                } else {
                    missing.push(child);
                }
            } else if let Some(&j) = backup.get(&child).filter(|&&j| prior[j]["kind"] == "macro") {
                restored.push(items.len());
                pending.push(items.len());
                current.insert(child, items.len());
                items.push(prior[j].clone());
            } else {
                missing.push(child);
            }
        }
    }
    let mut unresolved = HashSet::new();
    for &i in &restored {
        references::restore_item(
            &original,
            copy,
            &mut items[i],
            &mut renamed,
            &params["sharedMapping"],
            &mut unresolved,
        )?;
        if let Some(parent) = items[i]["parent"].as_str()
            && current
                .get(parent)
                .is_none_or(|&j| items[j]["kind"] != "folder")
        {
            items[i]["parent"] = Value::Null;
        }
        disable_triggers(&mut items[i]);
    }

    if !unresolved.is_empty() {
        let mut names: Vec<_> = unresolved.into_iter().collect();
        names.sort();
        return Ok(json!({"unresolved":names,"sharedIds":original["bindings"]["shared"]}));
    }
    // Include both disappearing and new references. Unrelated timers may
    // keep updating other session values while the preview is visible.
    let shared_keys: std::collections::BTreeSet<_> = restored
        .iter()
        .flat_map(|&i| original["items"].get(i).into_iter().chain([&items[i]]))
        .flat_map(super::shared_links::links)
        .map(|link| link.name)
        .collect();
    let related = references::related(&original, items, &restored);
    let mut also = restored[1..].to_vec();
    if items[target]["kind"] == "macro" {
        let paused = triggered_callers(items, &current, restored);
        for &i in &paused {
            disable_triggers(&mut items[i]);
        }
        also.extend(paused);
    }
    let also: Vec<_> = also.iter().map(|&j| &items[j]).collect();
    let unchanged = replace && original["items"][target] == items[target];
    let mut plan = json!({"item":items[target],"also":also,"missing":missing,"reused":reused,"unchanged":unchanged,
        "renamed":renamed,"related":related,"sharedKeys":shared_keys});
    references::finish_restore(&original, copy, lib)?;
    plan["sharedIds"] = lib["bindings"]["shared"].clone();
    Ok(plan)
}

fn triggered(item: &Value) -> bool {
    item["triggers"]
        .as_array()
        .is_some_and(|ts| ts.iter().any(|t| t["enabled"] == true))
}

// A caller could otherwise run restored or suggested code immediately.
fn triggered_callers(
    items: &[Value],
    current: &HashMap<String, usize>,
    mut pending: Vec<usize>,
) -> Vec<usize> {
    let mut callers: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, owner) in items
        .iter()
        .enumerate()
        .filter(|(_, m)| m["kind"] == "macro")
    {
        for child in calls(&owner["steps"]) {
            if let Some(&j) = current.get(&child) {
                callers.entry(j).or_default().push(i);
            }
        }
    }
    let mut paused = vec![];
    let mut affected: HashSet<_> = pending.iter().copied().collect();
    while let Some(i) = pending.pop() {
        for &j in callers.get(&i).into_iter().flatten() {
            if affected.insert(j) {
                pending.push(j);
                if triggered(&items[j]) {
                    paused.push(j);
                }
            }
        }
    }
    paused
}

fn patch(lib: &mut Value, changes: &Value) -> Result<(), String> {
    let mut updates = HashMap::new();
    for item in changes.as_array().ok_or(DAMAGED)? {
        if updates.insert(key(&item["id"])?, item).is_some() {
            return Err(DAMAGED.into());
        }
    }
    for old in lib["items"].as_array_mut().ok_or(DAMAGED)? {
        if let Some(item) = updates.remove(key(&old["id"])?) {
            if old["kind"] != item["kind"] {
                return Err(DAMAGED.into());
            }
            *old = item.clone();
        }
    }
    if !updates.is_empty() {
        return Err(CONFLICT.into());
    }
    Ok(())
}

// A digest is only trusted after this host validated the corresponding file.
// Always hash the file again before writing, even for single-macro changes.
#[derive(Default)]
pub(super) struct Book {
    verified: String,
    resolved: Option<Arc<Value>>,
    // The lowered tree is immutable. Old revisions live only as long as
    // their running roots or asynchronous children still reference them.
    program: Option<Arc<Value>>,
    automatic: Option<Instant>,
}

type Loaded = Result<(Value, Vec<Binding>), String>;

impl Book {
    pub(super) fn snapshot_before_edit(&self) -> Option<Arc<Value>> {
        self.resolved.clone()
    }
    pub(super) fn current(&self) -> Option<&Value> {
        self.resolved.as_deref()
    }

    pub(super) fn revision(&self) -> &str {
        &self.verified
    }

    fn verified(&mut self, revision: String) {
        if self.verified != revision {
            self.program = None;
            self.resolved = None;
            self.verified = revision;
        }
    }

    fn resolve(&mut self, disk: &Disk) -> Result<Arc<Value>, String> {
        if disk.revision == self.verified
            && let Some(lib) = &self.resolved
        {
            return Ok(Arc::clone(lib));
        }
        let lib = Arc::new(disk.parse()?);
        validate(&lib)?;
        // Never coalesce the first pre-migration backup of an external library.
        self.automatic = None;
        self.verified(disk.revision.clone());
        self.resolved = Some(Arc::clone(&lib));
        Ok(lib)
    }

    pub(super) fn latest(root: &Path) -> Result<Arc<Value>, String> {
        let disk = Disk::read(root, None)?;
        Self::default().resolve(&disk)
    }

    pub(super) fn program(&mut self, root: &Path, expected: &str) -> Result<Arc<Value>, String> {
        // Even a cache hit rechecks the file contents: timestamps and lengths
        // alone cannot distinguish an external edit from the saved version.
        let disk = Disk::read(root, Some(expected))?;
        if self.verified == disk.revision
            && let Some(program) = &self.program
        {
            return Ok(Arc::clone(program));
        }
        let lib = self.resolve(&disk)?.as_ref().clone();
        let program = Arc::new(super::inline::snapshot(references::projection(lib))?);
        self.verified(disk.revision);
        self.program = Some(Arc::clone(&program));
        Ok(program)
    }

    pub(super) fn open(&mut self, root: &Path, expected: Option<&str>) -> Loaded {
        let disk = Disk::read(root, expected)?;
        let lib = self.resolve(&disk)?.as_ref().clone();
        let bindings = validate(&lib)?;
        self.verified(disk.revision.clone());
        let mut result = json!({"revision":disk.revision});
        if disk.revision.is_empty()
            && disk.dir.join("versions").is_dir()
            && list(root).is_ok_and(|v| v["versions"][0].is_object())
        {
            result["recoverable"] = json!(true);
        }
        result["referenceVersion"] = json!(2);
        result["sharedIds"] = lib["bindings"]["shared"].clone();
        result["library"] = references::projection(lib);
        Ok((result, bindings))
    }

    pub(super) fn save(&mut self, write: &mut Write, root: &Path, params: &Value) -> Loaded {
        let expected = params["revision"].as_str().ok_or(CONFLICT)?;
        let disk = Disk::read(root, Some(expected))?;
        let current = self.resolve(&disk)?;
        let mut lib = match (params.get("library"), params.get("updates")) {
            (Some(lib), None) => lib.clone(),
            (None, Some(changes)) if params.get("renameShared").is_none() => {
                let mut merged = current.as_ref().clone();
                patch(&mut merged, changes)?;
                merged
            }
            _ => return Err(DAMAGED.into()),
        };
        super::triggers::check_dates(&current, &validate(&lib)?)?;
        references::prepare(&current, &mut lib, params.get("renameShared"))?;
        let reason = match params.get("checkpoint").and_then(Value::as_str) {
            Some("delete") => "delete",
            Some("bulk") => "bulk",
            _ if references::has_symbols(&lib) && !references::has_symbols(&current) => "bulk",
            _ => "auto",
        };
        self.commit(
            write,
            disk,
            &lib,
            reason,
            if params.get("renameShared").is_some() {
                "session"
            } else {
                ""
            },
        )
    }

    pub(super) fn restore(
        &mut self,
        write: &mut Write,
        shared: &super::Shared,
        root: &Path,
        params: &Value,
    ) -> Loaded {
        let disk = Disk::read(root, Some(params["revision"].as_str().ok_or(CONFLICT)?))?;
        let mut copy = version(root, params)?;
        let present = disk.parse().and_then(|lib| validate(&lib).map(|_| lib));
        if params.get("item").is_some() {
            let mut lib = present?;
            let mut plan = recover(&mut lib, &copy, params)?;
            if plan.get("unresolved").is_some() {
                return Err("历史共享变量身份不明，请先选择绑定再恢复。".into());
            }
            let (saved, bindings) =
                shared.with_restore_versions(&plan["sharedKeys"], params, || {
                    self.commit(write, disk, &lib, "restore", "")
                })?;
            plan["revision"] = saved["revision"].clone();
            Ok((plan, bindings))
        } else {
            if params.get("replace").is_some() {
                return Err(UNAVAILABLE.into());
            }
            for item in copy["items"].as_array_mut().unwrap() {
                disable_triggers(item)
            }
            references::refresh(&mut copy)?;
            let mut result = if present.is_err() {
                // Preserve the original separately. It is not a usable version.
                let name = format!("library-damaged-{}.json", storage::unique());
                storage::write(&disk.dir.join(&name), &disk.bytes).map_err(|_| BACKUP)?;
                let mut saved = self.commit(write, disk, &copy, "damaged", &name)?;
                saved.0["preserved"] = json!(name);
                saved
            } else {
                self.commit(write, disk, &copy, "restore", "")?
            };
            result.0["library"] = references::projection(copy);
            Ok(result)
        }
    }

    fn commit(
        &mut self,
        write: &mut Write,
        disk: Disk,
        lib: &Value,
        reason: &str,
        reference: &str,
    ) -> Loaded {
        let bindings = validate(lib)?;
        let data = references::encode(lib)?;
        let due = self.automatic.is_none_or(|last| last.elapsed() >= PERIOD);
        let checkpoint = data != disk.bytes
            && !disk.revision.is_empty()
            && reason != "damaged"
            && (reason != "auto" || due);
        let snapshot = checkpoint.then(|| disk.snapshot(reason)).transpose()?;
        let revision = match write.publish(
            &Library(&disk.dir),
            "library",
            &disk.revision,
            &data,
            reference,
            CONFLICT,
        ) {
            Ok(revision) => revision,
            Err(e) => {
                if let Some(snapshot) = snapshot {
                    remove_version(&snapshot.path);
                }
                return Err(if e == CONFLICT { e } else { WRITE_ERROR.into() });
            }
        };
        if let Some(snapshot) = snapshot {
            self.automatic = Some(Instant::now());
            for path in snapshot.expired {
                remove_version(&path);
            }
        }
        self.verified(revision);
        self.resolved = Some(Arc::new(lib.clone()));
        Ok((
            json!({"revision":self.verified,"sharedIds":lib["bindings"]["shared"]}),
            bindings,
        ))
    }
}

/// Reuse the validated immutable revision. Loading the library here does
/// not run startup hooks, schedule triggers or grant access. A restore can
/// always rebuild the full library, including a partial item recovery.
pub(crate) fn status(root: &Path, params: &Value) -> Result<Value, String> {
    let dir = directory(root.join("macros"))?;
    receipts::status(&Library(&dir), params, |commit| {
        let (mut value, _) = Book::default().open(root, Some(commit.revision))?;
        if commit.method != "macro.restore" {
            value.as_object_mut().unwrap().remove("library");
        }
        if commit.reference == "session" {
            value["requiresReload"] = json!(true);
        } else if commit.reference.starts_with("library-damaged-") {
            value["preserved"] = json!(commit.reference);
        }
        Ok(value)
    })
}

fn disable_triggers(item: &mut Value) {
    if let Some(list) = item.get_mut("triggers").and_then(Value::as_array_mut) {
        for t in list {
            t["enabled"] = json!(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macro_engine::Shared;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let root = std::env::temp_dir().join(storage::unique());
            fs::create_dir(&root).unwrap();
            Self(dunce::canonicalize(root).unwrap())
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn fixture() -> Value {
        json!({"version":1,"items":[{"id":"f","kind":"folder","name":"分类"},
        {"id":"m","kind":"macro","name":"测试","steps":[],"parent":"f","triggers":[
            {"id":"t","kind":"interval","seconds":60,"enabled":true}
        ]}]})
    }

    #[test]
    fn windows_utf8_bom_library_preserves_original_revision_and_image_in_history() {
        let root = &Temp::new().0;
        let dir = directory(root.join("macros")).unwrap();
        let path = dir.join("library.json");
        let mut original = fixture();
        original["items"][1]["steps"] = json!([{
            "id":"s","kind":"tool","plugin":"rmt-vision","server":"vision","rawName":"find_image",
            "args":{"template_path":"旧图.png"}
        }]);
        let bytes = format!("\u{feff}{original}").into_bytes();
        fs::write(&path, &bytes).unwrap();
        let mut book = Book::default();
        let opened = book.open(root, None).unwrap().0;
        assert_eq!(opened["revision"], digest(&bytes));
        assert_eq!(opened["library"], original);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let mut update = original["items"][1].clone();
        update["steps"][0]["args"]["template_path"] = json!("新图.png");
        book.save(
            &mut Default::default(),
            root,
            &json!({
                "revision":opened["revision"],"updates":[update],"checkpoint":"bulk"
            }),
        )
        .unwrap();
        let history = list(root).unwrap();
        let prior = &history["versions"][0];
        assert_eq!(
            fs::read(dir.join("versions").join(prior["id"].as_str().unwrap())).unwrap(),
            bytes
        );
        assert_eq!(preview(root, prior).unwrap(), original);
    }

    #[test]
    fn legacy_identity_survives_a_restart_and_partial_restore_with_a_live_reader() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let lib = json!({"version":1,"items":[
            {"kind":"macro","id":"a","name":"更新","steps":[
                {"id":"w","kind":"variable","op":"set","scope":"shared","name":"总额","value":100}]},
            {"kind":"macro","id":"b","name":"汇报","steps":[
                {"id":"r","kind":"return","value":{"$var":"共享.总额"}}]},
            {"kind":"macro","id":"c","name":"上游","steps":[
                {"id":"s","kind":"call","macroId":"b","args":{}}]},
            {"kind":"macro","id":"off","name":"禁用","steps":[
                {"id":"s","kind":"call","macroId":"b","args":{},"disabled":true}]}
        ]});
        let dir = directory(root.join("macros")).unwrap();
        let path = dir.join("library.json");
        let bytes = serde_json::to_vec_pretty(&lib).unwrap();
        fs::write(&path, &bytes).unwrap();
        let opened = book.open(root, None).unwrap().0;
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let mut next = lib.clone();
        next["items"][0]["steps"][0]["name"] = json!("报销总额");
        let mut req = json!({"revision":opened["revision"],"checkpoint":"bulk","library":next,
            "renameShared":{"from":"总额","to":"报销总额"}});
        assert!(book.save(&mut Default::default(), root, &req).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        req["library"]["items"][1]["steps"][0]["value"]["$var"] = json!("共享.报销总额");
        let saved = book.save(&mut Default::default(), root, &req).unwrap().0;
        let old = list(root).unwrap()["versions"][0]["id"].clone();
        assert_eq!(
            fs::read(dir.join("versions").join(old.as_str().unwrap())).unwrap(),
            bytes
        );
        assert_eq!(opened["sharedIds"]["总额"], saved["sharedIds"]["报销总额"]);
        let mut book = Book::default();
        let mut edit = req["library"]["items"][0].clone();
        edit["steps"][0]["value"] = json!(99);
        let updated = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":saved["revision"],"updates":[edit]}),
            )
            .unwrap()
            .0;
        let mut query = json!({"id":old,"revision":updated["revision"],"item":"a","replace":true});
        let preview = preview(root, &query).unwrap();
        assert_eq!(preview["related"], json!(["b", "c"]));
        assert_eq!(preview["renamed"], json!({"总额":"报销总额"}));
        assert_eq!(preview["item"]["steps"][0]["value"], 100);
        let shared = Shared::default();
        let prior = fs::read(&path).unwrap();
        query["sharedVersions"] = shared.restore_versions(&preview["sharedKeys"]).unwrap();
        shared
            .handle(&json!({"op":"set","name":"报销总额","value":80}))
            .unwrap();
        assert!(
            book.restore(&mut Default::default(), &shared, root, &query)
                .err()
                .unwrap()
                .contains("已变化")
        );
        assert_eq!(fs::read(&path).unwrap(), prior);
        query["sharedVersions"] = shared.restore_versions(&preview["sharedKeys"]).unwrap();
        shared
            .handle(&json!({"op":"set","name":"无关","value":0}))
            .unwrap();
        let restored = book
            .restore(&mut Default::default(), &shared, root, &query)
            .unwrap()
            .0;
        assert_eq!(
            shared.handle(&json!({"op":"list"})).unwrap()["variables"]["报销总额"],
            "80"
        );
        assert_eq!(restored["item"], preview["item"]);
        assert_eq!(restored["sharedIds"], saved["sharedIds"]);
        assert_eq!(book.open(root, None).unwrap().0["library"], req["library"]);
    }

    #[test]
    fn sealed_sites_are_checked_before_lowering_and_disabled_triggers_are_reindexed() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let mut lib = fixture();
        let item = &mut lib["items"][1];
        item["action"] = json!({"enabled":true,"inputs":[{"name":"数量","type":"number"}],
            "presets":[{"name":"正常","args":{"数量":3}}]});
        item["triggers"][0]["args"] = json!({"数量":2});
        item["steps"] = json!([{"kind":"return","id":"r","value":{"$var":"参数.数量"}}]);
        let dir = directory(root.join("macros")).unwrap();
        let path = dir.join("library.json");
        fs::write(&path, serde_json::to_vec(&lib).unwrap()).unwrap();
        let opened = book.open(root, None).unwrap().0;
        let first = book
            .program(root, opened["revision"].as_str().unwrap())
            .unwrap();
        let saved = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":opened["revision"],"library":opened["library"]}),
            )
            .unwrap()
            .0;
        let mut disk = decode(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(disk["version"], 2);
        assert_eq!(disk["bindings"]["uses"]["m"].as_array().unwrap().len(), 3);
        let mut book = Book::default();
        let second = book
            .program(root, saved["revision"].as_str().unwrap())
            .unwrap();
        assert_eq!(first, second);
        let id = &list(root).unwrap()["versions"][0]["id"];
        let rolled = book
            .restore(
                &mut Default::default(),
                &Shared::default(),
                root,
                &json!({"id":id,"revision":saved["revision"]}),
            )
            .unwrap()
            .0;
        assert_eq!(
            rolled["library"]["items"][1]["triggers"][0]["enabled"],
            false
        );
        Book::default().open(root, None).unwrap();
        disk["items"][1]["action"]["inputs"][0]["id"] = json!("replacement");
        let bytes = serde_json::to_vec(&disk).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(book.program(root, &digest(&bytes)).is_err());
        assert!(book.open(root, None).is_err());
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn conflict_drafts_preserve_both_libraries_and_can_restore_one_macro() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let (initial, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":fixture()}),
            )
            .unwrap();
        let mut draft = fixture();
        draft["items"][1]["name"] = json!("本地");
        let mut external = fixture();
        external["items"][0]["name"] = json!("外部");
        let bytes = serde_json::to_vec_pretty(&external).unwrap();
        let file = root.join("macros/library.json");
        fs::write(&file, &bytes).unwrap();
        let stale = json!({"revision":initial["revision"],"library":draft});
        assert_eq!(
            book.save(&mut Default::default(), root, &stale)
                .err()
                .as_deref(),
            Some(CONFLICT)
        );
        let saved = backup_draft(root, &draft, &Value::Null).unwrap();
        assert_eq!(backup_draft(root, &draft, &Value::Null).unwrap(), saved);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(preview(root, &saved).unwrap(), draft);
        assert_eq!(list(root).unwrap()["versions"][0]["reason"], "draft");
        let (loaded, _) = book.open(root, None).unwrap();
        assert_eq!(loaded["library"], external);
        let params =
            json!({"revision":loaded["revision"],"id":saved["id"],"item":"m","replace":true});
        book.restore(&mut Default::default(), &Shared::default(), root, &params)
            .unwrap();
        let (restored, _) = book.open(root, None).unwrap();
        assert_eq!(restored["library"]["items"][0]["name"], "外部");
        assert_eq!(restored["library"]["items"][1]["name"], "本地");
        assert_eq!(
            restored["library"]["items"][1]["triggers"][0]["enabled"],
            false
        );

        fs::write(&file, b"!").unwrap();
        assert!(backup_draft(root, &json!({}), &Value::Null).is_err());
        let saved = backup_draft(root, &draft, &Value::Null).unwrap();
        assert_eq!(preview(root, &saved).unwrap(), draft);
        assert_eq!(fs::read(&file).unwrap(), b"!");
    }

    #[test]
    fn runs_share_one_lowered_revision_and_detect_external_edits_of_the_same_length() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let mut lib = fixture();
        lib["items"][1]["steps"] = json!([
            {"kind":"comment","id":"note","note":"editor only"},
            {"kind":"return","id":"result","value":1}
        ]);
        let (saved, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":lib}),
            )
            .unwrap();
        let revision = saved["revision"].as_str().unwrap();
        let first = book.program(root, revision).unwrap();
        let second = book.program(root, revision).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first["items"][1]["steps"][0]["value"], 1);
        assert_eq!(book.open(root, None).unwrap().0["library"], lib);
        assert!(Arc::ptr_eq(&first, &book.program(root, revision).unwrap()));
        lib["items"][1]["steps"][1]["value"] = json!(2);
        let (changed, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":revision,"library":lib}),
            )
            .unwrap();
        let revision = changed["revision"].as_str().unwrap();
        let next = book.program(root, revision).unwrap();
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(first["items"][1]["steps"][0]["value"], 1);
        assert_eq!(next["items"][1]["steps"][0]["value"], 2);
        let path = root.join("macros/library.json");
        let before = fs::metadata(&path).unwrap().len();
        lib["items"][1]["steps"][1]["value"] = json!(3);
        fs::write(&path, serde_json::to_vec(&lib).unwrap()).unwrap();
        assert_eq!(before, fs::metadata(&path).unwrap().len());
        assert_eq!(book.program(root, revision).unwrap_err(), CONFLICT);
    }

    #[test]
    fn edit_patches_are_atomic_and_backups_are_coalesced() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let lib = fixture();
        let (mut saved, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":lib}),
            )
            .unwrap();
        let mut edit = lib["items"][1].clone();
        for i in 0..3 {
            edit["steps"] = json!([{"kind":"comment","note":i.to_string(),"id":"note"}]);
            let params = json!({"revision":saved["revision"],"updates":[edit]});
            (saved, _) = book.save(&mut Default::default(), root, &params).unwrap();
            assert!(book.save(&mut Default::default(), root, &params).is_err());
        }
        let change = json!({"revision":saved["revision"],"updates":[edit],"checkpoint":"bulk"});
        // No-op does not rotate backups, even if requested explicitly.
        assert_eq!(
            book.save(&mut Default::default(), root, &change).unwrap().0,
            saved
        );
        assert_eq!(list(root).unwrap()["versions"].as_array().unwrap().len(), 1);
        for bad in [
            json!([edit, edit]),
            json!([{"id":"missing"}]),
            json!([{"id":"m","kind":"macro"}]),
        ] {
            assert!(
                book.save(
                    &mut Default::default(),
                    root,
                    &json!({"revision":saved["revision"],"updates":bad})
                )
                .is_err()
            );
        }
        let current = book.open(root, None).unwrap().0;
        assert_eq!(current["library"]["items"], json!([lib["items"][0], edit]));
        let version = &list(root).unwrap()["versions"][0];
        assert_eq!(preview(root, version).unwrap(), lib);
    }

    #[test]
    fn restore_checks_revision_disables_triggers_and_retains_damaged_original() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let (first, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":fixture()}),
            )
            .unwrap();
        let (last, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":first["revision"],"checkpoint":"delete",
            "library":{"version":1,"items":[]}}),
            )
            .unwrap();
        let v = &list(root).unwrap()["versions"][0];
        assert_eq!(v["reason"], "delete");
        assert_eq!(
            preview(root, v).unwrap()["items"][1]["triggers"][0]["enabled"],
            true
        );
        let mut params = json!({"id":v["id"],"revision":first["revision"],"item":"m"});
        assert!(
            book.restore(&mut Default::default(), &Shared::default(), root, &params)
                .is_err()
        );
        params["revision"] = last["revision"].clone();
        let (saved, bindings) = book
            .restore(&mut Default::default(), &Shared::default(), root, &params)
            .unwrap();
        assert!(bindings.is_empty());
        assert!(saved["item"]["parent"].is_null());
        assert_eq!(saved["item"]["triggers"][0]["enabled"], false);
        params["revision"] = saved["revision"].clone();
        assert!(
            book.restore(&mut Default::default(), &Shared::default(), root, &params)
                .is_err()
        );
        let dir = root.join("macros");
        fs::write(dir.join("library.json"), b"!").unwrap();
        let (restored, bindings) = book
            .restore(
                &mut Default::default(),
                &Shared::default(),
                root,
                &json!({"id":v["id"],"revision":digest(b"!")}),
            )
            .unwrap();
        assert!(bindings.is_empty());
        assert_eq!(
            fs::read(dir.join(restored["preserved"].as_str().unwrap())).unwrap(),
            b"!"
        );
        assert_eq!(
            restored["library"]["items"][1]["triggers"][0]["enabled"],
            false
        );
        assert_eq!(
            book.open(root, None).unwrap().0["library"],
            restored["library"]
        );
    }

    #[test]
    fn assistance_checks_live_revision_and_indirect_automatic_callers_without_writing() {
        let root = &Temp::new().0;
        let path = directory(root.join("macros")).unwrap().join("library.json");
        let call = |target: &str| json!({"kind":"call","id":target,"macroId":target,"args":{}});
        let mut lib = fixture();
        let items = lib["items"].as_array_mut().unwrap();
        items[1]["steps"] =
            json!([{"kind":"try","id":"try","body":[],"catch":[],"finally":[call("mid")]}]);
        items.push(json!({"id":"mid","kind":"macro","name":"中间","steps":[call("leaf")]}));
        items.push(json!({"id":"leaf","kind":"macro","name":"编辑","steps":[]}));
        items.push(json!({"id":"free","kind":"macro","name":"无关","steps":[]}));
        let bytes = serde_json::to_vec_pretty(&lib).unwrap();
        fs::write(&path, &bytes).unwrap();
        let mut book = Book::default();
        let opened = book.open(root, None).unwrap().0;
        let work = |id: &str| json!({"revision":opened["revision"],"macroId":id});
        assert_eq!(
            assistance_item(root, &work("leaf"), false).unwrap()["name"],
            "编辑"
        );
        for id in ["m", "mid", "leaf"] {
            assert!(
                assistance_item(root, &work(id), true)
                    .unwrap_err()
                    .contains("自动触发")
            );
        }
        assert!(assistance_item(root, &work("free"), true).is_ok());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        lib["items"][1]["triggers"][0]["enabled"] = json!(false);
        fs::write(&path, serde_json::to_vec(&lib).unwrap()).unwrap();
        assert!(assistance_item(root, &work("leaf"), true).is_err());
        let fresh = book.open(root, None).unwrap().0;
        assert!(
            assistance_item(
                root,
                &json!({"macroId":"leaf","revision":fresh["revision"]}),
                true
            )
            .is_ok()
        );
    }

    #[test]
    fn rollback_fills_missing_dependencies_and_stops_automatic_callers_only() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let call = |target: &str| json!({"kind":"call","id":target,"macroId":target,"args":{}});
        let timer = |id: &str| json!({"id":id,"enabled":true,"kind":"interval","seconds":60});
        let historical = json!({"version":1,"items":[
            {"id":"m","kind":"macro","name":"旧版","triggers":[timer("mt")],"steps":[
                {"id":"if","kind":"if","then":[call("a")],"else":[call("live")]},
                {"id":"g","kind":"group","title":"跳过","disabled":true,"body":[call("skip")]},
                {"id":"tool","kind":"tool","plugin":"x","server":"x","rawName":"x","args":call("skip")}
            ]},
            {"id":"live","kind":"macro","name":"旧的子宏","steps":[]},
            {"id":"a","kind":"macro","name":"找回甲","steps":[
                {"kind":"inline","id":"i","title":"内联","args":{},"body":[call("b")]}
            ]},
            {"id":"b","kind":"macro","name":"找回乙","triggers":[timer("bt")],"steps":[
                call("a"), call("unresolved")
            ]},
            {"id":"skip","kind":"macro","name":"无需找回","steps":[]}
        ]});
        let live = json!({"version":1,"items":[
            {"id":"f","kind":"folder","name":"当前文件夹"},
            {"id":"m","kind":"macro","parent":"f","name":"新版","steps":[]},
            {"id":"live","kind":"macro","name":"新子宏","steps":[{"kind":"return","id":"r"}]},
            {"id":"mid","kind":"macro","name":"中间宏","steps":[call("m")]},
            {"id":"top","kind":"macro","name":"定时调用","steps":[
                {"kind":"try","id":"t","body":[],"catch":[],"finally":[call("mid")]}
            ],"triggers":[timer("tt")]},
            {"id":"other","kind":"macro","name":"无关宏","steps":[
                {"kind":"call","id":"off","macroId":"a","args":{},"disabled":true}
            ],"triggers":[timer("ot")]}
        ]});
        let (first, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":historical}),
            )
            .unwrap();
        let (saved, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":first["revision"],"library":live}),
            )
            .unwrap();
        let v = &list(root).unwrap()["versions"][0];
        let mut params =
            json!({"revision":saved["revision"],"id":v["id"],"item":"m","replace":true});
        let plan = preview(root, &params).unwrap();
        assert_eq!(plan["item"]["name"], "旧版");
        assert_eq!(plan["item"]["parent"], "f");
        assert_eq!(plan["item"]["triggers"][0]["enabled"], false);
        assert_eq!(plan["missing"], json!(["unresolved"]));
        assert_eq!(plan["reused"], json!(["live"]));
        assert_eq!(plan["also"][0]["id"], "a");
        assert_eq!(plan["also"][1]["id"], "b");
        assert_eq!(plan["also"][1]["triggers"][0]["enabled"], false);
        assert_eq!(plan["also"][2]["id"], "top");
        assert_eq!(plan["also"][2]["triggers"][0]["enabled"], false);
        assert_eq!(book.open(root, None).unwrap().0["library"], live);
        let (mut rolled, bindings) = book
            .restore(&mut Default::default(), &Shared::default(), root, &params)
            .unwrap();
        assert_eq!(bindings.len(), 1);
        assert!(
            book.restore(&mut Default::default(), &Shared::default(), root, &params)
                .is_err()
        );
        assert!(preview(root, &params).is_err());
        params["revision"] = rolled["revision"].take();
        rolled.as_object_mut().unwrap().remove("revision");
        assert_eq!(rolled, plan);
        let items = &book.open(root, None).unwrap().0["library"]["items"];
        assert_eq!(items.as_array().unwrap().len(), 8);
        for i in [0, 2, 3, 5] {
            assert_eq!(items[i], live["items"][i]);
        }
        assert_eq!(items[4]["steps"], live["items"][4]["steps"]);
        let checkpoint = &list(root).unwrap()["versions"][0];
        assert_eq!(checkpoint["reason"], "restore");
        assert_eq!(preview(root, checkpoint).unwrap(), live);
        params["item"] = json!("skip");
        assert!(
            book.restore(&mut Default::default(), &Shared::default(), root, &params)
                .is_err()
        );
    }

    #[test]
    fn missing_library_and_tampered_version_never_overwrite_other_data() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        assert!(
            book.open(root, None)
                .unwrap()
                .0
                .get("recoverable")
                .is_none()
        );
        let (saved, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":fixture()}),
            )
            .unwrap();
        book.save(
            &mut Default::default(),
            root,
            &json!({"revision":saved["revision"],"library":{"version":1,"items":[]}}),
        )
        .unwrap();
        let file = root.join("macros/library.json");
        fs::remove_file(&file).unwrap();
        let open = book.open(root, None).unwrap().0;
        assert_eq!(open["recoverable"], true);
        assert_eq!(open["revision"], "");
        let id = list(root).unwrap()["versions"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let params = json!({"revision":"","id":id});
        let old = preview(root, &params).unwrap();
        assert_eq!(old, fixture());
        let path = root.join("macros/versions").join(&id);
        fs::write(&path, br#"{"version":1,"items":[]}"#).unwrap();
        assert!(
            book.restore(&mut Default::default(), &Shared::default(), root, &params)
                .is_err()
        );
        assert!(!file.exists());
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let (restored, triggers) = book
            .restore(&mut Default::default(), &Shared::default(), root, &params)
            .unwrap();
        assert!(triggers.is_empty());
        assert_eq!(
            restored["library"]["items"][1]["triggers"][0]["enabled"],
            false
        );
        assert!(
            book.open(root, None)
                .unwrap()
                .0
                .get("recoverable")
                .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    fn failed_restore_preserves_full_history_and_allows_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let root = &Temp::new().0;
        let mut book = Book::default();
        let mut lib = fixture();
        let mut revision = json!("");
        for n in 0..=MAX_COPIES {
            lib["items"][0]["name"] = json!(n.to_string());
            let params = json!({"library":lib,"revision":revision,"checkpoint":"bulk"});
            revision =
                book.save(&mut Default::default(), root, &params).unwrap().0["revision"].take();
        }
        let before = list(root).unwrap();
        let oldest = before["versions"].as_array().unwrap().last().unwrap();
        let restore = json!({"revision":revision,"id":oldest["id"]});
        let expected = preview(root, &restore).unwrap();
        let last = book.automatic;
        let hold = |path: PathBuf| {
            fs::File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .open(path)
                .unwrap()
        };
        let lock = hold(root.join("macros/library.json"));
        for _ in 0..2 {
            assert_eq!(
                book.restore(&mut Default::default(), &Shared::default(), root, &restore)
                    .err()
                    .as_deref(),
                Some(WRITE_ERROR)
            );
            assert_eq!(book.automatic, last);
            assert_eq!(list(root).unwrap(), before);
            assert_eq!(preview(root, &restore).unwrap(), expected);
            assert_eq!(book.open(root, None).unwrap().0["library"], lib);
        }
        drop(lock);
        // If an old backup is busy, the successful restore must still be
        // acknowledged. The next checkpoint should reclaim the extra copy.
        let dir = root.join("macros/versions");
        let old = hold(dir.join(oldest["id"].as_str().unwrap()));
        let (restored, _) = book
            .restore(&mut Default::default(), &Shared::default(), root, &restore)
            .unwrap();
        assert_eq!(restored["library"]["items"][0], expected["items"][0]);
        assert_eq!(versions(&dir).unwrap().len(), MAX_COPIES + 1);
        assert_eq!(
            preview(root, &list(root).unwrap()["versions"][0]).unwrap(),
            lib
        );
        drop(old);
        let save = json!({"revision":restored["revision"],"library":lib,"checkpoint":"bulk"});
        book.save(&mut Default::default(), root, &save).unwrap();
        assert_eq!(versions(&dir).unwrap().len(), MAX_COPIES);
    }

    #[test]
    fn backup_failure_stops_deletion_and_pruning_ignores_other_files() {
        let root = &Temp::new().0;
        let mut book = Book::default();
        let (mut saved, _) = book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":fixture()}),
            )
            .unwrap();
        let dir = root.join("macros/versions");
        fs::write(&dir, b"unrelated").unwrap();
        let mut lib = fixture();
        lib["items"].as_array_mut().unwrap().pop();
        assert!(
            book.save(
                &mut Default::default(),
                root,
                &json!({"revision":saved["revision"],"library":lib,"checkpoint":"delete"})
            )
            .is_err()
        );
        assert_eq!(book.open(root, None).unwrap().0["library"], fixture());
        fs::remove_file(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("other.json"), b"unrelated").unwrap();
        for i in 0..MAX_COPIES + 3 {
            lib["items"][0]["name"] = json!(i.to_string());
            (saved, _) = book
                .save(
                    &mut Default::default(),
                    root,
                    &json!({"revision":saved["revision"],"library":lib,"checkpoint":"bulk"}),
                )
                .unwrap();
        }
        assert_eq!(versions(&dir).unwrap().len(), MAX_COPIES);
        assert_eq!(fs::read(dir.join("other.json")).unwrap(), b"unrelated");
        let v = &list(root).unwrap()["versions"][0];
        let id = v["id"].as_str().unwrap();
        assert!(preview(root, &json!({"id":format!("../{id}")})).is_err());
        fs::write(dir.join(id), b"{}").unwrap();
        assert!(preview(root, v).is_err());
    }
}
