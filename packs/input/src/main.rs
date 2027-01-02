#[cfg(windows)]
fn main() -> std::io::Result<()> {
    rmt_input::serve()
}

#[cfg(not(windows))]
fn main() {}
