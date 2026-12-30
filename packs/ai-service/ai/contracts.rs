//! Check the published protocol with the same validator as the broker.
//! Exercise the real ticket, chat and receipt stores without a network call.
use super::{Operation, Registry, Store, delivery::Delivery};
use crate::{native::receipts, streams};
use rmt_service_contract::{check, negotiate, registration};
use serde_json::{Value, json};
use std::{
    fs,
    sync::{Arc, LazyLock},
};

static CONTRACT: LazyLock<Value> = LazyLock::new(|| {
    let mut manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
    manifest["extensions"]["local.rmt.workbench"]["runtimeService"]["contract"].take()
});

fn accepts(method: &str, field: &str, value: &Value) {
    let shape = &CONTRACT["operations"][method][field];
    assert!(shape.is_object(), "missing {method}.{field}");
    check(shape, value).unwrap_or_else(|why| panic!("{method}.{field}: {why}"));
}

fn rejects(method: &str, field: &str, value: Value) {
    assert!(
        check(&CONTRACT["operations"][method][field], &value).is_err(),
        "{method}.{field}"
    );
}

#[test]
fn declared_ai_contract_matches_the_dispatcher_and_hides_absent_optional_methods() {
    let rules = CONTRACT["operations"].as_object().unwrap();
    assert_eq!(rules.len(), Operation::METHODS.len());
    let ready = |methods: &[&str]| {
        json!({
            "op":"ready","api":1,"version":1,"service":"ai",
            "registration":registration(&CONTRACT,methods,&[]).unwrap()
        })
    };
    let full = negotiate("ai", 1, &CONTRACT, &ready(Operation::METHODS)).unwrap();
    let core: Vec<_> = Operation::METHODS
        .iter()
        .copied()
        .filter(|name| rules[*name]["optional"] != true)
        .collect();
    let limited = negotiate("ai", 1, &CONTRACT, &ready(&core)).unwrap();
    for (name, rule) in rules {
        assert!(Operation::parse(&format!("ai.{name}")).is_some());
        assert!(full.supports(name, rule));
        assert_eq!(limited.supports(name, rule), rule["optional"] != true);
        // Neither a scalar nor an arbitrary empty object is an RPC contract.
        for field in ["params", "result"] {
            rejects(name, field, json!(42));
            if field == "result" {
                rejects(name, field, json!({}));
            }
        }
    }
    let missing: Vec<_> = core.into_iter().filter(|name| *name != "stop").collect();
    assert!(negotiate("ai", 1, &CONTRACT, &ready(&missing)).is_err());
    let mut stale = ready(Operation::METHODS);
    stale["registration"]["digest"] = json!("prior-build");
    assert!(negotiate("ai", 1, &CONTRACT, &stale).is_err());
}

#[test]
fn old_public_forms_and_exceptional_results_have_distinct_valid_shapes() {
    for name in [
        "history",
        "streams",
        "open",
        "assistance",
        "macroEditor",
        "organizers",
        "repairers",
    ] {
        accepts(name, "params", &Value::Null);
        accepts(name, "params", &json!({}));
        rejects(name, "params", json!({"unexpected":1}));
    }
    accepts("stop", "result", &Value::Null);
    accepts("stop", "result", &json!({"settled":true}));
    accepts("generate", "result", &Value::Null);
    accepts("search", "result", &json!(["chat"]));
    accepts("search", "result", &json!({"ids":["chat"],"skipped":1}));
    accepts(
        "configure",
        "result",
        &json!({"interrupts":{"generating":1,"waiting":0,"assisting":2}}),
    );
    accepts(
        "writeStatus",
        "result",
        &json!({"state":"unknown","reason":"expired"}),
    );
    rejects("stop", "result", json!({"settled":"yes"}));
    rejects(
        "prepare",
        "result",
        json!({"ticket":"t","preview":{"model":"m"}}),
    );
    rejects(
        "generate",
        "result",
        json!({"revision":"r","title":"title"}),
    );
    rejects("search", "result", json!({"ids":[1],"skipped":1}));
    rejects(
        "configure",
        "result",
        json!({"interrupts":{"generating":1}}),
    );
    rejects(
        "writeStatus",
        "result",
        json!({"state":"committed","current":true}),
    );
    rejects(
        "writeStatus",
        "result",
        json!({"state":"failed","code":"chatConflict"}),
    );
    rejects("streams", "result", json!([{"id":"job","chat":{}}]));
    rejects("put", "result", json!({"revision":false}));
    rejects(
        "decide",
        "params",
        json!({"id":"job","ticket":"t","decision":"session"}),
    );
    rejects(
        "complete",
        "params",
        json!({"id":"job","base":"x","model":"m","prompt":false}),
    );
    rejects(
        "repair",
        "result",
        json!({"summary":"result","suggestions":[{"id":"a"}]}),
    );
    rejects(
        "organize",
        "result",
        json!({"summary":"result","suggestions":[{"text":"a","reason":"b"}]}),
    );
    for (name, bad) in [
        ("done", json!({"id":"a"})),
        ("delta", json!({"id":"a","text":null})),
        ("tool", json!({"id":"a","step":{"seq":1}})),
        ("tools", json!({"plugins":[]})),
    ] {
        assert!(check(&CONTRACT["events"][name], &bad).is_err());
    }
}

