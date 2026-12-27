//! Remove editor metadata and lower expanded calls in the validated run snapshot.
//! Synchronous calls and independently spawned tasks share the same snapshot.
use super::{DAMAGED, key};
use serde_json::{Value, json};

pub(super) fn snapshot(mut library: Value) -> Result<Value, String> {
    let items = library["items"].as_array_mut().ok_or(DAMAGED)?;
    let mut children = Vec::new();
    for item in items.iter_mut().filter(|item| item["kind"] == "macro") {
        let owner = key(&item["id"])?.to_owned();
        lower(&mut item["steps"], &owner, &mut children)?;
    }
    items.extend(children);
    Ok(library)
}

fn lower(steps: &mut Value, owner: &str, children: &mut Vec<Value>) -> Result<(), String> {
    let steps = steps.as_array_mut().ok_or(DAMAGED)?;
    let mut output = Vec::with_capacity(steps.len());
    append(steps, owner, children, &mut output)?;
    *steps = output;
    Ok(())
}

fn append(
    steps: &mut Vec<Value>,
    owner: &str,
    children: &mut Vec<Value>,
    output: &mut Vec<Value>,
) -> Result<(), String> {
    for mut node in steps.drain(..) {
        node.as_object_mut().ok_or(DAMAGED)?.remove("note");
        match node["kind"].as_str() {
            Some("comment") => continue,
            Some("group") => {
                // Keep the enclosing block's scope, jumps and exception handling.
                if node["disabled"] != true {
                    let body = node["body"].as_array_mut().ok_or(DAMAGED)?;
                    append(body, owner, children, output)?;
                }
                continue;
            }
            Some("inline") => {
                // IDs are unique across the whole persisted macro, including
                // all nested bodies. A colon cannot occur in a saved ID.
                let id = format!("{owner}:{}", key(&node["id"])?);
                let mut child = json!({"kind":"macro","id":id});
                let fields = node.as_object_mut().ok_or(DAMAGED)?;
                child["name"] = fields.remove("title").ok_or(DAMAGED)?;
                child["steps"] = fields.remove("body").ok_or(DAMAGED)?;
                for key in ["action", "maxRunSeconds"] {
                    if let Some(value) = fields.remove(key) {
                        child[key] = value;
                    }
                }
                lower(&mut child["steps"], owner, children)?;
                children.push(child);
                node["kind"] = json!("call");
                node["macroId"] = Value::String(id);
            }
            Some("while") => lower(&mut node["body"], owner, children)?,
            Some("if") => {
                lower(&mut node["then"], owner, children)?;
                lower(&mut node["else"], owner, children)?;
            }
            Some("try") => {
                for branch in ["body", "catch", "finally"] {
                    lower(&mut node[branch], owner, children)?;
                }
            }
            Some("flow") => {
                if let Some(probe) = node.get_mut("probe").and_then(Value::as_object_mut) {
                    probe.remove("note");
                }
                for branch in node["branches"]
                    .as_object_mut()
                    .ok_or(DAMAGED)?
                    .values_mut()
                {
                    lower(branch, owner, children)?;
                }
            }
            _ => {}
        }
        output.push(node);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::{Engine, control, validate};

    fn library(steps: Value) -> Value {
        json!({"version":1,"items":[{"kind":"macro","id":"root","name":"主宏","steps":steps}]})
    }

    #[test]
    fn while_checks_nested_ids_and_executes_expanded_calls() {
        let mut saved = library(json!([{"kind":"while","id":"w","maxIterations":1,
        "left":"共享.skip","op":"exists","right":null,"join":"any",
        "extra":[{"left":"共享.skip","op":"missing","right":null}],"body":[
            {"kind":"comment","id":"note","note":"备注"},
            {"kind":"inline","id":"child","title":"副本","args":{},"saveAs":"result",
             "body":[{"kind":"return","id":"end","value":"ok"}]},
            {"kind":"return","id":"w","value":{"$var":"result"}}
        ]}]));
        assert!(validate(&saved).is_err());
        saved["items"][0]["steps"][0]["body"][2]["id"] = json!("done");
        validate(&saved).unwrap();
        let engine = Engine::from_library(&snapshot(saved).unwrap(), "root", vec![]).unwrap();
        assert_eq!(engine.run(|_| true).unwrap(), Some(json!("ok")));
    }

    #[test]
    fn group_bodies_share_ids_and_validate_even_when_disabled() {
        let saved = library(json!([
            {"kind":"group","id":"g","title":"分组","disabled":true,"collapsed":false,
             "body":[{"kind":"comment","id":"c","note":""}]},
            {"kind":"return","id":"end","note":"说明"}
        ]));
        validate(&saved).unwrap();
        for (path, bad) in [
            ("/0/title", json!("  ")),
            ("/0/body", json!({})),
            ("/0/collapsed", json!(1)),
            ("/0/body/0/id", json!("end")),
            ("/0/body/0/id", json!("g")),
            ("/0/body/0/note", json!(null)),
            ("/1/note", json!({})),
        ] {
            let mut changed = saved.clone();
            *changed["items"][0]["steps"].pointer_mut(path).unwrap() = bad;
            assert!(validate(&changed).is_err(), "{path}");
        }
        for path in ["/0", "/0/body/0"] {
            let mut changed = saved.clone();
            changed["items"][0]["steps"].pointer_mut(path).unwrap()["breakpoint"] = json!(true);
            assert!(validate(&changed).is_err(), "{path}");
        }
        assert!(validate(&library(json!([{"kind":"comment","id":"c"}]))).is_err());
    }

    #[test]
    fn groups_preserve_scope_order_breakpoints_and_return_without_extra_events() {
        let saved = library(json!([
            {"kind":"variable","id":"start","name":"x","scope":"local","op":"set","value":1},
            {"kind":"group","id":"off","title":"停用","disabled":true,"body":[
                {"kind":"inline","id":"a","title":"副本","args":{},"body":[
                    {"kind":"tool","id":"t","plugin":"p","server":"s","rawName":"missing","args":{}}
                ]}
            ]},
            {"kind":"group","id":"g","title":"折叠","collapsed":true,"note":"说明","body":[
                {"kind":"comment","id":"c","note":"说明"},
                {"kind":"group","id":"inner","title":"内层","body":[
                    {"kind":"variable","id":"add","name":"x","scope":"local","op":"add","value":2,
                     "breakpoint":true,"note":"说明"}
                ]}
            ]},
            {"kind":"group","id":"last","title":"结束","body":[
                {"kind":"return","id":"end","value":{"$var":"局部.x"},"note":"说明"}
            ]}
        ]));
        validate(&saved).unwrap();
        let runtime = snapshot(saved).unwrap();
        assert_eq!(runtime["items"].as_array().unwrap().len(), 1);
        let steps = runtime["items"][0]["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[1]["breakpoint"], true);
        assert!(steps.iter().all(|s| s.get("note").is_none()));
        let engine = Engine::from_library(&runtime, "root", vec![]).unwrap();
        let result = engine.run(|event| {
            if let Some(id) = event["nodeId"].as_str() {
                assert!(matches!(id, "start" | "add" | "end"));
            }
            true
        });
        assert_eq!(result.unwrap(), Some(json!(3)));
    }

    #[test]
    fn comment_only_catch_does_not_swallow_errors() {
        let saved = library(json!([{"kind":"try","id":"try","body":[
            {"kind":"variable","id":"bad","name":"x","scope":"local","op":"add","value":"text"}
        ],"catch":[
            {"kind":"group","id":"g","title":"分组","body":[{"kind":"comment","id":"c","note":"说明"}]}
        ],"finally":[]}]));
        validate(&saved).unwrap();
        let runtime = snapshot(saved).unwrap();
        let engine = Engine::from_library(&runtime, "root", vec![]).unwrap();
        assert_eq!(engine.run(|_| true).unwrap_err(), "加减操作需要数字。");
    }

    #[test]
    fn expanded_steps_share_the_owners_id_namespace_and_cannot_be_called_from_disk() {
        let saved = library(json!([
            {"kind":"inline","id":"a","title":"副本","args":{},"body":[
                {"kind":"inline","id":"b","title":"内层","args":{},"body":[
                    {"kind":"return","id":"leaf"}
                ]}
            ]},
            {"kind":"return","id":"end"}
        ]));
        validate(&saved).unwrap();
        for (field, bad) in [
            ("title", json!("  ")),
            ("args", json!([])),
            ("maxRunSeconds", json!(-1)),
            ("maxRunSeconds", json!(604801)),
            ("maxRunSeconds", json!(1.5)),
            ("maxRunSeconds", json!(null)),
            ("body", json!({})),
            ("body", json!([{"kind":"return","id":"end"}])),
            (
                "body",
                json!([{"kind":"call","id":"c","args":{},"macroId":"root:a"}]),
            ),
        ] {
            let mut changed = saved.clone();
            changed["items"][0]["steps"][0]["body"][0][field] = bad;
            assert!(validate(&changed).is_err());
        }
        assert!(validate(&snapshot(saved).unwrap()).is_err());
    }

    #[test]
    fn branches_lower_steps_but_leave_json_arguments_untouched() {
        let literal =
            json!({"id":"literal","kind":"inline","title":"值","note":"保留","body":[],"args":{}});
        let group = json!({"kind":"group","id":"g","title":"分组","body":[
            {"kind":"inline","id":"a","title":"展开","args":{},"note":"说明","body":[
                {"kind":"group","id":"inner","title":"内层","body":[{"kind":"return","id":"end"}]}
            ]},
            {"kind":"continue","id":"next"}
        ]});
        let saved = library(json!([{"kind":"if","id":"if","then":[],"else":[
            {"kind":"try","id":"try","body":[],"catch":[],"finally":[
                {"kind":"flow","id":"loop","plugin":"p","server":"s","rawName":"flow",
                 "args":{"literal":literal},"probe":{"kind":"tool","id":"probe","plugin":"p","server":"s",
                     "rawName":"detect","note":"说明","args":{"note":"保留"}},"branches":{"body":[group]}}
            ]}
        ]}]));
        validate(&saved).unwrap();
        let runtime = snapshot(saved).unwrap();
        let flow = &runtime["items"][0]["steps"][0]["else"][0]["finally"][0];
        assert_eq!(flow["args"]["literal"], literal);
        assert_eq!(flow["probe"]["args"]["note"], "保留");
        assert!(flow["probe"].get("note").is_none());
        assert_eq!(flow["branches"]["body"][0]["macroId"], "root:a");
        assert!(flow["branches"]["body"][0].get("note").is_none());
        assert_eq!(flow["branches"]["body"][1]["kind"], "continue");
        assert_eq!(runtime["items"].as_array().unwrap().len(), 2);
        assert_eq!(runtime["items"][1]["steps"][0]["id"], "end");
    }

    #[test]
    fn nested_copies_bind_defaults_return_locally_and_report_the_full_stack() {
        let saved = library(json!([
            {"kind":"inline","id":"a","title":"外层","args":{},"saveAs":"value","mode":"sync",
             "action":{"enabled":true,"inputs":[{"type":"number","name":"n","default":7}],"output":"out"},
             "body":[
                {"kind":"inline","id":"b","title":"内层","args":{"x":{"$var":"参数.n"}},"saveAs":"out",
                 "action":{"enabled":false,"inputs":[],"output":"参数.x"},
                 "body":[{"kind":"return","id":"leaf","value":[{"$var":"参数.x"}],"breakpoint":true}]}
             ]},
            {"kind":"return","id":"end","value":{"$var":"value"}}
        ]));
        validate(&saved).unwrap();
        let runtime = snapshot(saved).unwrap();
        let engine = Engine::from_library(&runtime, "root", vec![]).unwrap();
        let seen = std::cell::Cell::new(false);
        let result = engine
            .run(|event| {
                if event["nodeId"] == "leaf" {
                    seen.set(true);
                    assert_eq!(
                        event["stack"],
                        json!([
                            {"macroId":"root:a","name":"外层","callId":"a"},
                            {"macroId":"root:b","name":"内层","callId":"b"}
                        ])
                    );
                }
                true
            })
            .unwrap();
        assert!(seen.get());
        assert_eq!(result, Some(json!([7])));
    }

    #[test]
    fn async_target_uses_the_same_snapshot_including_ordinary_calls() {
        let mut saved = library(json!([
            {"kind":"inline","id":"task","title":"任务","args":{},"mode":"async",
             "saveAs":"job","detached":true,"maxRunSeconds":17,"breakpoint":true,"body":[
                {"kind":"call","id":"invoke","macroId":"other","args":{},"saveAs":"result"},
                {"kind":"return","id":"end","value":{"$var":"result"}}
             ]}
        ]));
        saved["items"].as_array_mut().unwrap().push(json!({
            "kind":"macro","id":"other","name":"普通宏","steps":[
                {"kind":"inline","id":"task","title":"另一个副本","args":{},"saveAs":"result",
                 "body":[{"kind":"return","id":"leaf","value":42}]},
                {"kind":"return","id":"end","value":{"$var":"result"}}
            ]
        }));
        validate(&saved).unwrap();
        let runtime = snapshot(saved).unwrap();
        let call = &runtime["items"][0]["steps"][0];
        assert_eq!(control::limit(&runtime, "root:task", None), 17);
        assert_eq!(
            *call,
            json!({"kind":"call","id":"task","macroId":"root:task","args":{},
            "mode":"async","saveAs":"job","detached":true,"breakpoint":true})
        );
        Engine::from_library(&runtime, "root", vec![]).unwrap();
        let task = Engine::from_target(&runtime, "root:task", vec![], Some(json!({}))).unwrap();
        assert_eq!(task.run(|_| true).unwrap(), Some(json!(42)));
    }

    #[test]
    fn enabled_copies_require_runnable_bodies_and_available_tools() {
        for body in [
            json!([]),
            json!([{"kind":"return","id":"off","disabled":true}]),
            json!([{"kind":"tool","id":"tool","plugin":"p","server":"s","rawName":"missing","args":{}}]),
        ] {
            let mut saved = library(json!([
                {"kind":"inline","id":"a","title":"副本","args":{},"body":body},
                {"kind":"return","id":"end"}
            ]));
            validate(&saved).unwrap();
            let runtime = snapshot(saved.clone()).unwrap();
            assert!(Engine::from_library(&runtime, "root", vec![]).is_err());
            saved["items"][0]["steps"][0]["disabled"] = json!(true);
            let runtime = snapshot(saved).unwrap();
            Engine::from_library(&runtime, "root", vec![]).unwrap();
        }
    }
}
