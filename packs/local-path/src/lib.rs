//! Local path validation and guarded file opens for native MCP tools.
pub mod save;

use std::{
    fs::{self, File},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub const MAX_PATH: usize = 1024;
pub const BAD_PATH: &str = "请指定本机的非敏感绝对路径。";
pub const ACCESS: &str = "无法访问此本地路径。";
pub const NOT_TEXT: &str = "只支持 UTF-8 文本文件。";

/// Common lexical restrictions for creating, moving and editing local data.
/// Callers must also guard parent handles and enforce their own file types.
pub fn validate_mutation(path: &str) -> Result<(), String> {
    validate_path(path, true)?;
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    let (parent, name) = lower.rsplit_once('/').ok_or(BAD_PATH)?;
    if !parent.contains('/')
        || name.is_empty()
        || lower.ends_with("/appdata")
        || lower.split('/').any(|part| {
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

pub fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("已取消".into())
    } else {
        Ok(())
    }
}

// Lexical checks only. Preserve the exact original path for the approval prompt.
fn location(path: &str, directory: bool) -> Result<&str, String> {
    if path.chars().count() > MAX_PATH || !Path::new(path).is_absolute() {
        return Err(BAD_PATH.into());
    }
    #[cfg(windows)]
    let relative = {
        let bytes = path.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'/' | b'\\')
        {
            return Err(BAD_PATH.into());
        }
        &path[3..]
    };
    #[cfg(unix)]
    let relative = {
        if path.contains('\\')
            || path.starts_with("//")
            || matches!(
                path.split('/').nth(1),
                Some("proc" | "sys" | "dev" | "net" | "run")
            )
        {
            return Err(BAD_PATH.into());
        }
        &path[1..]
    };
    if directory && relative.is_empty() {
        return Ok("");
    }
    let relative = if directory {
        relative.strip_suffix(['/', '\\']).unwrap_or(relative)
    } else {
        relative
    };
    let mut parent = "";
    for (depth, name) in relative.split(['/', '\\']).enumerate() {
        if depth >= 64 || !allowed_name(parent, name) {
            return Err(BAD_PATH.into());
        }
        parent = name;
    }
    Ok(parent)
}

/// Validate a local directory or text file name without probing the filesystem.
pub fn validate_path(path: &str, directory: bool) -> Result<(), String> {
    let parent = location(path, directory)?;
    if !directory
        && matches!(
            parent
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "exe"
                | "dll"
                | "bin"
                | "msi"
                | "sys"
                | "com"
                | "zip"
                | "7z"
                | "rar"
                | "gz"
                | "pdf"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "mp3"
                | "mp4"
                | "wav"
                | "db"
                | "sqlite"
                | "sqlite3"
                | "docx"
                | "xlsx"
                | "pptx"
        )
    {
        return Err(NOT_TEXT.into());
    }
    Ok(())
}

pub fn allowed_name(parent: &str, name: &str) -> bool {
    if name.is_empty() || name.starts_with('.') || name.ends_with(['.', ' '])
        || name.contains([':', '\\', '/', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    #[cfg(windows)]
    {
        let stem = lower.split('.').next().unwrap_or_default().trim_end();
        // Windows also accepts device names with extensions and superscript digits.
        if matches!(
            stem,
            "aux" | "prn" | "nul" | "con" | "clock$" | "conin$" | "conout$"
        ) || stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
            || lower
                .as_bytes()
                .windows(2)
                .any(|w| w[0] == b'~' && w[1].is_ascii_digit())
        {
            return false;
        }
    }
    if parent.eq_ignore_ascii_case("ai") && (lower.starts_with("settings.") || lower == "chats") {
        return false;
    }
    if matches!(
        lower.as_str(),
        "passwd"
            | "shadow"
            | "gshadow"
            | "login data"
            | "web data"
            | "cookies"
            | "ntuser.dat"
            | "window.endpoint"
            | "mcp.json"
            | "plugin.json"
            | "plugins.enabled.json"
            | "plugins.permissions.json"
            | "skill.md"
            | "rmt-input.json"
            | "session.lock"
            | "sam"
            | "authorized_keys"
            | "known_hosts"
    ) || matches!(
        lower.rsplit('.').next(),
        Some("key" | "pem" | "pfx" | "p12" | "ppk" | "kdbx" | "jks" | "keystore" | "rdp")
    ) {
        return false;
    }
    ![
        "id_rsa",
        "id_ed25519",
        "id_ecdsa",
        "id_dsa",
        "secret",
        "password",
        "passwd",
        "credential",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "private_key",
        "private-key",
        "keychain",
        "密钥",
        "密码",
    ]
    .iter()
    .any(|word| lower.contains(*word))
}

#[cfg(windows)]
fn local_volume(path: &Path) -> Result<(), String> {
    use windows::{Win32::Storage::FileSystem::QueryDosDeviceW, core::HSTRING};
    // Inspect the drive mapping locally, before opening even the drive root.
    // Network shares and substituted drives can look like ordinary drive letters.
    let drive = HSTRING::from(&path.to_str().ok_or(ACCESS)?[..2]);
    let mut target = [0u16; 1024];
    // SAFETY: drive is NUL-terminated and the output slice supplies its exact size.
    let count = unsafe { QueryDosDeviceW(&drive, Some(&mut target)) } as usize;
    let target = String::from_utf16_lossy(&target[..count]);
    let current = target.split('\0').next().unwrap_or_default();
    if current
        .strip_prefix(r"\Device\HarddiskVolume")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        Ok(())
    } else {
        Err(ACCESS.into())
    }
}

pub fn ordinary(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        let unsupported = FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
        if meta.file_attributes() & unsupported != 0 {
            return false;
        }
    }
    meta.is_dir() || meta.is_file()
}

// Hold each parent open through the operation. On Windows omit delete sharing
// so an ancestor cannot be renamed out from under the approved path.
pub fn open_path(
    path: &Path,
    directory: bool,
    cancelled: &AtomicBool,
) -> Result<Vec<File>, String> {
    check(cancelled)?;
    location(path.to_str().ok_or(BAD_PATH)?, directory)?;
    #[cfg(windows)]
    local_volume(path)?;
    let parts: Vec<_> = path.ancestors().collect();
    let mut handles = Vec::with_capacity(parts.len());
    for part in parts.into_iter().rev() {
        check(cancelled)?;
        let dir = directory || part != path;
        let allowed = |meta: &fs::Metadata| ordinary(meta) && meta.is_dir() == dir;
        let meta = fs::symlink_metadata(part).map_err(|_| ACCESS)?;
        if !allowed(&meta) {
            return Err(ACCESS.into());
        }
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
            };
            options
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);
            if dir {
                options.access_mode(FILE_READ_ATTRIBUTES.0 | FILE_TRAVERSE.0);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(
                libc::O_NOFOLLOW | libc::O_NONBLOCK | if dir { libc::O_DIRECTORY } else { 0 },
            );
        }
        let file = options.open(part).map_err(|_| ACCESS)?;
        if !allowed(&file.metadata().map_err(|_| ACCESS)?) {
            return Err(ACCESS.into());
        }
        handles.push(file);
    }
    Ok(handles)
}