const CHAT: &str = "56339b99-20d8-44d9-b46c-18b2745f8883";
const JOB: &str = "de540f98-2981-4981-97b8-d568479a04be";
const WRITE: &str = "5e1fa028-8616-42b5-a21d-f4c24fb2681f";
const CONFLICT: &str = "377ad379-01ad-460d-9e8b-8262452385c1";

#[test]
fn agent_approval_uses_public_event_fields_and_denial_does_not_dispatch() {
    use crate::{
        ai_agent::Agent,
        ai_transport::{ToolCall, Turn},
        domain::Entry,
    };
    use std::cell::RefCell;
    let read = Entry {
        spec: json!({"name":"read_file","group":"files","approval":true,"confirm":"session"}),
        remember: None,
        invoke: Arc::new(|_, _| panic!("denied request was dispatched")),
    };
    let agent = Agent::new(
        &["read_file".into()],
        Arc::default(),
        vec![read],
        Arc::default(),
    )
    .unwrap();
    let approval = agent.approval.clone();
    let mut turn = Some(Turn {
        content: String::new(),
        calls: ["question", "another"]
            .map(|id| ToolCall {
                id: id.into(),
                name: "read_file".into(),
                arguments: json!({"path":if cfg!(windows){"C:/notes.txt"}else{"/notes.txt"}})
                    .to_string(),
            })
            .into(),
    });
    let states = RefCell::new(vec![]);
    let error = agent
        .run(
            vec![],
            |_, _| {
                Ok(turn
                    .take()
                    .expect("must not return to the model after denial"))
            },
            |mut data| {
                data["id"] = json!(JOB);
                check(&CONTRACT["events"]["tool"], &data).unwrap();
                let state = data["step"]["state"].as_str().unwrap();
                states.borrow_mut().push(state.to_owned());
                if matches!(state, "denied" | "stopped") {
                    assert_eq!(data["evidence"]["delivery"], "notSent");
                    assert!(data.get("ticket").is_none());
                }
                if state == "approval" {
                    assert_eq!(data["chatPlugin"], false);
                    assert!(data.get("sessionPlugin").is_none());
                    let ticket = data["ticket"].as_str().unwrap();
                    accepts(
                        "decide",
                        "params",
                        &json!({"id":JOB,"ticket":ticket,"decision":"deny"}),
                    );
                    approval.decide(ticket, "deny").unwrap();
                    assert!(approval.decide(ticket, "once").is_err());
                }
                true
            },
        )
        .unwrap_err();
    assert!(error.contains("未获许可"));
    assert_eq!(
        states.into_inner(),
        ["queued", "queued", "approval", "denied", "stopped"]
    );
}

