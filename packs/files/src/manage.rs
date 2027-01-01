//! Path operations only transfer existing data. Text creation and edits have a
//! separate, narrower policy in write.rs.
use rmt_local_path::{
    ACCESS, BAD_PATH, check, identity, open_path, ordinary, validate_mutation, validate_path,
};
use rmt_mcp_server::{Effect, ToolError};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::SystemTime,
};

const LIMIT: u64 = 64 * 1024 * 1024;
const TOO_LARGE: &str = "最多处理 4 层、256 个目录项，合计不能超过 64 MiB。";
const OCCUPIED: &str = "目标已存在或不可写，请指定一个新名称。";
const CHANGED: &str = "源文件或目录已变更，请重新检查。";
const MOVE_ERROR: &str = "无法移动，请确认目标未被占用且位于同一卷。";

fn text(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| BAD_PATH.into())
}

fn parents(path: &Path, cancelled: &AtomicBool) -> Result<Vec<File>, String> {
    open_path(path.parent().ok_or(BAD_PATH)?, true, cancelled)
}

// A missing ancestor also means "absent". Never probe below an unverified
// ancestor, or report a denied / redirected path as an absent one.
pub(super) fn info(path: &Path, cancelled: &AtomicBool) -> Result<Value, String> {
    validate_path(text(path)?, true)?;
    let missing = || json!({"exists":false,"kind":"missing","bytes":0});
    let _parents = match path.parent() {
        None => open_path(path, true, cancelled)?,
        Some(parent) => match open_path(parent, true, cancelled) {
            Ok(handles) => handles,
            Err(error) => {
                if info(parent, cancelled)?["exists"] == false {
                    return Ok(missing());
                }
                return Err(error);
            }
        },
    };
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) if ordinary(&meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(missing()),
        _ => return Err(ACCESS.into()),
    };
    let handles = open_path(path, meta.is_dir(), cancelled)?;
    let item = handles.last().ok_or(ACCESS)?;
    if meta.is_dir() {
        Ok(json!({"exists":true,"kind":"directory","bytes":0}))
    } else {
        identity(item)?;
        Ok(json!({"exists":true,"kind":"file","bytes":item.metadata().map_err(|_| ACCESS)?.len()}))
    }
}

pub(super) fn create_directory(path: &Path, cancelled: &AtomicBool) -> Result<Value, String> {
    validate_mutation(text(path)?)?;
    let _parents = parents(path, cancelled)?;
    check(cancelled)?;
    fs::create_dir(path).map_err(|_| OCCUPIED)?;
    Ok(json!({"created":true}))
}

fn data_file(path: &Path) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "txt" | "md" | "markdown" | "rst" | "log" | "csv" | "tsv" | "json" | "jsonl" | "png"
        | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "tif" | "tiff" | "pdf" | "docx" | "xlsx"
        | "pptx" | "mp3" | "wav" | "mp4" | "mov" | "mkv" => Ok(()),
        _ => Err("仅支持常见文本、图像、文档和音视频文件。".into()),
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub(super) struct Snapshot {
    #[cfg(windows)]
    id: (u32, u32, u32),
    #[cfg(unix)]
    id: (u64, u64),
    bytes: Option<u64>,
    modified: SystemTime,
}

fn snapshot(file: &File) -> Result<Snapshot, String> {
    let meta = file.metadata().map_err(|_| ACCESS)?;
    if !ordinary(&meta) {
        return Err(ACCESS.into());
    }
    #[cfg(windows)]
    let id = identity(file)?;
    #[cfg(unix)]
    let id = if meta.is_dir() {
        // Unix directories normally have more than one link, including ".".
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    } else {
        identity(file)?
    };
    Ok(Snapshot {
        id,
        bytes: meta.is_file().then_some(meta.len()),
        modified: meta.modified().map_err(|_| ACCESS)?,
    })
}

#[derive(Default)]
struct Plan {
    entries: BTreeMap<PathBuf, Snapshot>,
    files: usize,
    bytes: u64,
}

