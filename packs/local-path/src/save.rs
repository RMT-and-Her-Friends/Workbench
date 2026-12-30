//! Shared publication for text edits and workbooks. A preflight comparison
//! alone cannot tell us which version was actually displaced by a rename.
use crate::{ACCESS, check, identity, open_path, ordinary};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

pub const CONFLICT: &str = "文件正在使用或已变更，请重新读取后再试。";
pub const CREATE_ERROR: &str = "无法新建文件。请确认目录可写且目标名称尚未被占用。";
const WRITE_ERROR: &str = "无法保存文件，请检查权限和可用空间。";
const REPLACE_ERROR: &str =
    "无法安全替换文件。请确认文件未被占用或移走，且目录可写并支持安全替换。";

/// Publication status of the requested change, independent of other writers.
#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    Unchanged(String),
    Unknown(String),
    Applied(String),
}

// Ordinary validation, staging and lock errors precede publication.
impl From<String> for SaveError {
    fn from(message: String) -> Self {
        Self::Unchanged(message)
    }
}

impl From<&str> for SaveError {
    fn from(message: &str) -> Self {
        Self::Unchanged(message.into())
    }
}

/// The initial handle obtained by open_path pins the target while we open a
/// read-only handle that permits atomic replacement but excludes other writers.
pub fn lock_source(path: &Path, pinned: File) -> Result<File, String> {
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
        if identity(&file)? != identity(&pinned)? {
            return Err(CONFLICT.into());
        }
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

fn sibling(path: &Path, suffix: &str) -> Result<PathBuf, String> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| WRITE_ERROR)?;
    Ok(path.with_file_name(format!(".rmt-{:032x}.{suffix}", u128::from_le_bytes(nonce))))
}

// Compare through the original, locked handle. Read at most the snapshot
// length plus one byte, even if another program has grown the file.
fn matches_bytes(mut file: &File, bytes: &[u8]) -> bool {
    let mut buf = [0; 16 * 1024];
    if file.rewind().is_err() {
        return false;
    }
    for chunk in bytes.chunks(buf.len()) {
        let buf = &mut buf[..chunk.len()];
        if file.read_exact(buf).is_err() || buf != chunk {
            return false;
        }
    }
    matches!(file.read(&mut buf[..1]), Ok(0))
}

/// Callers validate file types, retain open_path's parent handles, and keep
/// the locked source and its exact snapshot alive through publication.
pub fn save(
    path: &Path,
    bytes: &[u8],
    edit: Option<(&File, &[u8])>,
    cancelled: &AtomicBool,
) -> Result<(), SaveError> {
    save_with(path, bytes, edit, cancelled, exchange, discard)
}

fn save_with(
    path: &Path,
    bytes: &[u8],
    edit: Option<(&File, &[u8])>,
    cancelled: &AtomicBool,
    exchange_files: impl FnOnce(&Path, &Path, &Path) -> Exchange,
    discard_backup: impl FnOnce(&Path, &File) -> Result<(), String>,
) -> Result<(), SaveError> {
    check(cancelled)?;
    let temp = sibling(path, "tmp")?;
    #[cfg(windows)]
    let backup = sibling(path, "bak")?;
    #[cfg(unix)]
    let backup = temp.clone();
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
    let staged_id = identity(&out)?;
    let mut cleanup = true;
    let result = (|| {
        out.write_all(bytes).map_err(|_| WRITE_ERROR)?;
        #[cfg(unix)]
        if let Some((source, _)) = edit {
            let permissions = source.metadata().map_err(|_| CONFLICT)?.permissions();
            out.set_permissions(permissions).map_err(|_| WRITE_ERROR)?;
            out.try_lock().map_err(|_| CONFLICT)?;
        }
        out.sync_all().map_err(|_| WRITE_ERROR)?;
        if let Some((source, before)) = edit {
            let current = open_path(path, false, cancelled)?;
            if identity(current.last().ok_or(CONFLICT)?)? != identity(source)?
                || !matches_bytes(source, before)
            {
                return Err(CONFLICT.into());
            }
        }
        check(cancelled)?;
        #[cfg(windows)]
        drop(out); // ReplaceFileW opens its replacement without sharing.
        let Some((source, before)) = edit else {
            create(&temp, path)?;
            cleanup = false;
            return Ok(());
        };
        match exchange_files(&temp, path, &backup) {
            Exchange::Failed => return Err(REPLACE_ERROR.into()),
            #[cfg(windows)]
            Exchange::Partial => {
                // ReplaceFileW can move the original to its backup and then
                // fail to publish. Never delete either copy or roll back over
                // an entry another process may have just created.
                cleanup = false;
                return Err(SaveError::Unknown(format!(
                    "文件替换未完成。请检查原路径、原文件备份「{}」和待保存文件「{}」，确认后再操作。",
                    backup.display(),
                    temp.display()
                )));
            }
            Exchange::Complete => cleanup = false,
        }

        // No cancellation or rollback beyond this point. A failed comparison
        // must leave the displaced version recoverable, even on an I/O error.
        let verify = || -> Result<(File, File), String> {
            let old = open_sibling(&backup, true)?;
            let new = open_sibling(path, false)?;
            if identity(&old)? != identity(source)?
                || identity(&new)? != staged_id
                || !matches_bytes(&new, bytes)
                || !matches_bytes(source, before)
            {
                return Err(CONFLICT.into());
            }
            Ok((old, new))
        };
        let (old, _new) = verify().map_err(|_| SaveError::Unknown(format!(
            "保存时发生冲突，文件已替换。请核对原路径和同目录中保留的替换前版本「{}」，不要直接重试。",
            backup.display()
        )))?;
        discard_backup(&backup, &old).map_err(|_| {
            SaveError::Applied(format!(
                "文件已保存，未能清理原文件备份「{}」。请勿重复执行。",
                backup.display()
            ))
        })
    })();
    if cleanup
        && let Ok(file) = open_sibling(&temp, true)
        && identity(&file).is_ok_and(|id| id == staged_id)
    {
        let _ = discard(&temp, &file);
    }
    result
}

