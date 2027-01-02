#[cfg(windows)]
fn main() {
    // Keep WinRT factories alive between OCR requests on worker threads.
    let _apartment = rmt_ocr_core::Apartment::enter();
    rmt_mcp_server::serve(
        "rmt-vision",
        env!("CARGO_PKG_VERSION"),
        rmt_vision::catalog(),
        rmt_vision::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
