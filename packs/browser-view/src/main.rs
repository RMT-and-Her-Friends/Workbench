#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod viewer;

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    viewer::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Moli 交互窗口仅支持 Windows。");
    std::process::exit(1);
}
