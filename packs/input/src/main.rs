#[cfg(any(windows, test))]
mod holds;
#[cfg(windows)]
mod input;
#[cfg(windows)]
mod owner;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--input-owner")) {
        let mut command = std::process::Command::new(std::env::current_exe()?);
        return owner::relay(command.arg("--input-owner"));
    }
    owner::attach()?;
    rmt_mcp_server::serve_connected(
        "rmt-input",
        env!("CARGO_PKG_VERSION"),
        input::catalog(),
        input::execute,
    );
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
