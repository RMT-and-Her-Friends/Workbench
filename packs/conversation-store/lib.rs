//! 会话文件、历史索引和写入回执。调用方提供已持有独占租约的私有目录。
mod history;
mod records;
use records::read_chat;
pub use records::{CONFLICT, Edit, Snapshot};
use rmt_service_sdk::{
    self as native,
    domain::{STEP_INPUT_LIMIT, valid_id},
};
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const CHAT_LIMIT: usize = 32 * 1024 * 1024;
const NOTICE_LIMIT: usize = 4096;

// Bound host-generated summaries before they enter the WebView's chat copy.
// The approval subject and tool arguments must never be silently truncated.
pub fn bound_notice(notice: &mut Value) {
    if let Value::String(text) = notice
        && text.len() > NOTICE_LIMIT
    {
        text.truncate(text.floor_char_boundary(NOTICE_LIMIT - '…'.len_utf8()));
        text.push('…');
    }
}

const BAD_CHAT: &str = "会话文件损坏或格式不受支持，原文件已保留。";

#[derive(Clone)]
pub struct Store(PathBuf);

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self(root)
    }
    pub fn chats(&self) -> Result<PathBuf, String> {
        directory(&self.0)?;
        let chats = self.0.join("chats");
        directory(&chats)?;
        Ok(chats)
    }

    pub fn list(&self, summaries: bool) -> Result<(Vec<Value>, usize), String> {
        let mut chats = Vec::new();
        let mut skipped = 0;
        for entry in fs::read_dir(self.chats()?).map_err(|_| "无法读取会话目录。")? {
            let Ok(entry) = entry else {
                skipped += 1;
                continue;
            };
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension().is_some_and(|ext| ext == "json") && valid_id(id) {
                match if summaries {
                    self.summary(&path, id)
                } else {
                    read_chat(&path, id)
                } {
                    Ok(Some(chat)) => chats.push(chat),
                    Ok(None) => {}
                    Err(_) => skipped += 1,
                }
            }
        }
        chats.sort_by_key(|chat| std::cmp::Reverse(chat["updated"].as_u64()));
        Ok((chats, skipped))
    }
}
pub fn service_error_code(detail: &str) -> &'static str {
    match detail {
        CONFLICT => "chatConflict",
        native::receipts::USED => "operationUsed",
        native::receipts::RECHECK => "writeUnknown",
        native::receipts::MISMATCH => "operationMismatch",
        _ => "ai",
    }
}
pub fn valid_model(model: &str) -> bool {
    model.len() <= 1024 && !model.contains(char::is_control)
}

pub fn valid_chat(chat: &Value, id: &str) -> bool {
    let millis = |v: &Value| v.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991);
    chat.as_object().is_some_and(|fields| fields.len() == 5)
        && chat["id"] == id
        && chat["title"]
            .as_str()
            .is_some_and(|s| s.chars().count() <= 80)
        && millis(&chat["created"])
        && millis(&chat["updated"])
        && chat["messages"]
            .as_array()
            .is_some_and(|messages| messages.iter().all(valid_message))
}

// Only presentation data survives a restart. Approval tickets, raw tool
// results and the model's original requests must never be replayed.
// 已发布对话格式的展示容量。更换智能体或调整新任务预算不得缩减历史。
const HISTORY_STEP_LIMIT: usize = 24;
const HISTORY_ROUND_LIMIT: u64 = 8;

fn valid_steps(value: &Value) -> bool {
    let Some(steps) = value.as_array() else {
        return false;
    };
    let mut round = 0;
    steps.len() <= HISTORY_STEP_LIMIT
        && steps.iter().enumerate().all(|(i, step)| {
            let Some(current) = step["round"].as_u64() else {
                return false;
            };
            if current == 0
                || current > HISTORY_ROUND_LIMIT
                || current < round
                || current > round + 1
            {
                return false;
            }
            round = current;
            step.as_object().is_some_and(|fields| fields.len() == 6)
                && step["seq"].as_u64() == Some(i as u64 + 1)
                && step["name"].as_str().is_some_and(|n| {
                    !n.is_empty()
                        && n.len() <= 64
                        && n.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                })
                && step["input"]
                    .as_str()
                    .is_some_and(|s| s.len() <= STEP_INPUT_LIMIT)
                && step["output"]
                    .as_str()
                    .is_some_and(|s| s.len() <= NOTICE_LIMIT)
                && matches!(
                    step["state"].as_str(),
                    Some(
                        "queued"
                            | "approval"
                            | "running"
                            | "success"
                            | "error"
                            | "denied"
                            | "stopped"
                    )
                )
        })
}

fn valid_message(message: &Value) -> bool {
    let Some(fields) = message.as_object() else {
        return false;
    };
    let Some(text) = message["content"].as_str() else {
        return false;
    };
    match message["role"].as_str() {
        Some("user") => fields.len() == 2 && !text.trim().is_empty(),
        Some("assistant") => {
            fields.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "role" | "content" | "model" | "error" | "status" | "steps" | "interrupted"
                )
            }) && fields
                .get("model")
                .is_none_or(|m| m.as_str().is_some_and(valid_model))
                && fields
                    .get("error")
                    .is_none_or(|e| e.as_str().is_some_and(|s| s.len() <= NOTICE_LIMIT))
                && fields.get("interrupted").is_none_or(|old| {
                    message["status"] == "done"
                        && old["role"] == "assistant"
                        && old["status"] != "done"
                        && old.get("steps").is_none()
                        && old.get("interrupted").is_none()
                        && valid_message(old)
                })
                && fields.get("steps").is_none_or(valid_steps)
                && fields.get("status").is_none_or(|s| {
                    matches!(s.as_str(), Some("streaming" | "stopped" | "error" | "done"))
                })
        }
        _ => false,
    }
}

// Check each component below the session's canonical root before opening it.
pub fn exists(path: &Path, directory: bool) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("无法访问本地 AI 数据。".into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err("本地 AI 数据路径不能使用重解析点。".into());
        }
    }
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err("本地 AI 数据路径无效。".into());
    }
    Ok(true)
}

pub fn directory(path: &Path) -> Result<(), String> {
    if !exists(path, true)? {
        if let Err(e) = fs::create_dir(path)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err("无法创建本地 AI 数据目录。".into());
        }
        if !exists(path, true)? {
            return Err("无法访问本地 AI 数据目录。".into());
        }
    }
    Ok(())
}
