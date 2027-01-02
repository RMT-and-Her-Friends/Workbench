#[cfg(windows)]
mod desktop;

#[cfg(windows)]
pub fn catalog() -> Vec<serde_json::Value> {
    desktop::catalog()
}

#[cfg(windows)]
pub fn execute(
    name: &str,
    arguments: &str,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<serde_json::Value, String> {
    desktop::execute(name, arguments, cancelled)
}
