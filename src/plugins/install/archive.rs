use super::*;
use std::io::{self, Cursor, Read, Write};
use zip::ZipArchive;

const BAD: &str = "插件 ZIP 损坏、路径冲突、包含链接或使用了不支持的格式。";
const LIMIT: &str = "插件包超过限制（压缩 128 MiB、展开 256 MiB、4096 项、最多 32 层目录）。";
const MAX: u64 = 256 * 1024 * 1024;
const COUNT: usize = 4096;
const DEPTH: usize = 32;

// Only accept the portable subset, even when opening Windows packages on Unix.
pub(in crate::plugins) fn component(s: &str) -> bool {
    if s.is_empty()
        || s.ends_with([' ', '.'])
        || s.chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
    {
        return false;
    }
    let stem = s.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    })
}

// Validate every parent as well as the entry itself. An implicit directory
// may later have an explicit entry, but it cannot become a file or alias.
fn register(
    paths: &mut BTreeMap<String, (String, bool)>,
    name: &str,
    dir: bool,
) -> Result<(), String> {
    let name = name.strip_suffix('/').unwrap_or(name);
    let mut path = String::new();
    for (depth, part) in name.split('/').enumerate() {
        if depth >= DEPTH || name.len() > 1024 {
            return Err(LIMIT.into());
        }
        if !component(part) {
            return Err(BAD.into());
        }
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(part);
        let directory = dir || path != name;
        let existing = paths
            .entry(path.to_uppercase())
            .or_insert_with(|| (path.clone(), directory));
        if existing.0 != path || existing.1 != directory {
            return Err(BAD.into());
        }
        if paths.len() > COUNT {
            return Err(LIMIT.into());
        }
    }
    Ok(())
}

// A stage may contain only the first few entries after an interruption.
// Bind those entries to the original ZIP, including implicit directories.
pub(super) type Layout = BTreeMap<PathBuf, Option<(u64, u32)>>;

pub(crate) struct Package<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    pub layout: Layout,
    pub doc: Map<String, Value>,
    pub size: u64,
    pub files: usize,
}

impl<'a> Package<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() > 128 * 1024 * 1024 {
            return Err(LIMIT.into());
        }
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| BAD)?;
        if archive.len() > COUNT {
            return Err(LIMIT.into());
        }
        archive.validate_header_consistency().map_err(|_| BAD)?;
        let mut paths = BTreeMap::new();
        let mut layout = Layout::new();
        let mut size = 0;
        let mut files = 0;
        for index in 0..archive.len() {
            let entry = archive.by_index_data(index).map_err(|_| BAD)?;
            let name = entry.name().map_err(|_| BAD)?;
            let dir = entry.is_dir();
            let kind = entry.unix_mode().unwrap_or_default() & 0o170000;
            if entry.encrypted()
                || entry.is_symlink()
                || dir && entry.size() != 0
                || kind != 0 && kind != if dir { 0o040000 } else { 0o100000 }
                || name.as_bytes() != entry.name_raw()
            {
                return Err(BAD.into());
            }
            register(&mut paths, &name, dir)?;
            if !dir {
                layout.insert(
                    PathBuf::from(name.as_ref()),
                    Some((entry.size(), entry.crc32())),
                );
            }
            if entry.size() > MAX - size {
                return Err(LIMIT.into());
            }
            size += entry.size();
            files += usize::from(!dir);
        }
        for (name, dir) in paths.into_values() {
            if dir {
                layout.insert(name.into(), None);
            }
        }
        let mut raw = vec![];
        archive
            .by_name("plugin.json")
            .map_err(|_| "请使用根目录含 plugin.json 的插件 ZIP。")?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| BAD)?;
        if raw.len() > 1024 * 1024 {
            return Err("plugin.json 超过 1 MiB。".into());
        }
        let doc = manifest(&raw, &mut vec![])?;
        Ok(Self {
            archive,
            layout,
            doc,
            size,
            files,
        })
    }

    // Read one declared asset into an in-memory plugin without extracting
    // anything to disk. Still consume through EOF to validate size and CRC.
    pub(crate) fn read_file(&mut self, name: &str, max: usize) -> Result<Vec<u8>, String> {
        let file = self.archive.by_name(name).map_err(|_| BAD)?;
        let size = file.size();
        if file.is_dir() || size > max as u64 {
            return Err(BAD.into());
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| BAD)?;
        if bytes.len() as u64 != size {
            return Err(BAD.into());
        }
        Ok(bytes)
    }

    // Inspection streams to a sink. In both paths, consume through EOF to
    // verify the CRC and enforce the actual size independently of the header.
    pub fn unpack(&mut self, stage: Option<&Path>) -> Result<(), String> {
        for index in 0..self.archive.len() {
            let mut entry = self.archive.by_index(index).map_err(|_| BAD)?;
            let size = entry.size();
            let file = if let Some(root) = stage {
                let name = entry.name().map_err(|_| BAD)?;
                let path = root.join(name.as_ref());
                let dir = if entry.is_dir() {
                    path.as_path()
                } else {
                    path.parent().ok_or(BAD)?
                };
                fs::create_dir_all(dir).map_err(|_| IO)?;
                check_path(dir)?;
                if entry.is_dir() {
                    None
                } else {
                    let mut options = fs::File::options();
                    options.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        let executable = entry.unix_mode().unwrap_or(0) & 0o111 != 0;
                        options.mode(if executable { 0o700 } else { 0o600 });
                    }
                    Some(options.open(path).map_err(|_| IO)?)
                }
            } else {
                None
            };
            let mut sink = io::sink();
            let mut file = file;
            let out: &mut dyn Write = match file.as_mut() {
                Some(f) => f,
                None => &mut sink,
            };
            let written = io::copy(&mut (&mut entry).take(size + 1), out).map_err(|_| BAD)?;
            if written != size {
                return Err(BAD.into());
            }
            if let Some(f) = file {
                f.sync_all().map_err(|_| IO)?;
            }
        }
        Ok(())
    }
}

