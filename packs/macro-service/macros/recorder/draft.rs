//! Recording produces inert proposals. The editor must explicitly insert them;
//! the normal macro preflight and permissions still apply at playback.
use super::{Snapshot, hit, track::reached_drag_threshold};
use crate::{domain::Entry, macro_engine::Engine};
use serde_json::{Value, json};

const CLICK_MAX_MS: u64 = 500;

pub(super) fn find<'a>(tools: &'a [Entry], group: &str, name: &str) -> Option<&'a Entry> {
    tools.iter().find(|e| {
        e.spec["group"] == group && e.spec["rawName"] == name && e.spec["blocked"] != true
    })
}

pub(super) fn variant(spec: &Value, args: Value, source: &str, label: &str) -> Value {
    let step = json!({"id":"draft","kind":"tool","title":spec["title"],"plugin":spec["plugin"],
        "server":spec["server"],"rawName":spec["rawName"],
        "definition":spec.get("macroDefinition").unwrap_or(&spec["definition"]),"args":args});
    json!({"source":source,"label":label,"step":step})
}

fn literal(v: &Value) -> bool {
    match v {
        Value::Object(m) => m
            .iter()
            .all(|(k, x)| !k.starts_with('$') && k != "__proto__" && literal(x)),
        Value::Array(a) => a.iter().all(literal),
        Value::Number(n) => n
            .as_f64()
            .is_some_and(|v| v.abs() <= 9_007_199_254_740_991.0),
        _ => true,
    }
}

// A plugin can only propose one of its own declared actions. It cannot publish
// a flow, an executable script, a host-supplied binding, or another plugin's tool.
fn plugin(tool: &Entry, args: &Value) -> Option<Value> {
    let spec = &tool.spec;
    if spec["group"] != "external"
        || spec["blocked"] == true
        || spec["macro"]["macro"] != true
        || spec.get("flow").is_some()
        || !args.is_object()
        || !literal(args)
        || args.to_string().len() > 8192
    {
        return None;
    }
    let label = format!("{} · {}", spec["plugin"].as_str()?, spec["title"].as_str()?);
    let choice = variant(spec, args.clone(), "plugin", &label);
    Engine::new(&json!([choice["step"]]), vec![tool.clone()]).ok()?;
    Some(choice)
}

pub(super) fn plugin_event(tools: &[Entry], provider: &Entry, event: &Value) -> Option<Value> {
    let action = event["action"].as_str()?;
    let tool = tools.iter().find(|t| {
        t.spec["plugin"] == provider.spec["plugin"]
            && t.spec["server"] == provider.spec["server"]
            && t.spec["rawName"] == action
            && t.spec["rawName"] != provider.spec["rawName"]
    })?;
    let choice = plugin(tool, &event["args"])?;
    let event = json!({"source":provider.spec["rawName"],"plugin":provider.spec["plugin"],
        "server":provider.spec["server"],"action":action,"args":event["args"]});
    Some(
        json!({"event":event,"variants":[choice],"selected":false,"note":"插件事件，确认参数后再勾选。"}),
    )
}

fn mappings(tools: &[Entry], from: &str, args: &Value, window: &str, choices: &mut Vec<Value>) {
    for tool in tools {
        let rule = &tool.spec["macro"]["recording"];
        if rule["mode"] != "map" || rule["from"] != from || rule["window"] != window {
            continue;
        }
        let Some(fields) = rule["match"].as_object() else {
            continue;
        };
        if !fields.is_empty()
            && fields.iter().all(|(k, v)| args.get(k) == Some(v))
            && let Some(mapped) = plugin(tool, &rule["args"])
        {
            choices.push(mapped);
            if choices.len() >= 8 {
                break;
            }
        }
    }
}

// 先保留本次获准采集的动作和原始坐标系，不把回放工具、权限和临时窗口句柄写入事件。
fn captured(name: &str, args: &Value, binding: Option<(&str, &Value)>) -> Value {
    let mut event = json!({"name":name,"args":args,"space":"desktop"});
    if let Some((_, selector)) = binding {
        event["space"] = json!("window");
        event["window"] = selector.clone();
    }
    event
}

