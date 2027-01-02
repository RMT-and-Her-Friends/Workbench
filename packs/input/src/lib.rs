#[cfg(any(windows, test))]
mod holds;
#[cfg(windows)]
mod input;
#[cfg(windows)]
pub use input::{Release as HeldInput, hold_key};
#[cfg(windows)]
mod owner;

#[cfg(windows)]
pub fn serve() -> std::io::Result<()> {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--input-owner")) {
        let mut command = std::process::Command::new(std::env::current_exe()?);
        return owner::relay(command.arg("--input-owner"));
    }
    owner::attach()?;
    rmt_mcp_server::serve_connected(
        "rmt-input",
        env!("CARGO_PKG_VERSION"),
        input::catalog(),
        input::execute,
    );
    Ok(())
}

/// Always supply the selected window and an explicit input route.
#[cfg(windows)]
pub fn window_action(
    window_id: &str,
    name: &str,
    mut args: serde_json::Value,
    foreground: bool,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    if !args.is_object()
        || !matches!(
            name,
            "click_window"
                | "press_key"
                | "key_chord"
                | "move_mouse"
                | "scroll_mouse"
                | "drag_mouse"
                | "type_text"
        )
    {
        return Err("不支持的输入操作".into());
    }
    args["window_id"] = window_id.into();
    args["mode"] = (if foreground {
        "foreground"
    } else {
        "background"
    })
    .into();
    args["backend"] = (if foreground {
        "sendinput"
    } else {
        "window_message"
    })
    .into();
    input::execute(name, &args.to_string(), stop).map(|_| ())
}

#[cfg(windows)]
pub fn window_key(
    window_id: &str,
    key: &str,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    let args = serde_json::json!({
        "window_id": window_id, "mode": "background", "backend": "window_message",
        "key": key, "hold_ms": 25,
    });
    input::execute("press_key", &args.to_string(), stop).map(|_| ())
}
