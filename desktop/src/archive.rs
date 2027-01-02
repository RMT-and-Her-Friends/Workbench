mod check;
#[cfg(test)]
mod tests;
use crate::{Data, runtime::Runtime, shortcuts::Keys, storage::Library};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read, Write},
    path::PathBuf,
    sync::Mutex,
};
use tauri::Manager;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
const MAX: usize = 256 * 1024 * 1024;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
type ImageParams<'a> = BTreeSet<(&'a str, &'a str)>;

pub(crate) fn image_params<'a>(items: impl Iterator<Item = &'a Value>) -> ImageParams<'a> {
    let mut params = BTreeSet::new();
    for item in items {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        for var in item["variables"].as_array().into_iter().flatten() {
            if var["parameter"] == true
                && var["type"] == "image"
                && let Some(key) = var["id"].as_str().or_else(|| var["name"].as_str())
            {
                params.insert((id, key));
            }
        }
    }
    params
}

fn collect_id(s: &str, ids: &mut BTreeSet<String>) {
    if s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
        ids.insert(s.to_owned());
    }
}

#[derive(Clone, Copy)]
struct ImageScope<'a> {
    globals: &'a Value,
    locals: &'a Value,
    params: &'a ImageParams<'a>,
}

impl ImageScope<'_> {
    fn is_image(self, name: &str) -> bool {
        let (defs, plain) = match name.strip_prefix("全局.") {
            Some(global) => (self.globals, global),
            None => (self.locals, name),
        };
        defs.as_array()
            .into_iter()
            .flatten()
            .any(|v| v["name"] == plain && v["type"] == "image")
    }

    fn collect_values(self, values: &Value, ids: &mut BTreeSet<String>) {
        if let Some(map) = values.as_object() {
            for (name, value) in map {
                if let Some(raw) = value.as_str()
                    && self.is_image(name)
                {
                    collect_id(raw, ids);
                }
            }
        }
    }
}

fn collect(v: &Value, ids: &mut BTreeSet<String>, scope: ImageScope<'_>) {
    match v {
        Value::Array(a) => {
            for v in a {
                collect(v, ids, scope)
            }
        }
        Value::Object(m) => {
            let scope = if v["kind"] == "macro" {
                ImageScope {
                    locals: &v["variables"],
                    ..scope
                }
            } else {
                scope
            };
            for (key, child) in m {
                if key == "bindings" && matches!(v["kind"].as_str(), Some("call" | "trigger")) {
                    if let (Some(callee), Some(bindings)) =
                        (v["callee"].as_str(), child.as_object())
                    {
                        for (param, value) in bindings {
                            if scope.params.contains(&(callee, param.as_str()))
                                && let Some(raw) = value.as_str()
                            {
                                collect_id(raw.trim(), ids);
                            }
                        }
                    }
                    continue;
                }
                if let Some(raw) = child.as_str() {
                    let image = key == "source"
                        || key == "value"
                            && match v["kind"].as_str() {
                                Some("set") => v["variable"]
                                    .as_str()
                                    .is_some_and(|name| scope.is_image(name)),
                                Some("findImage") => true,
                                _ => v["type"] == "image",
                            };
                    if image {
                        collect_id(raw.trim(), ids);
                    }
                } else {
                    collect(child, ids, scope)
                }
            }
        }
        _ => (),
    }
}

