//! Compile and validate the entire timeline before activating a window or
//! touching the pointer. One track is always one physical input session.
use super::*;
use windows::Win32::Foundation::POINT;

const LIMITS: &str = "轨迹需要 1–512 个事件。时间从 0 开始，按毫秒递增或相同，最多 10 秒。含滚动格数合计最多 1024 次操作。";
const PAIRING: &str = "按键和鼠标键必须先按下再松开，不能重复按下，同时最多按住 4 个。";

pub(super) fn schema(screen: bool, keys: &[String]) -> Value {
    let point = if screen {
        json!({"type":"integer"})
    } else {
        json!({"type":"integer","minimum":0})
    };
    let mut variants = Vec::new();
    let mut add = |action: &str, title: &str, mut fields: Value| {
        fields["action"] = json!({"type":"string","const":action});
        fields["at_ms"] = json!({"type":"integer","minimum":0,"maximum":10000});
        let required: Vec<_> = fields
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| *k != "axis")
            .collect();
        variants.push(json!({"type":"object","title":title,"properties":fields,
            "additionalProperties":false,"required":required}));
    };
    if !screen {
        let choices: Vec<_> = ["Ctrl", "Shift", "Alt"]
            .into_iter()
            .chain(keys.iter().map(String::as_str))
            .collect();
        let key = json!({"key":{"type":"string","enum":choices}});
        add("key_down", "按下按键", key.clone());
        add("key_up", "松开按键", key);
    }
    let click =
        json!({"button":{"type":"string","enum":["left","right","middle"]},"x":point,"y":point});
    add("button_down", "按下鼠标键", click.clone());
    add("button_up", "松开鼠标键", click);
    add("move", "移动鼠标", json!({"x":point,"y":point}));
    add(
        "scroll",
        "滚动鼠标",
        json!({"x":point,"y":point,
        "steps":{"type":"integer","minimum":-100,"maximum":100,"not":{"const":0}},
        "axis":{"type":"string","enum":["vertical","horizontal"],"default":"vertical"}}),
    );
    json!({"type":"object","additionalProperties":false,"required":["events"],"properties":{
        "events":{"type":"array","title":"轨迹事件","description":format!("{LIMITS}{PAIRING}"),
            "minItems":1,"maxItems":512,"items":{"oneOf":variants}}
    }})
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    KeyDown {
        at_ms: u32,
        key: String,
    },
    KeyUp {
        at_ms: u32,
        key: String,
    },
    ButtonDown {
        at_ms: u32,
        button: Button,
        x: i32,
        y: i32,
    },
    ButtonUp {
        at_ms: u32,
        button: Button,
        x: i32,
        y: i32,
    },
    Move {
        at_ms: u32,
        x: i32,
        y: i32,
    },
    Scroll {
        at_ms: u32,
        x: i32,
        y: i32,
        steps: i32,
        #[serde(default)]
        axis: Axis,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Down(VIRTUAL_KEY),
    Up(VIRTUAL_KEY),
    Move,
    Scroll(Axis, i32),
}

pub(super) struct Frame {
    pub(super) at_ms: u32,
    pub(super) point: Option<POINT>,
    pub(super) action: Action,
}

impl Event {
    fn frame(self, screen: bool) -> Result<Frame, String> {
        use Event::*;
        let down = matches!(self, KeyDown { .. } | ButtonDown { .. });
        let edge = |vk| {
            if down {
                Action::Down(vk)
            } else {
                Action::Up(vk)
            }
        };
        let (at_ms, point, action) = match self {
            KeyDown { at_ms, key } | KeyUp { at_ms, key } => {
                if screen {
                    return Err("屏幕鼠标轨迹不支持键盘事件。".into());
                }
                let vk = match key.as_str() {
                    "Ctrl" => VK_CONTROL,
                    "Shift" => VK_SHIFT,
                    "Alt" => VK_MENU,
                    _ => virtual_key(&key)?,
                };
                (at_ms, None, edge(vk))
            }
            ButtonDown {
                at_ms,
                button,
                x,
                y,
            }
            | ButtonUp {
                at_ms,
                button,
                x,
                y,
            } => {
                let vk = match button {
                    Button::Left => VK_LBUTTON,
                    Button::Right => VK_RBUTTON,
                    Button::Middle => VK_MBUTTON,
                };
                (at_ms, Some(POINT { x, y }), edge(vk))
            }
            Move { at_ms, x, y } => (at_ms, Some(POINT { x, y }), Action::Move),
            Scroll {
                at_ms,
                x,
                y,
                steps,
                axis,
            } if (1..=100).contains(&steps.unsigned_abs()) => {
                (at_ms, Some(POINT { x, y }), Action::Scroll(axis, steps))
            }
            _ => return Err(BAD.into()),
        };
        if !screen && point.is_some_and(|p| p.x < 0 || p.y < 0) {
            return Err(BAD_POINT.into());
        }
        Ok(Frame {
            at_ms,
            point,
            action,
        })
    }
}

