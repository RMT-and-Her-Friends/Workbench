//! One invocation owns any pressed keys and buttons until their release.
mod ahi;
mod background;
mod native;
pub(crate) use native::recover;
mod routing;
#[cfg(test)]
mod tests;
mod track;
mod viiper;

use rmt_window::{Target, list_spec, list_windows, with_target};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const BAD: &str = "键鼠参数无效，请检查动作、键名、坐标和时长。";
const LIMIT: &str = "一次输入最多 64 步、1024 次操作，指定时长合计最多 10 秒。";
const BAD_POINT: &str = "鼠标位置不在目标客户区内、已被遮挡或发生了变化。";
static PHYSICAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
const KEY_NAMES: &[(&str, VIRTUAL_KEY)] = &[
    ("Enter", VK_RETURN),
    ("Space", VK_SPACE),
    ("Tab", VK_TAB),
    ("Escape", VK_ESCAPE),
    ("Backspace", VK_BACK),
    ("Delete", VK_DELETE),
    ("Home", VK_HOME),
    ("End", VK_END),
    ("Insert", VK_INSERT),
    ("PageUp", VK_PRIOR),
    ("PageDown", VK_NEXT),
    ("ArrowLeft", VK_LEFT),
    ("ArrowRight", VK_RIGHT),
    ("ArrowUp", VK_UP),
    ("ArrowDown", VK_DOWN),
    ("Minus", VK_OEM_MINUS),
    ("Equal", VK_OEM_PLUS),
    ("Comma", VK_OEM_COMMA),
    ("Period", VK_OEM_PERIOD),
    ("Slash", VK_OEM_2),
    ("Semicolon", VK_OEM_1),
    ("Quote", VK_OEM_7),
    ("Backquote", VK_OEM_3),
    ("Backslash", VK_OEM_5),
    ("BracketLeft", VK_OEM_4),
    ("BracketRight", VK_OEM_6),
];

// Keep these names out of press_key and input_sequence.
const STATE_KEYS: &[(&str, VIRTUAL_KEY)] = &[
    ("Ctrl", VK_CONTROL),
    ("Shift", VK_SHIFT),
    ("Alt", VK_MENU),
    ("LeftCtrl", VK_LCONTROL),
    ("RightCtrl", VK_RCONTROL),
    ("LeftShift", VK_LSHIFT),
    ("RightShift", VK_RSHIFT),
    ("LeftAlt", VK_LMENU),
    ("RightAlt", VK_RMENU),
    ("LeftWin", VK_LWIN),
    ("RightWin", VK_RWIN),
    ("CapsLock", VK_CAPITAL),
    ("NumLock", VK_NUMLOCK),
    ("ScrollLock", VK_SCROLL),
    ("MouseLeft", VK_LBUTTON),
    ("MouseRight", VK_RBUTTON),
    ("MouseMiddle", VK_MBUTTON),
    ("MouseX1", VK_XBUTTON1),
    ("MouseX2", VK_XBUTTON2),
];

fn key_state(raw: &str, sample: impl FnOnce(VIRTUAL_KEY) -> i16) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        key: String,
    }
    if raw.len() > 1024 || !raw.trim_start().starts_with('{') {
        return Err(BAD.into());
    }
    let Query { key } = serde_json::from_str(raw).map_err(|_| BAD)?;
    let code = STATE_KEYS
        .iter()
        .find_map(|(name, code)| name.eq_ignore_ascii_case(&key).then_some(*code))
        .map_or_else(|| virtual_key(&key), Ok)?;
    // GetAsyncKeyState's low bit reports historical activity, never current state.
    Ok(json!({"key":key,"pressed":sample(code)<0}))
}

