//! Compare and publish the chat and its private binding as one record.
mod exchange;
mod paths;
mod purge;
use super::{BAD_CHAT, CHAT_LIMIT, Store, directory, exists, valid_chat, valid_id};
use crate::native::receipts::{self, Documents, Write};
use base64::prelude::*;
use rmt_runtime::storage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

// Session owns the cross-process data lease. Serialize competing Store
// instances in that session from revision comparison through publication.
pub(super) static WRITER: Mutex<()> = Mutex::new(());
pub const CONFLICT: &str = "会话已更改或删除，请重新打开会话后再试。";
const SAVE_ERROR: &str = "无法保存会话，请检查磁盘空间和目录权限。";

pub type Snapshot = (Value, String, Option<String>);

#[derive(Serialize)]
struct Record<'a> {
    #[serde(flatten)]
    chat: &'a Value,
    #[serde(rename = "_host")]
    host: Metadata,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    // Distinguish identical writes and deletion followed by re-creation.
    nonce: String,
    recipient: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    paths: Vec<paths::Branch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported_through: Option<usize>,
    #[serde(default, skip_serializing_if = "Shelf::is_active")]
    shelf: Shelf,
}

#[derive(Default, Copy, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Shelf {
    #[default]
    Active,
    Archive,
    Trash,
    TrashedArchive,
}
impl Shelf {
    fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }
    fn folder(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archive => "archive",
            Self::Trash | Self::TrashedArchive => "trash",
        }
    }
    fn apply(self, action: &str) -> Result<Self, String> {
        match (self, action) {
            (Self::Active, "archive") | (Self::TrashedArchive, "restore") => Ok(Self::Archive),
            (Self::Archive, "unarchive") | (Self::Trash, "restore") => Ok(Self::Active),
            (Self::Active, "trash") => Ok(Self::Trash),
            (Self::Archive, "trash") => Ok(Self::TrashedArchive),
            _ => Err("当前会话所在位置不支持这项操作。".into()),
        }
    }
}

fn revision(bytes: &[u8]) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

pub(super) fn valid_digest(value: &str) -> bool {
    value.len() == 43 && BASE64_URL_SAFE_NO_PAD.decode(value).is_ok()
}

pub(super) struct OnDisk {
    paths: Vec<paths::Branch>,
    imported_through: Option<usize>,
    shelf: Shelf,
    snapshot: Snapshot,
    legacy: Option<Vec<u8>>,
}

pub(super) fn read_record(path: &Path, id: &str) -> Result<Option<OnDisk>, String> {
    if !exists(path, false)? {
        return Ok(None);
    }
    let bytes = storage::read(path, CHAT_LIMIT).map_err(|_| BAD_CHAT)?;
    let mut chat: Value = serde_json::from_slice(&bytes).map_err(|_| BAD_CHAT)?;
    if chat.get("purge").is_some() {
        purge::deleted(chat, id)?;
        return Ok(None);
    }
    let fields = chat.as_object_mut().ok_or(BAD_CHAT)?;
    let legacy = !fields.contains_key("_host");
    let mut shelf = Shelf::Active;
    let mut imported_through = None;
    let mut paths = Vec::new();
    let recipient = match fields.remove("_host") {
        None => None, // Legacy files provide no evidence of the recipient.
        Some(value) => {
            if value.get("recipient").is_none() {
                return Err(BAD_CHAT.into());
            }
            let meta: Metadata = serde_json::from_value(value).map_err(|_| BAD_CHAT)?;
            if meta.nonce.len() != 32
                || BASE64_URL_SAFE_NO_PAD.decode(meta.nonce).is_err()
                || meta
                    .recipient
                    .as_deref()
                    .is_some_and(|id| !valid_digest(id))
            {
                return Err(BAD_CHAT.into());
            }
            paths = meta.paths;
            shelf = meta.shelf;
            imported_through = meta.imported_through;
            meta.recipient
        }
    };
    if !valid_chat(&chat, id)
        || imported_through
            .is_some_and(|n| n == 0 || n > chat["messages"].as_array().map_or(0, Vec::len))
    {
        return Err(BAD_CHAT.into());
    }
    paths::check(&chat, &paths)?;
    Ok(Some(OnDisk {
        paths,
        imported_through,
        shelf,
        snapshot: (chat, revision(&bytes), recipient),
        legacy: legacy.then_some(bytes),
    }))
}

