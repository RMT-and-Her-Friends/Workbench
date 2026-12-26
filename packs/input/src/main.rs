#[cfg(windows)]
mod input;

#[cfg(windows)]
fn main() {
    rmt_mcp_server::serve(
        "rmt-input",
        env!("CARGO_PKG_VERSION"),
        input::catalog(),
        input::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
