//! Offline startup on Windows images whose Evergreen registration is stale.
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use windows::Win32::UI::Shell::{CSIDL_PROGRAM_FILESX86, SHGetFolderPathW};

const RUNTIME: &str = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";

fn version(s: &str) -> Option<[u32; 4]> {
    let parts: Vec<_> = s
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    parts.try_into().ok()
}
fn latest(root: &Path) -> Option<PathBuf> {
    fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            if !kind.is_dir() || kind.is_symlink() {
                return None;
            }
            let n = version(entry.file_name().to_str()?)?;
            let folder = entry.path();
            folder
                .join("msedgewebview2.exe")
                .is_file()
                .then_some((n, folder))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, path)| path)
}
fn system_root() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = [0u16; 260];
    unsafe { SHGetFolderPathW(None, CSIDL_PROGRAM_FILESX86 as i32, None, 0, &mut buf) }.ok()?;
    let end = buf.iter().position(|c| *c == 0)?;
    let root = PathBuf::from(std::ffi::OsString::from_wide(&buf[..end]));
    root.is_absolute()
        .then(|| root.join(r"Microsoft\EdgeWebView\Application"))
}

pub fn prepare() {
    if env::var_os(RUNTIME).is_some() {
        return;
    }
    let detected = tauri::webview_version().ok().filter(|s| !s.is_empty());
    let Some(root) = system_root() else { return };
    if let Some(current) = detected.as_ref()
        && (version(current).is_none() || root.join(current).join("msedgewebview2.exe").is_file())
    {
        return;
    }
    if let Some(dir) = latest(&root) {
        // Called before Tauri or application workers start. Do not change the machine or user settings.
        unsafe { env::set_var(RUNTIME, dir) }
    }
}
pub fn diagnostic() -> serde_json::Value {
    serde_json::json!({"version":tauri::webview_version().ok(),"explicit":env::var_os(RUNTIME).is_some()})
}
#[test]
fn selects_complete_numeric_runtime_only() {
    let root = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    for v in [
        "99.1.0.1",
        "100.0.0.2",
        "100.0.0.10",
        "101.0.0.0",
        "latest",
        "500.0.0",
    ] {
        let dir = root.join(v);
        fs::create_dir_all(&dir).unwrap();
        if v != "101.0.0.0" {
            fs::write(dir.join("msedgewebview2.exe"), b"").unwrap()
        }
    }
    assert_eq!(latest(&root).unwrap(), root.join("100.0.0.10"));
    fs::remove_dir_all(root).unwrap();
}
