//! 以不含正文的删除记录原子替换回收站原件。清理只按固定目录和已确认摘要接续。
use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

const DIRS: [&str; 3] = ["history", "chat-upgrade", "chat-before-summary"];
const INVALID: &str = "请核对回收站会话、修订和删除操作编号。";
const CHANGED: &str = "会话或受管副本已变化，未扩大清理范围。";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Deletion {
    purge: u8,
    id: String,
    operation: String,
    copies: [Option<String>; 3],
}

fn parse(value: Value, id: &str) -> Result<Deletion, String> {
    let entry: Deletion = serde_json::from_value(value).map_err(|_| BAD_CHAT)?;
    if entry.purge != 1
        || entry.id != id
        || !valid_id(&entry.operation)
        || !entry.copies.iter().flatten().all(|v| valid_digest(v))
    {
        return Err(BAD_CHAT.into());
    }
    Ok(entry)
}

pub(super) fn deleted(value: Value, id: &str) -> Result<(), String> {
    parse(value, id).map(|_| ())
}

fn ids(p: &Value) -> Result<(&str, &str), String> {
    let key = |name: &str| p[name].as_str().filter(|v| valid_id(v)).ok_or(INVALID);
    Ok((key("id")?, key("operationId")?))
}

impl Store {
    fn copy_info(&self, id: &str, slot: usize) -> Result<Option<(PathBuf, String)>, String> {
        let dir = self.0.join(DIRS[slot]);
        if !exists(&dir, true)? {
            return Ok(None);
        }
        let path = dir.join(format!("{id}.json"));
        if !exists(&path, false)? {
            return Ok(None);
        }
        let bytes =
            storage::read(&path, if slot == 0 { 4096 } else { CHAT_LIMIT }).map_err(|_| CHANGED)?;
        let doc: Value = serde_json::from_slice(&bytes).map_err(|_| CHANGED)?;
        if doc["id"] != id {
            return Err(CHANGED.into());
        }
        if slot == 0 {
            if !doc["revision"].as_str().is_some_and(valid_digest) || !doc["title"].is_string() {
                return Err(CHANGED.into());
            }
        } else {
            let record = read_record(&path, id)?.ok_or(CHANGED)?;
            if record.snapshot.1 != revision(&bytes) || slot == 1 && record.legacy.is_none() {
                return Err(CHANGED.into());
            }
        }
        Ok(Some((path, revision(&bytes))))
    }

    fn plan_purge(&self, p: &Value, scope: &str) -> Result<(Deletion, Value), String> {
        let (id, op) = ids(p)?;
        let record = read_record(&self.chats()?.join(format!("{id}.json")), id)?.ok_or(CONFLICT)?;
        let (chat, base, _) = record.snapshot;
        if record.shelf.folder() != "trash" || p["revision"] != base {
            return Err(CONFLICT.into());
        }
        let mut entry = Deletion {
            purge: 1,
            id: id.to_owned(),
            operation: op.to_owned(),
            copies: Default::default(),
        };
        for (slot, item) in entry.copies.iter_mut().enumerate() {
            *item = self.copy_info(id, slot)?.map(|(_, hash)| hash);
        }
        let confirmation =
            revision(&serde_json::to_vec(&(scope, base, &entry)).map_err(|_| INVALID)?);
        let preview = json!({"title":chat["title"],"messages":chat["messages"].as_array().ok_or(BAD_CHAT)?.len()+record.paths.iter().map(|b|b.tail.len()).sum::<usize>(),
            "copies":entry.copies.iter().flatten().count(),"confirmation":confirmation});
        Ok((entry, preview))
    }

    pub fn preview_purge(&self, p: &Value, scope: &str) -> Result<Value, String> {
        let _guard = WRITER.lock().map_err(|_| SAVE_ERROR)?;
        Ok(self.plan_purge(p, scope)?.1)
    }

    pub fn purge(&self, p: &Value, scope: &str, stop: &AtomicBool) -> Result<Value, String> {
        let _guard = WRITER.lock().map_err(|_| SAVE_ERROR)?;
        let (entry, preview) = self.plan_purge(p, scope)?;
        if p["confirmation"] != preview["confirmation"] {
            return Err(CHANGED.into());
        }
        let base = p["revision"].as_str().ok_or(INVALID)?;
        let bytes = serde_json::to_vec(&entry).map_err(|_| INVALID)?;
        let write = Write::begin(self, "conversation.purge", &entry.id, p)?;
        write.run(self, crate::service_error_code, |txn| {
            if stop.load(Ordering::Acquire) {
                return Err("已取消永久删除。".into());
            }
            txn.publish(self, &entry.id, base, &bytes, "purge", CONFLICT)?;
            Ok(progress(
                preview["copies"].as_u64().unwrap_or_default() as usize
            ))
        })
    }

    pub fn purge_progress(&self, p: &Value, finish: bool) -> Result<Value, String> {
        let _guard = WRITER.lock().map_err(|_| SAVE_ERROR)?;
        let (id, op) = ids(p)?;
        let path = self.chats()?.join(format!("{id}.json"));
        if !exists(&path, false)? {
            return Err(INVALID.into());
        }
        let bytes = storage::read(&path, 2048).map_err(|_| INVALID)?;
        let entry = parse(serde_json::from_slice(&bytes).map_err(|_| INVALID)?, id)?;
        if entry.operation != op {
            return Err(INVALID.into());
        }
        let mut remaining = 0;
        for (slot, approved) in entry.copies.iter().enumerate() {
            match self.copy_info(id, slot) {
                Ok(None) => continue,
                Ok(Some((copy, digest))) if finish && approved.as_ref() == Some(&digest) => {
                    if fs::remove_file(copy).is_ok() && matches!(self.copy_info(id, slot), Ok(None))
                    {
                        continue;
                    }
                }
                _ => {}
            }
            remaining += 1;
        }
        Ok(progress(remaining))
    }
}

fn progress(remaining: usize) -> Value {
    json!({"state":if remaining==0{"cleared"}else{"pending"},"remaining":remaining})
}
