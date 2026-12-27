//! Guard the original and stage the complete workbook before publishing.
use super::{LARGE, MAX_FILE};
use rmt_local_path::{ACCESS, BAD_PATH, check, identity, open_path, ordinary, validate_mutation};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::Path,
    sync::atomic::AtomicBool,
};
const CONFLICT: &str = "文件正在使用或已变更，请重新读取后再试。";
const CREATE_ERROR: &str = "无法新建文件。请确认目录可写且目标名称尚未被占用。";
const WRITE_ERROR: &str = "无法保存文件，请检查权限和可用空间。";

pub(super) struct Snapshot<'a> {
    path: &'a Path,
    _parents: Vec<File>,
    source: Option<File>,
    pub bytes: Option<Vec<u8>>,
}

fn read(mut file: &File, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    identity(file)?;
    if file.metadata().map_err(|_| ACCESS)?.len() > MAX_FILE as u64 {
        return Err(LARGE.into());
    }
    let mut bytes = Vec::new();
    let mut buf = [0u8; 16384];
    loop {
        check(cancel)?;
        let n = file.read(&mut buf).map_err(|_| ACCESS)?;
        if n == 0 {
            return Ok(bytes);
        }
        if bytes.len() + n > MAX_FILE {
            return Err(LARGE.into());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
}

impl<'a> Snapshot<'a> {
    pub fn open(path: &'a Path, writing: bool, cancel: &AtomicBool) -> Result<Self, String> {
        if writing {
            validate_mutation(path.to_str().ok_or(BAD_PATH)?)?;
        }
        let parents = open_path(path.parent().ok_or(BAD_PATH)?, true, cancel)?;
        let (source, bytes) = if writing
            && matches!(fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            (None, None)
        } else {
            let pinned = open_path(path, false, cancel)?.pop().ok_or(ACCESS)?;
            let file = if writing {
                lock_source(path, pinned)?
            } else {
                pinned
            };
            let bytes = read(&file, cancel)?;
            (Some(file), Some(bytes))
        };
        Ok(Self {
            path,
            _parents: parents,
            source,
            bytes,
        })
    }

    pub fn save(mut self, bytes: &[u8], cancel: &AtomicBool) -> Result<(), String> {
        if bytes.len() > MAX_FILE {
            return Err(LARGE.into());
        }
        let edit = self.source.as_mut().zip(self.bytes.as_deref());
        save(self.path, bytes, edit, cancel)
    }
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
    bytes: &[u8],
    edit: Option<(&mut File, &[u8])>,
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
        out.write_all(bytes).map_err(|_| WRITE_ERROR)?;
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
            if read(source, cancelled)? != before {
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