impl Plan {
    // Validate every source and its final name before writing anything. Never
    // silently skip a sensitive child when moving an entire directory.
    fn scan(
        &mut self,
        source: &Path,
        target: &Path,
        relative: &Path,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        check(cancelled)?;
        if self.entries.len() > 256 || relative.components().count() > 4 {
            return Err(TOO_LARGE.into());
        }
        validate_mutation(text(source)?)?;
        validate_mutation(text(target)?)?;
        let meta = fs::symlink_metadata(source).map_err(|_| ACCESS)?;
        if !ordinary(&meta) {
            return Err(ACCESS.into());
        }
        let handles = open_path(source, meta.is_dir(), cancelled)?;
        let item = handles.last().ok_or(ACCESS)?;
        let before = snapshot(item)?;
        self.entries.insert(relative.to_owned(), before);
        if meta.is_dir() {
            for child in fs::read_dir(source).map_err(|_| ACCESS)? {
                let name = child.map_err(|_| ACCESS)?.file_name();
                self.scan(
                    &source.join(&name),
                    &target.join(&name),
                    &relative.join(&name),
                    cancelled,
                )?;
            }
            if snapshot(item)? != before {
                return Err(CHANGED.into());
            }
        } else {
            data_file(source)?;
            if !source
                .extension()
                .unwrap()
                .eq_ignore_ascii_case(target.extension().unwrap_or_default())
            {
                return Err("移动或复制文件时须保留扩展名。".into());
            }
            let size = before.bytes.ok_or(ACCESS)?;
            if size > LIMIT - self.bytes {
                return Err(TOO_LARGE.into());
            }
            self.files += 1;
            self.bytes += size;
        }
        Ok(())
    }

    fn move_to(&self, source: &Path, target: &Path, cancelled: &AtomicBool) -> Result<(), String> {
        // Enumeration order is unspecified. Compare all relative paths, not
        // just totals, including empty directories and same-sized replacements.
        let mut current = Self::default();
        current.scan(source, target, Path::new(""), cancelled)?;
        if current.entries != self.entries {
            return Err(CHANGED.into());
        }
        move_checked(source, target, self.entries[Path::new("")], cancelled)
    }

    fn copy(
        &self,
        source: &Path,
        destination: &Path,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        let temp = destination.with_file_name(format!("rmt-copy-{}", rmt_mcp_server::token()?));
        let mut created = Vec::new();
        let result = (|| {
            for (relative, expected) in &self.entries {
                check(cancelled)?;
                let (from, to) = if relative.as_os_str().is_empty() {
                    (source.to_owned(), temp.clone())
                } else {
                    (source.join(relative), temp.join(relative))
                };
                let _parents = parents(&to, cancelled)?;
                if let Some(size) = expected.bytes {
                    let mut handles = open_path(&from, false, cancelled)?;
                    let mut input = handles.pop().ok_or(ACCESS)?;
                    if snapshot(&input)? != *expected {
                        return Err(CHANGED.into());
                    }
                    let mut options = File::options();
                    options.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        options.mode(0o600);
                    }
                    let mut output = options.open(&to).map_err(|_| OCCUPIED)?;
                    created.push((to, false));
                    copy_bytes(&mut input, &mut output, size, cancelled)?;
                    if snapshot(&input)? != *expected {
                        return Err(CHANGED.into());
                    }
                } else {
                    fs::create_dir(&to).map_err(|_| OCCUPIED)?;
                    created.push((to, true));
                }
            }
            check(cancelled)?;
            rename_new(&temp, destination)
        })();
        if result.is_err() {
            // Never recursively delete a directory into which another writer
            // could have placed unrelated data.
            for (path, directory) in created.into_iter().rev() {
                if let Ok(_parents) = parents(&path, &AtomicBool::new(false)) {
                    let _ = if directory {
                        fs::remove_dir(path)
                    } else {
                        fs::remove_file(path)
                    };
                }
            }
        }
        result
    }
}

fn copy_bytes(
    input: &mut File,
    output: &mut File,
    expected: u64,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0;
    loop {
        check(cancelled)?;
        let count = input.read(&mut buffer).map_err(|_| ACCESS)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > expected {
            return Err(CHANGED.into());
        }
        output.write_all(&buffer[..count]).map_err(|_| ACCESS)?;
    }
    if total != expected {
        return Err(CHANGED.into());
    }
    output.sync_all().map_err(|_| ACCESS.into())
}

pub(super) fn transfer(
    source: &Path,
    target: &Path,
    moving: bool,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    validate_mutation(text(source)?)?;
    validate_mutation(text(target)?)?;
    let _source_parents = parents(source, cancelled)?;
    let _target_parents = parents(target, cancelled)?;
    if !matches!(fs::symlink_metadata(target), Err(e) if e.kind() == ErrorKind::NotFound) {
        return Err(OCCUPIED.into());
    }
    let mut plan = Plan::default();
    plan.scan(source, target, Path::new(""), cancelled)?;
    if plan.entries[Path::new("")].bytes.is_none() {
        let _handles = open_path(source, true, cancelled)?;
        let src = fs::canonicalize(source).map_err(|_| ACCESS)?;
        let parent = fs::canonicalize(target.parent().ok_or(BAD_PATH)?).map_err(|_| ACCESS)?;
        if parent.starts_with(src) {
            return Err("不能将目录复制或移动到自身内部。".into());
        }
    }
    check(cancelled)?;
    if moving {
        plan.move_to(source, target, cancelled)?;
    } else {
        plan.copy(source, target, cancelled)?;
    }
    Ok(json!({"destination":target,"files":plan.files,"bytes":plan.bytes}))
}

