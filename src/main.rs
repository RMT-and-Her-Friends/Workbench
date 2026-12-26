#![cfg_attr(windows, windows_subsystem = "windows")]

mod ai;
mod ai_agent;
mod ai_store;
mod ai_tools;
mod ai_transport;
mod chrome;
mod geometry;
mod host;
mod macro_engine;
mod macros;
mod mcp;
mod permissions;
mod plugins;
mod prompt;
mod tool_executor;
#[cfg(windows)]
mod tray;
mod wake;
mod window;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let account = dirs::data_local_dir()
        .map(|path| path.join(rmt_workbench::config::NAME).join("Workbench"))
        .ok_or("No application data directory")?;
    let root = std::env::var_os("RMT_WORKBENCH_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| account.clone());
    // Changing the storage directory must never bypass the user's UI lease.
    if let Some(owner) = wake::acquire(account.join("instance"))? {
        let session = rmt_workbench::session::Session::acquire(root)
            .map_err(|e| std::io::Error::other(e.code))?;
        window::run(session, owner)?;
    }
    Ok(())
}
