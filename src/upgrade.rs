//! Preserve the exact input to a format change. Publication and recovery stay
//! in the owning service. A retry may reuse only an identical original.
use rmt_workbench::storage;
use std::{fs, io, path::Path, sync::atomic::AtomicBool};

pub(crate) fn preserve(path: &Path, original: &[u8], label: &str) -> Result<(), String> {
    let error = || {
        format!(
            "无法核对或创建{label}升级前备份，原文件未改动。请检查 {} 的内容和写入权限。",
            path.display()
        )
    };
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Create-only publication never overwrites another recovery point.
            rmt_local_path::save::save(path, original, None, &AtomicBool::new(false))
                .map_err(|_| error())?;
        }
        Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => {}
        _ => return Err(error()),
    }
    if storage::read(path, original.len()).as_deref().ok() != Some(original) {
        return Err(error());
    }
    Ok(())
}