// Keep both directories open through the final rename. Unlike transfer(), this
// operation never scans a subtree or accepts a directory as a move candidate.
pub(super) fn archive(
    source: &Path,
    target: &Path,
    cancelled: &AtomicBool,
) -> Result<Value, ToolError> {
    const BATCH_LIMIT: &str = "归档最多扫描 1024 项、移动 100 个文件，合计不能超过 64 MiB。";
    for directory in [source, target] {
        // Only children are moved. A first-level directory is valid, while
        // writing a file directly in a volume root is still forbidden.
        validate_path(text(directory)?, true)?;
        validate_mutation(text(&directory.join("archive.txt"))?)?;
    }
    let from = open_path(source, true, cancelled)?;
    let to = open_path(target, true, cancelled)?;
    let source_id = snapshot(from.last().ok_or(ACCESS)?)?.id;
    let target_id = snapshot(to.last().ok_or(ACCESS)?)?.id;
    if source_id == target_id || source_id.0 != target_id.0 {
        return Err("请选择同一本机卷内两个不同的目录。".into());
    }

    let mut files = BTreeMap::new();
    let mut bytes = 0;
    for (index, entry) in fs::read_dir(source).map_err(|_| ACCESS)?.enumerate() {
        check(cancelled)?;
        if index >= 1024 {
            return Err(BATCH_LIMIT.into());
        }
        let entry = entry.map_err(|_| ACCESS)?;
        let meta = entry.metadata().map_err(|_| ACCESS)?;
        if !ordinary(&meta) {
            return Err(ACCESS.into());
        }
        let path = entry.path();
        if meta.is_dir() || data_file(&path).is_err() {
            continue;
        }
        let destination = target.join(entry.file_name());
        validate_mutation(text(&path)?)?;
        validate_mutation(text(&destination)?)?;
        if !matches!(fs::symlink_metadata(&destination), Err(e) if e.kind() == ErrorKind::NotFound)
        {
            return Err(OCCUPIED.into());
        }
        let handles = open_path(&path, false, cancelled)?;
        let expected = snapshot(handles.last().ok_or(ACCESS)?)?;
        let size = expected.bytes.ok_or(ACCESS)?;
        if files.len() >= 100 || size > LIMIT - bytes {
            return Err(BATCH_LIMIT.into());
        }
        bytes += size;
        files.insert(entry.file_name(), expected);
    }
    for (moved, (name, expected)) in files.iter().enumerate() {
        if let Err(error) =
            move_checked(&source.join(name), &target.join(name), *expected, cancelled)
        {
            if moved == 0 {
                return Err(error.into());
            }
            return Err(
                ToolError::from(format!("已移动 {moved} 个文件，归档中止。{error}"))
                    .with_effect(Effect::Applied),
            );
        }
    }
    Ok(json!({"moved":files.len(),"bytes":bytes}))
}

#[cfg(windows)]
fn move_checked(
    source: &Path,
    target: &Path,
    expected: Snapshot,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    use std::{
        mem::{offset_of, size_of, size_of_val},
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo,
            SetFileInformationByHandle,
        },
    };
    // Rename the verified object itself. Opening it with DELETE access and
    // without delete sharing closes the last path-substitution race at the root.
    let file = File::options()
        .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .open(source)
        .map_err(|_| MOVE_ERROR)?;
    if snapshot(&file)? != expected {
        return Err(CHANGED.into());
    }
    let name: Vec<u16> = text(target)?.replace('/', "\\").encode_utf16().collect();
    let bytes = size_of_val(name.as_slice());
    let header = size_of::<FILE_RENAME_INFO>();
    let mut buffer = vec![FILE_RENAME_INFO::default(); 1 + bytes.div_ceil(header)];
    buffer[0].FileNameLength = bytes as u32;
    let ptr = buffer.as_mut_ptr().cast::<u8>();
    check(cancelled)?;
    // SAFETY: the aligned, zero-filled buffer has room for the header and all
    // UTF-16 code units. ReplaceIfExists and RootDirectory stay zero. The file
    // owns the handle throughout this synchronous operation.
    unsafe {
        std::ptr::copy_nonoverlapping(
            name.as_ptr().cast::<u8>(),
            ptr.add(offset_of!(FILE_RENAME_INFO, FileName)),
            bytes,
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            ptr.cast(),
            (header + bytes) as u32,
        )
    }
    .map_err(|_| MOVE_ERROR.into())
}

#[cfg(unix)]
fn move_checked(
    source: &Path,
    target: &Path,
    expected: Snapshot,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let handles = open_path(source, expected.bytes.is_none(), cancelled)?;
    if snapshot(handles.last().ok_or(ACCESS)?)? != expected {
        return Err(CHANGED.into());
    }
    check(cancelled)?;
    rename_new(source, target)
}

