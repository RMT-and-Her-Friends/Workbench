//! Local, data-only packages. Never use a filename supplied by an archive.
//! Decoding is off the macro scheduler. Nothing is written by preview.
use super::{CONFLICT, Manager, library::Book, references, shared_links};
use crate::plugins::digest;
use base64::{Engine, engine::general_purpose::STANDARD};
use rmt_runtime::storage;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool},
};

const INVALID: &str = "宏包格式无效，请重新导出。";
const LIMIT: &str = "宏包最多 32 MiB，最多附带 64 张图片，图片合计不超过 16 MiB。";
const CORRUPT: &str = "宏包图片不完整或校验失败，未导入。";
const DENIED: &str = "无法保存宏包、动作包或图片，请检查本地目录权限和磁盘空间。";
const STALE: &str = "宏包预览已过期，请重新选择文件。";
const MAX_PACKAGE: usize = 32 * 1024 * 1024;
const MAX_IMAGES: usize = 16 * 1024 * 1024;
const COUNT: usize = 64;
const FIXED_LIMIT: u64 = 256 * 1024 * 1024;

// 固定版本和导入批次共用配额。只枚举服务生成的目录和图片，不跟随外部路径。
fn image_usage(parent: &Path, mut visit: impl FnMut(PathBuf, bool)) -> Result<u64, String> {
    if !parent.try_exists().map_err(|_| DENIED)? {
        return Ok(0);
    }
    directory(parent)?;
    let mut total = 0u64;
    for entry in fs::read_dir(parent).map_err(|_| DENIED)? {
        let entry = entry.map_err(|_| DENIED)?;
        let name = entry.file_name();
        let Some(key) = name.to_str() else { continue };
        let hash = key.rsplit('-').next().unwrap_or_default();
        let fixed = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        let batch = key.split('-').count() == 3
            && key
                .split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_hexdigit()));
        if !fixed && !batch {
            continue;
        }
        if !entry.file_type().map_err(|_| DENIED)?.is_dir() {
            return Err(DENIED.into());
        }
        directory(&entry.path())?;
        for file in fs::read_dir(entry.path()).map_err(|_| DENIED)? {
            let file = file.map_err(|_| DENIED)?;
            let name = file.file_name();
            let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".png")) else {
                continue;
            };
            let index = stem.strip_prefix("linked-").unwrap_or(stem);
            if !index
                .parse::<usize>()
                .is_ok_and(|n| (1..=COUNT).contains(&n))
            {
                continue;
            }
            let info = fs::symlink_metadata(file.path()).map_err(|_| DENIED)?;
            if !info.is_file() {
                return Err(DENIED.into());
            }
            visit(
                file.path(),
                key.starts_with("linked-") || (batch && stem.starts_with("linked-")),
            );
            total = total.saturating_add(info.len());
        }
    }
    Ok(total)
}

#[derive(Clone, Default)]
pub(crate) struct Packages(Arc<Mutex<Option<Images>>>);

struct Images {
    ticket: String,
    dir: PathBuf,
    paths: Vec<PathBuf>,
    bytes: Vec<Vec<u8>>,
    revision: Option<String>,
}

fn check_items(items: &Value) -> Result<&[Value], String> {
    let items = items
        .as_array()
        .filter(|v| (1..=10000).contains(&v.len()))
        .ok_or(INVALID)?;
    for item in items {
        if let Some(rules) = item.get("triggers")
            && rules
                .as_array()
                .is_none_or(|v| v.iter().any(|t| t["enabled"] != false))
        {
            return Err("导入导出的触发器必须全部关闭。".into());
        }
    }
    Ok(items)
}

// Incoming IDs have already been remapped together in the editor. Validate
// both directions before merging: a new macro must not satisfy a dangling
// call in the existing library, even one stored in a disabled branch.
fn check_graph(current: &[Value], incoming: &[Value]) -> Result<(), String> {
    let mut macros = HashSet::new();
    let mut folders = HashSet::new();
    let mut names = HashSet::new();
    for item in current {
        names.insert((item["parent"].as_str(), item["name"].as_str()));
    }
    for item in incoming {
        let id = item["id"].as_str().ok_or(INVALID)?;
        match item["kind"].as_str() {
            Some("macro") => macros.insert(id),
            Some("folder") => folders.insert(id),
            _ => return Err(INVALID.into()),
        };
        if !names.insert((item["parent"].as_str(), item["name"].as_str())) {
            return Err("导入项目与同一文件夹中的项目重名，请重新核对导入预览。".into());
        }
    }
    for item in current.iter().filter(|m| m["kind"] == "macro") {
        let mut captured = false;
        references::calls(&item["steps"], false, &mut |node, _| {
            captured |= node["macroId"]
                .as_str()
                .is_some_and(|id| macros.contains(id));
        });
        if captured {
            return Err("导入的宏编号与当前宏库的调用冲突，请重新导入。".into());
        }
    }
    for item in incoming {
        if !item["parent"].is_null()
            && !item["parent"]
                .as_str()
                .is_some_and(|id| folders.contains(id))
        {
            return Err("宏包缺少上级文件夹，请重新导出。".into());
        }
        let mut external = false;
        references::calls(&item["steps"], false, &mut |node, _| {
            external |= node["macroId"]
                .as_str()
                .is_none_or(|id| !macros.contains(id));
        });
        if external {
            return Err("宏包缺少引用的宏，请重新导出完整依赖。".into());
        }
    }
    Ok(())
}

