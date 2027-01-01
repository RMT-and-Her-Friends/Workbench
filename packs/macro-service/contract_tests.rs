//! Run the wire validator on the plugin's real dispatch table and replies.
//! Keep macro fixtures here. The shared validator knows no operation names.
use super::{Extra, macros, mcp};
use rmt_service_contract::{check, negotiate, registration};
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

static CONTRACT: LazyLock<Value> = LazyLock::new(|| {
    let mut manifest: Value = serde_json::from_str(include_str!("plugin.json")).unwrap();
    manifest["extensions"]["local.rmt.workbench"]["runtimeService"]["contract"].take()
});

pub(crate) fn validate(name: &str, side: &str, value: &Value) {
    let rule = &CONTRACT["operations"][name][side];
    assert!(rule.is_object(), "missing {name}.{side}");
    check(rule, value).unwrap_or_else(|why| panic!("{name}.{side}: {why}"));
}

pub(crate) fn event(name: &str, data: &Value) {
    let rule = &CONTRACT["events"][name.strip_prefix("macro.").unwrap()];
    assert!(rule.is_object(), "missing {name}");
    check(rule, data).unwrap_or_else(|why| panic!("{name}: {why}"));
}

#[test]
fn dispatch_registers_all_core_methods_without_requiring_optional_features() {
    let methods = [
        Extra::METHODS,
        macros::Operation::METHODS,
        crate::assistance::Operation::METHODS,
    ]
    .concat();
    let operations = CONTRACT["operations"].as_object().unwrap();
    let handshake = |methods: &[&str]| {
        let registration = registration(&CONTRACT, methods, &["resume", "quiesce"]).unwrap();
        let ready =
            json!({"op":"ready","api":1,"service":"macro","version":1,"registration":registration});
        negotiate("macro", 1, &CONTRACT, &ready)
    };
    let full = handshake(&methods).unwrap();
    assert!(full.verified());
    for (name, rule) in operations {
        assert!(
            rule["params"].is_object() && rule["result"].is_object(),
            "{name}"
        );
        assert_eq!(
            full.supports(name, rule),
            cfg!(windows)
                || !matches!(
                    name.as_str(),
                    "image"
                        | "file"
                        | "record"
                        | "captureSuggestion"
                        | "recordingDrafts"
                        | "prepareRecordingDraft"
                        | "commitRecordingDraft"
                ),
            "{name}"
        );
    }
    let mut minimal: Vec<_> = methods
        .into_iter()
        .filter(|&name| operations[name]["optional"] != true)
        .collect();
    let core = handshake(&minimal).unwrap();
    for name in [
        "catalog",
        "restore",
        "record",
        "pause",
        "debug",
        "stepOperations",
    ] {
        assert!(!core.supports(name, &operations[name]));
    }
    assert!(core.supports("run", &operations["run"]));
    minimal.retain(|&name| name != "stop");
    assert!(handshake(&minimal).is_err());
}

