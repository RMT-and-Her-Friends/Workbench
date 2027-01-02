use super::*;

pub fn validate(step: &Value, vars: &Vars) -> Result<(), String> {
    build(step, vars, true).map(drop)
}

pub fn resolve(step: &Value, vars: &Vars) -> Result<Value, String> {
    build(step, vars, false)
}

fn build(step: &Value, vars: &Vars, planning: bool) -> Result<Value, String> {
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
    let numeric = |source: &str| -> Result<Option<i64>, String> {
        if planning && defer_number(source, &vars.numbers)? {
            return Ok(None);
        }
        number(source, &vars.numbers).map(Some)
    };
    let duration =
        numeric(
            step["duration"]
                .as_str()
                .unwrap_or(if kind == "drag" { "300" } else { "25" }),
        )?;
    if duration.is_some_and(|v| !(0..=5000).contains(&v) || (kind == "drag" && v == 0)) {
        return Err("持续时间超出范围".into());
    }
    let point = |s: &str| -> Result<Value, String> {
        let p = vars.resolve("point", s)?;
        if !(planning && s.starts_with('$'))
            && step["space"].as_str().unwrap_or("client") == "client"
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
            if !(planning && source.starts_with('$'))
                && (value.is_empty()
                    || value.chars().count() > 512
                    || value.chars().any(char::is_control))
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
                    let delta = numeric(step["delta"].as_str().unwrap_or("1"))?;
                    if delta.is_some_and(|v| v == 0 || !(-100..=100).contains(&v)) {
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
fn dynamic_text_checks_content_only_at_dispatch() {
    let step = json!({"kind":"text","id":"send","value":"$内容"});
    let item = json!({"id":"a","kind":"macro","variables":[
        {"name":"内容","type":"text","value":""},{"name":"数字","value":"1"}
    ],"steps":[{"id":"read","kind":"readClipboard","variable":"内容"},step]});
    let plan = Plan::build(&json!({"items":[item]}), "a").unwrap();
    let mut vars = plan.programs["a"].variables.clone();
    for invalid in ["", "第一行\n第二行", &"字".repeat(513)] {
        vars.set("内容", json!(invalid));
        validate(&step, &vars).unwrap();
        assert!(resolve(&step, &vars).is_err());
        assert!(validate(&json!({"kind":"text","value":invalid}), &vars).is_err());
    }
    for reference in ["$不存在", "$数字"] {
        assert!(validate(&json!({"kind":"text","value":reference}), &vars).is_err());
    }
    vars.set("内容", json!("已读取"));
    assert_eq!(resolve(&step, &vars).unwrap()["args"]["text"], "已读取");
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

#[test]
fn dynamic_input_ranges_are_checked_before_dispatch() {
    let mut vars = Vars::from_item(
        &json!({"variables":[{"name":"n","value":"0"},
        {"name":"pos","type":"point","value":"-1,0"}]}),
        &Value::Null,
    )
    .unwrap();
    let scroll = json!({"kind":"scroll","value":"0,0","delta":"$n"});
    let drag = json!({"kind":"drag","value":"$pos","end":"3,4","duration":"=100 / $n"});
    for step in [&scroll, &drag] {
        validate(step, &vars).unwrap();
        assert!(resolve(step, &vars).is_err());
    }
    vars.set("n", json!(2));
    assert_eq!(resolve(&scroll, &vars).unwrap()["args"]["steps"], 2);
    assert!(resolve(&drag, &vars).is_err());
    vars.set("pos", json!({"x":1,"y":2}));
    assert_eq!(resolve(&drag, &vars).unwrap()["args"]["duration_ms"], 50);
    assert!(
        validate(
            &json!({"kind":"drag","value":"1,2","end":"3,4","duration":"5001"}),
            &vars
        )
        .is_err()
    );
}