fn resources(payload: &Value) -> Result<BTreeSet<String>, String> {
    let mut ids = BTreeSet::new();
    let doc = &payload["document"];
    let trashed = doc["trash"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|entry| entry["items"].as_array().into_iter().flatten());
    let items = doc["items"].as_array().into_iter().flatten().chain(trashed);
    let params = image_params(items.clone());
    let scope = ImageScope {
        globals: &doc["globals"],
        locals: &Value::Null,
        params: &params,
    };
    collect(doc, &mut ids, scope);
    if let Some(bases) = payload["bases"].as_object() {
        let mut legacy = BTreeMap::<u64, Vec<&Value>>::new();
        for base in bases.values() {
            if let Some(saved) = base.get("imageParams") {
                let params: ImageParams<'_> =
                    serde::Deserialize::deserialize(saved).map_err(error)?;
                collect(
                    &base["item"],
                    &mut ids,
                    ImageScope {
                        params: &params,
                        ..scope
                    },
                );
            } else {
                let revision = base["revision"].as_u64().ok_or("草稿基准版本无效")?;
                legacy.entry(revision).or_default().push(&base["item"]);
            }
        }
        // Older bases have no parameter snapshot. Prefer definitions from the same revision.
        for (revision, callers) in legacy {
            let definitions = items
                .clone()
                .filter(|item| {
                    item["id"]
                        .as_str()
                        .and_then(|id| bases.get(id))
                        .is_none_or(|base| base["revision"] != revision)
                })
                .chain(
                    bases
                        .values()
                        .filter(|base| base["revision"] == revision)
                        .map(|base| &base["item"]),
                );
            let params = image_params(definitions);
            for caller in callers {
                collect(
                    caller,
                    &mut ids,
                    ImageScope {
                        params: &params,
                        ..scope
                    },
                );
            }
        }
    }
    let parse = |column: &Value| {
        serde_json::from_str::<Value>(column.as_str().ok_or("备份字段不完整")?).map_err(error)
    };
    for row in payload["values"].as_array().into_iter().flatten() {
        let value = parse(&row[2])?;
        if row[1] == "image"
            && let Some(id) = value.as_str()
        {
            collect_id(id, &mut ids);
        }
    }
    for row in payload["runs"].as_array().into_iter().flatten() {
        let snapshot = parse(&row[4])?;
        let details = parse(&row[5])?;
        let called = &snapshot["called"];
        let params = image_params(called.as_object().into_iter().flat_map(|m| m.values()));
        let root = ImageScope {
            locals: &snapshot["variables"],
            params: &params,
            ..scope
        };
        collect(&snapshot, &mut ids, root);
        root.collect_values(&details["returns"], &mut ids);
        for entry in details["trace"].as_array().into_iter().flatten() {
            let item = entry["macroId"]
                .as_str()
                .and_then(|id| called.get(id))
                .unwrap_or(&snapshot);
            let frame = ImageScope {
                locals: &item["variables"],
                ..root
            };
            frame.collect_values(&entry["variables"], &mut ids);
            frame.collect_values(&entry["output"], &mut ids);
            collect(&entry["value"], &mut ids, frame);
        }
    }
    Ok(ids)
}
fn pack(db: &Library, kind: &str, payload: &Value) -> Result<Vec<u8>, String> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let ids = resources(payload)?;
    if ids.len() > 4096 {
        return Err("资源数超过 4096".into());
    }
    let manifest =
        serde_json::to_vec(&json!({"version":1,"kind":kind,"payload":payload,"resources":ids}))
            .map_err(error)?;
    let mut size = manifest.len();
    if size > MAX {
        return Err("清单超过 256 MiB".into());
    }
    out.start_file(
        "manifest.json",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
    )
    .map_err(error)?;
    out.write_all(&manifest).map_err(error)?;
    for id in ids {
        let data = db.image_bytes(&id)?;
        size += data.len();
        if size > MAX {
            return Err("方案超过 256 MiB".into());
        }
        out.start_file(
            format!("resources/{id}.png"),
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )
        .map_err(error)?;
        out.write_all(&data).map_err(error)?;
    }
    let bytes = out.finish().map_err(error)?.into_inner();
    if bytes.len() > MAX {
        return Err("方案超过 256 MiB".into());
    }
    Ok(bytes)
}
struct Package {
    token: String,
    kind: String,
    payload: Value,
    images: BTreeMap<String, Vec<u8>>,
}
fn unpack(bytes: &[u8]) -> Result<Package, String> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(error)?;
    if zip.len() > 4097
        || zip.has_duplicate_names()
        || zip.has_overlapping_entries().map_err(error)?
    {
        return Err("归档目录异常".into());
    }
    let mut remaining = MAX as u64;
    let mut manifest = Value::Null;
    let mut images = BTreeMap::new();
    for i in 0..zip.len() {
        let file = zip.by_index(i).map_err(error)?;
        let name = std::str::from_utf8(file.name_raw())
            .map_err(error)?
            .to_owned();
        let size = file.size();
        if file.encrypted() || size > remaining {
            return Err("归档加密或超出大小限制".into());
        }
        let mut data = Vec::new();
        file.take(size + 1).read_to_end(&mut data).map_err(error)?;
        if data.len() as u64 != size {
            return Err("归档条目大小不符".into());
        }
        remaining -= size;
        if name == "manifest.json" {
            manifest = serde_json::from_slice(&data).map_err(error)?
        } else {
            let id = crate::vision::digest(&data);
            if name != format!("resources/{id}.png") {
                return Err("资源路径或摘要错误".into());
            }
            crate::vision::decode(&data)?;
            images.insert(id, data);
        }
    }
    if manifest["version"] != 1 || !matches!(manifest["kind"].as_str(), Some("scheme" | "backup")) {
        return Err("不支持的归档版本或类型".into());
    }
    let payload = manifest["payload"].take();
    let ids = resources(&payload)?;
    if json!(ids) != manifest["resources"] || !ids.iter().eq(images.keys()) {
        return Err("图片资源清单不完整".into());
    }
    check::document(&payload["document"])?;
    if let Some(bases) = payload.get("bases") {
        for (id, base) in bases.as_object().ok_or("草稿基准格式错误")? {
            let mut item = base["item"].clone();
            if item["kind"] != "macro" || item["id"] != *id || !base["revision"].is_u64() {
                return Err("草稿基准与宏不匹配".into());
            }
            item["parent"] = Value::Null;
            check::document(&json!({"version":1,"items":[item],"workspace":{"tabs":[]}}))?;
        }
    }
    Ok(Package {
        token: uuid::Uuid::new_v4().to_string(),
        kind: manifest["kind"].as_str().unwrap().into(),
        payload,
        images,
    })
}
#[derive(Default)]
pub struct Staging(Mutex<Option<Package>>);
fn dialog(save: bool, backup: bool) -> Result<Option<PathBuf>, String> {
    use windows::{
        Win32::UI::Controls::Dialogs::*,
        core::{PWSTR, w},
    };
    let mut buffer = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: if backup {
            w!("工作台备份\0*.rmtb\0\0")
        } else {
            w!("自动化方案\0*.rmtp\0\0")
        },
        lpstrDefExt: if backup { w!("rmtb") } else { w!("rmtp") },
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if !ok.as_bool() {
        let code = unsafe { CommDlgExtendedError() }.0;
        if code != 0 {
            return Err(format!("文件对话框错误 {code}"));
        }
        return Ok(None);
    }
    let path = PathBuf::from(
        String::from_utf16(&buffer[..buffer.iter().position(|&c| c == 0).unwrap()])
            .map_err(error)?,
    );
    if path.extension().and_then(|e| e.to_str()) != Some(if backup { "rmtb" } else { "rmtp" }) {
        return Err("请使用指定的扩展名".into());
    }
    Ok(Some(path))
}