#[test]
fn save_recover_and_reconcile_through_the_declared_wire_shapes() {
    let dir = std::env::temp_dir().join(rmt_runtime::storage::unique());
    std::fs::create_dir(&dir).unwrap();
    let root = dunce::canonicalize(&dir).unwrap();
    let registry = Arc::new(mcp::Registry::open(&root));
    let mut service = macros::Manager::new(
        macros::Stops::default(),
        "a".repeat(64),
        "b".repeat(64),
        Default::default(),
    );
    service.reload("ui");
    let mut call = |name: &str, params: Value| {
        validate(name, "params", &params);
        let response = if name == "writeStatus" {
            service.write_status(&root, &params)
        } else {
            service.handle(
                &root,
                &registry,
                (&format!("macro.{name}"), &params, None),
                None,
                |topic, data| {
                    event(topic, &data);
                    true
                },
            )
        };
        if let Ok(value) = &response {
            validate(name, "result", value);
        }
        response
    };
    let first = call("open", Value::Null).unwrap();
    let source = json!({"kind":"macro","id":"demo","name":"原始","steps":[]});
    let put_id = "10000000-0000-4000-8000-000000000001";
    let stale_id = "10000000-0000-4000-8000-000000000002";
    let restore_id = "10000000-0000-4000-8000-000000000003";
    let query = json!({"operationId":put_id});
    assert_eq!(
        call("writeStatus", query.clone()).unwrap()["state"],
        "unknown"
    );
    let save = json!({"referenceVersion":2,"revision":first["revision"],"operationId":put_id,
        "library":{"version":1,"items":[source]},"created":["demo"]});
    let saved = call("put", save.clone()).unwrap();
    let receipt = call("writeStatus", query.clone()).unwrap();
    assert_eq!(receipt["state"], "committed");
    assert_eq!(receipt["current"], true);
    assert_eq!(receipt["value"]["revision"], saved["revision"]);
    assert!(call("put", save.clone()).is_err());
    let mut stale = save;
    stale["operationId"] = json!(stale_id);
    assert!(call("put", stale).is_err());
    let failed = call("writeStatus", json!({"operationId":stale_id})).unwrap();
    assert_eq!(failed["state"], "failed");
    assert_eq!(failed["code"], "macroConflict");

    let mut edited = source.clone();
    edited["name"] = json!("修订");
    // An existing consumer may still write without an operation ID.
    let updated = call("put", json!({"referenceVersion":2,"revision":saved["revision"],"checkpoint":"bulk","updates":[edited]})).unwrap();
    let old = call("writeStatus", query).unwrap();
    assert_eq!(old["current"], false);
    assert!(old.get("value").is_none());
    let versions = call("versions", json!({})).unwrap();
    let backup = &versions["versions"][0];
    assert_eq!(backup["reason"], "bulk");
    let preview = call("version", json!({"id":backup["id"]})).unwrap();
    assert_eq!(preview["items"][0]["name"], source["name"]);
    let partial = call(
        "version",
        json!({"id":backup["id"],"revision":updated["revision"],"item":"demo","replace":true}),
    )
    .unwrap();
    assert_eq!(partial["item"]["name"], source["name"]);
    let recovered = call(
        "restore",
        json!({"id":backup["id"],"referenceVersion":2,
        "revision":updated["revision"],"item":"demo","replace":true,
        "sharedVersions":partial["sharedVersions"]}),
    )
    .unwrap();
    assert_eq!(recovered["item"], partial["item"]);
    let changed = call(
        "put",
        json!({"referenceVersion":2,"revision":recovered["revision"],"updates":[edited]}),
    )
    .unwrap();
    let restored = call(
        "restore",
        json!({"id":backup["id"],"referenceVersion":2,
        "revision":changed["revision"],"operationId":restore_id}),
    )
    .unwrap();
    let receipt = call("writeStatus", json!({"operationId":restore_id})).unwrap();
    assert_eq!(receipt["value"]["library"], restored["library"]);
    assert_eq!(restored["library"]["items"][0]["name"], source["name"]);
    assert_eq!(
        call("open", json!({"revisionOnly":true})).unwrap()["revision"],
        restored["revision"]
    );
    for name in ["permissions", "refreshPermissions"] {
        call(name, json!({"revision":restored["revision"]})).unwrap();
    }
    for op in ["versions", "list"] {
        call("shared", json!({"op":op})).unwrap();
    }
    let snapshot = call(
        "shared",
        json!({"op":"set","name":"test","value":[1,true,null]}),
    )
    .unwrap();
    event("macro.shared", &snapshot);
    call(
        "shared",
        json!({"op":"delete","name":"test","expectedVersion":snapshot["versions"]["test"]}),
    )
    .unwrap();
    call(
        "backupDraft",
        json!({"library":restored["library"],"sharedIds":restored["sharedIds"]}),
    )
    .unwrap();
    call("calendar", json!({"kind":"daily","time":"08:00"})).unwrap();
    call(
        "calendar",
        json!({"kind":"schedule","repeat":"monthly","time":"08:00","day":"last"}),
    )
    .unwrap();
    call("running", json!({"id":"missing"})).unwrap();
    let step = json!({"ownerId":"demo","nodeId":"post","plugin":"demo","server":"demo/test","rawName":"write"});
    assert_eq!(call("stepOperations", step).unwrap(), json!({"runs":[]}));
    call("dismissReview", json!({"ticket":"old"})).unwrap();
    assert_eq!(
        call("pauseTriggers", json!({"paused":true})).unwrap()["paused"],
        true
    );
    call("stopAll", Value::Null).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_writes_controls_and_replies_do_not_cross_the_wire() {
    for name in [
        "catalog",
        "instances",
        "versions",
        "stopAll",
        "file",
        "image",
    ] {
        validate(name, "params", &Value::Null);
        validate(name, "params", &json!({}));
        assert!(
            check(
                &CONTRACT["operations"][name]["params"],
                &json!({"ignored":"private"})
            )
            .is_err()
        );
    }
    let bad = [
        (
            "run",
            "params",
            json!({"revision":"r","id":"one","macroId":"m","debug":"private"}),
        ),
        ("run", "result", json!({"started":true})),
        ("stop", "params", json!({"macroId":"m"})),
        ("stop", "result", json!(true)),
        ("stepOperations", "params", json!({"nodeId":"write"})),
        ("stepOperations", "result", json!({"runs":[{"taskId":"t"}]})),
        ("pause", "params", json!({"id":"one","paused":1})),
        ("debug", "params", json!({"id":"one","action":"step"})),
        ("repair", "params", json!({"id":"one","action":"retry"})),
        (
            "decide",
            "params",
            json!({"id":"one","decision":"always","ticket":"private"}),
        ),
        (
            "permission",
            "params",
            json!({"revision":"r","macroId":"m","op":"always"}),
        ),
        ("open", "result", json!({"revision":"r","library":false})),
        (
            "put",
            "params",
            json!({"revision":"r","referenceVersion":2}),
        ),
        (
            "put",
            "params",
            json!({"revision":"r","referenceVersion":2,"updates":[{"id":"m","kind":"macro","name":"private"}]}),
        ),
        (
            "put",
            "result",
            json!({"revision":"r","sharedIds":{},"triggers":{"paused":false}}),
        ),
        (
            "backupDraft",
            "params",
            json!({"library":{"version":1,"items":[{"kind":"macro","id":"m","name":"draft","steps":[{"kind":"return"}]}]}}),
        ),
        (
            "importPackage",
            "params",
            json!({"revision":"r","referenceVersion":2,"items":[],"sharedNames":[3]}),
        ),
        (
            "restore",
            "params",
            json!({"id":"v","referenceVersion":2,"revision":"r","replace":1}),
        ),
        (
            "restore",
            "result",
            json!({"revision":"r","library":{},"sharedIds":{}}),
        ),
        (
            "writeStatus",
            "result",
            json!({"state":"committed","current":true}),
        ),
        (
            "writeStatus",
            "result",
            json!({"state":"failed","error":"private"}),
        ),
        ("writeStatus", "result", json!({"state":"pending"})),
        ("instances", "result", json!([{"start":{"id":"run"}}])),
        (
            "versions",
            "result",
            json!({"revision":"r","versions":[{"id":"v"}]}),
        ),
        (
            "record",
            "params",
            json!({"op":"start","id":"rec","windowId":"w","content":{"text":true}}),
        ),
        (
            "record",
            "result",
            json!({"events":[{"selected":true}],"warnings":[]}),
        ),
        ("shared", "params", json!({"op":"set","name":"x"})),
        ("shared", "result", json!({"versions":{},"variables":{}})),
        (
            "prepareImages",
            "params",
            json!({"resources":[{"png":"private"}]}),
        ),
        (
            "locate",
            "params",
            json!({"id":"r","target":{"scope":"desktop","locators":[{"type":"image"}]}}),
        ),
    ];
    for (name, side, value) in bad {
        let Err(reason) = check(&CONTRACT["operations"][name][side], &value) else {
            panic!("accepted malformed {name}.{side}");
        };
        assert!(!reason.contains("private"));
    }
}

#[test]
fn every_event_has_a_typed_payload_including_negative_terminal_states() {
    let frames = [
        (
            "started",
            json!({"id":"job","triggerId":"rule","macroId":"m","revision":"v"}),
        ),
        (
            "step",
            json!({"id":"job","step":{"name":"tool","seq":1,"round":1,"state":"error","input":"","output":"denied"}}),
        ),
        (
            "done",
            json!({"id":"job","ms":4,"returned":false,"returnValue":null,"timedOut":true,"cancelled":false,"error":"timeout"}),
        ),
        (
            "triggers",
            json!({"paused":true,"emergency":true,"errors":{},"pending":[],"expired":[],"next":{}}),
        ),
        (
            "trigger",
            json!({"id":"job","triggerId":"rule","macroId":"m"}),
        ),
        (
            "triggerError",
            json!({"id":"job","triggerId":"rule","macroId":"m","revision":"v","error":"stale"}),
        ),
        (
            "skipped",
            json!({"triggerId":"rule","macroId":"m","reason":"busy"}),
        ),
        (
            "shared",
            json!({"variables":{},"versions":{},"version":1,"truncated":false}),
        ),
        ("hotkey", json!({"id":"job","enabled":false})),
        (
            "task",
            json!({"id":"child","macroId":"m","name":"call","parentId":"job","parentName":"main","detached":false,"saveAs":"result"}),
        ),
        (
            "pauseState",
            json!({"id":"job","state":"pausing","revision":2}),
        ),
        (
            "debug",
            json!({"id":"job","nodeId":"","pauseId":0,"reason":"","state":"finished","variables":{},"truncated":false}),
        ),
        (
            "repair",
            json!({"id":"job","ticket":"t","message":"lookup","canReplace":true,"effect":"none"}),
        ),
    ];
    let names: std::collections::BTreeSet<_> = frames.iter().map(|(name, _)| *name).collect();
    assert_eq!(names.len(), CONTRACT["events"].as_object().unwrap().len());
    for (name, frame) in frames {
        event(&format!("macro.{name}"), &frame);
        let rule = &CONTRACT["events"][name];
        for key in rule["required"].as_array().unwrap() {
            let key = key.as_str().unwrap();
            let mut bad = frame.clone();
            bad.as_object_mut().unwrap().remove(key);
            assert!(check(rule, &bad).is_err(), "{name}.{key} missing");
            bad[key] = json!(1.5);
            assert!(check(rule, &bad).is_err(), "{name}.{key} wrong type");
        }
    }
}