// Check the handle, not just the path. A second hard link could bypass the
// sensitive-name filter. Editors also compare file identities before publish.
#[cfg(windows)]
pub fn identity(file: &File) -> Result<(u32, u32, u32), String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle and info is a writable output record.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|_| ACCESS)?;
    if info.nNumberOfLinks != 1 {
        return Err(ACCESS.into());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

#[cfg(unix)]
pub fn identity(file: &File) -> Result<(u64, u64), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().map_err(|_| ACCESS)?;
    if meta.nlink() != 1 {
        return Err(ACCESS.into());
    }
    Ok((meta.dev(), meta.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_paths_do_not_require_filesystem_access() {
        for path in [
            "",
            ".",
            "../test",
            r"\\server\doc",
            r"\\?\C:\doc",
            r"\\.\pipe\name",
            "//server/doc",
        ] {
            assert!(validate_path(path, false).is_err());
        }
        #[cfg(windows)]
        for path in [
            r"C:data",
            r"C:\data:abc",
            r"C:\AUX.txt",
            r"C:\LPT².txt",
            r"C:\CONIN$",
            r"C:\SHORT~1\doc",
            r"C:\ok\..\doc",
            r"C:\name. ",
            r"C:\.ssh\config",
        ] {
            assert!(validate_path(path, false).is_err());
        }
        #[cfg(unix)]
        for path in [
            "/proc/self/status",
            "/dev/null",
            "/etc/shadow",
            "/home/a/../b",
            "/home/.ssh/config",
        ] {
            assert!(validate_path(path, false).is_err());
        }
    }

    #[test]
    fn opening_a_path_rechecks_the_name_and_cancellation() {
        assert_eq!(
            open_path(Path::new("relative.txt"), false, &AtomicBool::new(false)).unwrap_err(),
            BAD_PATH
        );
        assert_eq!(
            open_path(Path::new("relative.txt"), false, &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
    }
}
