#![cfg_attr(windows, windows_subsystem = "windows")]

mod chrome;
mod data_home;
#[cfg_attr(not(test), allow(dead_code))]
mod domain;
mod frontend;
mod geometry;
mod host;
mod journal;
mod mcp;
#[cfg(windows)]
mod overlay;
mod permissions;
mod plugins;
mod prompt;
mod review;
mod services;
use rmt_protocol::trace;
use rmt_tool_contract::tools;
#[cfg(windows)]
mod tray;
mod updates;
use rmt_runtime::upgrade;
mod wake;
#[cfg(windows)]
mod webview_runtime;
mod window;

fn startup_fault(e: rmt_workbench::Fault) -> std::io::Error {
    std::io::Error::other(match e.detail {
        Some(detail) => format!("{} ({detail})", e.code),
        None => e.code.to_owned(),
    })
}

#[cfg(all(windows, feature = "distribution-test"))]
fn check_test_desktop() -> Result<(), Box<dyn std::error::Error>> {
    use windows::Win32::{
        Foundation::HANDLE,
        System::{
            StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_NAME},
            Threading::GetCurrentThreadId,
        },
    };
    let Some(expected) = std::env::var_os("RMT_ARCHITECTURE_DESKTOP") else {
        if cfg!(all(debug_assertions, feature = "architecture-e2e")) {
            return Err("该调试构建只能从独立验收桌面启动。".into());
        }
        return Ok(());
    };
    #[cfg(all(debug_assertions, feature = "architecture-e2e"))]
    {
        let home =
            std::path::PathBuf::from(std::env::var_os("RMT_WORKBENCH_HOME").ok_or("缺少测试目录")?)
                .canonicalize()?;
        let temp = std::env::temp_dir().canonicalize()?;
        if home == temp
            || !home.starts_with(temp)
            || std::env::var("RMT_REVIEW_FIXTURES").as_deref() != Ok("1")
            || std::env::var("RMT_TEST_DISTRIBUTION").as_deref() != Ok("1")
        {
            return Err("需要独立的临时验收配置。".into());
        }
    }
    let mut name = [0u16; 256];
    // The thread owns this borrowed desktop handle. The name is checked
    // before session startup, native dialogs, tray registration or WebView.
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId())?;
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            std::mem::size_of_val(&name) as u32,
            None,
        )?;
    }
    let actual = String::from_utf16(name.split(|v| *v == 0).next().unwrap_or_default())?;
    if !actual.starts_with("RmtArchitecture-") || expected != actual.as_str() {
        return Err("测试程序未继承独立桌面，已取消启动。".into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(windows, feature = "distribution-test"))]
    check_test_desktop()?;
    let result = launch();
    #[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
    if let Err(error) = &result {
        use std::os::windows::io::AsRawHandle;
        // Explorer has no stderr. Keep redirected CLI and test launches non-modal.
        if std::io::stderr().as_raw_handle().is_null() {
            prompt::startup_error(&error.to_string());
        }
    }
    result
}

fn launch() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s.to_string_lossy().starts_with("--updated="))
        && std::env::args().nth(2).as_deref() != Some(env!("CARGO_PKG_VERSION"))
    {
        return Err("Installed version mismatch".into());
    }
    let account = dirs::data_local_dir()
        .map(|path| path.join(rmt_workbench::config::NAME).join("Workbench"))
        .ok_or("No application data directory")?;
    // Test binaries must never select or lock a normal account profile.
    #[cfg(feature = "distribution-test")]
    let account = {
        let _ = account;
        let home = std::env::var_os("RMT_WORKBENCH_HOME")
            .filter(|v| !v.is_empty())
            .ok_or("An isolated RMT_WORKBENCH_HOME is required")?;
        std::path::PathBuf::from(home).join(".test-instance")
    };
    // Local and draft installations keep their own sibling profile after a restart.
    use rmt_workbench::distribution::{LOCAL, PRIVATE_DRAFT, TEST};
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    // The updater preserves the portable marker alongside the replacement EXE.
    let portable = LOCAL
        || (!TEST && PRIVATE_DRAFT.is_none() && exe.with_file_name("rmt-portable.txt").is_file());
    let private = if portable || PRIVATE_DRAFT.is_some() {
        let mut path = exe
            .parent()
            .ok_or("No installation directory")?
            .as_os_str()
            .to_owned();
        path.push(if portable { ".data" } else { ".private-data" });
        Some(std::path::PathBuf::from(path))
    } else {
        None
    };
    let account = private
        .as_ref()
        .map(|h| h.join(".private-instance"))
        .unwrap_or(account);
    // Keep the per-user gate shared with older releases and custom data roots.
    if let Some(owner) = wake::acquire(account.join("instance"))? {
        #[cfg(windows)]
        webview_runtime::discover();
        let root = private
            .map_or_else(|| data_home::resolve(&account), Ok)
            .map_err(|e| std::io::Error::new(e.kind(), format!("Resolve data directory ({e})")))?;
        let session = rmt_workbench::session::Session::acquire(root).map_err(|e| {
            std::io::Error::other(format!("Acquire data session ({})", startup_fault(e)))
        })?;
        if updates::trial_directory().is_some() {
            migrate_workbench_zip(exe.parent().ok_or("No installation directory")?)?;
        }
        window::run(session, owner)?;
    }
    Ok(())
}

// 0.9.5/6 updaters accept a fixed set of archive paths. The transition
// release carries the UI ZIP inside its signed version marker for one boot.
fn migrate_workbench_zip(dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use base64::prelude::*;
    use rmt_workbench::storage;
    let marker = dir.join("rmt-version.json");
    let data = storage::read(&marker, 24 * 1024 * 1024).map_err(|_| "Missing update marker")?;
    let mut meta: serde_json::Value = serde_json::from_slice(&data)?;
    let Some(encoded) = meta.as_object_mut().and_then(|m| m.remove("workbenchZip")) else {
        return Ok(());
    };
    if meta["version"] != env!("CARGO_PKG_VERSION") {
        return Err("Unexpected update version".into());
    }
    let bytes = BASE64_STANDARD.decode(encoded.as_str().ok_or("Invalid workbench package")?)?;
    frontend::verify_default(&bytes)?;
    let plugins = dir.join("plugins");
    if !plugins.symlink_metadata()?.is_dir() || dunce::canonicalize(&plugins)? != plugins {
        return Err("Invalid plugin directory".into());
    }
    storage::write(&plugins.join("rmt-workbench-ui.zip"), &bytes)
        .map_err(|_| "Failed to publish the default workbench")?;
    storage::write(&marker, &serde_json::to_vec(&meta)?)
        .map_err(|_| "Failed to update the version marker")?;
    Ok(())
}
