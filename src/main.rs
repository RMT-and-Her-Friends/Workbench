#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod chrome;
mod geometry;
mod host;
mod prompt;
mod tray;
mod wake;
mod window;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::var_os("RMT_WORKBENCH_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            dirs::data_local_dir()
                .map(|path| path.join(rmt_workbench::config::NAME).join("Workbench"))
        })
        .ok_or("No application data directory")?;
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--extension-host")) {
        return rmt_workbench::runtime::serve(&root)
            .map_err(|e| std::io::Error::other(e.code).into());
    }
    let paused = std::env::args_os().any(|arg| arg == "--disable-extensions");
    let launch = if paused || std::env::args_os().any(|arg| arg == "--new-window") {
        wake::Launch::New
    } else {
        wake::request(&root)
    };
    match launch {
        wake::Launch::Restored => Ok(()),
        wake::Launch::New => window::run(root, false, paused),
        wake::Launch::Unconfirmed => window::run(root, true, false),
    }
}
