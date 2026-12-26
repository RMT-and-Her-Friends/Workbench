//! Create without overwriting and publish exact edits from a staged file.
use crate::{MAX_TEXT, TOO_LONG, identity, read::read_text};
use rmt_local_path::{ACCESS, BAD_PATH, check, open_path, ordinary, validate_path};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Seek, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

const CONFLICT: &str = "文件正在使用或已变更，请重新读取后再试。";
const CREATE_ERROR: &str = "无法新建文件。请确认目录可写且目标名称尚未被占用。";
const WRITE_ERROR: &str = "无法保存文件，请检查权限和可用空间。";

pub(super) fn validate_destination(path: &str) -> Result<(), String> {
    validate_path(path, false)?;
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    let (parent, name) = lower.rsplit_once('/').ok_or(BAD_PATH)?;
    let extension = name.rsplit_once('.').map(|(_, ext)| ext);
    if !matches!(
        extension,
        Some("txt" | "md" | "markdown" | "rst" | "log" | "csv" | "tsv" | "json" | "jsonl")
    ) {
        return Err("仅能写入 txt、md、markdown、rst、log、csv、tsv、json、jsonl 文件。".into());
    }
    if !parent.contains('/')
        || parent.split('/').any(|part| {
            matches!(
                part,
                "windows"
                    | "program files"
                    | "program files (x86)"
                    | "programdata"
                    | "startup"
                    | "启动"
                    | "start menu"
                    | "launchagents"
                    | "launchdaemons"
                    | "startupitems"
                    | "node_modules"
                    | "webview"
            )
        })
        || lower
            .match_indices("/appdata/")
            .any(|(i, _)| !lower[i..].starts_with("/appdata/local/temp/"))
        || matches!(
            name,
            "manifest.json"
                | "package.json"
                | "package-lock.json"
                | "composer.json"
                | "settings.json"
                | "tasks.json"
                | "launch.json"
                | "config.json"
                | "extensions.json"
                | "tsconfig.json"
        )
    {
        return Err(BAD_PATH.into());
    }
    #[cfg(unix)]
    if matches!(
        lower.split('/').nth(1),
        Some("bin" | "sbin" | "lib" | "etc" | "usr" | "boot" | "system")
    ) || lower.starts_with("/private/etc/")
    {
        return Err(BAD_PATH.into());
    }
    Ok(())
}

pub(super) fn create(path: &Path, text: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    let _parents = open_path(path.parent().ok_or(BAD_PATH)?, true, cancelled)?;
    // Refuse occupied paths, including dangling links. Publication
    // still enforces no-replace if a target appears after this check.
    if !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Err(CREATE_ERROR.into());
    }
    save(path, text, None, cancelled)?;
    Ok(json!({"created":true,"bytes":text.len()}))
}

pub(super) fn edit(
    path: &Path,
    old: &str,
    new: &str,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    let mut handles = open_path(path, false, cancelled)?;
    let mut source = lock_source(path, handles.pop().ok_or(ACCESS)?)?;
    let before = read_text(&source, cancelled)?;
    let after = replace_unique(&before, old, new)?;
    save(path, &after, Some((&mut source, &before)), cancelled)?;
    Ok(json!({"replacements":1,"bytes":after.len()}))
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

// The initial handle obtained by open_path pins the target while we open a
// read-only handle that permits atomic replacement but excludes other writers.
fn lock_source(path: &Path, pinned: File) -> Result<File, String> {
    #[cfg(windows)]
    let source = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        let file = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
            .open(path)
            .map_err(|_| CONFLICT)?;
        drop(pinned);
        file
    };
    #[cfg(unix)]
    let source = {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        let meta = pinned.metadata().map_err(|_| ACCESS)?;
        // Replacing the inode must not change another owner's access or
        // create an executable from tool-supplied text.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o111 != 0 {
            return Err(ACCESS.into());
        }
        pinned
    };
    let meta = source.metadata().map_err(|_| ACCESS)?;
    if !meta.is_file() || !ordinary(&meta) || meta.permissions().readonly() {
        return Err(ACCESS.into());
    }
    source.try_lock().map_err(|_| CONFLICT)?;
    Ok(source)
}

