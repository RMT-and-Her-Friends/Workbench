//! Host-side consent and presentation for discovered MCP tools. No tool
//! implementation or executable path is supplied by the model or the WebView.
use crate::mcp::Entry;
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use serde_json::{Map, Value};
use std::{collections::HashMap, fmt};

pub const MAX_WIRE_ARGUMENTS: usize = 224 * 1024;
pub fn argument_limit(name: &str) -> usize {
    match name {
        "write_file" | "edit_file" => MAX_WIRE_ARGUMENTS,
        "set_control_value" => 128 * 1024,
        _ => 16 * 1024,
    }
}
const BAD: &str = "工具参数格式不正确。";

// Reject duplicate target fields before canonicalizing arguments for MCP.
struct Arguments(Map<String, Value>);
impl<'de> Deserialize<'de> for Arguments {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Arguments;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Arguments, A::Error> {
                let mut args = Map::new();
                while let Some((key, value)) = input.next_entry::<String, Value>()? {
                    if args.insert(key, value).is_some() {
                        return Err(A::Error::custom(BAD));
                    }
                }
                Ok(Arguments(args))
            }
        }
        de.deserialize_map(Object)
    }
}

pub struct Action {
    pub input: String,
    pub preview: String,
    pub args: Map<String, Value>,
}

// Keep the approved window/file on the history step. Text, templates and
// individual input actions belong only in the transient approval card.
fn details(args: &Map<String, Value>) -> String {
    let mut rows = vec![];
    for (k, v) in args {
        let label = match k.as_str() {
            "window_id" | "path" | "desktop" | "mode" | "backend" => continue,
            "steps" if v.is_array() => {
                for (i, step) in v.as_array().unwrap().iter().enumerate() {
                    rows.push(format!("{}. {}", i + 1, step));
                }
                continue;
            }
            "text" => "文本",
            "automation_id" => "控件 ID",
            "name" => "控件名称",
            "control_type" => "控件类型",
            "parent_name" => "父控件名称",
            "parent_id" => "父控件 ID",
            "value" => "写入内容",
            "language" => "语言",
            "region" => "识别区域",
            "template_path" => "模板",
            "template_paths" => "模板列表",
            "points" => "颜色点",
            "tolerance" => "容差",
            "similarity" => "最低匹配比例",
            "max_results" => "最多返回",
            "regex" => "正则匹配",
            "case_sensitive" => "区分大小写",
            "grayscale" => "灰度匹配",
            "button" => "鼠标键",
            "count" => "次数",
            "hold_ms" => "按住毫秒数",
            "interval_ms" => "间隔毫秒数",
            "duration_ms" => "持续毫秒数",
            "relative" => "相对移动",
            "steps" => "滚动格数",
            "axis" => "滚动轴",
            "key" => "按键",
            "modifiers" => "修饰键",
            "from_x" => "起点 X",
            "from_y" => "起点 Y",
            "to_x" => "终点 X",
            "to_y" => "终点 Y",
            _ => k,
        };
        rows.push(format!("{label}　{v}"));
    }
    rows.join("\n")
}

pub fn check_fields(
    schema: &Value,
    args: &Map<String, Value>,
    supplied_at_runtime: Option<&str>,
) -> Result<(), String> {
    if let Some(required) = schema["required"].as_array() {
        for key in required {
            let name = key.as_str().ok_or(BAD)?;
            if Some(name) != supplied_at_runtime && !args.contains_key(name) {
                return Err(BAD.into());
            }
        }
    }
    if schema["additionalProperties"] == false
        && schema["patternProperties"].is_null()
        && args.keys().any(|k| schema["properties"].get(k).is_none())
    {
        return Err(BAD.into());
    }
    Ok(())
}

