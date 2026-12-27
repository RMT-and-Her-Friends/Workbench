#[cfg(windows)]
mod vision;

#[cfg(windows)]
fn main() {
    // Keep WinRT factories alive between OCR requests on worker threads.
    let _apartment = rmt_ocr_core::Apartment::enter();
    rmt_mcp_server::serve(
        "rmt-vision",
        env!("CARGO_PKG_VERSION"),
        vision::catalog(),
        vision::execute,
    )
}

#[cfg(not(windows))]
fn main() {}
