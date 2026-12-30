//! Opaque, bounded file transfer. The installation determines the allowed
//! top-level names. A service does not get the list or the original paths.
use super::{CHANGED, INVALID, IO, Path, PathBuf, check_path, fs};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    pub digest: String,
    pub entries: u64,
    pub bytes: u64,
}

const MAX_ENTRIES: u64 = 200_000;
const MAX_DEPTH: usize = 48;

pub(super) fn metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) if rmt_local_path::ordinary(&m) && (m.is_file() || m.is_dir()) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(INVALID.into()),
    };
    check_path(path)?;
    Ok(Some(meta))
}
pub(super) fn file(path: &Path) -> Result<fs::File, String> {
    let file = fs::File::open(path).map_err(|_| IO)?;
    if !file.metadata().map_err(|_| IO)?.is_file() {
        return Err(INVALID.into());
    }
    rmt_local_path::identity(&file)?;
    Ok(file)
}
struct Capture<'a> {
    base: &'a Path,
    output: Option<&'a Path>,
    digest: Sha256,
    snapshot: Snapshot,
    buffer: Vec<u8>,
}

impl Capture<'_> {
    fn visit(&mut self, path: &Path, depth: usize) -> Result<(), String> {
        if self.snapshot.entries >= MAX_ENTRIES || depth > MAX_DEPTH {
            return Err(INVALID.into());
        }
        let Some(meta) = metadata(path)? else {
            if depth == 0 {
                return Ok(());
            }
            return Err(CHANGED.into());
        };
        let relative = path.strip_prefix(self.base).map_err(|_| INVALID)?;
        let name = relative.to_str().ok_or(INVALID)?.as_bytes();
        self.digest.update((name.len() as u64).to_le_bytes());
        self.digest.update(name);
        self.digest.update([u8::from(meta.is_dir())]);
        self.snapshot.entries += 1;
        let target = self.output.map(|dest| dest.join(relative));
        if meta.is_dir() {
            if let Some(target) = target {
                fs::create_dir(&target).map_err(|_| IO)?;
                check_path(&target)?
            }
            let mut paths = Vec::new();
            for child in fs::read_dir(path).map_err(|_| IO)? {
                if paths.len() as u64 >= MAX_ENTRIES - self.snapshot.entries {
                    return Err(INVALID.into());
                }
                paths.push(child.map_err(|_| IO)?.path());
            }
            paths.sort();
            for child in paths {
                self.visit(&child, depth + 1)?;
            }
        } else {
            self.snapshot.bytes = self.snapshot.bytes.checked_add(meta.len()).ok_or(INVALID)?;
            self.digest.update(meta.len().to_le_bytes());
            let mut src = file(path)?.take(meta.len().saturating_add(1));
            let mut dest = target
                .map(|p| {
                    let mut options = fs::OpenOptions::new();
                    options.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        options.mode(0o600);
                    }
                    options.open(p).map_err(|_| IO)
                })
                .transpose()?;
            let mut size = 0;
            loop {
                let used = src.read(&mut self.buffer).map_err(|_| IO)?;
                if used == 0 {
                    break;
                }
                size += used as u64;
                self.digest.update(&self.buffer[..used]);
                if let Some(out) = &mut dest {
                    out.write_all(&self.buffer[..used]).map_err(|_| IO)?;
                }
            }
            if size != meta.len() {
                return Err(CHANGED.into());
            }
            if let Some(out) = dest {
                out.sync_all().map_err(|_| IO)?;
            }
        }
        Ok(())
    }
}
pub(super) fn capture(
    base: &Path,
    entries: &[String],
    output: Option<&Path>,
) -> Result<Snapshot, String> {
    check_path(base)?;
    let mut scan = Capture {
        base,
        output,
        digest: Sha256::new(),
        snapshot: Snapshot::default(),
        buffer: vec![0; 64 * 1024],
    };
    for entry in entries {
        if !super::super::install::component(entry) {
            return Err(INVALID.into());
        }
        scan.visit(&base.join(entry), 0)?;
    }
    scan.snapshot.digest = super::super::hex(&scan.digest.finalize());
    Ok(scan.snapshot)
}

// A legacy profile also holds unrelated files. A new, unpublished store
// must contain only the declared roots, including when that list is empty.
pub(super) fn verify_copy(
    data: &Path,
    entries: &[String],
    expected: &Snapshot,
) -> Result<(), String> {
    check_path(data)?;
    for child in fs::read_dir(data).map_err(|_| IO)? {
        let name = child.map_err(|_| IO)?.file_name();
        if !entries.iter().any(|allowed| name == allowed.as_str()) {
            return Err(CHANGED.into());
        }
    }
    if capture(data, entries, None)? != *expected {
        return Err(CHANGED.into());
    }
    Ok(())
}

// Stage contents have not been handed to a plugin. Check each entry before
// removal, and only operate inside the journal's private staging directory.
pub(super) fn discard(stage: &Path) -> Result<(), String> {
    let Some(meta) = metadata(stage)? else {
        return Ok(());
    };
    if !meta.is_dir() {
        return Err(INVALID.into());
    }
    let mut dirs = vec![stage.to_path_buf()];
    let mut files = Vec::<PathBuf>::new();
    let mut i = 0;
    while i < dirs.len() {
        for item in fs::read_dir(&dirs[i]).map_err(|_| IO)? {
            if dirs.len() + files.len() > MAX_ENTRIES as usize + 4 {
                return Err(INVALID.into());
            }
            let child = item.map_err(|_| IO)?.path();
            if metadata(&child)?.ok_or(INVALID)?.is_dir() {
                dirs.push(child)
            } else {
                file(&child)?;
                files.push(child)
            }
        }
        i += 1;
    }
    for file in files {
        fs::remove_file(file).map_err(|_| IO)?;
    }
    for dir in dirs.into_iter().rev() {
        fs::remove_dir(dir).map_err(|_| IO)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn available(dir: &Path) -> Result<u64, String> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};
    let mut free = 0;
    // Preserve the extended local drive path across the Win32 boundary.
    // The directory has already passed the owner and ancestor checks.
    let dir = fs::canonicalize(dir).map_err(|_| IO)?;
    // SAFETY: an existing canonical directory and one live u64 output.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir.as_os_str()), Some(&mut free), None, None) }
        .map_err(|_| IO)?;
    Ok(free)
}

#[cfg(unix)]
pub(super) fn available(dir: &Path) -> Result<u64, String> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(dir.as_os_str().as_bytes()).map_err(|_| INVALID)?;
    let mut out = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs initializes out on success, path is NUL terminated.
    if unsafe { libc::statvfs(path.as_ptr(), out.as_mut_ptr()) } != 0 {
        return Err(IO.into());
    }
    let info = unsafe { out.assume_init() };
    let bytes = u128::from(info.f_bavail) * u128::from(info.f_frsize);
    Ok(u64::try_from(bytes).unwrap_or(u64::MAX))
}