// This checks the approval fields. Complete business validation remains in
// the service, including filesystem, process identity and input constraints.
pub fn prepare(
    entry: &Entry,
    arguments: &str,
    windows: &HashMap<String, String>,
) -> Result<Action, String> {
    let item = &entry.spec;
    let name = item["name"].as_str().ok_or(BAD)?;
    if arguments.len() > argument_limit(name) {
        return Err(BAD.into());
    }
    let Arguments(args) = serde_json::from_str(arguments).map_err(|_| BAD)?;
    let schema = &item["parameters"];
    check_fields(schema, &args, None)?;
    let arg = |k: &str| args.get(k).and_then(Value::as_str).ok_or(BAD);
    let number = |k: &str| args.get(k).and_then(Value::as_u64).ok_or(BAD);
    let window = || {
        let id = arg("window_id")?;
        let title = windows
            .get(id)
            .ok_or("请先列出窗口并使用本次返回的窗口编号。")?;
        Ok::<_, String>(format!("「{title}」 · {id}"))
    };
    let mut input = String::new();
    let mut preview = String::new();
    match item["group"].as_str().ok_or(BAD)? {
        "skill" if item["approval"] == false => input = item["title"].as_str().ok_or(BAD)?.into(),
        "external" => {
            input = format!(
                "{} · {}",
                item["server"].as_str().ok_or(BAD)?,
                item["rawName"].as_str().ok_or(BAD)?
            );
            preview = serde_json::to_string_pretty(&args).map_err(|_| BAD)?;
        }
        "basic" if name == "calculate" => input = arg("expression")?.to_owned(),
        "terminal" => {
            input = arg("cwd")?.to_owned();
            preview = arg("command")?.to_owned();
            if preview.trim().is_empty() {
                return Err(BAD.into());
            }
        }
        "files" => {
            input = arg("path")?.to_owned();
            match name {
                "write_file" => {
                    preview = match arg("content")? {
                        "" => "（空文件）".into(),
                        text => text.into(),
                    }
                }
                "edit_file" => {
                    let (old, new) = (arg("old_text")?, arg("new_text")?);
                    preview = format!(
                        "修改前（{} 个字符）\n{old}\n\n修改后（{} 个字符）\n{new}",
                        old.chars().count(),
                        new.chars().count()
                    );
                }
                "search_files" => preview = arg("query")?.to_owned(),
                "list_directory" | "read_file" | "view_image" => {}
                _ => return Err(BAD.into()),
            }
        }
        "desktop" if name == "list_windows" => input = "可见窗口列表".to_owned(),
        "uia" => {
            input = window()?;
            match name {
                "list_controls" => {}
                "find_control" | "invoke_control" | "set_control_value" => {
                    if !["automation_id", "name"]
                        .iter()
                        .any(|key| arg(key).is_ok_and(|s| !s.trim().is_empty()))
                    {
                        return Err("请指定控件 ID 或控件名称。".into());
                    }
                    if name == "set_control_value" {
                        arg("value")?;
                    }
                }
                _ => return Err(BAD.into()),
            }
            preview = details(&args);
        }
        "ocr" if name == "list_ocr_languages" => input = "本机 OCR 语言列表".to_owned(),
        "vision" | "ocr" => {
            let desktop = match args.get("desktop") {
                None => false,
                Some(value) => value.as_bool().ok_or(BAD)?,
            };
            input = match (
                args.contains_key("window_id"),
                args.contains_key("path"),
                desktop,
            ) {
                (true, false, false) => window()?,
                (false, true, false) => arg("path")?.to_owned(),
                (false, false, true) => "整个桌面（所有显示器的可见画面）".to_owned(),
                _ => return Err("请选择窗口、图片或整个桌面中的一项。".into()),
            };
            preview = details(&args);
        }
        "input" if name == "screen_mouse" => {
            input = "桌面屏幕坐标".to_owned();
            preview = format!("直接操作真实鼠标，不绑定窗口。\n{}", details(&args));
        }
        "input" => {
            input = window()?;
            let fields = &schema["properties"];
            if fields["mode"].is_null()
                && let Some(reason) = schema["description"].as_str()
            {
                return Err(reason.to_owned());
            }
            let choice = |key: &str| {
                let field = &fields[key];
                let selected = args.get(key).unwrap_or(&field["default"]);
                if field["enum"]
                    .as_array()
                    .is_some_and(|allowed| !allowed.contains(selected))
                {
                    return Err(BAD);
                }
                Ok(selected.as_str())
            };
            let mode = choice("mode")?.unwrap_or("foreground");
            let backend = choice("backend")?.unwrap_or("sendinput");
            let route = match (mode, backend) {
                ("background", "auto" | "window_message") if name != "key_chord" => {
                    "后台 · window_message\n仅投递窗口消息，目标应用可能忽略消息或自行激活。"
                        .to_owned()
                }
                ("foreground", "auto") => format!(
                    "前台 · 真实键鼠\n{}",
                    fields["backend"]["description"].as_str().ok_or(BAD)?
                ),
                ("foreground", "sendinput" | "windows_event" | "ahi" | "viiper") => {
                    format!("前台 · 真实键鼠 · {backend}")
                }
                _ => return Err("所选输入方式与动作或前后台模式不兼容。".into()),
            };
            let count = args
                .keys()
                .filter(|k| !matches!(k.as_str(), "mode" | "backend"))
                .count();
            let operation = match name {
                "click_window" if count == 3 => format!(
                    "在客户区坐标 ({}, {}) 单击一次左键。",
                    number("x")?,
                    number("y")?
                ),
                "press_key" if count == 2 => {
                    format!("发送一次 {} 键并释放。", arg("key")?)
                }
                _ => details(&args),
            };
            preview = format!("{route}\n{operation}");
        }
        "desktop" => {
            input = window()?;
            preview = match name {
                "focus_window" => "将此窗口恢复并切换到前台。".into(),
                "get_pixel_color" => format!("客户区坐标 ({}, {})", number("x")?, number("y")?),
                "find_color" => format!(
                    "目标颜色 {}，每个颜色分量容差为 {}",
                    arg("color")?,
                    number("tolerance")?
                ),
                "capture_window" => "截图可能包含隐私信息，请确认窗口内容。".into(),
                _ => return Err(BAD.into()),
            }
        }
        "basic" | "conversation" => {
            if item["approval"] == true {
                input = item["title"].as_str().unwrap_or(name).to_owned();
                preview = serde_json::to_string_pretty(&args).map_err(|_| BAD)?;
            }
        }
        _ => return Err(BAD.into()),
    }
    let invisible = |c: char| matches!(c,'\u{ad}'|'\u{34f}'|'\u{61c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}');
    if input.chars().any(|c| c.is_control() || invisible(c))
        || preview
            .replace("\r\n", "\n")
            .chars()
            .any(|c| invisible(c) || c.is_control() && !matches!(c, '\n' | '\t'))
        || (item["approval"] == true && input.trim().is_empty())
    {
        return Err(BAD.into());
    }
    Ok(Action {
        input,
        preview,
        args,
    })
}

