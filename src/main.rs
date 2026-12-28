#![cfg_attr(windows, windows_subsystem = "windows")]

mod ai;
mod ai_agent;
mod ai_store;
mod ai_transport;
mod chrome;
mod data_home;
mod domain;
mod frontend;
mod geometry;
mod host;
mod journal;
mod macro_engine;
mod macros;
mod mcp;
mod permissions;
mod plugins;
mod prompt;
mod tool_executor;
mod tools;
mod trace;
#[cfg(windows)]
mod tray;
mod updates;
mod upgrade;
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--macro-worker")) {
        return macro_engine::worker::serve().map_err(Into::into);
    }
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
        window::run(session, owner)?;
    }
    Ok(())
}
