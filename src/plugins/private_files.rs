//! File checks shared by staging and retirement of host-managed private data.
use super::{Path, UNSAFE, check_path, fs};
pub(super) fn metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) if rmt_local_path::ordinary(&m) && (m.is_file() || m.is_dir()) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(UNSAFE.into()),
    };
    check_path(path)?;
    Ok(Some(meta))
}
pub(super) fn file(path: &Path) -> Result<fs::File, String> {
    let file = fs::File::open(path).map_err(|_| UNSAFE)?;
    let info = file.metadata().map_err(|_| UNSAFE)?;
    if !info.is_file() || !rmt_local_path::ordinary(&info) {
        return Err(UNSAFE.into());
    }
    rmt_local_path::identity(&file)?;
    Ok(file)
}
