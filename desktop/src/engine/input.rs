use super::*;

pub fn resolve(step: &Value, vars: &Vars) -> Result<Value, String> {
    let kind = step["kind"].as_str().unwrap_or_default();
    let source = step["value"].as_str().unwrap_or_default();
    let foreground = step["foreground"] == true;
    let mode = step["keyMode"].as_str().unwrap_or("tap");
    if kind == "press" && (!matches!(mode, "tap" | "down" | "up") || mode != "tap" && foreground) {
        return Err("分离按下和松开需要后台窗口消息".into());
    }
    let button = step["button"].as_str().unwrap_or("left");
    if !matches!(button, "left" | "right" | "middle") {
        return Err("鼠标键无效".into());
    }
    let duration = step["duration"]
        .as_str()
        .unwrap_or(if kind == "drag" { "300" } else { "25" })
        .parse::<u32>()
        .map_err(|_| "持续时间无效")?;
    if duration > 5000 || (kind == "drag" && duration == 0) {
        return Err("持续时间超出范围".into());
    }
    let point = |s: &str| -> Result<Value, String> {
        let p = vars.resolve("point", s)?;
        if step["space"].as_str().unwrap_or("client") == "client"
            && (p["x"].as_i64().unwrap_or(-1) < 0 || p["y"].as_i64().unwrap_or(-1) < 0)
        {
            return Err("客户区坐标不能为负".into());
        }
        Ok(p)
    };
    let (name, args) = match kind {
        "pad" => (
            "pad",
            json!({"mask":crate::pad::mask(source.strip_prefix("Pad.").unwrap_or(source)).ok_or("手柄按键无效")?,"duration":duration}),
        ),
        "press" => ("press_key", json!({"key":key(source)?,"hold_ms":duration})),
        "chord" => {
            if !foreground {
                return Err("组合键需要前台输入".into());
            }
            let mut parts: Vec<_> = source.split('+').map(str::trim).collect();
            let main = key(parts.pop().unwrap_or_default())?;
            if parts.is_empty()
                || parts
                    .iter()
                    .enumerate()
                    .any(|(i, m)| !matches!(*m, "Ctrl" | "Alt" | "Shift") || parts[..i].contains(m))
            {
                return Err("组合键示例 Ctrl+Shift+A".into());
            }
            (
                "key_chord",
                json!({"modifiers":parts,"key":main,"hold_ms":duration}),
            )
        }
        "text" => {
            let text = vars.resolve("text", source)?;
            let value = text.as_str().ok_or("需要文本")?;
            if value.is_empty()
                || value.chars().count() > 512
                || value.chars().any(char::is_control)
            {
                return Err("请输入 1 至 512 个单行字符".into());
            }
            ("type_text", json!({"text":text}))
        }
        "click" | "move" | "scroll" | "drag" => {
            let mut p = point(source)?;
            match kind {
                "click" => {
                    p["button"] = json!(button);
                    p["hold_ms"] = json!(duration);
                    ("click_window", p)
                }
                "move" => ("move_mouse", p),
                "scroll" => {
                    let delta = number(step["delta"].as_str().unwrap_or("1"), &vars.numbers)?;
                    if delta == 0 || !(-100..=100).contains(&delta) {
                        return Err("滚轮格数需在 ±100 内且不为零".into());
                    }
                    p["steps"] = json!(delta);
                    p["axis"] = json!(if step["horizontal"] == true {
                        "horizontal"
                    } else {
                        "vertical"
                    });
                    ("scroll_mouse", p)
                }
                _ => {
                    let end = point(step["end"].as_str().unwrap_or_default())?;
                    (
                        "drag_mouse",
                        json!({"from_x":p["x"],"from_y":p["y"],"to_x":end["x"],"to_y":end["y"],"duration_ms":duration,"button":button}),
                    )
                }
            }
        }
        _ => return Err("输入操作无效".into()),
    };
    let offset = vars.resolve(
        "point",
        step["offset"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("0,0"),
    )?;
    Ok(
        json!({"keyMode":mode,"target":step["target"],"operation":name,"args":args,"foreground":foreground,"space":step["space"],"offset":offset}),
    )
}

#[test]
fn input_checks_before_dispatch() {
    let vars = Vars::from_item(
        &json!({"variables":[{"type":"point","name":"位置","value":"10,12"}]}),
        &Value::Null,
    )
    .unwrap();
    assert_eq!(
        resolve(&json!({"kind":"click","value":"$位置"}), &vars).unwrap()["args"]["y"],
        12
    );
    assert!(resolve(&json!({"kind":"scroll","value":"0,0","delta":"0"}), &vars).is_err());
    assert!(resolve(&json!({"kind":"chord","value":"Ctrl+A"}), &vars).is_err());
    assert!(
        resolve(
            &json!({"kind":"chord","value":"Ctrl+Shift+A","foreground":true}),
            &vars
        )
        .is_ok()
    );
}