fn compile(events: Vec<Value>, screen: bool) -> Result<Vec<Frame>, String> {
    if !(1..=512).contains(&events.len()) {
        return Err(LIMITS.into());
    }
    let mut held = Vec::with_capacity(4);
    let mut frames = Vec::with_capacity(events.len());
    let mut previous = 0;
    let mut cost = 0;
    for raw in events {
        // Internally tagged enums also accept positional arrays, and unit
        // enums accept {"left":null}. Neither is part of this wire format.
        if !raw.is_object()
            || ["button", "axis"]
                .iter()
                .any(|k| raw.get(k).is_some_and(|v| !v.is_string()))
        {
            return Err(BAD.into());
        }
        let frame = serde_json::from_value::<Event>(raw)
            .map_err(|_| BAD)?
            .frame(screen)?;
        if (frames.is_empty() && frame.at_ms != 0) || !(previous..=10000).contains(&frame.at_ms) {
            return Err(LIMITS.into());
        }
        previous = frame.at_ms;
        match frame.action {
            Action::Down(vk) => {
                if held.contains(&vk) || held.len() == 4 {
                    return Err(PAIRING.into());
                }
                held.push(vk);
                // Check the whole set, even if a modifier arrived last.
                let alt = held.contains(&VK_MENU);
                let ctrl = held.contains(&VK_CONTROL);
                if (alt && (held.contains(&VK_TAB) || held.contains(&VK_DELETE)))
                    || ((alt || ctrl) && held.contains(&VK_ESCAPE))
                    || (alt && ctrl && held.contains(&VK_END))
                {
                    return Err("不支持此系统级快捷键。".into());
                }
            }
            Action::Up(vk) => {
                let index = held.iter().position(|k| *k == vk).ok_or(PAIRING)?;
                held.remove(index);
            }
            Action::Scroll(_, steps) => cost += steps.unsigned_abs() - 1,
            Action::Move => {}
        }
        cost += 1;
        if cost > 1024 {
            return Err(LIMITS.into());
        }
        frames.push(frame);
    }
    if !held.is_empty() {
        return Err(PAIRING.into());
    }
    Ok(frames)
}

struct Track {
    window: Option<(String, routing::Route)>,
    frames: Vec<Frame>,
}

fn parse(raw: &str, screen: bool) -> Result<Track, String> {
    if raw.len() > 64 * 1024 {
        return Err(LIMITS.into());
    }
    let mut args: serde_json::Map<String, Value> = serde_json::from_str(raw).map_err(|_| BAD)?;
    let window = if screen {
        None
    } else {
        if ["mode", "backend"]
            .iter()
            .any(|k| args.get(*k).is_some_and(|v| !v.is_string()))
        {
            return Err(BAD.into());
        }
        let route = routing::settings()?.resolve(&mut args)?;
        route.validate_track()?;
        let Some(Value::String(id)) = args.remove("window_id") else {
            return Err(BAD.into());
        };
        Some((id, route))
    };
    let Some(Value::Array(events)) = args.remove("events") else {
        return Err(BAD.into());
    };
    if !args.is_empty() {
        return Err(BAD.into());
    }
    let frames = compile(events, screen)?;
    Ok(Track { window, frames })
}