pub fn summary(name: &str, v: &Value) -> String {
    if name.starts_with("skill__") {
        return "已加载技能".into();
    }
    if v["mode"] == "background" && v["backend"] == "window_message" && v["delivery"] == "posted" {
        return "后台消息已投递，未确认应用是否处理".into();
    }
    let count = |key: &str| v[key].as_array().map_or(0, Vec::len);
    let note = if v["truncated"] == true {
        "（已截断）"
    } else {
        ""
    };
    match name {
        "calculate" => v["value"]
            .as_f64()
            .map(|v| v.to_string())
            .unwrap_or_default(),
        "get_current_time" => v["local"].as_str().unwrap_or_default().into(),
        "wait" => format!("已等待 {} 毫秒", v["milliseconds"]),
        "list_directory" => format!("列出 {} 项{note}", count("entries")),
        "read_file" => format!(
            "读取了 {} 个字符",
            v["text"].as_str().unwrap_or_default().chars().count()
        ),
        "write_file" => format!("已新建文件，共 {} 字节", v["bytes"]),
        "edit_file" => "已替换 1 处文本".into(),
        "search_files" => format!("找到 {} 处匹配{note}", count("matches")),
        "run_command" => format!(
            "退出码 {}，标准输出 {} 字节，错误输出 {} 字节{note}",
            v["exit_code"], v["stdout_bytes"], v["stderr_bytes"]
        ),
        "list_windows" => format!("列出 {} 个窗口", count("windows")),
        "list_controls" => format!("列出 {} 个控件{note}", count("controls")),
        "find_control" if v["found"] == true => "已找到控件".into(),
        "find_control" => "未找到匹配控件".into(),
        "invoke_control" if v["invoked"] == true => "已调用控件".into(),
        "set_control_value" if v["updated"] == true => "已写入控件".into(),
        "focus_window" => "已激活指定窗口".into(),
        "capture_window" | "view_image" => format!("{} × {} 像素", v["width"], v["height"]),
        "click_window" => format!("已点击 {} 次", v["count"].as_u64().unwrap_or(1)),
        "press_key" => format!("已按键 {} 次", v["count"].as_u64().unwrap_or(1)),
        "key_chord" => "已发送组合键".into(),
        "type_text" => format!("已输入 {} 个字符", v["characters"]),
        "scroll_mouse" => format!("滚动 {} 格", v["steps"]),
        "move_mouse" | "drag_mouse" => format!("到达 ({}, {})", v["x"], v["y"]),
        "input_sequence" => format!("已完成 {} 步", v["completed"]),
        "list_ocr_languages" => format!("已安装 {} 种语言", count("languages")),
        "read_text" => format!("识别出 {} 行文字{note}", count("lines")),
        "find_text" | "find_image" | "find_color_pattern" if v["found"] == false => {
            "未找到匹配项".into()
        }
        "find_text" | "find_image" | "find_color_pattern" => {
            format!("找到 {} 处匹配{note}", count("matches"))
        }
        "find_images" => format!(
            "命中 {}/{} 个模板",
            v["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["found"] == true)
                .count(),
            count("targets")
        ),
        "find_color" if v["found"] == false => "未找到匹配颜色".into(),
        "get_pixel_color" | "find_color" => format!(
            "({}, {}) · {}",
            v["x"],
            v["y"],
            v["color"].as_str().unwrap_or_default()
        ),
        "ask_user" => "用户已选择".into(),
        "update_plan" => {
            let completed = v["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["status"] == "completed")
                .count();
            format!("已完成 {completed}/{} 步", count("steps"))
        }
        _ => "已完成".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn desktop_consent_requires_an_explicit_and_exclusive_source() {
        let windows = HashMap::from([("w".into(), "窗口".into())]);
        for (group, name) in [("vision", "find_image"), ("ocr", "read_text")] {
            let entry = Entry {
                spec: json!({"group":group,"name":name,"approval":true,
                    "parameters":{"properties":{"desktop":{},"window_id":{},"path":{},"region":{}},"additionalProperties":false}}),
                invoke: std::sync::Arc::new(|_, _| unreachable!()),
                remember: None,
            };
            let action = |args: Value| prepare(&entry, &args.to_string(), &windows);
            let approved =
                action(json!({"desktop":true,"region":{"x":20,"y":0,"width":1,"height":1}}))
                    .unwrap();
            assert!(approved.input.contains("整个桌面"));
            assert!(approved.preview.contains("识别区域"));
            assert_eq!(
                action(json!({"path":"image.png"})).unwrap().input,
                "image.png"
            );
            assert!(action(json!({"window_id":"w","desktop":false})).is_ok());
            for args in [
                json!({}),
                json!({"desktop":false}),
                json!({"desktop":"true"}),
                json!({"desktop":true,"window_id":"w"}),
                json!({"desktop":true,"path":"p"}),
                json!({"desktop":null,"path":"p"}),
                json!({"window_id":"w","path":"p"}),
            ] {
                assert!(action(args).is_err());
            }
        }
    }
}
