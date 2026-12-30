//! Exercise the same Engine/Entry boundary as a separate tool provider.
//! Count the observable side effect independently of its error report.
use rmt_macro_service::Engine;
use rmt_protocol::domain::{CallError, Effect, Entry};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn append_tool(invoke: impl Fn() -> Result<Value, CallError> + Send + Sync + 'static) -> Entry {
    Entry {
        spec: json!({"name":"append","plugin":"demo","server":"demo","rawName":"append",
            "definition":"version1","macroDefinition":"v2:action","group":"external",
            "approval":false,"readOnly":false,"parameters":{"type":"object"}}),
        invoke: Arc::new(move |_, _| invoke()),
        remember: None,
    }
}

fn guarded_append() -> Value {
    json!([{"kind":"try","id":"guard","finally":[],"body":[
        {"kind":"tool","id":"write","plugin":"demo","server":"demo","rawName":"append",
            "definition":"v2:action","args":{},"failure":{"retries":2,"delayMs":0}}
    ],"catch":[{"kind":"return","id":"out","value":{"$var":"错误"}}]}])
}

fn unconfirmed_append() -> Entry {
    append_tool(|| Err(CallError::Execution("connection lost".into())))
}

#[test]
fn legacy_ignore_does_not_continue_after_an_unconfirmed_write() {
    let mut write = guarded_append()[0]["body"][0].take();
    write["failure"]["ignore"] = json!(true);
    let steps = json!([write,{"kind":"return","id":"after","value":42}]);
    let result = Engine::new(&steps, vec![unconfirmed_append()])
        .unwrap()
        .run(|_| true);
    assert_eq!(result.unwrap_err(), "connection lost");
}

#[test]
fn explicitly_continuing_with_an_unconfirmed_effect_produces_no_output() {
    let mut write = guarded_append()[0]["body"][0].take();
    write["failure"]["continueOnUnknown"] = json!(true);
    write["saveAs"] = json!("output");
    for dependent in [false, true] {
        let value = if dependent {
            json!({"$var":"output"})
        } else {
            json!(42)
        };
        let steps = json!([write,{"kind":"return","id":"after","value":value}]);
        let states = RefCell::new(vec![]);
        let result = Engine::new(&steps, vec![unconfirmed_append()])
            .unwrap()
            .run(|event| {
                if event["nodeId"] == "write" {
                    states.borrow_mut().push(event["step"]["state"].clone());
                }
                true
            });
        if dependent {
            assert!(result.unwrap_err().contains("output"));
        } else {
            assert_eq!(result.unwrap(), Some(json!(42)));
        }
        assert_eq!(states.into_inner(), ["running", "error", "unresolved"]);
    }
}

#[test]
fn unresolved_effect_opt_in_cannot_swallow_a_revocation_or_an_ordinary_failure() {
    let mut write = guarded_append()[0]["body"][0].take();
    write["failure"] = json!({"continueOnUnknown":true});
    let steps = json!([write,{"kind":"return","id":"after","value":42}]);
    for tool in [
        append_tool(|| Err(CallError::Changed)),
        append_tool(|| Err(CallError::Execution("guard rejected".into()).before_dispatch())),
    ] {
        assert!(
            Engine::new(&steps, vec![tool])
                .unwrap()
                .run(|_| true)
                .is_err()
        );
    }
}

#[test]
fn a_provider_report_is_not_proof_that_the_write_was_never_sent() {
    for (reported, projected) in [
        (Some(Effect::None), "unknown"),
        (Some(Effect::Unknown), "unknown"),
        (Some(Effect::Applied), "applied"),
        (None, "unknown"),
    ] {
        let rows = Arc::new(Mutex::new(Vec::new()));
        let output = rows.clone();
        let tool = append_tool(move || {
            output.lock().unwrap().push("new row");
            Err(CallError::Reported {
                message: "reported after append".into(),
                hint: None,
                timeout: false,
                effect: reported,
            })
        });
        let evidence = RefCell::new(vec![]);
        let failure = Engine::new(&guarded_append(), vec![tool])
            .unwrap()
            .run(|event| {
                if event["step"]["state"] == "error" {
                    evidence.borrow_mut().push(event["evidence"].clone());
                }
                true
            })
            .unwrap()
            .unwrap();
        assert_eq!(*rows.lock().unwrap(), ["new row"]);
        assert_eq!(failure["attempts"], 1);
        assert_eq!(failure["effect"], projected);
        let evidence = evidence.into_inner();
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0]["delivery"], "responded");
        assert_eq!(evidence[0]["reported"], json!(reported));
    }
}

#[test]
fn a_failed_precondition_can_retry_the_original_write_even_if_the_check_timed_out() {
    for delayed in [false, true] {
        let rows = Arc::new(Mutex::new(Vec::new()));
        let output = rows.clone();
        let first = AtomicBool::new(true);
        let mut tool = append_tool(|| unreachable!());
        tool.invoke = Arc::new(move |_, dispatch| {
            if first.swap(false, Ordering::SeqCst) {
                if delayed {
                    while !dispatch.cancelled.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
                return Err(CallError::Reported {
                    message: "precondition failed".into(),
                    hint: None,
                    timeout: false,
                    effect: Some(Effect::Unknown),
                }
                .before_dispatch());
            }
            output.lock().unwrap().push("one");
            Ok(json!({"saved":true}))
        });
        let mut steps = guarded_append();
        steps[0]["body"][0]["failure"]["timeoutMs"] = json!(100);
        let failures = RefCell::new(vec![]);
        let attempts = RefCell::new(vec![]);
        let result = Engine::new(&steps, vec![tool])
            .unwrap()
            .run(|event| {
                if event["step"]["name"] == "append" && event["step"]["state"] == "running" {
                    attempts.borrow_mut().push(event["operation"].clone());
                }
                if event["step"]["state"] == "error" {
                    failures.borrow_mut().push(event["evidence"].clone());
                }
                true
            })
            .unwrap();
        assert_eq!(result, None);
        assert_eq!(*rows.lock().unwrap(), ["one"]);
        assert_eq!(failures.into_inner(), [json!({"delivery":"notSent"})]);
        let attempts = attempts.into_inner();
        assert_eq!(attempts.len(), 2);
        assert!(attempts[0]["id"].is_string());
        assert_eq!(attempts[0]["id"], attempts[1]["id"]);
        assert_eq!(attempts[0]["number"], 1);
        assert_eq!(attempts[1]["number"], 2);
    }
}

#[test]
fn identical_independent_actions_receive_different_operation_ids() {
    let first = guarded_append()[0]["body"][0].take();
    let mut second = first.clone();
    second["id"] = json!("second");
    let ids = RefCell::new(vec![]);
    Engine::new(
        &json!([first, second]),
        vec![append_tool(|| Ok(json!(true)))],
    )
    .unwrap()
    .run(|event| {
        if event["step"]["state"] == "success" {
            ids.borrow_mut().push(event["operation"]["id"].clone());
        }
        true
    })
    .unwrap();
    let ids = ids.into_inner();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}