fn virtual_key(key: &str) -> Result<VIRTUAL_KEY, String> {
    if let [byte] = key.as_bytes()
        && byte.is_ascii_alphanumeric()
    {
        return Ok(VIRTUAL_KEY(byte.to_ascii_uppercase() as u16));
    }
    if let Some(num) = key.strip_prefix('F')
        && let Ok(n @ 1..=24) = num.parse::<u16>()
        && num == n.to_string()
    {
        return Ok(VIRTUAL_KEY(VK_F1.0 + n - 1));
    }
    KEY_NAMES
        .iter()
        .find_map(|(name, code)| name.eq_ignore_ascii_case(key).then_some(*code))
        .ok_or_else(|| BAD.to_owned())
}

pub(super) fn catalog() -> Vec<Value> {
    let keys: Vec<_> = KEY_NAMES
        .iter()
        .map(|(name, _)| name.to_string())
        .chain(('A'..='Z').chain('0'..='9').map(|c| c.to_string()))
        .chain((1..=24).map(|n| format!("F{n}")))
        .collect();
    let key = json!({"type":"string","enum":keys});
    let point = json!({"type":"integer","minimum":0});
    let delta = json!({"type":"integer"});
    let count = json!({"type":"integer","minimum":1,"maximum":32,"default":1});
    let hold = json!({"type":"integer","minimum":0,"maximum":5000,"default":0});
    let interval = json!({"type":"integer","minimum":0,"maximum":1000,"default":0});
    let button = json!({"type":"string","enum":["left","right","middle"],"default":"left"});
    let mut tools = vec![list_spec()];
    let state_keys: Vec<_> = STATE_KEYS
        .iter()
        .map(|(name, _)| *name)
        .chain(keys.iter().map(String::as_str))
        .collect();
    tools.push(json!({"name":"key_state","risk":"localRead","title":"按键是否按下",
        "description":"读取当前桌面指定键或鼠标物理按键的瞬时按下状态。锁定键仅判断是否正按住。轮询可能错过短按，快捷键请用热键触发。",
        "parameters":{"type":"object","required":["key"],"additionalProperties":false,
            "properties":{"key":{"type":"string","title":"按键或鼠标键","enum":state_keys}}},
        "outputSchema":{"type":"object","required":["key","pressed"],"additionalProperties":false,
            "properties":{"key":{"type":"string"},"pressed":{"type":"boolean","title":"正按住"}}}}));
    let mut variants = vec![];
    let entries: [(&str, &str, &str, Value, &[&str]); 8] = [
        (
            "click_window",
            "点击窗口",
            "在客户区像素坐标点击。默认左键单击，可选择按钮、次数、按住时间和间隔。",
            json!({"x":point,"y":point,"button":button,"count":count,"hold_ms":hold,"interval_ms":interval}),
            &["x", "y"],
        ),
        (
            "press_key",
            "按下按键",
            "向焦点控件发送按键，自动释放。可指定次数、按住时间和间隔。",
            json!({"key":key,"count":count,"hold_ms":hold,"interval_ms":interval}),
            &["key"],
        ),
        (
            "key_chord",
            "组合键",
            "仅限前台。依次按下修饰键和主键，逆序释放。例如 Ctrl+A 使用 modifiers=[\"Ctrl\"], key=\"A\"。",
            json!({"key":key,"modifiers":{"type":"array","minItems":1,"maxItems":3,"uniqueItems":true,
                "items":{"type":"string","enum":["Ctrl","Shift","Alt"]}},"hold_ms":hold}),
            &["modifiers", "key"],
        ),
        (
            "type_text",
            "输入文本",
            "向焦点控件输入单行 Unicode 文本，不使用剪贴板。interval_ms 为字符间隔。",
            json!({"text":{"type":"string","minLength":1,"maxLength":512},"interval_ms":interval}),
            &["text"],
        ),
        (
            "move_mouse",
            "移动鼠标",
            "移动至客户区像素坐标。relative 为真时 x、y 是相对位移。相对或平滑移动需从客户区内开始。",
            json!({"x":delta,"y":delta,"relative":{"type":"boolean","default":false},"duration_ms":hold}),
            &["x", "y"],
        ),
        (
            "scroll_mouse",
            "滚动鼠标",
            "将鼠标定位到客户区坐标并滚动。正数向上或向右，负数向下或向左，每步一格。",
            json!({"x":point,"y":point,"steps":{"type":"integer","minimum":-100,"maximum":100,"not":{"const":0}},
                "axis":{"type":"string","enum":["vertical","horizontal"],"default":"vertical"}}),
            &["x", "y", "steps"],
        ),
        (
            "drag_mouse",
            "鼠标拖动",
            "在目标客户区内按住鼠标并直线拖动，完成或停止时释放。",
            json!({"from_x":point,"from_y":point,"to_x":point,"to_y":point,"button":button,
                "duration_ms":{"type":"integer","minimum":1,"maximum":5000,"default":300}}),
            &["from_x", "from_y", "to_x", "to_y"],
        ),
        (
            "wait",
            "",
            "",
            json!({"milliseconds":{"type":"integer","minimum":1,"maximum":5000}}),
            &["milliseconds"],
        ),
    ];
    let tool = |name: &str, title: &str, description: &str, mut schema: Value| {
        routing::describe(&mut schema, name);
        schema["properties"]["window_id"] =
            json!({"type":"string","description":"list_windows 返回的窗口编号"});
        schema["required"]
            .as_array_mut()
            .unwrap()
            .push(json!("window_id"));
        json!({"name":name,"risk":"localWrite","title":title,"description":description,"parameters":schema})
    };
    for (name, title, description, properties, required) in entries {
        let mut schema = json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
        if name != "wait" {
            tools.push(tool(name, title, description, schema.clone()));
        }
        schema["properties"]["action"] = json!({"type":"string","const":name});
        schema["required"]
            .as_array_mut()
            .unwrap()
            .push(json!("action"));
        variants.push(schema);
    }
    tools.push(tool("input_sequence","键鼠序列","按顺序执行同一窗口的键鼠动作或等待。每步用 action 指定动作，不重复 window_id。最多 64 步、1024 次操作、合计 10 秒，遇错停止，已执行动作无法撤销。",
        json!({"type":"object","properties":{"steps":{"type":"array","minItems":1,"maxItems":64,
            "items":{"oneOf":variants}}},"required":["steps"],"additionalProperties":false})));
    tools.push(json!({"name":"screen_mouse","risk":"localWrite","title":"屏幕鼠标","description":"按桌面物理像素移动、点击、滚动或跨窗口拖动鼠标。坐标允许为负，直接操作当前屏幕，无需窗口编号。",
        "group":"input","approval":true,"confirm":"once","parameters":{
            "type":"object","additionalProperties":false,"required":["action","x","y"],
            "properties":{
                "action":{"type":"string","title":"鼠标操作","enum":["click","move","drag","scroll"]},
                "x":delta,"y":delta,"to_x":delta,"to_y":delta,"button":button,
                "duration_ms":hold,"axis":{"type":"string","enum":["vertical","horizontal"]},
                "steps":{"type":"integer","minimum":-100,"maximum":100}
            }
        }}));
    tools.push(tool(
        "input_track",
        "窗口键鼠轨迹",
        "按时间回放同一窗口的键鼠事件。鼠标使用客户区像素坐标。仅支持前台 SendInput，切换窗口时停止并释放。",
        track::schema(false, &keys),
    ));
    tools.push(json!({"name":"screen_track","risk":"localWrite","title":"屏幕鼠标轨迹",
        "description":"按时间在真实屏幕上回放鼠标事件，可跨窗口。使用桌面物理像素，允许负坐标，不支持键盘。",
        "group":"input","approval":true,"confirm":"once","parameters":track::schema(true, &keys)}));
    tools
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Axis {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
enum Modifier {
    Ctrl,
    Shift,
    Alt,
}

fn one() -> u32 {
    1
}
fn drag_duration() -> u32 {
    300
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    ClickWindow {
        x: i32,
        y: i32,
        #[serde(default)]
        button: Button,
        #[serde(default = "one")]
        count: u32,
        #[serde(default)]
        hold_ms: u32,
        #[serde(default)]
        interval_ms: u32,
    },
    PressKey {
        key: String,
        #[serde(default = "one")]
        count: u32,
        #[serde(default)]
        hold_ms: u32,
        #[serde(default)]
        interval_ms: u32,
    },
    KeyChord {
        modifiers: Vec<Modifier>,
        key: String,
        #[serde(default)]
        hold_ms: u32,
    },
    TypeText {
        text: String,
        #[serde(default)]
        interval_ms: u32,
    },
    MoveMouse {
        x: i32,
        y: i32,
        #[serde(default)]
        relative: bool,
        #[serde(default)]
        duration_ms: u32,
    },
    ScrollMouse {
        x: i32,
        y: i32,
        steps: i32,
        #[serde(default)]
        axis: Axis,
    },
    DragMouse {
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        #[serde(default)]
        button: Button,
        #[serde(default = "drag_duration")]
        duration_ms: u32,
    },
    Wait {
        milliseconds: u32,
    },
}

impl Step {
    fn cost(&self) -> Result<(u32, u32), String> {
        use Step::*;
        match self {
            ClickWindow { x, y, .. }
            | MoveMouse {
                x,
                y,
                relative: false,
                ..
            }
            | ScrollMouse { x, y, .. }
                if *x < 0 || *y < 0 =>
            {
                return Err(BAD_POINT.into());
            }
            DragMouse {
                from_x,
                from_y,
                to_x,
                to_y,
                ..
            } if [from_x, from_y, to_x, to_y].iter().any(|&&v| v < 0) => {
                return Err(BAD_POINT.into());
            }
            PressKey { key, .. } => {
                virtual_key(key)?;
            }
            _ => {}
        }
        Ok(match self {
            ClickWindow {
                count,
                hold_ms,
                interval_ms,
                ..
            }
            | PressKey {
                count,
                hold_ms,
                interval_ms,
                ..
            } if (1..=32).contains(count) && *hold_ms <= 5000 && *interval_ms <= 1000 => {
                (*count, count * hold_ms + (count - 1) * interval_ms)
            }
            KeyChord {
                key,
                modifiers,
                hold_ms,
            } if (1..=3).contains(&modifiers.len()) && *hold_ms <= 5000 => {
                let vk = virtual_key(key)?;
                if modifiers
                    .iter()
                    .enumerate()
                    .any(|(i, m)| modifiers[..i].contains(m))
                {
                    return Err(BAD.into());
                }
                if (modifiers.contains(&Modifier::Alt)
                    && matches!(vk, VK_TAB | VK_ESCAPE | VK_DELETE))
                    || (modifiers.contains(&Modifier::Ctrl) && vk == VK_ESCAPE)
                {
                    return Err("不支持此系统级快捷键。".into());
                }
                (1, *hold_ms)
            }
            TypeText { text, interval_ms } if *interval_ms <= 1000 => {
                let len = text.chars().count() as u32;
                if !(1..=512).contains(&len)
                    || text.chars().any(|c| {
                        c.is_control()
                            || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    })
                {
                    return Err("请输入 1 到 512 个单行可见文本字符。".into());
                }
                (len, (len - 1) * interval_ms)
            }
            MoveMouse { duration_ms, .. } if *duration_ms <= 5000 => (1, *duration_ms),
            DragMouse { duration_ms, .. } if (1..=5000).contains(duration_ms) => (1, *duration_ms),
            ScrollMouse { steps, .. } if (1..=100).contains(&steps.unsigned_abs()) => {
                (steps.unsigned_abs(), 0)
            }
            Wait { milliseconds } if (1..=5000).contains(milliseconds) => (0, *milliseconds),
            _ => return Err(BAD.into()),
        })
    }

    fn check_bounds(&self, target: &Target) -> Result<(), String> {
        let valid = match self {
            Self::ClickWindow { x, y, .. }
            | Self::MoveMouse {
                x,
                y,
                relative: false,
                ..
            }
            | Self::ScrollMouse { x, y, .. } => target.contains(*x, *y),
            Self::DragMouse {
                from_x,
                from_y,
                to_x,
                to_y,
                ..
            } => target.contains(*from_x, *from_y) && target.contains(*to_x, *to_y),
            _ => true,
        };
        if valid { Ok(()) } else { Err(BAD_POINT.into()) }
    }
}

fn parse(name: &str, arguments: &str) -> Result<(String, Vec<Step>, routing::Route), String> {
    if arguments.len() > 16 * 1024 || name == "wait" {
        return Err(BAD.into());
    }
    let mut args =
        serde_json::from_str::<serde_json::Map<String, Value>>(arguments).map_err(|_| BAD)?;
    let settings = routing::settings()?;
    let route = settings.resolve(&mut args)?;
    let id = args
        .remove("window_id")
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or(BAD)?;
    let steps: Vec<Step> = if name == "input_sequence" {
        let steps = args.remove("steps").ok_or(BAD)?;
        if !args.is_empty() {
            return Err(BAD.into());
        }
        serde_json::from_value(steps).map_err(|_| BAD)?
    } else {
        if args.insert("action".into(), json!(name)).is_some() {
            return Err(BAD.into());
        }
        vec![serde_json::from_value(Value::Object(args)).map_err(|_| BAD)?]
    };
    if !(1..=64).contains(&steps.len()) {
        return Err(LIMIT.into());
    }
    let (mut total, mut duration) = (0, 0);
    for step in &steps {
        let (events, ms) = step.cost()?;
        total += events;
        duration += ms;
    }
    if total > 1024 || total == 0 || duration > 10000 {
        return Err(LIMIT.into());
    }
    route.validate(&steps)?;
    Ok((id, steps, route))
}

pub(super) fn execute(
    name: &str,
    arguments: &str,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if name == "list_windows" {
        return list_windows(arguments, cancelled);
    }
    if name == "key_state" {
        return key_state(arguments, |key| unsafe { GetAsyncKeyState(key.0.into()) });
    }
    if matches!(name, "input_track" | "screen_track") {
        return track::run(name, arguments, cancelled);
    }
    if name == "screen_mouse" {
        let _physical = PHYSICAL.lock().map_err(|_| "前台输入服务异常。")?;
        return native::desktop::run(arguments, cancelled);
    }
    let (id, steps, route) = parse(name, arguments)?;
    with_target(&id, cancelled, |target| {
        // A cancelled MCP request can still be releasing pressed keys.
        // Keep physical input exclusive through session teardown.
        let _physical = if route.foreground() {
            Some(PHYSICAL.lock().map_err(|_| "前台输入服务异常。")?)
        } else {
            None
        };
        if cancelled.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        for step in &steps {
            step.check_bounds(target)?;
        }
        target.check_size()?;
        if !route.foreground() {
            background::check_bounds(&steps, target)?;
        }
        let mut session = route.open(&steps, cancelled)?;
        if route.foreground() {
            target.verify()?;
            target.check_size()?;
            target.activate(cancelled)?;
        }
        let mut result = Value::Null;
        for (index, step) in steps.iter().enumerate() {
            let sequence = name == "input_sequence";
            result = session.run(target, step, cancelled).map_err(|e| {
                if sequence {
                    format!("第 {} 步停止，已发送的输入无法撤销。{e}", index + 1)
                } else {
                    e
                }
            })?;
        }
        if name == "input_sequence" {
            result = json!({"completed":steps.len()})
        }
        result["window_id"] = json!(id);
        route.receipt(&mut result);
        Ok(result)
    })
}
