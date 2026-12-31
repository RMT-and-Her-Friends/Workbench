#![cfg_attr(windows, windows_subsystem = "windows")]

mod chrome;
mod data_home;
#[cfg_attr(not(test), allow(dead_code))]
mod domain;
mod extensions;
mod frontend;
mod geometry;
mod host;
mod journal;
mod mcp;
#[cfg(windows)]
mod overlay;
mod permissions;
#[cfg(plugin_trial)]
mod plugin_trial;
mod plugins;
mod prompt;
mod review;
mod services;
mod tool_grants;
use rmt_protocol::trace;
use rmt_tool_contract::tools;
#[cfg(windows)]
mod tray;
mod updates;
use rmt_runtime::upgrade;
mod wake;
#[cfg(windows)]
mod webview_runtime;
mod window;

fn startup_fault(e: rmt_workbench::Fault) -> std::io::Error {
    std::io::Error::other(match e.detail {
        Some(detail) => format!("{} ({detail})", e.code),
        None => e.code.to_owned(),
    })
}

#[cfg(all(windows, feature = "distribution-test"))]
fn check_test_desktop() -> Result<(), Box<dyn std::error::Error>> {
    use windows::Win32::{
        Foundation::HANDLE,
        System::{
            StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_NAME},
            Threading::GetCurrentThreadId,
        },
    };
    let Some(expected) = std::env::var_os("RMT_ARCHITECTURE_DESKTOP") else {
        if cfg!(all(debug_assertions, feature = "architecture-e2e")) {
            return Err("该调试构建只能从独立验收桌面启动。".into());
        }
        return Ok(());
    };
    #[cfg(all(debug_assertions, feature = "architecture-e2e"))]
    {
        let home =
            std::path::PathBuf::from(std::env::var_os("RMT_WORKBENCH_HOME").ok_or("缺少测试目录")?)
                .canonicalize()?;
        let temp = std::env::temp_dir().canonicalize()?;
        if home == temp
            || !home.starts_with(temp)
            || std::env::var("RMT_REVIEW_FIXTURES").as_deref() != Ok("1")
            || std::env::var("RMT_TEST_DISTRIBUTION").as_deref() != Ok("1")
        {
            return Err("需要独立的临时验收配置。".into());
        }
    }
    let mut name = [0u16; 256];
    // The thread owns this borrowed desktop handle. The name is checked
    // before session startup, native dialogs, tray registration or WebView.
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId())?;
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            std::mem::size_of_val(&name) as u32,
            None,
        )?;
    }
    let actual = String::from_utf16(name.split(|v| *v == 0).next().unwrap_or_default())?;
    if !actual.starts_with("RmtArchitecture-") || expected != actual.as_str() {
        return Err("测试程序未继承独立桌面，已取消启动。".into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(plugin_trial)]
    if cfg!(plugin_trial) {
        return plugin_trial::run();
    }
    #[cfg(all(windows, feature = "distribution-test"))]
    check_test_desktop()?;
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--probe-shell")
    {
        // 不占用用户实例，不打开用户目录，不运行扩展或后台服务。
        let probe = updates::candidate::read_probe()?;
        #[cfg(windows)]
        webview_runtime::discover();
        return window::check_shell(probe);
    }
    let headless = std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--headless");
    let result = launch(headless);
    if headless {
        return result;
    }
    // The updater owns the error UI and the deadline. A modal startup
    // prompt would pin the replacement executable during rollback.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a.to_string_lossy().starts_with("--updated="))
    {
        return result;
    }
    #[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
    if let Err(error) = &result {
        use std::os::windows::io::AsRawHandle;
        // Explorer has no stderr. Keep redirected CLI and test launches non-modal.
        if std::io::stderr().as_raw_handle().is_null() {
            prompt::startup_error(&error.to_string());
        }
    }
    result
}

fn launch(headless: bool) -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s.to_string_lossy().starts_with("--updated="))
        && std::env::args().nth(2).as_deref() != Some(env!("CARGO_PKG_VERSION"))
    {
        return Err("Installed version mismatch".into());
    }
    let minimal_trial = cfg!(minimal_host)
        && std::env::args_os()
            .nth(1)
            .is_some_and(|v| v.to_string_lossy().starts_with("--updated="));
    let account = dirs::data_local_dir()
        .map(|path| path.join(rmt_workbench::config::NAME).join("Workbench"))
        .ok_or("No application data directory")?;
    // Test binaries must never select or lock a normal account profile.
    #[cfg(feature = "distribution-test")]
    let account = {
        let _ = account;
        let home = std::env::var_os("RMT_WORKBENCH_HOME")
            .filter(|v| !v.is_empty())
            .ok_or("An isolated RMT_WORKBENCH_HOME is required")?;
        std::path::PathBuf::from(home).join(".test-instance")
    };
    // Local and draft installations keep their own sibling profile after a restart.
    use rmt_workbench::distribution::{LOCAL, PRIVATE_DRAFT, TEST};
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    // The updater preserves the portable marker alongside the replacement EXE.
    let portable = LOCAL
        || (!TEST && PRIVATE_DRAFT.is_none() && exe.with_file_name("rmt-portable.txt").is_file());
    let private = if portable || PRIVATE_DRAFT.is_some() {
        let mut path = exe
            .parent()
            .ok_or("No installation directory")?
            .as_os_str()
            .to_owned();
        path.push(if portable { ".data" } else { ".private-data" });
        Some(std::path::PathBuf::from(path))
    } else {
        None
    };
    let account = private
        .as_ref()
        .map(|h| h.join(".private-instance"))
        .unwrap_or(account);
    // 自定义资料目录仍与默认目录共用账户实例锁。
    if let Some(owner) = wake::acquire(account.join("instance"), !headless && !minimal_trial)? {
        #[cfg(windows)]
        if !headless && !minimal_trial {
            webview_runtime::discover();
        }
        let root = private
            .map_or_else(data_home::resolve, Ok)
            .map_err(|e| std::io::Error::new(e.kind(), format!("Resolve data directory ({e})")))?;
        let session = rmt_workbench::session::Session::acquire(root).map_err(|e| {
            std::io::Error::other(format!("Acquire data session ({})", startup_fault(e)))
        })?;
        if minimal_trial || headless {
            if cfg!(minimal_host) {
                updates::trial::startup(
                    &session.root,
                    |_| Err("最小发行不应启动外壳。".into()),
                    host::commands::trial,
                )?;
            }
            if minimal_trial {
                return Ok(());
            }
            // 账户锁由启动层持有，命令处理不依赖桌面唤醒机制。
            return host::commands::serve(session);
        }
        window::run(session, owner)?;
    }
    Ok(())
}
