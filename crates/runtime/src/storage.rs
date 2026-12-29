use crate::{Fault, Result};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

pub fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err("invalid".into());
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err("invalid".into());
    }
    if meta.len() > limit as u64 {
        return Err("stateTooLarge".into());
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() > limit {
        return Err("stateTooLarge".into());
    }
    Ok(data)
}

static SERIAL: AtomicU64 = AtomicU64::new(0);
pub fn unique() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{time:x}-{:x}-{:x}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    )
}

/// Publish a complete record by renaming a synced file in the same directory.
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_file_name(format!(".rmt-{}.tmp", unique()));
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(&temp)?;
    let result = (|| {
        out.write_all(bytes)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&temp, path)?;
        Ok::<(), Fault>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_file_respects_read_bounds_and_leaves_no_temporary_files() {
        let root = std::env::temp_dir().join(format!("rmt-storage-{}", unique()));
        fs::create_dir(&root).unwrap();
        let path = root.join("record.json");
        write(&path, b"first").unwrap();
        write(&path, b"next").unwrap();
        assert_eq!(read(&path, 4).unwrap(), b"next");
        assert_eq!(read(&path, 3).unwrap_err().code, "stateTooLarge");
        let directory = root.join("directory");
        fs::create_dir(&directory).unwrap();
        assert!(write(&directory, b"invalid").is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }
}