pub(super) fn run(name: &str, raw: &str, stop: &AtomicBool) -> Result<Value, String> {
    let Track { window, frames } = parse(raw, name == "screen_track")?;
    let mut result = json!({"completed":frames.len()});
    if let Some((id, route)) = window {
        with_target(&id, stop, |target| {
            native::playback::run(Some(target), &frames, stop)
        })?;
        result["window_id"] = json!(id);
        route.receipt(&mut result);
    } else {
        let _dpi = rmt_window::PixelContext::enter()?;
        native::playback::run(None, &frames, stop)?;
        result["space"] = json!("screen");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(events: Value, screen: bool) -> bool {
        let mut args = json!({"events":events});
        if !screen {
            args["window_id"] = json!("test");
        }
        parse(&args.to_string(), screen).is_ok()
    }

    fn key(action: &str, key: &str) -> Value {
        json!({"action":action, "at_ms":0, "key":key})
    }

    #[test]
    fn mixed_tracks_allow_equal_times_and_non_lifo_releases() {
        let events = json!([
            {"at_ms":0,"action":"key_down","key":"Ctrl"},
            {"at_ms":0,"action":"key_down","key":"A"},
            {"at_ms":1,"action":"button_down","button":"middle","x":1,"y":2},
            {"at_ms":2,"action":"button_down","button":"right","x":2,"y":2},
            {"at_ms":10,"action":"key_up","key":"Ctrl"},
            {"at_ms":10,"action":"scroll","x":5,"y":2,"steps":-1,"axis":"horizontal"},
            {"at_ms":15,"action":"move","x":3,"y":2},
            {"at_ms":18,"action":"button_up","button":"middle","x":4,"y":2},
            {"at_ms":20,"action":"button_up","button":"right","x":4,"y":2},
            {"at_ms":10000,"action":"key_up","key":"A"}
        ]);
        assert!(valid(events.clone(), false));
        assert!(!valid(events, true));
        let desktop = json!([
            {"at_ms":0,"action":"button_down","button":"left","x":-20,"y":-2},
            {"at_ms":101,"action":"move","x":-1,"y":0},
            {"at_ms":121,"action":"button_up","button":"left","x":4,"y":10}
        ]);
        assert!(valid(desktop.clone(), true));
        assert!(!valid(desktop, false));
    }

    #[test]
    fn advertised_keys_round_trip_and_desktop_has_no_key_or_route_fields() {
        let tools = catalog();
        let properties =
            |name| &tools.iter().find(|s| s["name"] == name).unwrap()["parameters"]["properties"];
        let desktop = properties("screen_track");
        assert_eq!(desktop.as_object().unwrap().len(), 1);
        for spec in desktop["events"]["items"]["oneOf"].as_array().unwrap() {
            assert!(spec["properties"].get("key").is_none());
        }
        let window = properties("input_track");
        assert_eq!(window["mode"]["enum"], json!(["foreground"]));
        assert_eq!(window["backend"]["enum"], json!(["auto", "sendinput"]));
        let choices = &window["events"]["items"]["oneOf"][0]["properties"]["key"]["enum"];
        for name in choices.as_array().unwrap() {
            let k = name.as_str().unwrap();
            assert!(
                valid(json!([key("key_down", k), key("key_up", k)]), false),
                "{k}"
            );
        }
    }

    #[test]
    fn invalid_pairs_and_system_shortcuts_fail_even_with_modifier_last() {
        let down = |k| key("key_down", k);
        let up = |k| key("key_up", k);
        for events in [
            json!([up("A")]),
            json!([down("A")]),
            json!([down("A"), up("B")]),
            json!([down("A"), down("a"), up("A"), up("a")]),
            json!([down("LeftWin"), up("LeftWin")]),
            json!([down("F25"), up("F25")]),
            json!([down("A"),down("B"),down("C"),down("D"),
                {"action":"button_down","at_ms":0,"button":"left","x":0,"y":0},
                up("A"),up("B"),up("C"),up("D"),
                {"action":"button_up","at_ms":0,"button":"left","x":0,"y":0}]),
            json!([down("Tab"), down("Alt"), up("Tab"), up("Alt")]),
            json!([down("Alt"), down("Delete"), up("Delete"), up("Alt")]),
            json!([down("Ctrl"), down("Escape"), up("Ctrl"), up("Escape")]),
            json!([
                down("End"),
                down("Alt"),
                down("Ctrl"),
                up("Ctrl"),
                up("Alt"),
                up("End")
            ]),
        ] {
            assert!(!valid(events.clone(), false), "{events}");
        }
    }

    #[test]
    fn malformed_tails_limits_and_unsupported_routes_are_rejected_in_preflight() {
        let m = json!({"action":"move","at_ms":0,"x":1,"y":2});
        for bad in [
            json!(["move", 0, 1, 2]),
            json!({"action":"move","x":1,"y":2}),
            json!({"action":"move","at_ms":10001,"x":1,"y":2}),
            json!({"action":"move","at_ms":-1,"x":1,"y":2}),
            json!({"action":"move","at_ms":0,"x":1,"y":2,"mode":"foreground"}),
            json!({"action":"move","at_ms":0,"x":1.5,"y":2}),
            json!({"action":"button_down","at_ms":0,"x":1,"y":2,"button":"x1"}),
            json!({"action":"scroll","at_ms":0,"x":0,"y":0,"steps":0}),
            json!({"action":"scroll","at_ms":0,"x":0,"y":0,"steps":-101}),
            json!({"action":"scroll","at_ms":0,"x":0,"y":0,"steps":1,"axis":"other"}),
            json!({"action":"scroll","at_ms":0,"x":0,"y":0,"steps":1,"axis":{"vertical":null}}),
            json!({"action":"press_key","at_ms":0,"key":"A"}),
        ] {
            assert!(!valid(json!([m, bad]), false), "{bad}");
            assert!(!valid(json!([m, bad]), true), "{bad}");
        }
        let mut later = m.clone();
        later["at_ms"] = json!(1);
        assert!(!valid(json!([later]), true));
        assert!(!valid(json!([m, later, m]), false));
        assert!(!valid(json!([]), true));
        assert!(valid(json!(vec![m.clone(); 512]), true));
        assert!(!valid(json!(vec![m.clone(); 513]), true));
        let mut many = vec![json!({"at_ms":0,"action":"scroll","x":0,"y":0,"steps":-100}); 10];
        many.extend(vec![m.clone(); 24]);
        assert!(valid(json!(many), false));
        many.push(m.clone());
        assert!(!valid(json!(many), false));
        for mut args in [
            json!({"mode":"background"}),
            json!({"mode":{"foreground":null}}),
            json!({"backend":{"sendinput":null}}),
            json!({"backend":"windows_event"}),
            json!({"backend":"window_message"}),
            json!({"backend":"ahi"}),
            json!({"backend":"viiper"}),
            json!({"other":false}),
        ] {
            args["events"] = json!([m]);
            assert!(parse(&args.to_string(), true).is_err());
            args["window_id"] = json!("test");
            assert!(parse(&args.to_string(), false).is_err());
        }
    }
}
