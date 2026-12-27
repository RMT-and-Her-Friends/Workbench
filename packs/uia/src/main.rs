#[cfg(windows)]
mod controls;
#[cfg(windows)]
mod native;

#[cfg(windows)]
fn main() {
    rmt_mcp_server::serve(
        "rmt-uia",
        env!("CARGO_PKG_VERSION"),
        controls::catalog(),
        controls::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
