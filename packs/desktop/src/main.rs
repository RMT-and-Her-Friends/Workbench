#[cfg(windows)]
mod desktop;

#[cfg(windows)]
fn main() {
    rmt_mcp_server::serve(
        "rmt-desktop",
        env!("CARGO_PKG_VERSION"),
        desktop::catalog(),
        desktop::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