// Bind the complete package, including executable contents and empty folders,
// to the user's preview and to the independently stored rollback receipt.
pub(super) fn tree(root: &Path) -> Result<String, String> {
    inspect_tree(root, None)
}

pub(super) fn inspect_tree(root: &Path, stage: Option<&Layout>) -> Result<String, String> {
    fingerprint(root, stage, true)
}

// Manually installed plugins need the same content identity without imposing
// ZIP-specific limits on existing unpacked directories.
pub(super) fn fingerprint(
    root: &Path,
    stage: Option<&Layout>,
    package: bool,
) -> Result<String, String> {
    check_path(root)?;
    let mut paths = vec![root.to_owned()];
    let mut total = 0;
    let mut entries = BTreeMap::new();
    let mut buf = vec![0; 65536];
    while let Some(dir) = paths.pop() {
        for item in fs::read_dir(&dir).map_err(|_| IO)? {
            let path = item.map_err(|_| IO)?.path();
            let rel = path.strip_prefix(root).map_err(|_| UNSAFE)?;
            if package && (entries.len() >= COUNT || rel.components().count() > DEPTH) {
                return Err(LIMIT.into());
            }
            let name = rel.to_str().ok_or(UNSAFE)?.to_owned();
            let meta = fs::symlink_metadata(&path).map_err(|_| IO)?;
            if !rmt_local_path::ordinary(&meta) {
                return Err(UNSAFE.into());
            }
            let expected = stage
                .map(|layout| layout.get(rel).ok_or(CORRUPT))
                .transpose()?;
            if expected.is_some_and(|file| file.is_none() != meta.is_dir()) {
                return Err(CORRUPT.into());
            }
            if meta.is_dir() {
                entries.insert(name, None);
                paths.push(path);
            } else {
                let file = fs::File::open(&path).map_err(|_| IO)?;
                rmt_local_path::identity(&file)?;
                let mut input = file.take(if package { MAX - total + 1 } else { u64::MAX });
                let mut hash = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
                let mut crc = flate2::Crc::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    hash.update(&meta.permissions().mode().to_le_bytes());
                }
                loop {
                    let len = input.read(&mut buf).map_err(|_| IO)?;
                    if len == 0 {
                        break;
                    }
                    total += len as u64;
                    if package && total > MAX {
                        return Err(LIMIT.into());
                    }
                    hash.update(&buf[..len]);
                    if stage.is_some() {
                        crc.update(&buf[..len]);
                    }
                }
                if let Some(Some((size, checksum))) = expected
                    && (*size != u64::from(crc.amount()) || *checksum != crc.sum())
                {
                    return Err(CORRUPT.into());
                }
                entries.insert(name, Some(hex(hash.finish().as_ref())));
            }
        }
    }
    Ok(digest(&serde_json::to_vec(&entries).unwrap()))
}