#[test]
fn optional_clients_can_select_local_or_model_help_and_cancel_separately() {
    for method in [
        "cancelComplete",
        "cancelEditMacro",
        "cancelOrganize",
        "cancelRepair",
        "revoke",
        "delete",
    ] {
        accepts(method, "params", &json!({"id":JOB}));
        accepts(method, "result", &Value::Null);
        rejects(method, "params", json!({}));
    }
    accepts("discard", "params", &json!({"ticket":"t"}));
    accepts("discard", "result", &Value::Null);
    accepts("models", "params", &json!({"base":"local"}));
    accepts("models", "result", &json!(["model"]));
    accepts(
        "assistance",
        "result",
        &json!({"base":"local","model":"fixture"}),
    );
    accepts(
        "complete",
        "params",
        &json!({"id":JOB,"base":"local","model":"fixture","prompt":"draft"}),
    );
    accepts("complete", "result", &json!({"text":"result"}));
    let target = json!({"base":"local","model":"fixture","plugins":[
        {"id":"sample","title":"Sample","plugin":"example","argumentKiB":null}
    ]});
    for name in ["macroEditor", "organizers", "repairers"] {
        accepts(name, "result", &target);
    }
    accepts(
        "editMacro",
        "params",
        &json!({"id":JOB,"provider":"ai","base":"local","model":"fixture",
        "context":{"mode":"draft","instruction":"draft","steps":[],"catalog":[]}}),
    );
    accepts(
        "editMacro",
        "result",
        &json!({"summary":"review","steps":[{"action":"return","value":1}]}),
    );
    accepts(
        "organize",
        "params",
        &json!({"id":JOB,"provider":"sample",
        "context":{"events":[{"index":1,"action":"click_window","source":"input","window":"W1","gapMs":20}],
            "candidates":[]}}),
    );
    accepts(
        "organize",
        "result",
        &json!({"summary":"local","suggestions":[]}),
    );
    accepts(
        "repair",
        "params",
        &json!({"id":JOB,"provider":"sample","runId":CHAT,"image":null,
        "context":{"error":"missing","scope":"window","methods":[{"type":"image"}],"candidates":[]}}),
    );
    accepts(
        "repair",
        "result",
        &json!({"summary":"review","suggestions":[{"text":"button","reason":"name"}]}),
    );
    for window in [
        json!("Document"),
        json!({"titleContains":"Doc","process":"example.exe"}),
    ] {
        accepts(
            "repairScene",
            "params",
            &json!({"id":JOB,"runId":CHAT,"scope":"window","windowTitle":window}),
        );
    }
    accepts("repairScene", "result", &json!("data:image/png;base64,..."));
}