impl OnDisk {
    pub(super) fn matches_query(&self, folder: &str, query: &str) -> bool {
        self.shelf.folder() == folder
            && self.snapshot.0["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(self.paths.iter().flat_map(|b| &b.tail))
                .any(|m| {
                    m["content"]
                        .as_str()
                        .is_some_and(|s| s.to_lowercase().contains(query))
                })
    }
}

fn read_snapshot(path: &Path, id: &str) -> Result<Option<Snapshot>, String> {
    Ok(read_record(path, id)?.map(|record| record.snapshot))
}

pub(super) fn read_chat(path: &Path, id: &str) -> Result<Option<Value>, String> {
    Ok(read_record(path, id)?.map(|record| {
        let (mut chat, revision, _) = record.snapshot;
        if let Some(n) = record.imported_through {
            chat["importedThrough"] = Value::from(n);
        }
        if !record.shelf.is_active() {
            chat["folder"] = Value::from(record.shelf.folder());
        }
        chat["revision"] = Value::String(revision);
        chat
    }))
}

impl Documents for Store {
    fn area(&self) -> Result<PathBuf, String> {
        directory(&self.0)?;
        Ok(self.0.clone())
    }
    fn document(&self, id: &str) -> Result<PathBuf, String> {
        if !valid_id(id) {
            return Err(BAD_CHAT.into());
        }
        Ok(self.chats()?.join(format!("{id}.json")))
    }
    fn revision(&self, bytes: &[u8]) -> String {
        revision(bytes)
    }
    fn limit(&self) -> usize {
        CHAT_LIMIT
    }
}

pub enum Edit {
    Paths(Vec<paths::Branch>),
    Import,
    Admission,
    Reply,
    Summary,
    Organize(String),
}
impl Store {
    pub fn write_status(&self, params: &Value) -> Result<Value, String> {
        let _guard = WRITER.lock().map_err(|_| SAVE_ERROR)?;
        receipts::status(self, params, |commit| {
            let mut result = serde_json::json!({"revision":commit.revision});
            if commit.reference == "summary" {
                let (chat, revision, _) = self.snapshot(commit.object)?.ok_or(CONFLICT)?;
                if revision != commit.revision {
                    return Err(CONFLICT.into());
                }
                let original = chat["messages"]
                    .as_array()
                    .and_then(|m| m.last())
                    .and_then(|row| row.get("interrupted"))
                    .ok_or(BAD_CHAT)?;
                result["interrupted"] = original.clone();
            }
            Ok(result)
        })
    }
    pub fn snapshot(&self, id: &str) -> Result<Option<Snapshot>, String> {
        if !valid_id(id) {
            return Err("会话编号无效。".into());
        }
        read_snapshot(&self.chats()?.join(format!("{id}.json")), id)
    }

