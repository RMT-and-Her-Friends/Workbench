#[cfg(windows)]
mod interaction;

#[cfg(windows)]
fn main() {
    rmt_mcp_server::serve_shared(
        "rmt-interaction",
        env!("CARGO_PKG_VERSION"),
        interaction::catalog(),
        interaction::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
