//! 资料目录与账户实例锁分别定位，启动时不探测其他目录。
use std::{io, path::PathBuf};

pub fn resolve() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("RMT_WORKBENCH_HOME").filter(|s| !s.is_empty()) {
        return Ok(path.into());
    }
    dirs::home_dir()
        .map(|profile| profile.join(".rmt"))
        .ok_or_else(|| io::Error::other("无法定位用户主目录。"))
}

/// The updater and the host must resolve the same portable or private profile.
pub fn private(program: &std::path::Path) -> Option<PathBuf> {
    use crate::distribution::{LOCAL, PRIVATE_DRAFT, TEST};
    let portable =
        LOCAL || (!TEST && PRIVATE_DRAFT.is_none() && program.join("rmt-portable.txt").is_file());
    if !portable && PRIVATE_DRAFT.is_none() {
        return None;
    }
    let mut path = program.as_os_str().to_owned();
    path.push(if portable { ".data" } else { ".private-data" });
    Some(PathBuf::from(path))
}

pub const TASK_HISTORY_VERSION: u8 = 2;
pub const LEGACY_TASK_HISTORY_VERSION: u8 = 1;
