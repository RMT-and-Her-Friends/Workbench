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
    let account = dirs::data_local_dir()
        .map(|path| path.join(rmt_workbench::config::NAME).join("Workbench"))
        .ok_or("No application data directory")?;
    // Keep the per-user gate shared with older releases and custom data roots.
    if let Some(owner) = wake::acquire(account.join("instance"))? {
        #[cfg(windows)]
        webview_runtime::discover();
        let root = data_home::resolve(&account)
            .map_err(|e| std::io::Error::new(e.kind(), format!("Resolve data directory ({e})")))?;
        let session = rmt_workbench::session::Session::acquire(root).map_err(|e| {
            std::io::Error::other(format!("Acquire data session ({})", startup_fault(e)))
        })?;
        window::run(session, owner)?;
    }
    Ok(())
}
