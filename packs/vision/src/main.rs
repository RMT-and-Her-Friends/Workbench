#[cfg(windows)]
mod vision;

#[cfg(windows)]
fn main() {
    rmt_mcp_server::serve(
        "rmt-vision",
        env!("CARGO_PKG_VERSION"),
        vision::catalog(),
        vision::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