// No check-then-replace via std::fs::rename. The OS must reject an occupied
// target even if a second writer wins the race at publication time.
#[cfg(windows)]
fn rename_new(source: &Path, target: &Path) -> Result<(), String> {
    use windows::{
        Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW},
        core::HSTRING,
    };
    let from = HSTRING::from(source.as_os_str());
    let to = HSTRING::from(target.as_os_str());
    // SAFETY: both paths are owned NUL-terminated strings. No replacement or
    // cross-volume copy/delete flags are set.
    unsafe { MoveFileExW(&from, &to, MOVEFILE_WRITE_THROUGH) }.map_err(|_| MOVE_ERROR.into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_new(source: &Path, target: &Path) -> Result<(), String> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(source.as_os_str().as_bytes()).map_err(|_| BAD_PATH)?;
    let to = CString::new(target.as_os_str().as_bytes()).map_err(|_| BAD_PATH)?;
    // SAFETY: both C strings outlive the native call.
    let result = unsafe {
        #[cfg(target_os = "linux")]
        {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        }
        #[cfg(target_os = "macos")]
        {
            libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL)
        }
    };
    if result == 0 {
        Ok(())
    } else {
        Err(MOVE_ERROR.into())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn rename_new(_: &Path, _: &Path) -> Result<(), String> {
    Err(MOVE_ERROR.into())
}

pub(super) fn recycle(path: &Path, cancelled: &Arc<AtomicBool>) -> Result<Value, String> {
    validate_mutation(text(path)?)?;
    let _parents = parents(path, cancelled)?;
    let original = check_recycle(path, cancelled)?;
    check(cancelled)?;
    #[cfg(windows)]
    {
        crate::recycle::send(path, original, cancelled)?;
        Ok(json!({"recycled":true}))
    }
    #[cfg(not(windows))]
    {
        let _ = original;
        Err("当前系统不支持移入 Windows 回收站。".into())
    }
}

pub(super) fn check_recycle(path: &Path, cancelled: &AtomicBool) -> Result<Snapshot, String> {
    check(cancelled)?;
    let directory = fs::symlink_metadata(path).map_err(|_| ACCESS)?.is_dir();
    let handles = open_path(path, directory, cancelled)?;
    let original = snapshot(handles.last().ok_or(ACCESS)?)?;
    if directory {
        if fs::read_dir(path).map_err(|_| ACCESS)?.next().is_some() {
            return Err("仅允许将空目录移入回收站。".into());
        }
    } else {
        data_file(path)?;
        if original.bytes.ok_or(ACCESS)? > LIMIT {
            return Err(TOO_LARGE.into());
        }
    }
    check(cancelled)?;
    Ok(original)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::isolated;

    #[test]
    fn move_rechecks_nested_additions_and_same_size_replacements() {
        isolated(|root| {
            let source = root.join("source");
            let child = source.join("nested");
            let target = root.join("target");
            fs::create_dir_all(&child).unwrap();
            let path = child.join("data.txt");
            fs::write(&path, b"original").unwrap();
            let cancelled = AtomicBool::new(false);
            let scan = || {
                let mut plan = Plan::default();
                plan.scan(&source, &target, Path::new(""), &cancelled)
                    .unwrap();
                plan
            };
            let first = scan();
            let added = child.join("added.txt");
            fs::write(&added, b"new").unwrap();
            assert!(first.move_to(&source, &target, &cancelled).is_err());
            assert_eq!(fs::read(&added).unwrap(), b"new");
            let second = scan();
            fs::rename(&path, root.join("original.txt")).unwrap();
            fs::write(&path, b"replaced").unwrap();
            assert!(second.move_to(&source, &target, &cancelled).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"replaced");
            assert!(!target.exists());
        });
    }

    #[test]
    fn final_move_rejects_a_swapped_root_or_occupied_destination() {
        isolated(|root| {
            let source = root.join("original.txt");
            let target = root.join("target.txt");
            let cancelled = AtomicBool::new(false);
            fs::write(&source, b"one").unwrap();
            let original = snapshot(&File::open(&source).unwrap()).unwrap();
            fs::rename(&source, root.join("saved.txt")).unwrap();
            fs::write(&source, b"two").unwrap();
            assert!(move_checked(&source, &target, original, &cancelled).is_err());
            assert!(!target.exists());
            let current = snapshot(&File::open(&source).unwrap()).unwrap();
            assert_ne!(original.id, current.id);
            fs::write(&target, b"keep").unwrap();
            assert!(move_checked(&source, &target, current, &cancelled).is_err());
            assert_eq!(fs::read(&source).unwrap(), b"two");
            assert_eq!(fs::read(&target).unwrap(), b"keep");
        });
    }
}
