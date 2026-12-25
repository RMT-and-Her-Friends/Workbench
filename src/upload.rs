//! A per-document, single-use upload. Names are metadata, never OS paths.
//! Delete-on-close also covers navigation, abandoned selection and process exit.
use crate::{Result, config::*, manifest::*, packages};
use base64::prelude::*;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{Read, Seek, Write},
    path::Path,
};

pub struct Upload {
    pub token: String,
    folder: bool,
    stream: File,
    parts: Vec<(String, usize)>,
    size: usize,
    pub ready: Option<(Value, Files)>,
}
impl Upload {
    pub fn new(root: &Path, folder: bool) -> Result<Self> {
        let path = root.join(format!(".upload-{}", packages::token()?));
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE.0);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let stream = opts.open(&path)?;
        #[cfg(unix)]
        std::fs::remove_file(&path)?;
        Ok(Self {
            token: packages::token()?,
            stream,
            folder,
            size: 0,
            parts: vec![],
            ready: None,
        })
    }
    pub fn chunk(&mut self, p: &Value) -> Result<()> {
        if self.ready.is_some() {
            return Err("packageChanged".into());
        }
        let name = string(p, "name")?;
        let offset = p["offset"].as_u64().ok_or("packageInvalid")?;
        let raw = p["data"].as_str().ok_or("packageInvalid")?;
        if raw.len() > UPLOAD_LIMIT.div_ceil(3) * 4 {
            return Err("packageTooLarge".into());
        }
        let data = BASE64_STANDARD.decode(raw).map_err(|_| "packageInvalid")?;
        let max = if self.folder {
            SOURCE_LIMIT
        } else {
            SOURCE_LIMIT * 2
        };
        if data.len() > UPLOAD_LIMIT || self.size + data.len() > max + MANIFEST_LIMIT {
            return Err("packageTooLarge".into());
        }
        if offset == 0 {
            if !path_ok(name)
                || self.parts.len() > PACKAGE_FILES
                || !self.folder && !self.parts.is_empty()
                || self.parts.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
            {
                return Err("packageInvalid".into());
            }
            self.parts.push((name.to_owned(), 0));
        }
        let (_, len) = self
            .parts
            .last_mut()
            .filter(|(n, l)| n == name && *l as u64 == offset)
            .ok_or("packageInvalid")?;
        if self.folder && name == "extension.json" && *len + data.len() > MANIFEST_LIMIT {
            return Err("packageTooLarge".into());
        }
        self.stream.write_all(&data)?;
        *len += data.len();
        self.size += data.len();
        Ok(())
    }
    pub fn inspect(&mut self) -> Result<Value> {
        if self.ready.is_some() {
            return Err("packageChanged".into());
        }
        self.stream.rewind()?;
        let archive = if self.folder {
            let mut files = Files::new();
            let mut seen = BTreeSet::new();
            for (name, size) in &self.parts {
                if !seen.insert(name.to_ascii_lowercase()) {
                    return Err("packageInvalid".into());
                }
                let mut bytes = vec![0; *size];
                self.stream.read_exact(&mut bytes)?;
                files.insert(name.clone(), bytes);
            }
            let header = files.get("extension.json").ok_or("packageInvalid")?;
            if self.size - header.len() > SOURCE_LIMIT {
                return Err("packageTooLarge".into());
            }
            let manifest = serde_json::from_slice(header).map_err(|_| "packageInvalid")?;
            (validate(manifest, &files)?, files)
        } else {
            packages::check_package(&mut self.stream)?
        };
        let manifest = archive.0.clone();
        self.ready = Some(archive);
        Ok(manifest)
    }
}
