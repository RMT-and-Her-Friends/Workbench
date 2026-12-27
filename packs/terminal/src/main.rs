#[cfg(windows)]
mod process;
#[cfg(windows)]
mod program;
#[cfg(windows)]
mod terminal;

#[cfg(windows)]
fn main() {
    rmt_mcp_server::serve(
        "rmt-terminal",
        env!("CARGO_PKG_VERSION"),
        terminal::catalog(),
        terminal::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
