//! 宿主逐次确认后才保存、取回或删除录制。传输线程只持弱引用，不延长预览寿命。
use super::Delivery;
use crate::plugins::digest;
use rmt_runtime::storage;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

const LIMIT: u64 = 64 * 1024 * 1024;
const FILE: usize = 8 * 1024 * 1024;
const COUNT: usize = 64;
const STALE: &str = "录制草稿或核对内容已变化，请重新核对。";
const IO: &str = "无法核对录制草稿目录，请检查本地文件和磁盘空间。";

enum Change {
    Save(Weak<Delivery>),
    Read,
    Remove,
}
struct Plan {
    owner: String,
    change: Change,
    id: String,
    created: Instant,
}
#[derive(Clone, Default)]
pub(crate) struct Archive(Arc<Mutex<HashMap<String, Plan>>>);

fn valid(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

fn inventory(dir: &Path) -> Result<Value, String> {
    let mut items = Vec::new();
    let mut used = 0u64;
    for entry in fs::read_dir(dir).map_err(|_| IO)? {
        let entry = entry.map_err(|_| IO)?;
        let meta = fs::symlink_metadata(entry.path()).map_err(|_| IO)?;
        if !meta.is_file() {
            return Err(IO.into());
        }
        used = used.saturating_add(meta.len());
        let file = entry.file_name();
        let Some(id) = file
            .to_str()
            .and_then(|name| name.strip_suffix(".json"))
            .filter(|id| valid(id))
        else {
            continue;
        };
        let saved = meta
            .modified()
            .ok()
            .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        items.push(json!({"id":id,"bytes":meta.len(),"saved":saved}));
        if items.len() > COUNT {
            return Err(IO.into());
        }
    }
    items.sort_by_key(|v| std::cmp::Reverse(v["saved"].as_u64()));
    Ok(json!({"items":items,"bytes":used,"limit":LIMIT,"countLimit":COUNT}))
}

fn original(source: &Weak<Delivery>, owner: &str) -> Result<Vec<u8>, String> {
    let d = source
        .upgrade()
        .filter(|d| d.owner == owner && !d.remaining().is_zero())
        .ok_or(STALE)?;
    let bytes = serde_json::to_vec(&json!({"version":1,"nonce":d.nonce,"draft":d.draft}))
        .map_err(|_| IO)?;
    if bytes.len() > FILE {
        return Err("单份录制草稿超过 8 MiB。".into());
    }
    Ok(bytes)
}

fn read(dir: &Path, id: &str) -> Result<Vec<u8>, String> {
    if !valid(id) {
        return Err(STALE.into());
    }
    let data = storage::read(&dir.join(format!("{id}.json")), FILE).map_err(|_| STALE)?;
    if digest(&data) != id {
        return Err(STALE.into());
    }
    Ok(data)
}

impl Archive {
    pub(crate) fn request(
        &self,
        root: &Path,
        method: &str,
        params: &Value,
        owner: Option<&str>,
        source: Weak<Delivery>,
        cancelled: &AtomicBool,
    ) -> Result<Value, String> {
        let owner = owner.ok_or(STALE)?;
        let dir = crate::macros::library::directory(root.join("recording-drafts"))?;
        if cancelled.load(Ordering::Acquire) {
            return Err(STALE.into());
        }
        if method == "macro.recordingDrafts" {
            return inventory(&dir);
        }
        if method == "macro.prepareRecordingDraft" {
            let (change, action, id, bytes) = match params["action"].as_str() {
                Some("save") => {
                    let d = source
                        .upgrade()
                        .filter(|d| {
                            d.owner == owner
                                && d.id == params["id"]
                                && d.receipt == params["receipt"]
                        })
                        .ok_or(STALE)?;
                    let bytes = original(&source, owner)?;
                    if d.draft["events"].as_array().is_none_or(Vec::is_empty) {
                        return Err("没有可保存的录制事件。".into());
                    }
                    (
                        Change::Save(source),
                        "在本机宏服务私有目录保存原始录制，直到手动删除",
                        digest(&bytes),
                        bytes.len(),
                    )
                }
                Some(action @ ("read" | "remove")) => {
                    let id = params["id"].as_str().ok_or(STALE)?;
                    let bytes = read(&dir, id)?;
                    let (change, label) = if action == "read" {
                        (Change::Read, "将录制内容交给本次请求的工作区预览")
                    } else {
                        (Change::Remove, "永久删除这份本机草稿，不影响已插入的步骤")
                    };
                    (change, label, id.to_owned(), bytes.len())
                }
                _ => return Err(STALE.into()),
            };
            let ticket = rmt_runtime::token().map_err(|_| IO)?;
            let mut plans = self.0.lock().map_err(|_| IO)?;
            plans.retain(|_, p| p.owner != owner && p.created.elapsed() < Duration::from_secs(180));
            if plans.len() >= 128 || cancelled.load(Ordering::Acquire) {
                return Err(STALE.into());
            }
            let summary = json!([
                action,
                format!("草稿 {id} · {bytes} 字节"),
                "可能包含按键、文字、窗口标识、插件事件及画面。不会启动采集或执行步骤。"
            ]);
            plans.insert(
                ticket.clone(),
                Plan {
                    owner: owner.into(),
                    change,
                    id,
                    created: Instant::now(),
                },
            );
            return Ok(json!({"review":{"ticket":ticket,"summary":summary}}));
        }
        if method != "macro.commitRecordingDraft" {
            return Err(STALE.into());
        }
        let ticket = params["ticket"].as_str().ok_or(STALE)?;
        let plan = {
            let mut plans = self.0.lock().map_err(|_| IO)?;
            if plans.get(ticket).is_none_or(|p| p.owner != owner) {
                return Err(STALE.into());
            }
            plans.remove(ticket).ok_or(STALE)?
        };
        if plan.created.elapsed() >= Duration::from_secs(180) {
            return Err(STALE.into());
        }
        let id = plan.id;
        let path = dir.join(format!("{id}.json"));
        match plan.change {
            Change::Save(source) => {
                let data = original(&source, owner)?;
                if digest(&data) != id {
                    return Err(STALE.into());
                }
                if path.try_exists().map_err(|_| IO)? {
                    read(&dir, &id)?;
                } else {
                    let index = inventory(&dir)?;
                    if index["items"].as_array().unwrap().len() >= COUNT
                        || index["bytes"]
                            .as_u64()
                            .unwrap()
                            .saturating_add(data.len() as u64)
                            > LIMIT
                    {
                        return Err("录制草稿已满，请核对并删除不再需要的草稿。".into());
                    }
                    if cancelled.load(Ordering::Acquire)
                        || source.upgrade().is_none_or(|d| d.remaining().is_zero())
                    {
                        return Err(STALE.into());
                    }
                    storage::write(&path, &data).map_err(|_| IO)?;
                }
                Ok(json!({"id":id,"action":"save"}))
            }
            Change::Read => {
                let data = read(&dir, &id)?;
                let mut record: Value = serde_json::from_slice(&data).map_err(|_| STALE)?;
                if record["version"] != 1 || cancelled.load(Ordering::Acquire) {
                    return Err(STALE.into());
                }
                Ok(json!({"id":id,"action":"read","draft":record["draft"].take()}))
            }
            Change::Remove => {
                read(&dir, &id)?;
                if cancelled.load(Ordering::Acquire) {
                    return Err(STALE.into());
                }
                fs::remove_file(path).map_err(|_| IO)?;
                Ok(json!({"id":id,"action":"remove"}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract_tests::validate;

    #[test]
    fn persistence_needs_a_live_preview_scoped_ticket_and_unchanged_bytes() {
        let dir = std::env::temp_dir().join(storage::unique());
        fs::create_dir(&dir).unwrap();
        let dir = dunce::canonicalize(dir).unwrap();
        let archive = Archive::default();
        let draft = json!({"events":[{"event":{"name":"press_key","args":{"key":"F15"}},"variants":[],"selected":false}],"warnings":[]});
        let sample = Arc::new(Delivery {
            nonce: "sample".into(),
            id: "one".into(),
            owner: "page".into(),
            receipt: "receipt".into(),
            created: Instant::now(),
            draft: draft.clone(),
        });
        let weak = Arc::downgrade(&sample);
        let cancelled = AtomicBool::new(false);
        let call = |archive: &Archive, method: &str, params: Value, owner: &str| {
            validate(method, "params", &params);
            let result = archive.request(
                &dir,
                &format!("macro.{method}"),
                &params,
                Some(owner),
                weak.clone(),
                &cancelled,
            );
            if let Ok(value) = &result {
                validate(method, "result", value);
            }
            result
        };
        let list = || call(&archive, "recordingDrafts", json!({}), "page").unwrap();
        let save = json!({"action":"save","id":"one","receipt":"receipt"});
        let preview = |store: &Archive, params| {
            let response = call(store, "prepareRecordingDraft", params, "page").unwrap();
            assert!(!response.to_string().contains("F15"));
            json!({"ticket":response["review"]["ticket"]})
        };
        assert!(call(&archive, "prepareRecordingDraft", save.clone(), "other").is_err());
        let ticket = preview(&archive, save.clone());
        assert!(call(&archive, "commitRecordingDraft", ticket.clone(), "other").is_err());
        assert_eq!(list()["bytes"], 0);
        let saved = call(&archive, "commitRecordingDraft", ticket.clone(), "page").unwrap();
        assert!(call(&archive, "commitRecordingDraft", ticket, "page").is_err());
        let second = preview(&archive, save.clone());
        assert_eq!(
            call(&archive, "commitRecordingDraft", second, "page").unwrap(),
            saved
        );
        assert_eq!(list()["items"].as_array().unwrap().len(), 1);
        assert!(!list().to_string().contains("F15"));
        let stale = preview(&archive, save);
        drop(sample);
        assert!(call(&archive, "commitRecordingDraft", stale, "page").is_err());
        let fresh = Archive::default();
        let id = &saved["id"];
        let read = preview(&fresh, json!({"action":"read","id":id}));
        assert_eq!(
            call(&fresh, "commitRecordingDraft", read, "page").unwrap()["draft"],
            draft
        );
        let remove = preview(&fresh, json!({"action":"remove","id":id}));
        let file = dir
            .join("recording-drafts")
            .join(format!("{}.json", id.as_str().unwrap()));
        let before = fs::read(&file).unwrap();
        fs::write(&file, b"changed").unwrap();
        assert!(call(&fresh, "commitRecordingDraft", remove, "page").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"changed");
        fs::write(&file, before).unwrap();
        let remove = preview(&fresh, json!({"action":"remove","id":id}));
        call(&fresh, "commitRecordingDraft", remove, "page").unwrap();
        assert_eq!(list()["items"], json!([]));
        fs::remove_dir_all(dir).unwrap();
    }
}
