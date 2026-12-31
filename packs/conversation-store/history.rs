//! The chat file remains authoritative. Cache only sidebar metadata,
//! invalidate it on replacement, and validate the full record before use.
use super::{BAD_CHAT, CHAT_LIMIT, Store, directory, exists, read_chat, valid_id};
use rmt_runtime::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Summary {
    id: String,
    title: String,
    created: u64,
    updated: u64,
    revision: String,
    stamp: (u64, u64, u32),
}

fn stamp(path: &Path) -> Option<(u64, u64, u32)> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > CHAT_LIMIT as u64 {
        return None;
    }
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((metadata.len(), modified.as_secs(), modified.subsec_nanos()))
}

fn project(chat: &Value, revision: &str) -> Value {
    json!({"id":chat["id"],"title":chat["title"],"created":chat["created"],"updated":chat["updated"],"revision":revision})
}

impl Store {
    fn index_path(&self, id: &str) -> Option<PathBuf> {
        let dir = self.0.join("history");
        directory(&dir).ok()?;
        Some(dir.join(format!("{id}.json")))
    }

    fn cached(&self, path: &Path, id: &str) -> Option<Value> {
        let bytes = storage::read(&self.index_path(id)?, 4096).ok()?;
        let row: Summary = serde_json::from_slice(&bytes).ok()?;
        if row.id != id
            || !super::records::valid_digest(&row.revision)
            || row.title.chars().count() > 80
            || row.stamp != stamp(path)?
            || row.created.max(row.updated) > 9_007_199_254_740_991
        {
            return None;
        }
        Some(
            json!({"id":row.id,"title":row.title,"created":row.created,"updated":row.updated,"revision":row.revision}),
        )
    }

    pub(super) fn cache_summary(&self, path: &Path, id: &str, chat: &Value, revision: &str) {
        if let (Some(dest), Some(stamp)) = (self.index_path(id), stamp(path)) {
            let mut row = project(chat, revision);
            row["stamp"] = json!(stamp);
            // Index failures never change the outcome of a published chat write.
            if let Ok(bytes) = serde_json::to_vec(&row) {
                let _ = storage::write(&dest, &bytes);
            }
        }
    }

    pub(super) fn forget_summary(&self, id: &str) {
        if let Some(path) = self.index_path(id) {
            let _ = fs::remove_file(path);
        }
    }

    pub(super) fn summary(&self, path: &Path, id: &str) -> Result<Option<Value>, String> {
        if !exists(path, false)? {
            return Ok(None);
        }
        if let Some(cached) = self.cached(path, id) {
            return Ok(Some(cached));
        }
        let before = stamp(path);
        let Some(chat) = read_chat(path, id)? else {
            return Ok(None);
        };
        let revision = chat["revision"].as_str().ok_or(BAD_CHAT)?;
        if let Some(folder) = chat.get("folder") {
            let mut row = project(&chat, revision);
            row["folder"] = folder.clone();
            return Ok(Some(row));
        }
        // 不允许旧列表在归档或回收提交之后用新文件时间戳重新发布旧索引。
        if let Ok(_writer) = super::records::WRITER.try_lock()
            && before == stamp(path)
        {
            self.cache_summary(path, id, &chat, revision);
        }
        Ok(Some(project(&chat, revision)))
    }

    pub fn read(&self, id: &str) -> Result<Value, String> {
        if !valid_id(id) {
            return Err("会话编号无效。".into());
        }
        read_chat(&self.chats()?.join(format!("{id}.json")), id)?.ok_or_else(|| BAD_CHAT.into())
    }

    // Search is deliberately separate from opening the history. Only IDs
    // leave this worker, and newer queries can cancel between records.
    pub fn search(&self, query: &str, cancelled: impl Fn() -> bool) -> Result<Value, String> {
        self.search_in(query, "active", cancelled)
    }

    pub fn search_in(
        &self,
        query: &str,
        folder: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value, String> {
        let query = query.trim().to_lowercase();
        let mut matches = vec![];
        let mut skipped = 0;
        if query.is_empty() {
            return Ok(json!(matches));
        }
        for entry in fs::read_dir(self.chats()?).map_err(|_| "无法读取会话目录。")? {
            if cancelled() {
                return Ok(Value::Null);
            }
            let Ok(entry) = entry else {
                skipped += 1;
                continue;
            };
            let path = entry.path();
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|id| valid_id(id))
            else {
                continue;
            };
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let chat = match read_chat(&path, id) {
                Ok(Some(chat)) => chat,
                Ok(None) => continue,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            if chat["folder"].as_str().unwrap_or("active") != folder {
                continue;
            }
            if chat["messages"].as_array().is_some_and(|list| {
                list.iter().any(|m| {
                    m["content"]
                        .as_str()
                        .is_some_and(|text| text.to_lowercase().contains(&query))
                })
            }) {
                matches.push(id.to_owned());
            }
        }
        Ok(if skipped == 0 {
            json!(matches)
        } else {
            json!({"ids":matches,"skipped":skipped})
        })
    }
}