// Only the legacy preview can opt into sharing a name. Absence from the
// reservation list is not consent. Ignore unused reservations (for example,
// after selecting a subset of the converted macros).
fn reservations(current: &Value, incoming: &[Value], params: &Value) -> Result<Value, String> {
    fn names(list: &Value) -> Result<HashSet<&str>, &'static str> {
        list.as_array()
            .ok_or(INVALID)?
            .iter()
            .map(|v| v.as_str().ok_or(INVALID))
            .collect()
    }
    let reserved = names(&params["sharedNames"])?;
    let reuse = params
        .get("sharedReuse")
        .map(names)
        .transpose()?
        .unwrap_or_default();
    let mut used: BTreeSet<_> = incoming
        .iter()
        .flat_map(shared_links::links)
        .map(|l| l.name)
        .collect();
    for name in reuse {
        if reserved.contains(name) || !used.remove(name) {
            return Err(STALE.into());
        }
    }
    for name in &used {
        if !reserved.contains(name.as_str()) {
            return Err(STALE.into());
        }
        if current["sharedIds"].get(name).is_some() {
            return Err(format!(
                "共享变量名称已变化，当前宏库已有「{name}」，请重新核对导入预览。"
            ));
        }
    }
    Ok(json!(used))
}

fn strings<'a>(value: &'a Value, found: &mut HashSet<&'a str>) {
    match value {
        Value::String(s) => {
            found.insert(s);
        }
        Value::Array(a) => {
            for v in a {
                strings(v, found)
            }
        }
        Value::Object(m) => {
            for v in m.values() {
                strings(v, found)
            }
        }
        _ => {}
    }
}

fn directory(dir: &Path) -> Result<(), String> {
    if !dir.try_exists().map_err(|_| DENIED)? {
        fs::create_dir(dir).map_err(|_| DENIED)?;
    }
    if !dir.is_dir() || dunce::canonicalize(dir).as_deref().ok() != Some(dir) {
        return Err(DENIED.into());
    }
    Ok(())
}

// The UI supplies an action bundle, never a destination or an executable.
pub(crate) fn export_action(root: &Path, data: &Value) -> Result<Value, String> {
    let invalid = "请检查自定义动作及其依赖。";
    let items = data["items"].as_array().ok_or(invalid)?;
    if data["format"] != "rmt-workbench-action"
        || data["version"] != 1
        || items.iter().any(|item| {
            item["kind"] != "macro"
                || item
                    .get("triggers")
                    .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
        })
    {
        return Err(invalid.into());
    }
    let name = items
        .iter()
        .find(|m| m["id"] == data["root"])
        .and_then(|m| m["name"].as_str())
        .ok_or(invalid)?;
    write_bundle(root, name, "action", data)
}

// Both formats must fit the same import limit after UTF-8 serialization.
fn write_bundle(
    root: &Path,
    title: &str,
    extension: &str,
    bundle: &Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(bundle).map_err(|_| INVALID)?;
    if bytes.len() > MAX_PACKAGE {
        return Err("宏包或动作包不能超过 32 MiB，请减少内容后再导出。".into());
    }
    let slug: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        .take(40)
        .collect();
    let dir = root.join("exports");
    directory(&dir)?;
    let path = dir.join(format!("rmt-{slug}-{}.{extension}.json", storage::unique()));
    storage::write(&path, &bytes).map_err(|_| DENIED)?;
    Ok(json!({"path":path.to_string_lossy()}))
}

