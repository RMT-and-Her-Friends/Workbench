//! Lower expanded calls only in the validated run snapshot. Synchronous calls
//! and independently spawned tasks then use the same ordinary call machinery.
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
    for node in steps.as_array_mut().ok_or(DAMAGED)? {
        match node["kind"].as_str() {
            Some("inline") => {
                // IDs are unique across the whole persisted macro, including
                // all nested bodies. A colon cannot occur in a saved ID.
                let id = format!("{owner}:{}", key(&node["id"])?);
                let mut child = json!({"kind":"macro","id":id});
                let fields = node.as_object_mut().ok_or(DAMAGED)?;
                child["name"] = fields.remove("title").ok_or(DAMAGED)?;
                child["steps"] = fields.remove("body").ok_or(DAMAGED)?;
                if let Some(action) = fields.remove("action") {
                    child["action"] = action;
                }
                lower(&mut child["steps"], owner, children)?;
                children.push(child);
                node["kind"] = json!("call");
                node["macroId"] = Value::String(id);
            }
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
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::{Engine, validate};

    fn library(steps: Value) -> Value {
        json!({"version":1,"items":[{"kind":"macro","id":"root","name":"主宏","steps":steps}]})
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
        let literal = json!({"id":"literal","kind":"inline","title":"值","body":[],"args":{}});
        let saved = library(json!([{"kind":"if","id":"if","then":[],"else":[
            {"kind":"try","id":"try","body":[],"catch":[],"finally":[
                {"kind":"flow","id":"loop","plugin":"p","server":"s","rawName":"flow",
                 "args":{"literal":literal},"branches":{"body":[
                    {"kind":"inline","id":"a","title":"展开","args":{},"body":[]}
                 ]}}
            ]}
        ]}]));
        validate(&saved).unwrap();
        let runtime = snapshot(saved).unwrap();
        let flow = &runtime["items"][0]["steps"][0]["else"][0]["finally"][0];
        assert_eq!(flow["args"]["literal"], literal);
        assert_eq!(flow["branches"]["body"][0]["macroId"], "root:a");
        assert_eq!(runtime["items"].as_array().unwrap().len(), 2);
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
             "saveAs":"job","detached":true,"breakpoint":true,"body":[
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
