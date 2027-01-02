//! Local code contributions. Only an installed manifest determines what to run.
//! Protocol v1: image input (PNG stdin), one typed JSON output on stdout.
use crate::{Data, storage::Library};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Manifest {
    api: u32,
    id: String,
    executable: String,
    #[serde(default)]
    args: Vec<String>,
    contributes: Contributions,
}
#[derive(Deserialize)]
struct Contributions {
    instructions: Vec<Descriptor>,
}
#[derive(Deserialize, Serialize)]
pub struct Descriptor {
    id: String,
    label: String,
    section: String,
    input: String,
    output: String,
    #[serde(default)]
    aliases: String,
    #[serde(default)]
    help: String,
}
struct Installed {
    info: Descriptor,
    dir: PathBuf,
    exe: PathBuf,
    args: Vec<String>,
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}
fn read_package(dir: &Path) -> Result<Vec<Installed>, String> {
    let manifest = fs::read(dir.join("plugin.json")).map_err(|e| e.to_string())?;
    let p: Manifest = serde_json::from_slice(&manifest).map_err(|e| e.to_string())?;
    if p.api != 1 || !valid_id(&p.id) || dir.file_name() != Some(p.id.as_ref()) {
        return Err("插件标识与目录不一致或接口版本不支持".into());
    }
    if !p.executable.ends_with(".exe") || !valid_id(&p.executable) {
        return Err("插件程序必须是包内的可执行文件".into());
    }
    let exe = dir.join(&p.executable);
    if !exe.is_file() {
        return Err(format!("缺少 {}", p.executable));
    }
    let mut result = vec![];
    let mut seen = std::collections::HashSet::new();
    for mut info in p.contributes.instructions {
        if !valid_id(&info.id)
            || !seen.insert(info.id.clone())
            || info.label.trim().is_empty()
            || info.input != "image"
            || !matches!(info.output.as_str(), "text" | "number" | "boolean")
        {
            return Err("指令标识、名称或输入输出类型无效".into());
        }
        let mut args = p.args.clone();
        args.push(info.id.clone());
        info.id = format!("{}:{}", p.id, info.id);
        result.push(Installed {
            info,
            dir: dir.to_owned(),
            exe: exe.clone(),
            args,
        })
    }
    Ok(result)
}
fn root() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .map(|p| p.join("plugins"))
        .ok_or("找不到插件目录".into())
}
#[derive(Serialize)]
pub struct Catalog {
    entries: BTreeMap<String, Descriptor>,
    errors: Vec<String>,
}
#[tauri::command]
pub fn instruction_catalog() -> Result<Catalog, String> {
    let mut result = Catalog {
        entries: BTreeMap::new(),
        errors: vec![],
    };
    let bundled = root()?;
    for root in std::iter::once(bundled.as_path()).chain(crate::data_home::plugins()) {
        if !root.exists() {
            continue;
        }
        for entry in fs::read_dir(root).map_err(|e| e.to_string())?.flatten() {
            let dir = entry.path();
            if root != bundled
                && bundled
                    .join(entry.file_name())
                    .join("plugin.json")
                    .is_file()
            {
                continue;
            }
            if !dir.join("plugin.json").is_file() {
                continue;
            }
            match read_package(&dir) {
                Ok(list) => {
                    for item in list {
                        result.entries.insert(item.info.id.clone(), item.info);
                    }
                }
                Err(e) => result
                    .errors
                    .push(format!("{} · {e}", entry.file_name().to_string_lossy())),
            }
        }
    }
    Ok(result)
}
fn installed(id: &str) -> Result<Installed, String> {
    let (package, local) = id.split_once(':').ok_or("缺少插件指令标识")?;
    if !valid_id(package) || !valid_id(local) {
        return Err("插件指令标识无效".into());
    }
    let mut dir = root()?.join(package);
    if !dir.join("plugin.json").is_file()
        && let Some(user) = crate::data_home::plugins()
    {
        dir = user.join(package);
    }
    let entries = read_package(&dir).map_err(|e| format!("插件 {package} 不可用 · {e}"))?;
    entries
        .into_iter()
        .find(|i| i.info.id == id)
        .ok_or_else(|| format!("找不到插件指令 {id}"))
}
pub fn validate(id: &str, output: &str) -> Result<(), String> {
    let item = installed(id)?;
    if item.info.output != output {
        return Err(format!("插件指令需要 {} 类型的输出变量", item.info.output));
    }
    Ok(())
}
fn run(item: Installed, png: Vec<u8>, stop: &AtomicBool) -> Result<Value, String> {
    if stop.load(Ordering::Acquire) {
        return Err("已停止".into());
    }
    let mut child = Command::new(&item.exe)
        .args(&item.args)
        .current_dir(&item.dir)
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动插件 · {e}"))?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    // Read and write concurrently so a full pipe cannot block the cancellation loop.
    let writer = thread::spawn(move || input.write_all(&png));
    let reader = thread::spawn(move || {
        let mut bytes = vec![];
        output
            .take(4_194_305)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let status = loop {
        let abort = if stop.load(Ordering::Acquire) {
            Some("已停止".to_owned())
        } else if Instant::now() >= deadline {
            Some("插件执行超时".to_owned())
        } else {
            match child.try_wait() {
                Ok(Some(status)) if reader.is_finished() && writer.is_finished() => break status,
                Ok(Some(_)) => None,
                Ok(None) => None,
                Err(e) => Some(e.to_string()),
            }
        };
        if let Some(reason) = abort {
            let _ = child.kill();
            let _ = child.wait();
            return Err(reason);
        }
        thread::sleep(Duration::from_millis(10))
    };
    let data = reader
        .join()
        .map_err(|_| "插件输出读取中断")?
        .map_err(|e| e.to_string())?;
    if data.len() > 4_194_304 {
        return Err("插件输出超过 4 MiB".into());
    }
    let mut response: Value =
        serde_json::from_slice(&data).map_err(|_| format!("插件未返回有效 JSON · {status}"))?;
    if let Some(e) = response["error"].as_str() {
        return Err(format!("{} · {e}", item.info.label));
    }
    if !status.success() {
        return Err(format!("插件异常退出 · {status}"));
    }
    writer
        .join()
        .map_err(|_| "写入插件中断")?
        .map_err(|e| e.to_string())?;
    let value = response["value"].take();
    let valid = match item.info.output.as_str() {
        "text" => value.is_string(),
        "boolean" => value.is_boolean(),
        "number" => value.is_i64(),
        _ => false,
    };
    if !valid {
        return Err("插件输出与声明类型不一致".into());
    }
    Ok(value)
}
pub fn execute(id: &str, output: &str, png: Vec<u8>, stop: &AtomicBool) -> Result<Value, String> {
    let item = installed(id)?;
    if item.info.output != output {
        return Err("插件输出类型已变更".into());
    }
    run(item, png, stop)
}
#[tauri::command]
pub async fn run_image_instruction(
    app: tauri::AppHandle,
    instruction: String,
    asset: String,
) -> Result<Value, String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let data = app.state::<Data>();
        let db: &Library = data.library()?;
        run(
            installed(&instruction)?,
            db.image_bytes(&asset)?,
            &AtomicBool::new(false),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_installed_instruction_ids_are_used() {
        for bad in [
            "",
            "..",
            "..:task",
            "../bad:task",
            "a:b:c",
            "a:b/c",
            "C:\\bad:x",
        ] {
            assert!(installed(bad).is_err())
        }
        assert!(valid_id("example.image-effect"));
    }
}