fn export(root: &Path, exchange: &Path, mut params: Value) -> Result<Value, String> {
    let expected = params["revision"].as_str().ok_or(CONFLICT)?;
    let (current, _) = Book::default().open(root, Some(expected))?;
    let mut bundle = params["bundle"].take();
    if bundle["format"] != "rmt-workbench-library"
        || bundle["version"] != 1
        || bundle["roots"].as_array().is_none_or(Vec::is_empty)
    {
        return Err(INVALID.into());
    }
    check_items(&bundle["items"])?;
    let paths = params["images"].as_array().ok_or(INVALID)?;
    if paths.len() > COUNT {
        return Err(LIMIT.into());
    }
    let mut images = Vec::new();
    if !paths.is_empty() {
        // Restrict file access to explicitly checked references from this
        // saved revision. No lookup is ever performed for an imported path.
        let mut selected = HashSet::new();
        let ids: HashSet<_> = bundle["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["id"].as_str())
            .collect();
        for item in current["library"]["items"].as_array().unwrap() {
            if item["id"].as_str().is_some_and(|id| ids.contains(id)) {
                strings(item, &mut selected)
            }
        }
        let cancelled = AtomicBool::new(false);
        let mut shared = HashSet::new();
        image_usage(&resource_dir(exchange)?, |path, linked| {
            if linked {
                shared.insert(path);
            }
        })?;
        let mut remaining = MAX_IMAGES;
        for (i, path) in paths.iter().enumerate() {
            let path = path
                .as_str()
                .filter(|p| selected.contains(*p))
                .ok_or(INVALID)?;
            let bytes = rmt_image::load(Path::new(path), &cancelled)
                .and_then(|p| p.clean_png(&cancelled))
                .map_err(|e| format!("第 {} 张图片无法打包。{e} 请检查文件或取消勾选。", i + 1))?;
            remaining = remaining.checked_sub(bytes.len()).ok_or(LIMIT)?;
            let mut resource = json!({"sha256":digest(&bytes),"png":STANDARD.encode(bytes)});
            if shared.contains(Path::new(path)) {
                resource["shared"] = json!(true);
            }
            images.push(resource);
        }
    }
    bundle["resources"] = Value::Array(images);
    write_bundle(
        exchange,
        bundle["name"].as_str().ok_or(INVALID)?,
        "macro",
        &bundle,
    )
}

// Shared inputs must be accessible to the selected recognition provider.
fn resource_dir(exchange: &Path) -> Result<PathBuf, String> {
    let parent = exchange.join("resources");
    rmt_local_path::validate_path(parent.to_str().ok_or(DENIED)?, true)
        .map_err(|_| "当前数据目录无法供图片插件读取，请选用不含隐藏目录的本地路径。")?;
    Ok(parent)
}

impl Packages {
    pub(crate) fn image_inventory(
        root: &Path,
        exchange: &Path,
        params: &Value,
    ) -> Result<Value, String> {
        let revision = params["revision"].as_str().ok_or(CONFLICT)?;
        let (current, _) = Book::default().open(root, Some(revision))?;
        let mut references = HashSet::new();
        strings(&current["library"]["items"], &mut references);
        let mut shared = Vec::new();
        let mut current_count = 0usize;
        let mut remaining = std::collections::HashMap::new();
        let used = image_usage(&resource_dir(exchange)?, |path, linked| {
            if path.to_str().is_some_and(|s| references.contains(s)) {
                current_count += 1;
                if linked {
                    shared.push(path);
                }
            } else {
                remaining.insert(path, 0u8);
            }
        })?;
        let complete = remaining.is_empty()
            || super::library::visit_history(root, |copy, draft| {
                let mut paths = HashSet::new();
                strings(copy, &mut paths);
                for path in paths {
                    if let Some(kind) = remaining.get_mut(Path::new(path)) {
                        *kind = (*kind).max(if draft { 1 } else { 2 });
                    }
                }
            })
            .is_ok();
        let count = |kind| remaining.values().filter(|&&value| value == kind).count();
        let mut usage = json!({"complete":complete,"current":current_count,"history":count(2),"draft":count(1)});
        if complete {
            usage["unmatched"] = json!(count(0));
        }
        if super::library::revision(root)?["revision"] != revision {
            return Err(CONFLICT.into());
        }
        Ok(json!({"used":used,"limit":FIXED_LIMIT,"shared":shared,"usage":usage}))
    }

    // 客户端只交付用户此次选中的图像，不按工作区传来的路径读取磁盘。
    pub(crate) fn prepare_version(
        &self,
        root: &Path,
        exchange: &Path,
        params: &Value,
    ) -> Result<Value, String> {
        let revision = params["revision"].as_str().ok_or(CONFLICT)?;
        Book::default().open(root, Some(revision))?;
        let png = params["png"].as_str().ok_or(CORRUPT)?;
        if png.len() > rmt_image::MAX_IMAGE.div_ceil(3) * 4 {
            return Err("固定版本仅支持不超过 3 MiB 的 PNG。".into());
        }
        let source = STANDARD.decode(png).map_err(|_| CORRUPT)?;
        let cancel = AtomicBool::new(false);
        let clean = rmt_image::decode_png(&source, &cancel)?.clean_png(&cancel)?;
        let hash = digest(&clean);
        let parent = resource_dir(exchange)?;
        let used = image_usage(&parent, |_, _| {})?;
        let name = if params["shared"] == true {
            format!("linked-{}-{hash}", storage::unique())
        } else {
            hash.clone()
        };
        let dir = parent.join(name);
        if !dir.try_exists().map_err(|_| DENIED)?
            && used.saturating_add(clean.len() as u64) > FIXED_LIMIT
        {
            return Err("固定图片版本合计超过 256 MiB。原版本仍保留。".into());
        }
        let path = dir.join("1.png");
        if path.as_os_str().len() > rmt_local_path::MAX_PATH {
            return Err(DENIED.into());
        }
        let ticket = rmt_runtime::token().map_err(|_| DENIED)?;
        let response = json!({"ticket":ticket,"path":path,"sha256":hash,"bytes":clean.len(),"used":used,"limit":FIXED_LIMIT});
        *self.0.lock().map_err(|_| STALE)? = Some(Images {
            ticket,
            dir,
            paths: vec![path],
            bytes: vec![clean],
            revision: Some(revision.into()),
        });
        Ok(response)
    }

    pub(crate) fn process(
        &self,
        root: &Path,
        exchange: &Path,
        params: Value,
        exporting: bool,
    ) -> Result<Value, String> {
        if exporting {
            return export(root, exchange, params);
        }
        let resources = params["resources"].as_array().ok_or(INVALID)?;
        if !(1..=COUNT).contains(&resources.len()) {
            return Err(LIMIT.into());
        }
        let ticket = storage::unique();
        let dir = resource_dir(exchange)?.join(&ticket);
        let cancelled = AtomicBool::new(false);
        let mut bytes = Vec::new();
        let mut paths = Vec::new();
        let mut budget = MAX_IMAGES;
        for (index, resource) in resources.iter().enumerate() {
            let payload = resource["png"].as_str().ok_or(CORRUPT)?;
            if payload.len() > rmt_image::MAX_IMAGE.div_ceil(3) * 4 {
                return Err(LIMIT.into());
            }
            let data = STANDARD.decode(payload).map_err(|_| CORRUPT)?;
            if data.len() > rmt_image::MAX_IMAGE || resource["sha256"] != digest(&data) {
                return Err(CORRUPT.into());
            }
            let clean = rmt_image::decode_png(&data, &cancelled)?.clean_png(&cancelled)?;
            budget = budget
                .checked_sub(data.len().max(clean.len()))
                .ok_or(LIMIT)?;
            bytes.push(clean);
            let prefix = if resource["shared"] == true {
                "linked-"
            } else {
                ""
            };
            let path = dir.join(format!("{prefix}{}.png", index + 1));
            if path.as_os_str().len() > rmt_local_path::MAX_PATH {
                return Err(DENIED.into());
            }
            paths.push(path);
        }
        let result = json!({"ticket":ticket,"paths":paths});
        *self.0.lock().map_err(|_| STALE)? = Some(Images {
            ticket,
            dir,
            paths,
            bytes,
            revision: None,
        });
        Ok(result)
    }
    fn take(&self, ticket: &Value) -> Result<Images, String> {
        let mut pending = self.0.lock().map_err(|_| STALE)?;
        if !pending
            .as_ref()
            .is_some_and(|p| ticket == p.ticket.as_str())
        {
            return Err(STALE.into());
        }
        pending.take().ok_or_else(|| STALE.into())
    }
}

// Only roll back files successfully created by this transaction. Backups
// can refer to earlier installations, so never sweep other directories.
#[derive(Default)]
struct Installation {
    dir: Option<PathBuf>,
    paths: Vec<PathBuf>,
}
impl Installation {
    fn install(&mut self, batch: Images, items: &Value) -> Result<(), String> {
        let mut refs = HashSet::new();
        strings(items, &mut refs);
        let dir = batch.dir;
        let parent = dir.parent().ok_or(DENIED)?;
        directory(parent)?;
        if batch.revision.is_some() && dir.try_exists().map_err(|_| DENIED)? {
            directory(&dir)?;
            let path = dir.join("1.png");
            if !refs.contains(path.to_str().ok_or(DENIED)?)
                || storage::read(&path, rmt_image::MAX_IMAGE).map_err(|_| CORRUPT)?
                    != batch.bytes[0]
            {
                return Err(CORRUPT.into());
            }
            return Ok(());
        }
        let used = image_usage(parent, |_, _| {})?;
        if used.saturating_add(batch.bytes.iter().map(|b| b.len() as u64).sum()) > FIXED_LIMIT {
            return Err("受管图片合计超过 256 MiB，原有图片仍保留。".into());
        }
        fs::create_dir(&dir).map_err(|_| DENIED)?;
        self.dir = Some(dir.clone());
        let _handles = rmt_local_path::open_path(&dir, true, &AtomicBool::new(false))?;
        for (path, bytes) in batch.paths.into_iter().zip(&batch.bytes) {
            if !refs.contains(path.to_str().ok_or(DENIED)?) {
                return Err(CORRUPT.into());
            }
            storage::write(&path, bytes).map_err(|_| DENIED)?;
            self.paths.push(path);
        }
        Ok(())
    }
}
impl Drop for Installation {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take()
            && dunce::canonicalize(&dir).as_deref().ok() == Some(dir.as_path())
        {
            for path in &self.paths {
                let _ = fs::remove_file(path);
            }
            let _ = fs::remove_dir(dir);
        }
    }
}

