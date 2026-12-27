//! Create without overwriting and publish exact edits from a staged file.
use crate::{MAX_TEXT, TOO_LONG, read::read_text};
use rmt_local_path::{
    ACCESS, BAD_PATH, open_path,
    save::{CREATE_ERROR, SaveError, lock_source, save},
    validate_mutation,
};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::atomic::AtomicBool};

pub(super) fn validate_destination(path: &str) -> Result<(), String> {
    validate_mutation(path)?;
    if !matches!(
        Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("txt" | "md" | "markdown" | "rst" | "log" | "csv" | "tsv" | "json" | "jsonl")
    ) {
        return Err("仅能写入 txt、md、markdown、rst、log、csv、tsv、json、jsonl 文件。".into());
    }
    Ok(())
}

pub(super) fn create(path: &Path, text: &str, cancelled: &AtomicBool) -> Result<Value, SaveError> {
    let _parents = open_path(path.parent().ok_or(BAD_PATH)?, true, cancelled)?;
    // Refuse occupied paths, including dangling links. Publication
    // still enforces no-replace if a target appears after this check.
    if !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Err(CREATE_ERROR.into());
    }
    save(path, text.as_bytes(), None, cancelled)?;
    Ok(json!({"created":true,"bytes":text.len()}))
}

pub(super) fn edit(
    path: &Path,
    old: &str,
    new: &str,
    cancelled: &AtomicBool,
) -> Result<Value, SaveError> {
    let bytes = update(path, cancelled, |before| replace_unique(before, old, new))?;
    Ok(json!({"replacements":1,"bytes":bytes}))
}

pub(super) fn append(path: &Path, text: &str, cancelled: &AtomicBool) -> Result<Value, SaveError> {
    let bytes = update(path, cancelled, |before| {
        if before.len() + text.len() > MAX_TEXT {
            return Err(TOO_LONG.into());
        }
        Ok(format!("{before}{text}"))
    })?;
    Ok(json!({"appended":text.len(),"bytes":bytes}))
}

fn update(
    path: &Path,
    cancelled: &AtomicBool,
    change: impl FnOnce(&str) -> Result<String, String>,
) -> Result<usize, SaveError> {
    let mut handles = open_path(path, false, cancelled)?;
    let source = lock_source(path, handles.pop().ok_or(ACCESS)?)?;
    let before = read_text(&source, cancelled)?;
    let after = change(&before)?;
    save(
        path,
        after.as_bytes(),
        Some((&source, before.as_bytes())),
        cancelled,
    )?;
    Ok(after.len())
}

fn replace_unique(text: &str, old: &str, new: &str) -> Result<String, String> {
    let Some(start) = text.find(old) else {
        return Err("没有找到完全匹配的原文，请重新读取文件。".into());
    };
    // A non-overlapping match iterator would miss the second "aa" in "aaa".
    if text.rfind(old) != Some(start) {
        return Err("原文匹配到多处，请提供更多上下文。".into());
    }
    let updated = text.replacen(old, new, 1);
    if updated.len() > MAX_TEXT {
        return Err(TOO_LONG.into());
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{call, isolated};
    use rmt_local_path::save::CONFLICT;

    #[test]
    fn publication_rechecks_identity_and_content_without_truncating() {
        isolated(|root| {
            let path = root.join("note.txt");
            fs::write(&path, b"before").unwrap();
            let cancel = AtomicBool::new(false);
            let pinned = open_path(&path, false, &cancel).unwrap().pop().unwrap();
            let source = lock_source(&path, pinned).unwrap();
            assert_eq!(
                save(&path, b"after", Some((&source, b"stale")), &cancel).unwrap_err(),
                SaveError::Unchanged(CONFLICT.into())
            );
            assert!(
                call(
                    "edit_file",
                    json!({"path":path,"old_text":"before","new_text":"new"})
                )
                .is_err()
            );
            fs::rename(&path, root.join("previous.txt")).unwrap();
            fs::write(&path, b"before").unwrap();
            assert_eq!(
                save(&path, b"after", Some((&source, b"before")), &cancel).unwrap_err(),
                SaveError::Unchanged(CONFLICT.into())
            );
            drop(source);
            assert_eq!(fs::read_to_string(&path).unwrap(), "before");
            assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        });
    }
}
