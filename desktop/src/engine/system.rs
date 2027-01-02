use super::*;
use crate::shortcuts::rules::button;
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

pub fn kind(s: &Value) -> &str {
    s["kind"].as_str().unwrap_or_default()
}

pub fn resolve(s: &Value, vars: &Vars) -> Result<Value, String> {
    let raw = s["value"].as_str().unwrap_or_default();
    let key = kind(s);
    if key.starts_with("wait") {
        validate_millis(s["timeout"].as_str().unwrap_or("5000"), &vars.numbers)?;
    }
    let output = match key {
        "time" | "textLength" => Some("number"),
        "readClipboard" | "transform" => Some("text"),
        "windowInfo" => Some("region"),
        "keyState" | "windowExists" => Some("boolean"),
        _ => None,
    };
    if let Some(expected) = output {
        let name = s["variable"].as_str().ok_or("请选择输出变量")?;
        if vars.definition(name)?.kind != expected {
            return Err("输出类型不匹配".into());
        }
    }
    match key {
        "waitCondition" => crate::conditions::step(s, vars),
        "keyState" | "waitKey" => {
            if button(raw).is_none() {
                return Err("设备按键无效".into());
            }
            Ok(json!(raw))
        }
        "moveWindow" | "resizeWindow" => vars.resolve("point", raw),
        "writeClipboard" | "transform" | "textLength" | "notify" => vars.resolve("text", raw),
        "openFile" | "launchApp" => {
            if raw.is_empty() {
                return Err("请选择本地路径".into());
            }
            let path = std::path::Path::new(raw);
            if !path.is_absolute() || raw.starts_with(['\\', '/']) || !path.is_file() {
                return Err("本地文件不存在".into());
            }
            let ext = path
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if key == "launchApp" && ext != "exe"
                || key == "openFile"
                    && !matches!(
                        ext.as_str(),
                        "txt" | "png" | "jpg" | "jpeg" | "pdf" | "md" | "csv" | "log"
                    )
            {
                return Err("请选择本地程序或支持的文档类型".into());
            }
            Ok(json!(raw))
        }
        _ => Ok(Value::Null),
    }
}
impl Execution<'_> {
    pub(super) fn write(
        &mut self,
        step: &Value,
        out: Value,
        entry: &mut Value,
    ) -> Result<(), String> {
        let name = step["variable"].as_str().ok_or("请选择输出变量")?;
        self.control.check()?;
        if name.starts_with("全局.") {
            self.host
                .library()
                .ok_or("全局变量存储未就绪")?
                .write_global(&mut self.vars, name, out.clone())?;
        } else {
            self.vars.set(name, out.clone())
        }
        entry["output"] = json!({(name):out});
        Ok(())
    }
    pub(super) fn system(
        &mut self,
        s: &Value,
        value: &Value,
        entry: &mut Value,
    ) -> Result<Flow, String> {
        let k = kind(s);
        let raw = value.as_str().unwrap_or_default();
        if k.starts_with("wait") {
            let timeout = millis(s["timeout"].as_str().unwrap_or("5000"), &self.vars.numbers)?;
            let start = Instant::now();
            let seq = if k == "waitClipboard" {
                unsafe { GetClipboardSequenceNumber() }
            } else {
                0
            };
            let initial = if k == "waitScreen" {
                self.host.system(self.id, k, value, &s["target"])?
            } else {
                Value::Null
            };
            loop {
                self.control.check()?;
                let ready = match k {
                    "waitCondition" => {
                        if let Some(db) = self.host.library() {
                            db.refresh_globals(&mut self.vars)?
                        }
                        self.matches_guard(value)?
                    }
                    "waitClipboard" => unsafe { GetClipboardSequenceNumber() != seq },
                    "waitKey" => button(raw) == Some(true),
                    "waitScreen" => self.host.system(self.id, k, value, &s["target"])? != initial,
                    "waitWindow" => {
                        self.host
                            .system(self.id, "windowExists", value, &s["target"])?
                            == true
                    }
                    _ => return Err("等待类型无效".into()),
                };
                if ready != (s["invert"] == true) {
                    return Ok(Flow::Next);
                }
                let left = Duration::from_millis(timeout).saturating_sub(start.elapsed());
                if left.is_zero() {
                    if s["ignoreTimeout"] == true {
                        entry["ignored"] = json!("等待超时");
                        return Ok(Flow::Next);
                    }
                    return Err("等待超时".into());
                }
                self.control.wait(
                    (left.as_millis() as u64).clamp(1, if k == "waitScreen" { 120 } else { 15 }),
                )?;
            }
        }
        let output = match k {
            "time" => json!(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|e| e.to_string())?
                    .as_millis() as i64
            ),
            "keyState" => json!(button(raw).ok_or("无效按键")?),
            "textLength" => json!(raw.chars().count()),
            "transform" => match s["operation"].as_str() {
                Some("upper") => json!(raw.to_uppercase()),
                Some("lower") => json!(raw.to_lowercase()),
                Some("replace") => json!(raw.replace(
                    s["pattern"].as_str().unwrap_or_default(),
                    s["replacement"].as_str().unwrap_or_default()
                )),
                _ => json!(raw.trim()),
            },
            "readClipboard" | "writeClipboard" => {
                let read = k == "readClipboard";
                let (name, args) = if read {
                    ("read_clipboard", json!({}))
                } else {
                    ("write_clipboard", json!({"text":raw}))
                };
                let result = desktop_device::execute(name, &args.to_string(), &self.control.stop)?;
                if read {
                    result["text"].clone()
                } else {
                    Value::Null
                }
            }
            "launchApp" | "openFile" => {
                use windows::{
                    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
                    core::HSTRING,
                };
                let path = HSTRING::from(raw);
                let result = unsafe { ShellExecuteW(None, None, &path, None, None, SW_SHOWNORMAL) };
                if result.0 as isize <= 32 {
                    return Err("Windows 无法打开所选文件".into());
                }
                Value::Null
            }
            _ => self.host.system(self.id, k, value, &s["target"])?,
        };
        if !output.is_null() {
            self.write(s, output, entry)?
        }
        Ok(Flow::Next)
    }
}
#[test]
fn waiting_and_text() {
    let mut trace = Trace::default();
    let item = json!({"variables":[{"name":"结果","type":"text","value":""}],"steps":[
        {"id":"a","kind":"waitCondition","value":"=1 == 1"},
        {"id":"b","kind":"waitCondition","value":"=1 == 0","timeout":"10","ignoreTimeout":true},
        {"id":"c","kind":"transform","operation":"upper","value":"test","variable":"结果"}]});
    execute(
        compile(&item).unwrap(),
        &Control::default(),
        false,
        &mut trace,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(trace.entries[1]["ignored"], "等待超时");
    assert_eq!(trace.entries[2]["output"]["结果"], "TEST");
}