#[test]
fn accepted_turn_live_recovery_and_lost_save_reply_follow_the_published_contract() {
    let root = std::env::temp_dir().join(format!(
        "rmt-ai-contract-{}",
        rmt_runtime::storage::unique()
    ));
    fs::create_dir(&root).unwrap();
    let store = Store::new(&root);
    let registry = Arc::new(Registry);
    let mut delivery = Delivery::default();
    let settings = json!({"base":"http://127.0.0.1:31337/v1","model":"fixture","key":""});
    accepts("configure", "params", &settings);
    accepts("configure", "result", &store.configure(&settings).unwrap());
    let mut turn = json!({"id":JOB,"chatId":CHAT,"forkId":"cca54930-bad4-40d5-bc00-25c97fb87376",
        "base":settings["base"],"model":"fixture","kind":"ask","content":"question","tools":[],"updated":5});
    let k = "a".repeat(64);
    let mut guided = turn.clone();
    guided["skills"] = json!([{"id":k,"revision":k,"context":k,"mode":"manual","resources":[]}]);
    accepts("prepare", "params", &guided);
    for case in ["missing", "changed", "dropped"] {
        let proposal = delivery.prepare(&store, &registry, guided.clone()).unwrap();
        let mut send = guided.clone();
        send["ticket"] = proposal["ticket"].clone();
        send["decision"] = json!("send");
        accepts("generate", "params", &send);
        let mut guides = vec![];
        if case == "changed" {
            guides.push(serde_json::from_value(json!({
                "id":k,"revision":k,"context":"b".repeat(64),"mode":"manual","source":{"stamp":k,"owner":k,"plugin":"demo"},
                "command":"/demo:check","description":"check","instructions":"private","missing":[],"limited":[],"resources":[]
            })).unwrap());
        } else if case == "dropped" {
            send.as_object_mut().unwrap().remove("skills");
        }
        assert!(delivery.accept(&store, &registry, send, guides).is_err());
        assert!(store.snapshot(CHAT).unwrap().is_none());
    }
    accepts("prepare", "params", &turn);
    let proposal = delivery.prepare(&store, &registry, turn.clone()).unwrap();
    accepts("prepare", "result", &proposal);
    assert!(proposal["preview"].is_null());
    turn["ticket"] = proposal["ticket"].clone();
    turn["decision"] = json!("send");
    accepts("generate", "params", &turn);
    let mut wrong = turn.clone();
    wrong["tools"] = json!([1]);
    rejects("generate", "params", wrong);
    let mut candidate = delivery
        .accept(&store, &registry, turn.clone(), vec![])
        .unwrap();
    assert!(
        delivery
            .accept(&store, &registry, turn.clone(), vec![])
            .is_err()
    );
    let receipt = candidate.commit(&store, &mut delivery).unwrap();
    accepts("generate", "result", &receipt);
    assert_eq!(receipt["messageCount"], 2);
    streams::observe(
        "ai.lifecycle",
        &json!({"id":JOB,"owner":CHAT,"count":2,"kind":"ask",
        "model":"fixture","base":settings["base"],"tools":[],"revision":receipt["revision"]}),
    );
    let events = super::GenerationEvents::new("page", JOB, |frame| {
        let topic = frame["event"].as_str().unwrap();
        let event = topic.strip_prefix("ai.").unwrap();
        check(&CONTRACT["events"][event], &frame["data"]).unwrap();
        streams::observe(topic, &frame["data"]);
        true
    });
    events.admit(None);
    let update = |event: &str, data: Value| {
        assert!(events.publish(&format!("ai.{event}"), data));
        let rows = streams::snapshot(&store);
        accepts("streams", "result", &rows);
        rows[0].clone()
    };
    let active = update("delta", json!({"id":JOB,"text":"partial"}));
    assert_eq!(active["text"], "partial");
    let mut step =
        json!({"round":1,"seq":1,"name":"lookup","state":"approval","input":"subject","output":""});
    let waiting = update("tool", json!({"id":JOB,"ticket":"temporary","step":step}));
    assert_eq!(waiting["approval"]["ticket"], "temporary");
    step["state"] = json!("denied");
    let denied = update("tool", json!({"id":JOB,"step":step}));
    assert!(denied["approval"].is_null());
    assert_eq!(denied["steps"].as_array().unwrap().len(), 1);
    assert!(events.publish("ai.delta", json!({"text":"visible"})));
    assert!(!events.stop());
    assert!(!events.publish("ai.delta", json!({"text":"late"})));
    assert!(!events.finish(json!({"error":null}), || panic!("late proof")));
    let ended = streams::snapshot(&store);
    accepts("streams", "result", &ended);
    assert_eq!(ended[0]["done"]["stopped"], true);
    assert_eq!(ended[0]["text"], "visible");
    streams::checkpoint(&store, true, |chat| delivery.put(&store, chat));
    assert_eq!(streams::snapshot(&store), json!([]));
    let mut chat = store.read(CHAT).unwrap();
    accepts("read", "result", &chat);
    assert_eq!(chat["messages"][1]["status"], "stopped");
    assert_eq!(chat["messages"][1]["content"], "visible");
    assert!(!chat.to_string().contains("temporary"));
    accepts("history", "result", &store.history().unwrap());
    // Old callers save a known revision without a receipt request.
    accepts("put", "params", &chat);
    let first = delivery.put(&store, chat.clone()).unwrap();
    accepts("put", "result", &first);
    chat["revision"] = first["revision"].clone();
    chat["title"] = json!("saved");
    chat["operationId"] = json!(WRITE);
    accepts("put", "params", &chat);
    let mut malformed = chat.clone();
    malformed["messages"][1]["steps"][0]["seq"] = json!("first");
    rejects("put", "params", malformed);
    let saved = delivery.put(&store, chat.clone()).unwrap();
    // Simulate losing the reply and recreating the client from the disk only.
    let reopened = Store::new(&root);
    let status = |op: &str| {
        let query = json!({"operationId":op});
        let result = reopened.write_status(&query).unwrap();
        accepts("writeStatus", "params", &query);
        accepts("writeStatus", "result", &result);
        result
    };
    let current = status(WRITE);
    assert_eq!(current["value"], saved);
    assert_eq!(current["current"], true);
    assert_eq!(
        delivery.put(&reopened, chat.clone()).unwrap_err(),
        receipts::USED
    );
    chat["operationId"] = json!(CONFLICT);
    assert!(delivery.put(&reopened, chat).is_err());
    assert_eq!(status(CONFLICT)["code"], "chatConflict");
    assert_eq!(status(JOB)["state"], "unknown");
    reopened.delete(CHAT).unwrap();
    let stale = status(WRITE);
    assert_eq!(stale["current"], false);
    assert!(stale.get("value").is_none());
    fs::remove_dir_all(root).unwrap();
}