impl Manager {
    pub(super) fn save_image_version(
        &mut self,
        write: &mut crate::native::receipts::Write,
        root: &Path,
        params: &Value,
    ) -> Result<Value, String> {
        let batch = self.packages.take(&params["imageTicket"])?;
        if batch
            .revision
            .as_deref()
            .is_none_or(|saved| params["revision"] != saved)
            || params["checkpoint"] != "bulk"
            || params.get("renameShared").is_some()
        {
            return Err(STALE.into());
        }
        let mut installation = Installation::default();
        installation.install(batch, &params["library"]["items"])?;
        let (result, _) = self.book.save(write, root, params)?;
        installation.dir = None;
        Ok(result)
    }

    pub(super) fn import_package(
        &mut self,
        write: &mut crate::native::receipts::Write,
        root: &Path,
        params: &Value,
    ) -> Result<Value, String> {
        let revision = params["revision"].as_str().ok_or(CONFLICT)?;
        let (mut current, _) = self.book.open(root, Some(revision))?;
        let incoming = check_items(&params["items"])?;
        check_graph(
            current["library"]["items"].as_array().ok_or(INVALID)?,
            incoming,
        )?;
        let reserved = reservations(&current, incoming, params)?;
        let mut installation = Installation::default();
        if let Some(ticket) = params.get("ticket") {
            let batch = self.packages.take(ticket)?;
            if batch.revision.is_some() {
                return Err(STALE.into());
            }
            installation.install(batch, &params["items"])?;
        }
        let mut library = current["library"].take();
        library["items"]
            .as_array_mut()
            .unwrap()
            .extend_from_slice(incoming);
        let mut request = json!({"revision":revision,"checkpoint":"bulk"});
        request["library"] = library;
        let (result, _) = self
            .shared
            .with_unused(&reserved, || self.book.save(write, root, &request))?;
        installation.dir = None;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("rmt-macropack-{}", storage::unique()));
            fs::create_dir(&path).unwrap();
            Self(dunce::canonicalize(path).unwrap())
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn images() -> Value {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        json!({"resources":[{"sha256":digest(&STANDARD.decode(png).unwrap()),"png":png}]})
    }
    fn prepare(manager: &Manager, root: &Path) -> (Value, PathBuf) {
        let batch = manager
            .packages
            .process(root, root, images(), false)
            .unwrap();
        let path = PathBuf::from(batch["paths"][0].as_str().unwrap());
        assert!(!path.exists());
        let params = json!({"ticket":batch["ticket"],"revision":"","sharedNames":["count"],
        "items":[{"kind":"macro","id":"new","name":"新宏","steps":[
            {"kind":"tool","id":"s","plugin":"rmt-vision","server":"vision","rawName":"find_image",
            "args":{"template_path":path}}
        ]}]});
        (params, path)
    }

