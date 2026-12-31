//! 安装前在独立进程中加载候选。更新线程等待结果，原窗口和任务循环继续工作。
use std::{
    env, fs,
    io::{Read, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn check(bytes: &[u8]) -> Result<()> {
    let root = env::temp_dir().join(format!(
        "rmt-shell-{}",
        rmt_workbench::token().map_err(|_| "无法创建试运行标识")?
    ));
    fs::create_dir(&root)?;
    let result = launch(&root, bytes);
    // WebView2 的辅助进程可能延迟放开临时缓存。
    for _ in 0..10 {
        if fs::remove_dir_all(&root).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    result
}

fn launch(root: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let home = root.join("home");
    fs::create_dir(&home)?;
    let file = root.join("candidate");
    fs::File::create_new(&file)?.write_all(bytes)?;
    let mut child = Command::new(env::current_exe()?)
        .arg("--probe-shell")
        .arg(crate::plugins::digest(bytes))
        .stdin(fs::File::open(&file)?)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("RMT_WORKBENCH_HOME", home)
        .env("TEMP", root)
        .env("TMP", root)
        .env("TMPDIR", root)
        .env_remove("WEBVIEW2_USER_DATA_FOLDER")
        .env_remove("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        .spawn()?;
    let limit = Instant::now() + Duration::from_secs(50);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("候选外壳未就绪".into()),
            Ok(None) if Instant::now() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("试运行进程超时或不可用".into());
            }
        }
    }
}

pub(crate) fn run() -> Result<()> {
    let expected = env::args().nth(2).ok_or("缺少候选摘要")?;
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(crate::frontend::release::MAX_UI as u64 + 1)
        .read_to_end(&mut bytes)?;
    if crate::plugins::digest(&bytes) != expected {
        return Err("试运行内容与预览不符".into());
    }
    #[cfg(windows)]
    crate::webview_runtime::discover();
    let context = env::temp_dir().join(format!("probe-{}", rmt_workbench::storage::unique()));
    let probe = super::trial::candidate(&bytes, context)?;
    crate::window::check_shell(probe)
}
