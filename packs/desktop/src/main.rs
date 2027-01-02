#[cfg(windows)]
fn main() {
    rmt_mcp_server::serve(
        "rmt-desktop",
        env!("CARGO_PKG_VERSION"),
        rmt_desktop::catalog(),
        rmt_desktop::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
