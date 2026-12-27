//! Guard the original and stage the complete workbook before publishing.
use super::{LARGE, MAX_FILE};
use rmt_local_path::{
    ACCESS, BAD_PATH, check, identity, open_path,
    save::{SaveError, lock_source, save},
    validate_mutation,
};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    sync::atomic::AtomicBool,
};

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

    pub fn save(self, bytes: &[u8], cancel: &AtomicBool) -> Result<(), SaveError> {
        if bytes.len() > MAX_FILE {
            return Err(LARGE.into());
        }
        let edit = self.source.as_ref().zip(self.bytes.as_deref());
        save(self.path, bytes, edit, cancel)
    }
}
