//! Recording produces inert proposals. The editor must explicitly insert them;
//! the normal macro preflight and permissions still apply at playback.
use super::{Snapshot, hit};
use crate::{macro_engine::Engine, mcp::Entry};
use serde_json::{Value, json};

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
    Some(json!({"variants":[choice],"selected":false,"note":"插件事件，确认参数后再勾选。"}))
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
    let (title, selector) = binding.unwrap_or(("", &Value::Null));
    let window = json!({"$window":selector});
    if controls && name == "click_window" && args["button"] == "left" {
        let result = match (&snapshot.tree, args["x"].as_i64(), args["y"].as_i64()) {
            (Some(tree), Some(x), Some(y)) => hit::locate(tree, x, y),
            _ => Err("没有近期控件快照。".into()),
        };
        match result {
            Ok(Some(mut selector)) => {
                if let Some(tool) = find(tools, "uia", "invoke_control") {
                    selector["window_id"] = window.clone();
                    choices.push(variant(&tool.spec, selector.clone(), "control", "调用控件"));
                    mappings(tools, "invoke_control", &selector, title, &mut choices);
                } else {
                    note = "调用控件工具不可用。".into();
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
    if let Some(tool) = find(tools, "input", name) {
        if !title.is_empty() {
            args["window_id"] = window;
        }
        args["mode"] = json!("foreground");
        let label = if name == "click_window" {
            "按坐标点击"
        } else {
            tool.spec["title"].as_str().unwrap_or(name)
        };
        choices.push(variant(&tool.spec, args.clone(), "input", label));
        if !title.is_empty() {
            mappings(tools, name, &args, title, &mut choices);
        }
    } else if choices.is_empty() {
        note = "对应的键鼠工具不可用或已禁止。".into();
        selected = false;
    }
    json!({"variants":choices,"selected":selected,"note":note})
}

// Only an isolated click may also be offered as a UIA action. Never
// substitute a click for a chord, a curved drag or a long hold.
pub(super) fn simple_click(args: &Value) -> Option<Value> {
    let [a, b] = args["events"].as_array()?.as_slice() else {
        return None;
    };
    (a["action"] == "button_down"
        && a["button"] == "left"
        && b["action"] == "button_up"
        && a["x"] == b["x"]
        && a["y"] == b["y"]
        && b["at_ms"].as_u64()? <= 500)
        .then(|| json!({"button":"left","x":a["x"],"y":a["y"],"hold_ms":b["at_ms"]}))
}

pub(super) fn track(
    tools: &[Entry],
    name: &str,
    mut args: Value,
    binding: Option<(&str, &Value)>,
    control: Option<Value>,
) -> Value {
    let Some(tool) = find(tools, "input", name) else {
        return json!({"variants":[],"selected":false,"note":"轨迹工具不可用。"});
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
    json!({"variants":choices,"selected":selected,"note":note})
}

pub(super) fn desktop(
    tools: &[Entry],
    name: &str,
    mut args: Value,
    point: Option<((&str, &Value), i32, i32)>,
    snapshot: &Snapshot,
) -> Value {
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
    json!({"variants":choices,"selected":!choices.is_empty(),"note":""})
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
    fn track_drafts_preserve_the_window_without_changing_the_event_stream() {
        let mut tool = external("input_track");
        tool.spec["group"] = json!("input");
        let events = json!([{"at_ms":0,"action":"button_down","button":"left","x":3,"y":8},
            {"at_ms":40,"action":"button_up","button":"left","x":3,"y":8}]);
        let args = json!({"events":events});
        assert!(simple_click(&args).is_some());
        let binding = json!({"process":"edit.exe","titleContains":"标题"});
        let event = track(&[tool], "input_track", args, Some(("标题", &binding)), None);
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