// Internal sibling names are generated here and are intentionally hidden
// from the public path API. Never follow a substituted symlink or reparse point.
fn open_sibling(path: &Path, delete: bool) -> Result<File, String> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .share_mode(FILE_SHARE_READ.0);
        if delete {
            options.access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = delete;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| CONFLICT)?;
    let meta = file.metadata().map_err(|_| CONFLICT)?;
    if !meta.is_file() || !ordinary(&meta) {
        return Err(CONFLICT.into());
    }
    Ok(file)
}

#[cfg(windows)]
fn discard(_: &Path, file: &File) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        },
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: mark only the verified file for deletion using its open handle.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(|_| WRITE_ERROR.into())
}

#[cfg(unix)]
fn discard(path: &Path, file: &File) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|_| CONFLICT)?;
    if (meta.dev(), meta.ino()) != identity(file)? {
        return Err(CONFLICT.into());
    }
    fs::remove_file(path).map_err(|_| WRITE_ERROR.into())
}

enum Exchange {
    Complete,
    Failed,
    #[cfg(windows)]
    Partial,
}

#[cfg(windows)]
fn native_path(path: &Path) -> windows::core::HSTRING {
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    use windows::core::HSTRING;
    // std::fs handles long paths for staging. Its normalization does not
    // carry over to raw Win32 calls. Apply extended syntax only to a local,
    // absolute drive path and only at the API boundary, after validation.
    if path.is_absolute()
        && path.as_os_str().encode_wide().count() >= 260
        && let Some(Component::Prefix(p)) = path.components().next()
        && matches!(p.kind(), Prefix::Disk(_))
        && let Ok(absolute) = std::path::absolute(path)
    {
        let mut extended = OsString::from(r"\\?\");
        extended.push(absolute);
        return HSTRING::from(extended.as_os_str());
    }
    HSTRING::from(path.as_os_str())
}

#[cfg(windows)]
fn create(temp: &Path, target: &Path) -> Result<(), String> {
    use windows::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let temp = native_path(temp);
    let target = native_path(target);
    // SAFETY: both strings are NUL-terminated. No replacement flag.
    unsafe { MoveFileExW(&temp, &target, MOVEFILE_WRITE_THROUGH) }.map_err(|_| CREATE_ERROR.into())
}

#[cfg(windows)]
fn exchange(temp: &Path, target: &Path, backup: &Path) -> Exchange {
    use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
    let temp = native_path(temp);
    let target = native_path(target);
    let displaced = native_path(backup);
    // SAFETY: the owned strings outlive the call. Let Windows preserve ACLs
    // and retain the file actually replaced, not a copy made before the call.
    let result = unsafe {
        ReplaceFileW(
            &target,
            &temp,
            &displaced,
            REPLACE_FILE_FLAGS::default(),
            None,
            None,
        )
    };
    exchange_result(backup, result)
}

#[cfg(windows)]
fn exchange_result(backup: &Path, result: windows::core::Result<()>) -> Exchange {
    use windows::Win32::Foundation::ERROR_UNABLE_TO_MOVE_REPLACEMENT_2;
    match result {
        Ok(()) => Exchange::Complete,
        Err(error) if error.code() == ERROR_UNABLE_TO_MOVE_REPLACEMENT_2.to_hresult() => {
            Exchange::Partial
        }
        Err(_) => match fs::symlink_metadata(backup) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Exchange::Failed,
            _ => Exchange::Partial,
        },
    }
}

#[cfg(unix)]
fn create(temp: &Path, target: &Path) -> Result<(), String> {
    fs::hard_link(temp, target).map_err(|_| CREATE_ERROR)?;
    let _ = fs::remove_file(temp);
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exchange(temp: &Path, target: &Path, _: &Path) -> Exchange {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let (Ok(from), Ok(to)) = (
        CString::new(temp.as_os_str().as_bytes()),
        CString::new(target.as_os_str().as_bytes()),
    ) else {
        return Exchange::Failed;
    };
    // SAFETY: both paths are live C strings. The old target takes the
    // staging name in the same operation that publishes the new contents.
    let result = unsafe {
        #[cfg(target_os = "linux")]
        {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_EXCHANGE,
            )
        }
        #[cfg(target_os = "macos")]
        {
            libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP)
        }
    };
    if result == 0 {
        Exchange::Complete
    } else {
        Exchange::Failed
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn exchange(_: &Path, _: &Path, _: &Path) -> Exchange {
    // Never fall back to an unconditional, destructive rename.
    Exchange::Failed
}

#[cfg(test)]
mod tests;
