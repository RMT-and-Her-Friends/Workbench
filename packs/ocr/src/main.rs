#[cfg(windows)]
mod ocr;

#[cfg(windows)]
fn main() {
    // Keep the process MTA alive between requests. Otherwise WinRT can unload
    // the factories cached by windows-rs when the last worker uninitializes.
    let _apartment = rmt_ocr_core::Apartment::enter();
    rmt_mcp_server::serve(
        "rmt-ocr",
        env!("CARGO_PKG_VERSION"),
        ocr::catalog(),
        ocr::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
