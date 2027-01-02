use super::*;

mod desktop_probe;

fn valid(name: &str, mut args: Value) -> bool {
    args["window_id"] = json!("placeholder");
    parse(name, &args.to_string()).is_ok()
}

#[test]
fn single_actions_and_batched_forms_agree() {
    let examples = [
        ("click_window", json!({"x":10,"y":20})),
        ("press_key", json!({"key":"A"})),
        (
            "key_chord",
            json!({"modifiers":["Ctrl","Shift"],"key":"F12","hold_ms":40}),
        ),
        ("type_text", json!({"text":"若梦兔 🐇", "interval_ms":2})),
        (
            "move_mouse",
            json!({"x":-10,"y":0,"relative":true,"duration_ms":50}),
        ),
        (
            "scroll_mouse",
            json!({"x":10,"y":20,"steps":-3,"axis":"horizontal"}),
        ),
        (
            "drag_mouse",
            json!({"from_x":1,"from_y":2,"to_x":3,"to_y":4,"button":"middle"}),
        ),
    ];
    let tools = catalog();
    assert_eq!(tools.len(), examples.len() + 6);
    let mut steps = vec![json!({"action":"wait","milliseconds":200})];
    for (name, mut args) in examples {
        assert!(valid(name, args.clone()), "{name}");
        let spec = tools.iter().find(|s| s["name"] == name).unwrap();
        assert_eq!(spec["parameters"]["additionalProperties"], false);
        args["action"] = json!(name);
        steps.push(args);
    }
    assert!(valid("input_sequence", json!({"steps":steps})));
}

#[test]
fn state_reads_one_key_and_ignores_previous_press_bit() {
    let spec = catalog()
        .into_iter()
        .find(|s| s["name"] == "key_state")
        .unwrap();
    let choices = spec["parameters"]["properties"]["key"]["enum"]
        .as_array()
        .unwrap();
    for key in choices {
        let raw = json!({"key":key}).to_string();
        assert_eq!(
            key_state(&raw, |_| 1).unwrap(),
            json!({"key":key,"pressed":false})
        );
    }
    for &(name, code) in STATE_KEYS {
        let raw = json!({"key":name}).to_string();
        assert_eq!(
            key_state(&raw, |vk| {
                assert_eq!(vk, code);
                i16::MIN
            })
            .unwrap()["pressed"],
            true
        );
        assert!(!valid("press_key", json!({"key":name})));
    }
    for raw in [
        r#"{"key":"Ctrl+A"}"#,
        r#"{"key":"A","window_id":"x"}"#,
        r#"["A"]"#,
    ] {
        assert!(key_state(raw, |_| unreachable!()).is_err());
    }
}

#[test]
fn reject_unsafe_or_malformed_requests_before_any_input() {
    for (name, args) in [
        ("key_chord", json!({"modifiers":["Ctrl","Ctrl"],"key":"A"})),
        ("key_chord", json!({"modifiers":["Alt"],"key":"Tab"})),
        ("press_key", json!({"key":"Ctrl+A"})),
        ("press_key", json!({"key":"F25"})),
        ("press_key", json!({"key":"A","action":"press_key"})),
        ("press_key", json!({"key":"A","hold_ms":5001})),
        ("press_key", json!({"key":"A","count":0})),
        ("type_text", json!({"text":"prefix\nsuffix"})),
        ("move_mouse", json!({"x":-1,"y":10})),
        ("click_window", json!({"x":1,"y":2,"unexpected":true})),
        ("scroll_mouse", json!({"x":1,"y":2,"steps":0})),
        (
            "input_sequence",
            json!({"steps":[{"action":"press_key","key":"A"},{"action":"press_key","key":"B","window_id":"other"}]}),
        ),
        (
            "input_sequence",
            json!({"steps":[{"action":"input_sequence","steps":[]}]}),
        ),
        (
            "input_sequence",
            json!({"steps":[{"action":"press_key","key":"A","count":3,"hold_ms":3500}]}),
        ),
        (
            "input_sequence",
            json!({"steps":vec![json!({"action":"press_key","key":"A","count":32});33]}),
        ),
    ] {
        assert!(!valid(name, args), "{name}");
    }
}

#[test]
fn incompatible_routes_fail_before_any_step_runs() {
    let steps = json!([{"action":"press_key","key":"A"},{"action":"type_text","text":"若梦兔"}]);
    assert!(valid(
        "input_sequence",
        json!({"steps":steps,"mode":"background"})
    ));
    assert!(!valid(
        "input_sequence",
        json!({"steps":steps,"backend":"windows_event"})
    ));
    assert!(!valid(
        "input_sequence",
        json!({"mode":"background","steps":[
            {"action":"press_key","key":"A"},{"action":"key_chord","modifiers":["Ctrl"],"key":"B"}
        ]})
    ));
    assert!(!valid(
        "input_sequence",
        json!({"steps":[
            {"action":"press_key","key":"A","mode":"background"}
        ]})
    ));
    assert!(!valid(
        "press_key",
        json!({"key":"A","mode":"background","backend":"sendinput"})
    ));
}

#[test]
fn early_cancellation_requires_no_desktop_access() {
    for tool in catalog() {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(
            execute(name, "{}", &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
    }
}
