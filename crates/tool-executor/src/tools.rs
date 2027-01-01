//! Consent descriptions for the desktop tool packs, for opt-in native clients.
use rmt_service_sdk::domain::Entry;
use rmt_tool_contract::tools::{BAD, check_argument_size, check_fields, invisible, parse};
use serde_json::{Map, Value};
use std::collections::HashMap;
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
            "targets" => "搜索目标",
            "minimum" => "最少命中目标数",
            "action" => "操作",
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

// Window captions are OS metadata, not tool arguments. Show formatting marks
// visibly in the approval label without changing the selector or bound ID.
fn window_label(title: &str, id: &str) -> String {
    use std::fmt::Write;
    let mut label = String::from("「");
    for c in title.chars() {
        if invisible(c) {
            write!(label, "[U+{:04X}]", c as u32).unwrap();
        } else {
            label.push(c);
        }
    }
    write!(label, "」 · {id}").unwrap();
    label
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
    check_argument_size(name, arguments)?;
    let args = parse(arguments)?;
    let schema = &item["parameters"];
    check_fields(schema, &args, None)?;
    let arg = |k: &str| args.get(k).and_then(Value::as_str).ok_or(BAD);
    let number = |k: &str| args.get(k).and_then(Value::as_u64).ok_or(BAD);
    let window = || {
        let id = arg("window_id")?;
        let title = windows
            .get(id)
            .ok_or("请先列出窗口并使用本次返回的窗口编号。")?;
        Ok::<_, String>(window_label(title, id))
    };
    let mut input = String::new();
    let mut preview = String::new();
    match item["group"].as_str().ok_or(BAD)? {
        "external" => {
            input = format!(
                "{} · {}",
                item["server"].as_str().ok_or(BAD)?,
                item["rawName"].as_str().ok_or(BAD)?
            );
            preview = serde_json::to_string_pretty(&args).map_err(|_| BAD)?;
        }
        "basic" if name == "calculate" => input = arg("expression")?.to_owned(),
        "http" if name == "http_request" => {
            let url = url::Url::parse(arg("url")?).map_err(|_| BAD)?;
            if !matches!(url.scheme(), "http" | "https")
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err("请使用不包含登录信息的 HTTP 或 HTTPS 地址。".into());
            }
            // Paths, query values, headers and bodies stay out of persisted step labels.
            let method = args
                .get("method")
                .map_or(Ok("GET"), |v| v.as_str().ok_or(BAD))?;
            if !matches!(
                method,
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
            ) {
                return Err(BAD.into());
            }
            input = format!("{method} {}", url.origin().ascii_serialization());
            preview = format!(
                "将向该地址发送以下请求，可能修改远程数据。\n{}",
                serde_json::to_string_pretty(&args).map_err(|_| BAD)?
            );
        }
        "terminal" if matches!(name, "process_exists" | "list_processes") => {
            input = if name == "process_exists" {
                "检查进程"
            } else {
                "查询进程列表"
            }
            .into();
            preview = details(&args);
        }
        "terminal" if name == "close_process" => {
            input = arg("process_id")?.to_owned();
            preview = "将向此进程的窗口发送关闭请求。请先保存工作。".into();
        }
        "terminal" if name == "run_program" => {
            input = arg("executable")?.to_owned();
            let mut options = args.clone();
            options.remove("executable");
            preview = format!(
                "以当前用户身份启动程序。{}\n{}",
                if args.get("wait") == Some(&Value::Bool(true)) {
                    "等待结束，停止任务时会终止程序及其子进程。"
                } else {
                    "启动后独立运行，停止任务不会关闭它。"
                },
                serde_json::to_string_pretty(&options).map_err(|_| BAD)?
            );
        }
        "terminal" if name == "run_command" => {
            input = arg("cwd")?.to_owned();
            preview = arg("command")?.to_owned();
            if preview.trim().is_empty() {
                return Err(BAD.into());
            }
        }
        "files" if schema["properties"].get("path").is_some() || args.contains_key("path") => {
            input = arg("path")?.to_owned();
            match name {
                "write_file" | "append_file" => {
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
                "copy_path" | "move_path" => preview = format!("目标路径：{}", arg("destination")?),
                "archive_files" => {
                    preview = format!(
                        "归档目录　{}\n仅移动来源目录本层的常见数据文件，保留原名，不覆盖同名文件。执行中止时已移动的文件不回滚。",
                        arg("destination")?
                    )
                }
                "recycle_path" => preview = "将指定项目移入系统回收站。".into(),
                "list_directory" | "read_file" | "view_image" | "create_directory"
                | "file_info" => {}
                _ => preview = serde_json::to_string_pretty(&args).map_err(|_| BAD)?,
            }
        }
        "desktop" if name == "list_windows" => input = "可见窗口列表".to_owned(),
        "desktop" if name == "window_exists" => {
            input = rmt_window::describe(&Value::Object(args.clone()))?;
        }
        "desktop" if name == "export_screenshot" => {
            input = match (args.contains_key("window_id"), args.get("desktop")) {
                (true, None | Some(Value::Bool(false))) => window()?,
                (false, Some(Value::Bool(true))) => "整个桌面（所有显示器的可见画面）".into(),
                _ => return Err("请在目标窗口和整个桌面中选择一项。".into()),
            };
            let dest = match arg("destination")? {
                "file" => format!("保存为新 PNG 文件：{}", arg("output_path")?),
                "clipboard" if !args.contains_key("output_path") => {
                    "替换系统剪贴板中的全部内容。".to_owned()
                }
                _ => return Err(BAD.into()),
            };
            preview = format!(
                "{dest}\n截图可能包含隐私信息。{}",
                args.get("region")
                    .map(|area| format!("\n区域：{area}"))
                    .unwrap_or_default()
            );
        }
        "desktop"
            if matches!(
                name,
                "read_clipboard" | "write_clipboard" | "clear_clipboard" | "clipboard_has_text"
            ) =>
        {
            input = "系统剪贴板".into();
            preview = match name {
                "write_clipboard" => format!("替换剪贴板内容：\n{}", arg("text")?),
                "clear_clipboard" => "将清空剪贴板中的所有格式。".into(),
                "read_clipboard" => "读取当前剪贴板文本，可能包含隐私信息。".into(),
                _ => "仅检查是否含有文本，不读取内容。".into(),
            };
        }
        "uia"
            if schema["properties"].get("window_id").is_some()
                || args.contains_key("window_id") =>
        {
            input = window()?;
            match name {
                "list_controls" => {}
                "find_control" | "invoke_control" | "set_control_value" | "read_control"
                | "set_control_state" => {
                    if !["automation_id", "name"]
                        .iter()
                        .any(|key| arg(key).is_ok_and(|s| !s.trim().is_empty()))
                    {
                        return Err("请指定控件 ID 或控件名称。".into());
                    }
                    if name == "set_control_value" {
                        arg("value")?;
                    } else if name == "set_control_state" {
                        arg("action")?;
                    }
                }
                _ => {}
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
        "input" if name == "key_state" => {
            input = format!("检查按键 {}", arg("key")?);
            preview = "只查询当前是否按下，不发送按键。".into();
        }
        "input" if matches!(name, "screen_mouse" | "screen_track") => {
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
            let profile = if let Some(value) = args.get("ahi_profile") {
                if backend != "ahi"
                    || !fields["ahi_profile"]["enum"]
                        .as_array()
                        .is_some_and(|list| list.contains(value))
                {
                    return Err("请明确选择 AHI 后端和本机允许的设备组合。".into());
                }
                let key = value.as_str().ok_or(BAD)?;
                if key.len() > 16
                    || key.is_empty()
                    || !key
                        .bytes()
                        .all(|c| c.is_ascii_digit() || matches!(c, b'K' | b'M' | b'-'))
                {
                    return Err(BAD.into());
                }
                Some(key)
            } else {
                None
            };
            let route = match (mode, backend) {
                ("background", "auto" | "window_message")
                    if !matches!(name, "key_chord" | "input_track") =>
                {
                    "后台 · window_message\n仅投递窗口消息，目标应用可能忽略消息或自行激活。"
                        .to_owned()
                }
                ("foreground", "auto") => format!(
                    "前台 · 真实键鼠\n{}",
                    fields["backend"]["description"].as_str().ok_or(BAD)?
                ),
                ("foreground", "ahi") => match profile {
                    Some(key) => format!("前台 · 真实键鼠 · ahi · 设备组合 {key}"),
                    None => "前台 · 真实键鼠 · ahi · 本机默认设备".to_owned(),
                },
                ("foreground", "sendinput" | "windows_event" | "viiper") => {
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
        "desktop"
            if schema["properties"].get("window_id").is_some()
                || args.contains_key("window_id") =>
        {
            input = window()?;
            preview = match name {
                "focus_window" => "将此窗口恢复并切换到前台。".into(),
                "get_window_info" => "获取窗口位置、大小与状态。".into(),
                "move_window" | "resize_window" | "set_window_topmost" => details(&args),
                "minimize_window" => "最小化此窗口。".into(),
                "maximize_window" => "最大化此窗口。".into(),
                "restore_window" => "还原此窗口。".into(),
                "close_window" => "请求关闭此窗口，请先确认未保存的工作。".into(),
                "get_pixel_color" => format!("客户区坐标 ({}, {})", number("x")?, number("y")?),
                "find_color" => format!(
                    "目标颜色 {}，每个颜色分量容差为 {}",
                    arg("color")?,
                    number("tolerance")?
                ),
                "capture_window" => "截图可能包含隐私信息，请确认窗口内容。".into(),
                _ => serde_json::to_string_pretty(&args).map_err(|_| BAD)?,
            }
        }
        // New ordinary bundled tools use the same schema-driven consent
        // path. Only persist the title, never unclassified argument values.
        _ if item["confirm"] == "once" => {
            input = item["title"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(name)
                .to_owned();
            preview = serde_json::to_string_pretty(&args).map_err(|_| BAD)?;
        }
        "basic" | "data" | "conversation" => {
            if item["approval"] == true {
                input = item["title"].as_str().unwrap_or(name).to_owned();
                preview = serde_json::to_string_pretty(&args).map_err(|_| BAD)?;
            }
        }
        _ => return Err(BAD.into()),
    }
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
        "calculate" | "calculate_expression" | "time_difference" => v["value"]
            .as_f64()
            .map(|v| v.to_string())
            .unwrap_or_default(),
        "get_current_time" => v["local"].as_str().unwrap_or_default().into(),
        "timestamp_to_date" | "add_time" => v["date"].as_str().unwrap_or_default().into(),
        "date_to_timestamp" => v["timestamp"].to_string(),
        "format_date" => "已格式化日期".into(),
        "wait" | "random_wait" => format!("已等待 {} 毫秒", v["milliseconds"]),
        "random_integer" => v["value"].to_string(),
        "text_split" | "text_extract" | "array_count" | "array_edit" => {
            format!("共 {} 项", v["count"])
        }
        "array_get" => format!("已读取第 {} 项", v["index"]),
        "array_find" if v["found"] == true => format!("在第 {} 项找到", v["index"]),
        "array_find" => "未找到匹配项".into(),
        "text_join" | "text_replace" | "text_transform" | "json_stringify" => format!(
            "生成了 {} 个字符",
            v["text"].as_str().unwrap_or_default().chars().count()
        ),
        "json_parse" => "已解析 JSON".into(),
        "list_directory" => format!("列出 {} 项{note}", count("entries")),
        "read_file" => format!(
            "读取了 {} 个字符",
            v["text"].as_str().unwrap_or_default().chars().count()
        ),
        "write_file" => format!("已新建文件，共 {} 字节", v["bytes"]),
        "append_file" => format!("已追加 {} 字节", v["appended"]),
        "create_directory" => "已新建目录".into(),
        "file_info" | "window_exists" | "process_exists" => if v["exists"] == true {
            "存在"
        } else {
            "不存在"
        }
        .into(),
        "copy_path" => "已复制".into(),
        "move_path" => "已移动".into(),
        "archive_files" => format!("已归档 {} 个文件，共 {} 字节", v["moved"], v["bytes"]),
        "recycle_path" => "已移入回收站".into(),
        "run_program" if v["waited"] == true => {
            format!("程序已结束，退出码 {}{note}", v["exit_code"])
        }
        "run_program" => format!("已启动程序，进程 ID {}", v["pid"]),
        "close_process" => "已请求关闭进程窗口".into(),
        "list_processes" => format!("找到 {} 个进程{note}", count("processes")),
        "key_state" => if v["pressed"] == true {
            "已按下"
        } else {
            "未按下"
        }
        .into(),
        "http_request" => format!("HTTP {} · {} 字节", v["status"], v["bytes"]),
        "export_screenshot" => format!("已导出截图 {} × {}", v["width"], v["height"]),
        "read_control" => "已读取控件".into(),
        "set_control_state" => "已设置控件状态".into(),
        "find_combination" => format!("命中 {} / {} 个目标", v["count"], count("targets")),
        "request_input" => if v["accepted"] == true {
            "已回答"
        } else {
            "未回答"
        }
        .into(),
        "show_notification" => "已显示通知".into(),
        "read_clipboard" => "已读取剪贴板文本".into(),
        "write_clipboard" => "已写入剪贴板".into(),
        "clear_clipboard" => "已清空剪贴板".into(),
        "clipboard_has_text" => if v["has_text"] == true {
            "剪贴板有文本"
        } else {
            "剪贴板没有文本"
        }
        .into(),
        "close_window" => "已请求关闭窗口".into(),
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
        "input_sequence" | "input_track" | "screen_track" => {
            format!("已完成 {} 步", v["completed"])
        }
        "list_ocr_languages"
            if v["languages"].as_array().is_some_and(Vec::is_empty) && v["text"].is_string() =>
        {
            "没有可用的 OCR 语言，展开查看下载方法".into()
        }
        "list_ocr_languages" => format!("已安装 {} 种语言", count("languages")),
        "read_text" => format!("识别出 {} 行文字{note}", count("lines")),
        "find_text" | "find_image" | "find_scaled_image" | "find_color_pattern"
            if v["found"] == false =>
        {
            "未找到匹配项".into()
        }
        "find_text" | "find_image" | "find_scaled_image" | "find_color_pattern" => {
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
        _ => "已完成".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn archive_review_shows_the_directory_pair_and_reports_the_batch_totals() {
        let entry = Entry {
            spec: json!({"group":"files","name":"archive_files","approval":true,
                "parameters":{"required":["path","destination"]}}),
            invoke: std::sync::Arc::new(|_, _| unreachable!()),
            remember: None,
        };
        let action = prepare(
            &entry,
            r#"{"path":"D:/下载","destination":"D:/归档"}"#,
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(action.input, "D:/下载");
        assert!(action.preview.contains("D:/归档"));
        assert!(action.preview.contains("不覆盖"));
        assert_eq!(
            summary("archive_files", &json!({"moved":2,"bytes":123})),
            "已归档 2 个文件，共 123 字节"
        );
    }

    #[test]
    fn preview_shows_the_selected_device_pair() {
        let entry = Entry {
            spec: json!({"name":"press_key","group":"input","approval":true,
        "parameters":{"required":["window_id","key"],"properties":{
            "mode":{"enum":["foreground"]},"backend":{"enum":["ahi","viiper","auto"]},
            "ahi_profile":{"enum":["K1-M11","K2-M12"]}}}}),
            invoke: std::sync::Arc::new(|_, _| unreachable!()),
            remember: None,
        };
        let windows = HashMap::from([("id".into(), "测试窗口".into())]);
        let run = |backend: &str, key: &str| {
            prepare(&entry,&json!({"window_id":"id","key":"A","mode":"foreground","backend":backend,"ahi_profile":key}).to_string(),&windows)
        };
        assert!(
            run("ahi", "K2-M12")
                .unwrap()
                .preview
                .contains("设备组合 K2-M12")
        );
    }

    #[test]
    fn press_key_escapes_invisible_window_title_without_changing_arguments() {
        let entry = Entry {
            spec: json!({"name":"press_key","group":"input","approval":true,
            "parameters":{"required":["window_id","key"],"properties":{
                "mode":{"enum":["foreground","background"]},
                "backend":{"enum":["auto","sendinput"],"description":"自动选择"}
            }}}),
            invoke: std::sync::Arc::new(|_, _| unreachable!()),
            remember: None,
        };
        let windows = HashMap::from([("id".into(), "网页\u{200b} - Edge".into())]);
        let mut args = json!({"window_id":"id","key":"A","mode":"foreground","backend":"auto",
            "count":3,"hold_ms":20,"interval_ms":100});
        let action = prepare(&entry, &args.to_string(), &windows).unwrap();
        assert_eq!(action.input, "「网页[U+200B] - Edge」 · id");
        assert_eq!(&action.args, args.as_object().unwrap());
        args["key"] = json!("A\u{200b}");
        assert!(prepare(&entry, &args.to_string(), &windows).is_err());
    }

    #[test]
    fn argument_limit_counts_the_complete_utf8_object() {
        let name = "future__write";
        let limit = 16 * 1024;
        let mut args = json!({"path":"表.xlsx","values":["汉字"]}).to_string();
        args.insert_str(1, &" ".repeat(limit - args.len()));
        assert!(check_argument_size(name, &args).is_ok());
        args.push(' ');
        assert!(
            check_argument_size(name, &args)
                .unwrap_err()
                .contains("16 KiB")
        );
    }

    #[test]
    fn ordinary_new_bundled_tool_uses_schema_and_a_transient_preview() {
        let item = Entry {
            spec: json!({"name":"new_action","title":"新动作","group":"future","confirm":"once","approval":true,
                "parameters":{"type":"object","properties":{"value":{"type":"string"}},"required":["value"],"additionalProperties":false}}),
            invoke: std::sync::Arc::new(|_, _| unreachable!()),
            remember: None,
        };
        let action = prepare(&item, r#"{"value":"private"}"#, &HashMap::new()).unwrap();
        assert_eq!(action.input, "新动作");
        assert!(action.preview.contains("private"));
        assert!(prepare(&item, "{}", &HashMap::new()).is_err());
        assert!(prepare(&item, r#"{"value":0,"extra":1}"#, &HashMap::new()).is_err());
    }

    #[test]
    fn http_step_label_retains_only_method_and_origin() {
        let entry = Entry {
            spec: json!({"group":"http","name":"http_request","approval":true,
                "parameters":{"required":["url"]}}),
            invoke: std::sync::Arc::new(|_, _| unreachable!()),
            remember: None,
        };
        let action = |args: Value| prepare(&entry, &args.to_string(), &HashMap::new());
        let request = action(json!({
            "method":"POST","url":"https://example.test:8443/private?token=example",
            "headers":{"X-Test":"header-value"},"body":"request-content"
        }))
        .unwrap();
        assert_eq!(request.input, "POST https://example.test:8443");
        for detail in ["/private?token=example", "header-value", "request-content"] {
            assert!(request.preview.contains(detail));
        }
        for url in ["file:///tmp/file", "https://user:pass@example.test/"] {
            assert!(action(json!({"url":url})).is_err());
        }
    }

    #[test]
    fn window_probe_consent_shows_every_criterion_and_rejects_an_empty_filter() {
        let entry = Entry {
            spec: json!({"group":"desktop","name":"window_exists","approval":true,
                "parameters":{"required":[]}}),
            invoke: std::sync::Arc::new(|_, _| unreachable!()),
            remember: None,
        };
        let action = |args: Value| prepare(&entry, &args.to_string(), &HashMap::new());
        let probe =
            action(json!({"process":"foo.exe","class":"Edit","titleContains":"标题片段"})).unwrap();
        for term in ["foo.exe", "Edit", "标题片段"] {
            assert!(probe.input.contains(term));
        }
        assert!(action(json!({})).is_err());
        assert!(action(json!({"title":"示例","titleContains":"示"})).is_err());
    }

    #[test]
    fn screenshot_consent_distinguishes_source_and_destination() {
        let entry = Entry {
            spec: json!({"group":"desktop","name":"export_screenshot","approval":true,
                "parameters":{"required":["destination"]}}),
            invoke: std::sync::Arc::new(|_, _| unreachable!()),
            remember: None,
        };
        let windows = HashMap::from([("w".into(), "窗口".into())]);
        let action = |args: Value| prepare(&entry, &args.to_string(), &windows);
        let clipboard = action(json!({"window_id":"w","destination":"clipboard"})).unwrap();
        assert!(clipboard.input.contains("窗口"));
        assert!(clipboard.preview.contains("剪贴板"));
        let file =
            action(json!({"desktop":true,"destination":"file","output_path":"shot.png"})).unwrap();
        assert!(file.input.contains("整个桌面"));
        assert!(file.preview.contains("shot.png"));
        for args in [
            json!({"destination":"clipboard"}),
            json!({"window_id":"w","desktop":true,"destination":"clipboard"}),
            json!({"desktop":true,"destination":"clipboard","output_path":"shot.png"}),
            json!({"desktop":true,"destination":"file"}),
        ] {
            assert!(action(args).is_err());
        }
    }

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