fn validate_share(source: &Value, scheme: &Value) -> Result<(), String> {
    // 本机路径和窗口绑定在分享时已清空，校验必须针对原始文档。
    for item in scheme["items"].as_array().ok_or("缺少方案内容")? {
        if item["kind"] == "macro" {
            let id = item["id"].as_str().ok_or("缺少宏标识")?;
            crate::engine::Plan::build(source, id)
                .map_err(|e| format!("请先修正所选宏，或改用完整备份。{e}"))?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn export_archive(
    app: tauri::AppHandle,
    revision: i64,
    scheme: Option<Value>,
    history: bool,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let data = app.state::<Data>();
        let db = data.library()?;
        let backup = scheme.is_none();
        if let Some(doc) = &scheme {
            let snapshot = db.load()?;
            if snapshot.revision != revision {
                return Err("自动化库已更新，请重新导出".into());
            }
            validate_share(&snapshot.document, doc)?;
        }
        let Some(path) = dialog(true, backup)? else {
            return Ok(None);
        };
        let bytes = match scheme {
            Some(doc) => pack(db, "scheme", &json!({"document":doc}))?,
            None => pack(db, "backup", &db.backup(history)?)?,
        };
        let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut f = fs::File::create_new(&tmp).map_err(error)?;
        f.write_all(&bytes).map_err(error)?;
        f.sync_all().map_err(error)?;
        drop(f);
        unpack(&fs::read(&tmp).map_err(error)?)?;
        fs::rename(tmp, &path).map_err(error)?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(error)?
}
#[tauri::command]
pub async fn preview_archive(app: tauri::AppHandle, backup: bool) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move||{
        let Some(path)=dialog(false,backup)?else{return Ok(Value::Null)};
        if fs::metadata(&path).map_err(error)?.len()>MAX as u64{return Err("归档过大".into())}
        let package=unpack(&fs::read(path).map_err(error)?)?;
        if (package.kind=="backup")!=backup{return Err("类型与操作不一致".into())}
        let result=json!({"token":package.token,"document":package.payload["document"],"images":package.images.len(),"history":package.payload["runs"].as_array().map(Vec::len)});
        *app.state::<Staging>().0.lock().unwrap()=Some(package);
        Ok(result)
    }).await.map_err(error)?
}
#[tauri::command]
pub fn cancel_archive(stage: tauri::State<Staging>, token: String) -> Result<(), String> {
    let mut pending = stage.0.lock().map_err(error)?;
    if pending.as_ref().is_some_and(|p| p.token == token) {
        *pending = None
    }
    Ok(())
}
#[tauri::command]
pub async fn apply_archive(
    app: tauri::AppHandle,
    token: String,
    revision: i64,
    merged: Option<Value>,
) -> Result<crate::storage::Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let stage = app.state::<Staging>();
        let mut pending = stage.0.lock().map_err(error)?;
        let package = pending
            .as_ref()
            .filter(|p| p.token == token)
            .ok_or("请重新选择归档")?;
        let data = app.state::<Data>();
        let db = data.library()?;
        let keys = app.state::<Keys>();
        let rt = app.state::<Runtime>();
        let restoring = package.kind == "backup";
        let document = if restoring {
            &package.payload["document"]
        } else {
            merged.as_ref().ok_or("缺少导入预览")?
        };
        check::document(document)?;
        for bytes in package.images.values() {
            db.install(bytes)?;
        }
        if restoring {
            rt.restore(|| {
                db.commit(revision, document, Some(&package.payload))?;
                keys.suspend();
                Ok(())
            })?;
        } else {
            db.save(revision, document)?;
        }
        keys.refresh(document);
        *pending = None;
        db.load()
    })
    .await
    .map_err(error)?
}