pub(super) fn has_control(event: &Value, excluded: &std::collections::HashSet<String>) -> bool {
    let args = &event["args"];
    let matches = |key: &str, mods: [bool; 3]| {
        let mut chord = String::new();
        for (prefix, down) in ["Ctrl+", "Alt+", "Shift+"].into_iter().zip(mods) {
            if down {
                chord.push_str(prefix);
            }
        }
        chord.push_str(if key == "Escape" { "Esc" } else { key });
        excluded.contains(&chord)
    };
    let modifiers = ["Ctrl", "Alt", "Shift"];
    match event["name"].as_str() {
        Some("press_key" | "key_chord") => args["key"].as_str().is_some_and(|key| {
            let mods = modifiers.map(|m| {
                args["modifiers"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|v| v == m))
            });
            matches(key, mods)
        }),
        Some("input_track") => {
            let mut mods = [false; 3];
            args["events"].as_array().is_some_and(|events| {
                events.iter().any(|e| {
                    let Some(key) = e["key"].as_str() else {
                        return false;
                    };
                    let down = e["action"] == "key_down";
                    if let Some(i) = modifiers.iter().position(|m| *m == key) {
                        mods[i] = down;
                        return false;
                    }
                    down && matches(key, mods)
                })
            })
        }
        _ => false,
    }
}

pub(super) fn input(
    tools: &[Entry],
    binding: Option<(&str, &Value)>,
    controls: bool,
    name: &str,
    mut args: Value,
    snapshot: &Snapshot,
) -> Value {
    let mut choices = Vec::new();
    let mut note = String::new();
    let mut selected = true;
    let event = captured(name, &args, binding);
    let (title, selector) = binding.unwrap_or(("", &Value::Null));
    let window = json!({"$window":selector});
    if controls
        && name == "click_window"
        && args["button"] == "left"
        && args["hold_ms"].as_u64().unwrap_or(0) <= CLICK_MAX_MS
    {
        let result = match (&snapshot.tree, args["x"].as_i64(), args["y"].as_i64()) {
            (Some(tree), Some(x), Some(y)) => hit::locate(tree, x, y),
            _ => Err("没有近期控件快照。".into()),
        };
        match result {
            Ok(Some(mut selector)) => {
                selector["window_id"] = window.clone();
                if let Some(tool) = find(tools, "uia", "invoke_control") {
                    choices.push(variant(&tool.spec, selector.clone(), "control", "调用控件"));
                } else {
                    note = "调用控件工具不可用。".into();
                    selected = false;
                }
                if !title.is_empty() {
                    mappings(tools, "invoke_control", &selector, title, &mut choices);
                }
            }
            Ok(None) => note = "这里没有可直接调用的控件。".into(),
            Err(reason) => note = reason,
        }
        if choices.is_empty() {
            selected = false;
            note.push_str("请核对后再选用坐标。");
        }
    }
    if !title.is_empty() {
        args["window_id"] = window;
    }
    args["mode"] = json!("foreground");
    if let Some(tool) = find(tools, "input", name) {
        let label = if name == "click_window" {
            "按坐标点击"
        } else {
            tool.spec["title"].as_str().unwrap_or(name)
        };
        choices.push(variant(&tool.spec, args.clone(), "input", label));
    } else if choices.is_empty() {
        note = "对应的键鼠工具不可用或已禁止。".into();
        selected = false;
    }
    if !title.is_empty() {
        mappings(tools, name, &args, title, &mut choices);
    }
    if choices.first().is_some_and(|v| v["source"] == "plugin") {
        selected = false;
    }
    json!({"event":event,"variants":choices,"selected":selected,"note":note})
}

// Only an isolated click may also be offered as a UIA action. Never
// substitute a click for a chord, a curved drag or a long hold.
pub(super) fn simple_click(args: &Value) -> Option<Value> {
    let [down, moves @ .., up] = args["events"].as_array()?.as_slice() else {
        return None;
    };
    if down["action"] != "button_down"
        || down["button"] != "left"
        || up["action"] != "button_up"
        || up["button"] != "left"
        || up["at_ms"].as_u64()? > CLICK_MAX_MS
        || moves.iter().any(|event| event["action"] != "move")
    {
        return None;
    }
    let point = |e: &Value| {
        Some((
            i32::try_from(e["x"].as_i64()?).ok()?,
            i32::try_from(e["y"].as_i64()?).ok()?,
        ))
    };
    let origin = point(down)?;
    for event in moves.iter().chain([up]) {
        if reached_drag_threshold(origin, point(event)?) {
            return None;
        }
    }
    Some(json!({"button":"left","x":origin.0,"y":origin.1,"hold_ms":up["at_ms"]}))
}