    #[test]
    fn action_export_uses_compact_json_and_rejects_oversized_utf8_before_writing() {
        let Temp(ref root) = Temp::new();
        let mut data = json!({"format":"rmt-workbench-action","version":1,"root":"a",
            "items":[{"id":"a","kind":"macro","name":"测试","steps":[{"kind":"return","value":[1,2]}]}]});
        crate::contract_tests::validate("exportAction", "params", &data);
        let exported = export_action(root, &data).unwrap();
        crate::contract_tests::validate("exportAction", "result", &exported);
        let file = Path::new(exported["path"].as_str().unwrap());
        assert_eq!(fs::read(file).unwrap(), serde_json::to_vec(&data).unwrap());
        data["items"][0]["steps"][0]["value"] = Value::String("测".repeat(MAX_PACKAGE / 3));
        assert!(export_action(root, &data).unwrap_err().contains("32 MiB"));
        assert_eq!(fs::read_dir(root.join("exports")).unwrap().count(), 1);
    }

    #[test]
    fn fixed_image_publication_keeps_previous_references_and_reuses_identical_pixels() {
        let Temp(ref root) = Temp::new();
        let mut manager = Manager::default();
        let (initial, old) = prepare(&manager, root);
        let mut saved = manager
            .import_package(&mut Default::default(), root, &initial)
            .unwrap();
        let mut book = json!({"version":1,"items":initial["items"]});
        let mut first = None;
        for _ in 0..2 {
            let input = json!({"revision":saved["revision"],"png":images()["resources"][0]["png"]});
            crate::contract_tests::validate("prepareImageVersion", "params", &input);
            let preview = manager
                .packages
                .prepare_version(root, root, &input)
                .unwrap();
            crate::contract_tests::validate("prepareImageVersion", "result", &preview);
            let path = PathBuf::from(preview["path"].as_str().unwrap());
            if let Some(previous) = &first {
                assert_eq!(previous, &path);
            } else {
                assert!(!path.exists());
                first = Some(path.clone());
            }
            book["items"][0]["steps"][0]["args"]["template_path"] = json!(path);
            let update = json!({"checkpoint":"bulk","referenceVersion":2,"revision":saved["revision"],"library":book,"imageTicket":preview["ticket"]});
            crate::contract_tests::validate("put", "params", &update);
            saved = manager.put(&mut Default::default(), root, &update).unwrap();
            assert_eq!(digest(&fs::read(path).unwrap()), preview["sha256"]);
        }
        let prior = super::super::library::list(root).unwrap();
        let previous = super::super::library::preview(root, &prior["versions"][0]).unwrap();
        assert_eq!(
            previous["items"][0]["steps"][0]["args"]["template_path"],
            json!(old)
        );
        assert!(old.is_file());
        let input = json!({"revision":saved["revision"],"png":images()["resources"][0]["png"],"shared":true});
        let shared = manager
            .packages
            .prepare_version(root, root, &input)
            .unwrap();
        let mut second = book["items"][0].clone();
        second["id"] = json!("second");
        second["name"] = json!("另一处");
        book["items"].as_array_mut().unwrap().push(second);
        for item in book["items"].as_array_mut().unwrap() {
            item["steps"][0]["args"]["template_path"] = shared["path"].clone();
        }
        let update = json!({"checkpoint":"bulk","referenceVersion":2,"revision":saved["revision"],"library":book,"imageTicket":shared["ticket"]});
        saved = manager.put(&mut Default::default(), root, &update).unwrap();
        let inventory = Packages::image_inventory(root, root, &saved).unwrap();
        crate::contract_tests::validate("imageInventory", "result", &inventory);
        assert_eq!(inventory["shared"], json!([shared["path"]]));
        assert!(first.unwrap().is_file());
        // 同一张图在历史中出现多次，按占用的物理文件计数。
        assert_eq!(inventory["usage"]["current"], 1);
        assert_eq!(inventory["usage"]["history"], 2);
        assert_eq!(inventory["usage"]["unmatched"], 0);
        assert_eq!(inventory["usage"]["complete"], true);

        // 跨库迁移仅保留包内的共享关系，目标库另建独立身份。
        let output = export(root, root, json!({"revision":saved["revision"],"images":[shared["path"]],
            "bundle":{"format":"rmt-workbench-library","version":1,"name":"迁移","roots":["second"],"items":book["items"]}})).unwrap();
        let data: Value =
            serde_json::from_slice(&fs::read(output["path"].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!(data["resources"][0]["shared"], true);
        let Temp(ref destination) = Temp::new();
        let mut other = Manager::default();
        let request = json!({"resources":data["resources"]});
        crate::contract_tests::validate("prepareImages", "params", &request);
        let prepared = other
            .packages
            .process(destination, destination, request, false)
            .unwrap();
        for item in book["items"].as_array_mut().unwrap() {
            item["steps"][0]["args"]["template_path"] = prepared["paths"][0].clone();
        }
        let imported = other.import_package(&mut Default::default(), destination, &json!({"ticket":prepared["ticket"],"revision":"","sharedNames":[],"items":book["items"]})).unwrap();
        let inventory = Packages::image_inventory(destination, destination, &imported).unwrap();
        assert_ne!(prepared["paths"][0], shared["path"]);
        assert_eq!(inventory["shared"], prepared["paths"]);
        assert!(inventory["used"].as_u64().unwrap() > 0);

        // 仅冲突草稿引用的图像也要保留。历史损坏时不再提供未匹配数。
        let path = PathBuf::from(prepared["paths"][0].as_str().unwrap());
        let draft_path = path.with_file_name("2.png");
        fs::copy(&path, &draft_path).unwrap();
        book["items"][0]["steps"][0]["args"]["template_path"] = json!(draft_path);
        let copy = super::super::library::backup_draft(destination, &book, &Value::Null).unwrap();
        let usage = || {
            Packages::image_inventory(destination, destination, &imported).unwrap()["usage"].clone()
        };
        assert_eq!(usage()["draft"], 1);
        fs::write(
            destination
                .join("macros/versions")
                .join(copy["id"].as_str().unwrap()),
            b"broken",
        )
        .unwrap();
        let incomplete = usage();
        assert_eq!(incomplete["complete"], false);
        assert!(incomplete.get("unmatched").is_none());
        assert!(draft_path.is_file());
    }

    #[test]
    fn image_installation_is_bound_to_successful_import_and_single_use() {
        let Temp(ref root) = Temp::new();
        let mut manager = Manager::default();
        let (params, path) = prepare(&manager, root);
        let saved = manager
            .import_package(&mut Default::default(), root, &params)
            .unwrap();
        let (opened, _) = manager
            .book
            .open(root, Some(saved["revision"].as_str().unwrap()))
            .unwrap();
        assert_eq!(opened["library"]["items"], params["items"]);
        assert_eq!(
            rmt_image::load(&path, &AtomicBool::new(false))
                .unwrap()
                .width,
            1
        );
        assert!(manager.packages.take(&params["ticket"]).is_err());
        assert!(
            manager
                .import_package(&mut Default::default(), root, &params)
                .is_err()
        );
        assert!(path.exists());
    }

    #[test]
    fn imports_without_resources_recheck_only_names_reserved_in_preview() {
        let Temp(ref root) = Temp::new();
        let mut manager = Manager::default();
        let mut params = json!({"revision":"","sharedNames":["count_导入"],
        "items":[{"kind":"macro","id":"new","name":"旧版宏","steps":[
            {"kind":"variable","id":"del","scope":"shared","op":"delete","name":"count_导入"}
        ]}]});
        manager
            .shared
            .handle(&json!({"op":"set","name":"count_导入","value":1}))
            .unwrap();
        let err = manager
            .import_package(&mut Default::default(), root, &params)
            .unwrap_err();
        assert!(err.contains("共享变量名称已变化"));
        assert!(!root.join("macros/library.json").exists());
        // An omitted reservation cannot silently turn into a shared binding.
        params["sharedNames"] = json!([]);
        assert_eq!(
            manager
                .import_package(&mut Default::default(), root, &params)
                .unwrap_err(),
            STALE
        );
        params["sharedReuse"] = json!(["count_导入"]);
        manager
            .import_package(&mut Default::default(), root, &params)
            .unwrap();
    }

    #[test]
    fn imports_do_not_cross_the_existing_graph_in_either_direction() {
        let Temp(ref root) = Temp::new();
        let mut manager = Manager::default();
        // Ordinary drafts can contain missing calls, including dormant ones.
        let lib = json!({"version":1,"items":[
            {"kind":"folder","id":"dir","name":"目录"},
            {"kind":"macro","id":"old","name":"原有","steps":[
                {"kind":"call","id":"missing","macroId":"dangling","disabled":true,"args":{}}
            ]}
        ]});
        let (saved, _) = manager
            .book
            .save(
                &mut Default::default(),
                root,
                &json!({"revision":"","library":lib}),
            )
            .unwrap();
        let mut params = json!({"revision":saved["revision"],"sharedNames":[],
        "items":[{"kind":"macro","id":"new","name":"新宏","steps":[
            {"kind":"group","title":"待核对","id":"off","disabled":true,"body":[
                {"kind":"inline","title":"副本","id":"copy","args":{},"body":[
                    {"kind":"call","id":"nested","macroId":"old","args":{}}
                ]}
            ]}
        ]}]});
        assert!(
            manager
                .import_package(&mut Default::default(), root, &params)
                .unwrap_err()
                .contains("缺少引用")
        );
        params["items"][0]["steps"] = json!([]);
        for (field, value) in [("id", "dangling"), ("parent", "dir"), ("name", "原有")] {
            let mut bad = params.clone();
            bad["items"][0][field] = json!(value);
            assert!(
                manager
                    .import_package(&mut Default::default(), root, &bad)
                    .is_err()
            );
        }
        assert_eq!(manager.book.open(root, None).unwrap().0["library"], lib);
    }

    #[test]
    fn legacy_inputs_without_ids_receive_distinct_persistent_bindings() {
        let Temp(ref root) = Temp::new();
        let mut manager = Manager::default();
        let mut params = json!({"revision":"","sharedNames":[],
            "items":[{"kind":"macro","id":"first","name":"动作","steps":[],
                "action":{"inputs":[{"name":"数量","type":"number"}]}}]});
        let saved = manager
            .import_package(&mut Default::default(), root, &params)
            .unwrap();
        let (before, _) = Book::default().open(root, None).unwrap();
        params["revision"] = saved["revision"].clone();
        params["items"][0]["id"] = json!("second");
        params["items"][0]["name"] = json!("动作 2");
        manager
            .import_package(&mut Default::default(), root, &params)
            .unwrap();
        let (after, _) = Book::default().open(root, None).unwrap();
        let items = &after["library"]["items"];
        assert_eq!(items[0], before["library"]["items"][0]);
        let first = &items[0]["action"]["inputs"][0]["id"];
        let second = &items[1]["action"]["inputs"][0]["id"];
        assert!(first.is_string() && second.is_string());
        assert_ne!(first, second);
    }

    #[test]
    fn imports_preserve_remapped_inputs_and_resolve_only_real_stored_references() {
        let Temp(ref root) = Temp::new();
        let mut manager = Manager::default();
        manager
            .shared
            .handle(&json!({"op":"set","name":"忽略","value":1}))
            .unwrap();
        let params = json!({"revision":"","sharedNames":["忽略","包内"],
        "items":[{"kind":"macro","id":"caller","name":"主宏","steps":[
            {"kind":"inline","title":"展开","id":"copy","macroId":"absent","args":{},"body":[
                {"kind":"call","id":"call","disabled":true,"macroId":"action","args":{"数":{"$var":"共享.包内.值"}}}
            ]},
            {"kind":"return","id":"literal","value":{"kind":"call","macroId":"absent","text":"共享.忽略"}}
        ]},{"kind":"macro","id":"action","name":"动作",
            "action":{"inputs":[{"name":"数","id":"fresh","type":"number"}],
                "presets":[{"id":"preset","name":"预设","args":{"数":1}}]},
            "steps":[{"kind":"variable","id":"write","scope":"shared","op":"set","name":"包内","value":{"$var":"参数.数"}}],
            "triggers":[{"kind":"startup","id":"rule","enabled":false,"args":{"数":2}}]
        }]});
        let mut omitted = params.clone();
        omitted["sharedNames"] = json!(["忽略"]);
        omitted["items"][1]["steps"] = json!([]);
        assert_eq!(
            manager
                .import_package(&mut Default::default(), root, &omitted)
                .unwrap_err(),
            STALE
        );
        let saved = manager
            .import_package(&mut Default::default(), root, &params)
            .unwrap();
        let (opened, triggers) = Book::default().open(root, None).unwrap();
        assert!(triggers.is_empty());
        assert_eq!(opened["library"]["items"], params["items"]);
        assert_eq!(opened["sharedIds"], saved["sharedIds"]);
        assert!(opened["sharedIds"]["包内"].is_string());
        assert!(opened["sharedIds"].get("忽略").is_none());

        // A definition can already be in use without any live session value.
        let mut again = json!({"revision":saved["revision"],"sharedNames":["包内"],
            "items":[{"kind":"macro","id":"other","name":"另一个宏","steps":[],
                "action":{"output":"共享.包内.值"}}]});
        assert!(
            manager
                .import_package(&mut Default::default(), root, &again)
                .unwrap_err()
                .contains("当前宏库已有")
        );
        again["sharedNames"] = json!([]);
        again["sharedReuse"] = json!(["包内"]);
        let reused = manager
            .import_package(&mut Default::default(), root, &again)
            .unwrap();
        assert_eq!(reused["sharedIds"], saved["sharedIds"]);
    }

    #[test]
    fn failed_validation_or_shared_conflict_leaves_no_installed_images() {
        let Temp(ref root) = Temp::new();
        let mut manager = Manager::default();
        for failure in ["cycle", "duplicate", "timer", "ref", "shared"] {
            let (mut params, path) = prepare(&manager, root);
            match failure {
                "cycle" => params["items"][0]["parent"] = json!("new"),
                "duplicate" => {
                    let copy = params["items"][0].clone();
                    params["items"].as_array_mut().unwrap().push(copy);
                }
                "timer" => {
                    params["items"][0]["triggers"] =
                        json!([{"kind":"interval","enabled":true,"id":"t","seconds":5}])
                }
                "ref" => params["items"][0]["steps"] = json!([]),
                _ => {
                    params["items"][0]["steps"][0]["args"]["value"] = json!({"$var":"共享.count"});
                    manager
                        .shared
                        .handle(&json!({"op":"set","name":"count","value":1}))
                        .unwrap();
                }
            }
            assert!(
                manager
                    .import_package(&mut Default::default(), root, &params)
                    .is_err()
            );
            assert!(!path.parent().unwrap().exists());
            assert!(!root.join("macros/library.json").exists());
        }
    }

    #[test]
    fn invalid_digest_and_non_images_are_rejected_before_writing() {
        let Temp(ref root) = Temp::new();
        let packages = Packages::default();
        let mut bad = images();
        bad["resources"][0]["sha256"] = json!("0".repeat(64));
        assert!(packages.process(root, root, bad, false).is_err());
        let fake = json!({"resources":[{"sha256":digest(b"fake"),"png":STANDARD.encode(b"fake")}]});
        assert!(packages.process(root, root, fake, false).is_err());
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
        assert!(resource_dir(&root.join(".rmt")).is_err());
        assert_eq!(resource_dir(root).unwrap(), root.join("resources"));
    }
}