    pub fn organize(&self, params: &Value) -> Result<Value, String> {
        let id = params["id"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or(BAD_CHAT)?;
        let base = params["revision"].as_str().ok_or(CONFLICT)?;
        let action = params["action"].as_str().ok_or(CONFLICT)?;
        if !params["operationId"].as_str().is_some_and(valid_id) {
            return Err("缺少操作编号。".into());
        }
        let write = Write::begin(self, "conversation.organize", id, params)?;
        write.run(self, crate::service_error_code, |txn| {
            let record =
                read_record(&self.chats()?.join(format!("{id}.json")), id)?.ok_or(CONFLICT)?;
            let (chat, revision, _) = record.snapshot;
            if revision != base {
                return Err(CONFLICT.into());
            }
            let folder = record.shelf.apply(action)?.folder();
            let revision =
                self.write_record(txn, &chat, Some(base), None, Edit::Organize(action.into()))?;
            Ok(serde_json::json!({"revision":revision,"folder":folder}))
        })
    }

    pub fn rename(&self, method: &str, params: &Value) -> Result<Value, String> {
        let id = params["id"].as_str().ok_or(BAD_CHAT)?;
        let revision = params["revision"].as_str().ok_or(CONFLICT)?;
        let write = Write::begin(self, method, id, params)?;
        write.run(self, crate::service_error_code, |txn| {
            let (mut chat, current, _) = self.snapshot(id)?.ok_or(CONFLICT)?;
            if revision != current {
                return Err(CONFLICT.into());
            }
            chat["title"] = params["title"].clone();
            let revision = self.save_reply(txn, &chat, Some(revision), None)?;
            Ok(serde_json::json!({"revision":revision}))
        })
    }

    // Only admission of a reviewed turn can add a question. Progress saves
    // can update the title and the current answer, including a retry trace.
    pub fn save_reply(
        &self,
        write: &mut Write,
        chat: &Value,
        expected: Option<&str>,
        bind: Option<&str>,
    ) -> Result<String, String> {
        self.write_record(write, chat, expected, bind, Edit::Reply)
    }

    pub fn write_record(
        &self,
        write: &mut Write,
        chat: &Value,
        expected: Option<&str>,
        bind: Option<&str>,
        edit: Edit,
    ) -> Result<String, String> {
        let reply = matches!(edit, Edit::Reply);
        let id = chat["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("会话编号无效。")?;
        if !valid_chat(chat, id) || bind.is_some_and(|id| !id.is_empty() && !valid_digest(id)) {
            return Err("会话格式无效，请检查标题、时间和消息。".into());
        }
        let _guard = WRITER.lock().map_err(|_| SAVE_ERROR)?;
        let path = self.chats()?.join(format!("{id}.json"));
        let mut first_archive = false;
        let mut branches = Vec::new();
        let (previous, legacy, shelf, imported_through) = match (read_record(&path, id)?, expected)
        {
            (None, None) if !reply && !matches!(edit, Edit::Organize(_)) => (
                None,
                None,
                Shelf::Active,
                matches!(edit, Edit::Import)
                    .then(|| chat["messages"].as_array().map_or(0, Vec::len)),
            ),
            (
                Some(OnDisk {
                    snapshot: (before, current, recipient),
                    paths,
                    legacy,
                    imported_through,
                    shelf,
                }),
                Some(expected),
            ) if current == expected && !matches!(edit, Edit::Import) => {
                branches = paths;
                if let Some(n) = imported_through
                    && before["messages"].as_array().and_then(|a| a.get(..n))
                        != chat["messages"].as_array().and_then(|a| a.get(..n))
                {
                    return Err(CONFLICT.into());
                }
                if reply && !same_questions(&before, chat) {
                    return Err(CONFLICT.into());
                }
                first_archive = !reply && has_archive(chat) && !has_archive(&before);
                let next = match &edit {
                    Edit::Organize(action) if before == *chat && bind.is_none() => {
                        shelf.apply(action)?
                    }
                    Edit::Organize(_) => return Err(CONFLICT.into()),
                    _ if !shelf.is_active() => return Err("请先恢复会话再继续编辑。".into()),
                    _ => shelf,
                };
                (recipient, legacy, next, imported_through)
            }
            _ => return Err(CONFLICT.into()),
        };
        if imported_through == Some(0) {
            return Err(BAD_CHAT.into());
        }
        let summary = matches!(edit, Edit::Summary);
        if let Edit::Paths(new) = edit {
            branches = new;
        }
        paths::check(chat, &branches)?;
        let host = Metadata {
            paths: branches,
            imported_through,
            shelf,
            nonce: rmt_runtime::token().map_err(|_| SAVE_ERROR)?,
            recipient: match bind {
                None => previous,
                Some("") => None, // A limited disclosure grants no future history access.
                Some(id) => Some(id.to_owned()),
            },
        };
        let bytes = serde_json::to_vec(&Record { chat, host }).map_err(|_| "无法编码会话。")?;
        if bytes.len() > CHAT_LIMIT {
            return Err("单条会话过大，请新建会话。".into());
        }
        if let Some(original) = legacy {
            let dir = self.0.join("chat-upgrade");
            directory(&dir).map_err(|_| "无法创建会话升级前备份目录，原会话未改动。")?;
            rmt_runtime::upgrade::preserve(&dir.join(format!("{id}.json")), &original, "会话")?;
            if storage::read(&path, CHAT_LIMIT).map_err(|_| CONFLICT)? != original {
                return Err(CONFLICT.into());
            }
        }
        if first_archive {
            // Keep an independently readable pre-attachment file for older hosts.
            let dir = self.0.join("chat-before-summary");
            directory(&dir).map_err(|_| "无法创建整理前备份目录，原会话未改动。")?;
            let copy = dir.join(format!("{id}.json"));
            let original = storage::read(&path, CHAT_LIMIT).map_err(|_| CONFLICT)?;
            if Some(revision(&original).as_str()) != expected {
                return Err(CONFLICT.into());
            }
            // A failed publication can leave the first backup in place.
            if let Some(record) = read_record(&copy, id)? {
                if has_archive(&record.snapshot.0)
                    || record.snapshot.0["created"] != chat["created"]
                {
                    return Err(CONFLICT.into());
                }
            } else {
                rmt_runtime::upgrade::preserve(&copy, &original, "整理前会话")?;
            }
            if storage::read(&path, CHAT_LIMIT).map_err(|_| CONFLICT)? != original {
                return Err(CONFLICT.into());
            }
        }
        let reference = if summary { "summary" } else { "" };
        let revision = write.publish(
            self,
            id,
            expected.unwrap_or_default(),
            &bytes,
            reference,
            CONFLICT,
        )?;
        if shelf.is_active()
            && chat["messages"]
                .as_array()
                .and_then(|a| a.last())
                .is_none_or(|msg| msg["status"] != "streaming")
        {
            self.cache_summary(&path, id, chat, &revision);
        } else if !shelf.is_active() {
            self.forget_summary(id);
        }
        Ok(revision)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("会话编号无效。".into());
        }
        let _guard = WRITER.lock().map_err(|_| "无法删除会话。")?;
        receipts::invalidate(self, id)?;
        let path = self.chats()?.join(format!("{id}.json"));
        if read_snapshot(&path, id)?.is_some() {
            // Do not retain a second copy of a conversation the user deletes.
            let dir = self.0.join("chat-upgrade");
            if exists(&dir, true)? {
                let copy = dir.join(format!("{id}.json"));
                if let Some(record) = read_record(&copy, id)? {
                    if record.legacy.is_none() {
                        return Err(BAD_CHAT.into());
                    }
                    fs::remove_file(copy)
                        .map_err(|_| "无法删除会话升级前备份，请检查目录权限。")?;
                }
            }
            let dir = self.0.join("chat-before-summary");
            if exists(&dir, true)? {
                let copy = dir.join(format!("{id}.json"));
                if read_record(&copy, id)?.is_some() {
                    fs::remove_file(copy).map_err(|_| "无法删除整理前备份，请检查目录权限。")?;
                }
            }
            fs::remove_file(path).map_err(|_| "无法删除会话，请检查目录权限。")?;
            self.forget_summary(id);
        }
        Ok(())
    }
}

fn has_archive(chat: &Value) -> bool {
    chat["messages"]
        .as_array()
        .is_some_and(|m| m.iter().any(|v| v.get("interrupted").is_some()))
}

fn same_questions(old: &Value, new: &Value) -> bool {
    fn questions(chat: &Value) -> impl Iterator<Item = (usize, &Value)> {
        chat["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, m)| m["role"] == "user")
    }
    fn archives(chat: &Value) -> impl Iterator<Item = (usize, &Value)> {
        chat["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(i, m)| m.get("interrupted").map(|v| (i, v)))
    }
    old["created"] == new["created"]
        && questions(old).eq(questions(new))
        && archives(old).eq(archives(new))
}