pub(super) fn track(
    tools: &[Entry],
    name: &str,
    mut args: Value,
    binding: Option<(&str, &Value)>,
    control: Option<Value>,
) -> Value {
    let event = captured(name, &args, binding);
    let Some(tool) = find(tools, "input", name) else {
        return json!({"event":event,"variants":[],"selected":false,"note":"轨迹工具不可用。"});
    };
    let screen = name == "screen_track";
    if !screen {
        args["mode"] = json!("foreground");
        args["backend"] = json!("sendinput");
        if let Some((_, selector)) = binding {
            args["window_id"] = json!({"$window":selector})
        }
    }
    let mut choices = vec![];
    let mut note = Value::Null;
    let mut selected = true;
    if let Some(alt) = control {
        if alt["variants"][0]["source"] == "control" {
            choices.push(alt["variants"][0].clone());
        } else if !screen {
            selected = false;
            note = alt["note"].clone();
        }
    }
    choices.push(variant(
        &tool.spec,
        args,
        if screen { "screen" } else { "input" },
        if screen {
            "屏幕轨迹"
        } else {
            "键鼠轨迹"
        },
    ));
    json!({"event":event,"variants":choices,"selected":selected,"note":note})
}

pub(super) fn desktop(
    tools: &[Entry],
    name: &str,
    mut args: Value,
    point: Option<((&str, &Value), i32, i32)>,
    snapshot: &Snapshot,
) -> Value {
    let event = captured(name, &args, None);
    let mut choices = vec![];
    if let Some((binding, x, y)) = point {
        let mut client = args.clone();
        client["x"] = json!(x);
        client["y"] = json!(y);
        let alternative = input(tools, Some(binding), true, name, client, snapshot);
        if alternative["variants"][0]["source"] == "control" {
            choices.push(alternative["variants"][0].clone());
        }
    }
    let (action, label) = match name {
        "click_window" => ("click", "屏幕点击"),
        "drag_mouse" => ("drag", "屏幕拖动"),
        "scroll_mouse" => ("scroll", "屏幕滚轮"),
        _ => ("move", "屏幕移动"),
    };
    args["action"] = json!(action);
    let fields = args.as_object_mut().unwrap();
    for (from, to) in [("from_x", "x"), ("from_y", "y"), ("hold_ms", "duration_ms")] {
        if let Some(value) = fields.remove(from) {
            fields.insert(to.to_owned(), value);
        }
    }
    if let Some(tool) = find(tools, "input", "screen_mouse") {
        choices.push(variant(&tool.spec, args, "screen", label));
    }
    json!({"event":event,"variants":choices,"selected":!choices.is_empty(),"note":""})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn external(name: &str) -> Entry {
        Entry {
            spec: json!({"group":"external","plugin":"test","server":"test/demo","rawName":name,"title":name,
            "definition":"a","macro":{"macro":true},"parameters":{"type":"object","required":["id"],"properties":{"id":{"type":"string"}},"additionalProperties":false}}),
            invoke: Arc::new(|_, _| panic!("draft must be inert")),
            remember: None,
        }
    }

    #[test]
    fn unconverted_events_keep_authorized_arguments_without_an_executable_binding() {
        let selector = json!({"titleContains":"示例"});
        let binding = Some(("示例", &selector));
        let key = json!({"key":"F15","hold_ms":90});
        let trail = json!({"events":[{"action":"key_down","key":"F15","at_ms":0}]});
        let point = json!({"x":4,"y":9,"button":"left"});
        for (row, name, original, space) in [
            (
                input(
                    &[],
                    binding,
                    false,
                    "press_key",
                    key.clone(),
                    &Snapshot::default(),
                ),
                "press_key",
                key,
                "window",
            ),
            (
                track(&[], "input_track", trail.clone(), binding, None),
                "input_track",
                trail,
                "window",
            ),
            (
                desktop(
                    &[],
                    "click_window",
                    point.clone(),
                    None,
                    &Snapshot::default(),
                ),
                "click_window",
                point,
                "desktop",
            ),
        ] {
            assert_eq!(row["selected"], false);
            assert_eq!(row["variants"], json!([]));
            assert_eq!(row["event"]["name"], name);
            assert_eq!(row["event"]["args"], original);
            assert_eq!(row["event"]["space"], space);
            assert!(row["event"].get("plugin").is_none());
            if space == "window" {
                assert_eq!(row["event"]["window"], selector);
            }
        }
    }

    #[test]
    fn track_drafts_preserve_the_window_without_changing_the_event_stream() {
        let mut tool = external("input_track");
        tool.spec["group"] = json!("input");
        let events = json!([{"at_ms":0,"action":"button_down","button":"left","x":3,"y":8},
            {"at_ms":40,"action":"button_up","button":"left","x":3,"y":8}]);
        let args = json!({"events":events});
        assert!(simple_click(&args).is_some());
        let binding = json!({"process":"edit.exe","titleContains":"标题"});
        let event = track(
            &[tool],
            "input_track",
            args.clone(),
            Some(("标题", &binding)),
            None,
        );
        assert_eq!(event["event"]["args"], args);
        assert_eq!(event["event"]["window"], binding);
        assert_eq!(
            event["variants"][0]["step"]["args"],
            json!({"events":events,
            "window_id":{"$window":binding},"mode":"foreground","backend":"sendinput"})
        );
        let mut long = json!({"events":events});
        long["events"][1]["at_ms"] = json!(520);
        assert!(simple_click(&long).is_none());
        assert_eq!(
            track(&[], "input_track", long, None, None)["selected"],
            false
        );
    }

    #[test]
    fn jitter_uses_the_same_click_threshold_and_keeps_the_original_track() {
        use super::super::{Content, track::Track};
        let mut tool = external("input_track");
        tool.spec["group"] = json!("input");
        let mut coordinate = external("click_window");
        coordinate.spec["group"] = json!("input");
        let tools = [tool, coordinate];
        let content = Content {
            click: true,
            drag: true,
            ..Content::default()
        };
        let binding = Some(("文档", &json!("文档")));
        for raw in [false, true] {
            for delta in 1..=4 {
                let mut gesture = Track::default();
                gesture.pointer(0, (20, 10), "left", true, content);
                gesture.movement(20, (20 - delta, 10), raw);
                let args = gesture
                    .pointer(45, (20, 10 + delta), "left", false, content)
                    .unwrap();
                let click = simple_click(&args);
                if delta == 4 {
                    assert!(click.is_none());
                    continue;
                }
                let click = click.unwrap();
                assert_eq!(click, json!({"button":"left","x":20,"y":10,"hold_ms":45}));
                let unresolved = input(
                    &tools,
                    binding,
                    true,
                    "click_window",
                    click,
                    &Snapshot::default(),
                );
                let event = track(
                    &tools,
                    "input_track",
                    args.clone(),
                    binding,
                    Some(unresolved),
                );
                assert_eq!(event["selected"], false);
                assert!(event["note"].as_str().unwrap().contains("核对"));
                assert_eq!(
                    event["variants"][0]["step"]["args"]["events"],
                    args["events"]
                );
            }
        }
    }

    #[test]
    fn smart_clicks_preserve_long_holds_even_on_an_invokable_control() {
        let tools = [
            ("input", "click_window"),
            ("input", "screen_mouse"),
            ("uia", "invoke_control"),
        ]
        .map(|(group, name)| {
            let mut tool = external(name);
            tool.spec["group"] = json!(group);
            tool
        });
        let snapshot = Snapshot {
            tree: Some(Arc::new(json!({"truncated":false,"controls":[{
                "name":"保存","control_type":"Button","depth":1,"enabled":true,
                "offscreen":false,"can_invoke":true,
                "bounds":{"left":0,"top":0,"right":20,"bottom":20}
            }]}))),
            ..Default::default()
        };
        let binding = ("文档", &json!("文档"));
        for hold in [500, 501] {
            let args = json!({"button":"left","x":3,"y":8,"hold_ms":hold});
            let window = input(
                &tools,
                Some(binding),
                true,
                "click_window",
                args.clone(),
                &snapshot,
            );
            let screen = desktop(
                &tools,
                "click_window",
                args,
                Some((binding, 3, 8)),
                &snapshot,
            );
            for (row, name, field) in [
                (window, "click_window", "hold_ms"),
                (screen, "screen_mouse", "duration_ms"),
            ] {
                assert_eq!(row["selected"], true);
                if hold == 500 {
                    assert_eq!(row["variants"][0]["step"]["rawName"], "invoke_control");
                } else {
                    assert_eq!(row["variants"].as_array().unwrap().len(), 1);
                    assert_eq!(row["variants"][0]["step"]["rawName"], name);
                    assert_eq!(row["variants"][0]["step"]["args"][field], hold);
                }
            }
        }
    }

    #[test]
    fn desktop_actions_have_no_implicit_window_or_coordinate_conversion() {
        let mut tool = external("screen_mouse");
        tool.spec["group"] = json!("input");
        let event = desktop(
            &[tool],
            "drag_mouse",
            json!({"from_x":-410,"from_y":-16,"to_x":250,"to_y":435,"button":"left","duration_ms":821}),
            None,
            &Snapshot::default(),
        );
        assert_eq!(event["event"]["args"]["from_x"], -410);
        assert_eq!(event["event"]["space"], "desktop");
        assert!(event["event"].get("window").is_none());
        assert_eq!(
            event["variants"][0]["step"]["args"],
            json!({"action":"drag","x":-410,"y":-16,"to_x":250,"to_y":435,"button":"left","duration_ms":821})
        );
    }

    #[test]
    fn plugin_drafts_are_local_unchecked_and_cannot_inject_bindings() {
        let tools = [external("apply")];
        let source = external("sample");
        let event = json!({"action":"apply","args":{"id":"A"}});
        let item = plugin_event(&tools, &source, &event).unwrap();
        assert_eq!(item["selected"], false);
        assert_eq!(item["variants"][0]["step"]["args"]["id"], "A");
        assert_eq!(item["event"]["args"], json!({"id":"A"}));
        assert_eq!(item["event"]["action"], "apply");
        assert_eq!(item["event"]["source"], "sample");
        for args in [
            json!({}),
            json!({"id":2}),
            json!({"id":{"$var":"共享.私密"}}),
        ] {
            assert!(
                plugin_event(&tools, &source, &json!({"action":"apply","args":args})).is_none()
            );
        }
        let mut foreign = external("apply");
        foreign.spec["plugin"] = json!("other");
        assert!(plugin_event(&[foreign], &source, &event).is_none());
    }

    #[test]
    fn precise_binding_survives_recording_without_temporary_ids() {
        let mut tool = external("press_key");
        tool.spec["group"] = json!("input");
        let selector = json!({"process":"note.exe","class":"Edit","titleContains":"文档"});
        let row = input(
            &[tool],
            Some(("文档 1", &selector)),
            false,
            "press_key",
            json!({"key":"F3"}),
            &Snapshot::default(),
        );
        assert_eq!(
            row["variants"][0]["step"]["args"]["window_id"],
            json!({"$window":selector})
        );
    }

    #[test]
    fn uncertain_left_click_requires_explicit_coordinate_confirmation() {
        let mut tool = external("click_window");
        tool.spec["group"] = json!("input");
        let tools = [tool];
        for controls in [false, true] {
            let row = input(
                &tools,
                Some(("fixture", &json!("fixture"))),
                controls,
                "click_window",
                json!({"button":"left","x":10,"y":16}),
                &Snapshot::default(),
            );
            assert_eq!(row["selected"], !controls);
            assert_eq!(row["variants"][0]["source"], "input");
        }
    }

    #[test]
    fn independent_mapping_survives_without_native_input_and_never_selects_itself() {
        let mut tool = external("apply");
        tool.spec["macro"]["recording"] = json!({"mode":"map","from":"press_key","window":"订单","match":{"key":"F15"},"args":{"id":"A"}});
        let row = input(
            &[tool],
            Some(("订单", &json!({"title":"订单"}))),
            false,
            "press_key",
            json!({"key":"F15"}),
            &Snapshot::default(),
        );
        assert_eq!(row["event"]["args"], json!({"key":"F15"}));
        assert_eq!(row["variants"][0]["step"]["rawName"], "apply");
        assert_eq!(row["selected"], false);
    }

    #[test]
    fn mappings_are_scoped_to_an_exact_window_and_matching_action() {
        let mut tool = external("apply");
        tool.spec["macro"]["recording"] = json!({"mode":"map","from":"invoke_control","window":"订单","match":{"automation_id":"save"},"args":{"id":"A"}});
        let mut out = vec![];
        let tools = [tool];
        for title in ["设置", "订单"] {
            mappings(
                &tools,
                "invoke_control",
                &json!({"automation_id":"save"}),
                title,
                &mut out,
            );
        }
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["step"]["rawName"], "apply");
    }
}
