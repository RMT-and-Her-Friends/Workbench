use super::*;

fn target() -> Value {
    json!({"connection":"first","recipient":"account","revision":"v1","base":"https://example.invalid/v1","model":"small","images":true,"tools":true})
}
fn endpoint() -> rmt_service_sdk::services::Reference {
    serde_json::from_value(json!({"service":"model","version":1,"plugin":"other-model","stamp":"revision","activation":"active","instance":"live","operations":["generate","targets","generationStatus"]})).unwrap()
}
#[test]
fn offers_pin_the_model_request_instance_account_model_and_capabilities() {
    let mut peer = endpoint();
    let mut item = json!({"target":target(),"label":"模型","primary":false});
    let id = |p, peer: &_, entry: &Value| model::describe(p, peer, entry.clone()).unwrap().0.id;
    let original = id(Purpose::Organize, &peer, &item);
    item["label"] = json!("新名称");
    item["primary"] = json!(true);
    assert_eq!(id(Purpose::Organize, &peer, &item), original);
    assert_ne!(id(Purpose::Edit, &peer, &item), original);
    for key in [
        "connection",
        "recipient",
        "revision",
        "base",
        "model",
        "tools",
        "images",
    ] {
        let mut next = item.clone();
        next["target"][key] = if key == "tools" || key == "images" {
            json!(false)
        } else {
            json!("changed")
        };
        assert_ne!(id(Purpose::Organize, &peer, &next), original);
    }
    item["target"]["credential"] = json!("sample");
    assert!(model::describe(Purpose::Edit, &peer, item.clone()).is_err());
    item["target"] = target();
    peer.instance = "restarted".into();
    assert_ne!(id(Purpose::Organize, &peer, &item), original);
    peer = endpoint();
    peer.activation = "reactivated".into();
    assert_ne!(id(Purpose::Organize, &peer, &item), original);
    peer = endpoint();
    peer.plugin = "second".into();
    assert_ne!(id(Purpose::Organize, &peer, &item), original);
}
#[test]
fn prompt_is_a_fresh_turn_and_a_malformed_or_actionable_reply_is_rejected() {
    let review=Review::new(Purpose::Repair,json!({"scope":"window","error":"定位失败","methods":[{"type":"text"}],"candidates":[{"id":"C1","title":"确认"}]}),vec![]).unwrap();
    let messages = prompt::messages(&review).unwrap();
    assert_eq!(messages.as_array().unwrap().len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(
        serde_json::from_str::<Value>(messages[1]["text"].as_str().unwrap()).unwrap(),
        *review.context()
    );
    for invalid in [
        json!({"summary":"ok","suggestions":[{"id":"unlisted"}]}),
        json!({"summary":"ok","suggestions":[],"retry":true}),
    ] {
        assert!(prompt::answer(&review, json!({"text":invalid.to_string(),"calls":[]})).is_err());
    }
    let good = json!({"summary":"ok","suggestions":[{"id":"C1","reason":"同名"}]});
    assert_eq!(
        prompt::answer(&review, json!({"text":good.to_string(),"calls":[]})).unwrap(),
        good
    );
    assert!(
        prompt::answer(
            &review,
            json!({"text":good.to_string(),"calls":[{"name":"other"}]})
        )
        .is_err()
    );
}

#[test]
fn no_task_storage_tools_or_model_management_are_requested() {
    let doc: Value = serde_json::from_str(include_str!("plugin.json")).unwrap();
    let spec = &doc["extensions"]["local.rmt.workbench"]["runtimeService"];
    assert_eq!(spec["permissions"], json!([]));
    assert_eq!(
        spec["links"]["model"]["permissions"],
        json!(["model.infer"])
    );
    assert_eq!(
        spec["links"]["model"]["operations"],
        json!(["targets", "generate", "generationStatus"])
    );
    for key in ["taskSource", "inputs"] {
        assert!(spec.get(key).is_none())
    }
    let c = &spec["contract"];
    rmt_service_contract::registration(c, Operation::METHODS, &[]).unwrap();
    for name in Operation::METHODS {
        assert!(
            c["operations"][name]["params"].is_object()
                && c["operations"][name]["result"].is_object()
        );
    }
}
