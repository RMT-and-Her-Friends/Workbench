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
