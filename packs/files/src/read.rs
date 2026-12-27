//! Bounded local text reads, listing, and literal searches.
use crate::{MAX_TEXT, identity};
use rmt_local_path::{ACCESS, NOT_TEXT, allowed_name, check, open_path, ordinary, validate_path};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::Read,
    path::Path,
    sync::atomic::AtomicBool,
};

const MAX_ENTRIES: usize = 100;
const TOO_LARGE: &str = "文件超过 16 KiB，未读取内容。";
const MAX_MATCHES: usize = 20;
const MAX_DEPTH: usize = 4;
const MAX_VISITS: usize = 256;

pub(super) fn read_file(path: &Path, cancelled: &AtomicBool) -> Result<Value, String> {
    let handles = open_path(path, false, cancelled)?;
    let file = handles.last().ok_or(ACCESS)?;
    let text = read_text(file, cancelled)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(json!({"text":text}))
}

pub(super) fn read_text(file: &File, cancelled: &AtomicBool) -> Result<String, String> {
    let meta = file.metadata().map_err(|_| ACCESS)?;
    identity(file)?;
    if meta.len() > MAX_TEXT as u64 {
        return Err(TOO_LARGE.into());
    }
    check(cancelled)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_TEXT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ACCESS)?;
    if bytes.len() > MAX_TEXT {
        return Err(TOO_LARGE.into());
    }
    let text = String::from_utf8(bytes).map_err(|_| NOT_TEXT)?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(NOT_TEXT.into());
    }
    Ok(text)
}

pub(super) fn list_directory(path: &Path, cancelled: &AtomicBool) -> Result<Value, String> {
    let _handles = open_path(path, true, cancelled)?;
    let parent = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let mut entries = Vec::new();
    let mut truncated = false;
    check(cancelled)?;
    for (index, entry) in fs::read_dir(path).map_err(|_| ACCESS)?.enumerate() {
        check(cancelled)?;
        if index >= 1024 {
            // Bound work even for directories consisting entirely of hidden names.
            truncated = true;
            break;
        }
        let entry = entry.map_err(|_| ACCESS)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !allowed_name(parent, &name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !ordinary(&meta) {
            continue;
        }
        if entries.len() == MAX_ENTRIES {
            truncated = true;
            break;
        }
        let kind = if meta.is_dir() { "directory" } else { "file" };
        entries.push((name, kind));
    }
    entries.sort_unstable();
    let mut items = Vec::new();
    let mut paths = Vec::new();
    // Keep the result below 64 KiB even when paths contain many escaped
    // separators. Both arrays end at the same entry.
    let mut budget = 60 * 1024;
    for (name, kind) in entries {
        let absolute = path.join(&name);
        if !absolute
            .to_str()
            .is_some_and(|s| validate_path(s, true).is_ok())
        {
            truncated = true;
            continue;
        }
        let item = json!({"name":name,"kind":kind});
        let full = json!(absolute);
        let size = item.to_string().len() + full.to_string().len() + 2;
        if size > budget {
            truncated = true;
            break;
        }
        budget -= size;
        items.push(item);
        paths.push(full);
    }
    Ok(json!({"entries":items,"paths":paths,"truncated":truncated}))
}

pub(super) fn search(root: &Path, query: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    let mut pending = VecDeque::from([(root.to_owned(), 1)]);
    let mut hits = Vec::new();
    let mut visits = 0;
    let mut truncated = false;
    let mut budget = MAX_TEXT;
    'walk: while let Some((path, depth)) = pending.pop_front() {
        check(cancelled)?;
        let _parents = match open_path(&path, true, cancelled) {
            Ok(handles) => handles,
            Err(_) if depth > 1 => continue,
            Err(error) => return Err(error),
        };
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(_) if depth > 1 => continue,
            Err(_) => return Err(ACCESS.into()),
        };
        let parent = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        for entry in entries {
            check(cancelled)?;
            visits += 1;
            if visits > MAX_VISITS {
                truncated = true;
                break 'walk;
            }
            let Ok(entry) = entry else { continue };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !allowed_name(parent, &name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !ordinary(&meta) {
                continue;
            }
            let child = entry.path();
            let Some(absolute) = child.to_str() else {
                continue;
            };
            // File names follow the directory-listing policy. Only the
            // content branch below may open a file as text.
            if validate_path(absolute, true).is_err() {
                continue;
            }
            if meta.is_dir() {
                if depth < MAX_DEPTH {
                    pending.push_back((child, depth + 1));
                } else {
                    truncated = true;
                }
                continue;
            }
            let file = if meta.len() <= MAX_TEXT as u64 && validate_path(absolute, false).is_ok() {
                read_file(&child, cancelled).ok()
            } else {
                None
            };
            let text = file
                .as_ref()
                .and_then(|v| v["text"].as_str())
                .unwrap_or_default();
            let lines = std::iter::once((None, name.as_str())).chain(
                text.lines()
                    .enumerate()
                    .map(|(i, line)| (Some(i + 1), line)),
            );
            for (number, line) in lines {
                let Some(offset) = line.find(query) else {
                    continue;
                };
                check(cancelled)?;
                let start = line[..offset]
                    .char_indices()
                    .rev()
                    .nth(29)
                    .map_or(0, |(i, _)| i);
                let snippet: String = line[start..].chars().take(160).collect();
                let kind = if number.is_some() { "text" } else { "name" };
                let hit = json!({"path":absolute,"kind":kind,"line":number,"snippet":snippet});
                let size = hit.to_string().len() + 1;
                if hits.len() == MAX_MATCHES || size > budget {
                    truncated = true;
                    break 'walk;
                }
                budget -= size;
                hits.push(hit);
            }
        }
    }
    check(cancelled)?;
    Ok(json!({"matches":hits,"truncated":truncated}))
}