// Write and sync the new bytes without truncating the original. A matching
// filename alone is insufficient: another editor may have replaced the inode.
fn save(
    path: &Path,
    text: &str,
    edit: Option<(&mut File, &str)>,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    check(cancelled)?;
    let nonce = rmt_mcp_server::token().map_err(|_| WRITE_ERROR)?;
    let temp = path.with_file_name(format!(".rmt-{nonce}.tmp"));
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let mut out = options.open(&temp).map_err(|_| WRITE_ERROR)?;
    let replace = edit.is_some();
    let result = (|| {
        out.write_all(text.as_bytes()).map_err(|_| WRITE_ERROR)?;
        #[cfg(unix)]
        if let Some((source, _)) = &edit {
            let permissions = source.metadata().map_err(|_| CONFLICT)?.permissions();
            out.set_permissions(permissions).map_err(|_| WRITE_ERROR)?;
        }
        out.sync_all().map_err(|_| WRITE_ERROR)?;
        if let Some((source, before)) = edit {
            let current = open_path(path, false, cancelled)?;
            if identity(current.last().ok_or(CONFLICT)?)? != identity(source)? {
                return Err(CONFLICT.into());
            }
            source.rewind().map_err(|_| CONFLICT)?;
            if read_text(source, cancelled)? != before {
                return Err(CONFLICT.into());
            }
        }
        check(cancelled)?;
        drop(out);
        publish(&temp, path, replace)
    })();
    if result.is_err() || (cfg!(unix) && !replace) {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn publish(temp: &Path, target: &Path, replace: bool) -> Result<(), String> {
    use windows::{
        Win32::Storage::FileSystem::{
            MOVEFILE_WRITE_THROUGH, MoveFileExW, REPLACE_FILE_FLAGS, ReplaceFileW,
        },
        core::{HSTRING, PCWSTR},
    };
    let temp = HSTRING::from(temp.as_os_str());
    let target = HSTRING::from(target.as_os_str());
    // SAFETY: both paths are owned NUL-terminated strings. The create branch
    // intentionally omits MOVEFILE_REPLACE_EXISTING. ReplaceFile preserves ACLs.
    unsafe {
        if replace {
            ReplaceFileW(
                &target,
                &temp,
                PCWSTR::null(),
                REPLACE_FILE_FLAGS::default(),
                None,
                None,
            )
            .map_err(|_| WRITE_ERROR.into())
        } else {
            MoveFileExW(&temp, &target, MOVEFILE_WRITE_THROUGH).map_err(|_| CREATE_ERROR.into())
        }
    }
}

#[cfg(unix)]
fn publish(temp: &Path, target: &Path, replace: bool) -> Result<(), String> {
    if replace {
        fs::rename(temp, target).map_err(|_| WRITE_ERROR.into())
    } else {
        // link(2) never replaces an existing directory entry.
        fs::hard_link(temp, target).map_err(|_| CREATE_ERROR.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{call, isolated};
    #[test]
    fn publication_rechecks_identity_and_content_without_truncating() {
        isolated(|root| {
            let path = root.join("note.txt");
            fs::write(&path, b"before").unwrap();
            let cancel = AtomicBool::new(false);
            let pinned = open_path(&path, false, &cancel).unwrap().pop().unwrap();
            let mut source = lock_source(&path, pinned).unwrap();
            assert_eq!(
                save(&path, "after", Some((&mut source, "stale")), &cancel).unwrap_err(),
                CONFLICT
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
                save(&path, "after", Some((&mut source, "before")), &cancel).unwrap_err(),
                CONFLICT
            );
            drop(source);
            assert_eq!(fs::read_to_string(&path).unwrap(), "before");
            assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        });
    }
}
