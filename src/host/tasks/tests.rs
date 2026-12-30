use super::*;
mod history;

fn call(service: &mut Service, method: &str, params: Value) -> Result<Value, String> {
    service.handle(crate::host::Request {
        epoch: "page".into(),
        id: 7,
        method: format!("tasks.{method}"),
        params,
    })
}

fn report(
    service: &mut Service,
    source: &str,
    id: &str,
    op: &str,
    state: &str,
) -> Result<Value, String> {
    call(
        service,
        "report",
        json!({"id":id,"source":source,"name":"同名","kind":"测试","op":op,
        "owner":"owner","state":state,"canStop":true,"canPause":source=="macro","ticket":"secret",
        "content":"private","messages":["private"],"args":{"key":"private"}}),
    )
}

#[test]
fn service_start_cannot_adopt_a_live_ui_task() {
    let mut s = Service::default();
    s.begin("page");
    let ui = report(&mut s, "transfer", "a", "start", "running").unwrap();
    assert!(ui["taskId"].is_string());
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    s.native(crate::services::Report {
        instance: "new".into(),
        channel: tx.into(),
        data: Some(
            json!({"id":"a","source":"transfer","name":"different","kind":"test",
            "start":true,"state":"running","canStop":true}),
        ),
    });
    let response = call(
        &mut s,
        "control",
        json!({"id":ui["taskId"],"source":"transfer","action":"stop"}),
    )
    .unwrap();
    assert_eq!(response["action"], "stop");
    assert!(rx.try_recv().is_err());
    assert!(!s.active[0].native);
    assert_eq!(s.active.len(), 2);
    let other = s.active[1].id.clone();
    assert_ne!(ui["taskId"], other);
    call(
        &mut s,
        "control",
        json!({"id":other,"source":"transfer","action":"stop"}),
    )
    .unwrap();
    assert_eq!(rx.try_recv().unwrap()["run"], "a");
}

#[test]
fn service_runs_survive_pages_and_route_to_one_instance() {
    let mut s = Service::default();
    s.begin("page");
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    let report = |instance: &str, data| crate::services::Report {
        instance: instance.into(),
        channel: tx.clone().into(),
        data,
    };
    for id in ["a", "b"] {
        s.native(report("first",Some(json!({"source":"test","id":id,"name":"同名","kind":"模拟","state":"running","canPause":true,"canStop":true,"start":true}))));
    }
    let before = s.revision();
    let a = s.active[0].id.clone();
    let b = s.active[1].id.clone();
    s.begin("next");
    s.begin("page");
    assert!(s.changes_since(before).is_none());
    assert_eq!(s.active.len(), 2);
    assert!(
        call(
            &mut s,
            "control",
            json!({"id":a,"source":"test","revision":0,"action":"pause"})
        )
        .is_err()
    );
    call(
        &mut s,
        "control",
        json!({"id":a,"source":"test","revision":0,"action":"stop"}),
    )
    .unwrap();
    assert_eq!(rx.try_recv().unwrap()["run"], "a");
    assert_eq!(s.active[0].state, State::Stopping);
    assert_eq!(s.active[1].state, State::Running);
    s.native(report("foreign", Some(json!({"id":"a","state":"stopped"}))));
    assert_eq!(s.active.len(), 2);
    s.native(report("first", Some(json!({"id":"a","state":"success"}))));
    s.native(report("first", Some(json!({"id":"a","state":"stopped"}))));
    assert_eq!(s.recent.len(), 1);
    assert_eq!(s.recent[0].state, State::Success);
    assert_eq!(s.recent[0].timeline.len(), 3);
    assert_eq!(
        call(&mut s, "lookup", json!({"source":"test","id":"a"})).unwrap()["state"],
        "success"
    );
    assert_eq!(
        call(&mut s, "lookup", json!({"source":"other","id":"a"})).unwrap(),
        Value::Null
    );
    let before = s.revision();
    s.native(report("first", None));
    let delta = s.changes_since(before).unwrap();
    assert_eq!(
        json!(delta)["interrupted"],
        json!([{"source":"test","id":"b","taskId":b}])
    );
    let after = s.revision();
    s.native(report("first", None));
    assert!(s.changes_since(after).is_none());
    assert!(s.active.is_empty());
    assert_eq!(s.recent[0].state, State::Error);
    s.native(report("second", Some(json!({"source":"test","id":"c","name":"同名","kind":"模拟","state":"running","canStop":true,"start":true}))));
    s.native(report("first", Some(json!({"id":"c","state":"stopped"}))));
    assert!(
        call(
            &mut s,
            "control",
            json!({"id":b,"source":"test","revision":0,"action":"stop"})
        )
        .is_err()
    );
    assert!(rx.try_recv().is_err());
    assert_eq!(s.active.len(), 1);
    assert_eq!(s.active[0].state, State::Running);
}

#[test]
fn plugin_controls_are_scoped_to_the_originating_connection() {
    let mut s = Service::default();
    let (a, mut first) = tokio::sync::mpsc::channel(1);
    let (b, mut second) = tokio::sync::mpsc::channel(1);
    let event =
        |instance: &str, tx: &tokio::sync::mpsc::Sender<Value>, data| crate::mcp::tasks::Report {
            plugin: "demo".into(),
            instance: instance.into(),
            control: tx.downgrade(),
            data,
        };
    let start = json!({"op":"start","id":"local","name":"任务","state":"running","source":"chat",
        "traceId":"injected","owner":"other","canStop":true,"parentId":"another"});
    s.plugin(event("one", &a, Some(start.clone())));
    s.plugin(event("two", &b, Some(start.clone())));
    s.begin("page");
    assert_eq!(s.active.len(), 2);
    let first_id = s.active[0].id.clone();
    let second_id = s.active[1].id.clone();
    assert_ne!(first_id, second_id);
    assert!(s.active[0].owner.is_none());
    assert_eq!(s.active[0].run(), "local");
    assert!(s.active[0].trace_id.is_none() && s.active[0].parent_id.is_none());
    assert!(
        call(
            &mut s,
            "control",
            json!({"id":first_id,"action":"stop","source":"chat"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut s,
            "report",
            json!({"id":first_id,"op":"finish","name":"spoof",
        "state":"success","source":"plugin:demo","owner":"one","kind":"demo"})
        )
        .is_err()
    );
    let result = call(
        &mut s,
        "control",
        json!({"id":first_id,"action":"stop","source":"plugin:demo"}),
    )
    .unwrap();
    assert_eq!(result["dispatched"], true);
    assert_eq!(
        first.try_recv().unwrap(),
        json!({"id":"local","action":"stop"})
    );
    assert!(second.try_recv().is_err());
    s.plugin(event("one", &a, None));
    assert_eq!(s.active[0].id, second_id);
    assert_eq!(s.failures.len(), 1);
    s.plugin(event(
        "two",
        &b,
        Some(json!({"op":"finish","id":"local","name":"任务","state":"success"})),
    ));
    assert!(s.active.is_empty());
    assert_eq!(s.recent[0].state, State::Success);
}

#[test]
fn independent_controls_and_terminal_outcomes() {
    let mut s = Service::default();
    s.begin("page");
    let a = report(&mut s, "macro", "a", "start", "running").unwrap()["taskId"].clone();
    let b = report(&mut s, "chat", "b", "start", "approval").unwrap()["taskId"].clone();
    assert_eq!(s.counts(), (1, 0));
    assert_ne!(a, b);
    assert_eq!(
        report(&mut s, "macro", "a", "start", "running").unwrap()["taskId"],
        a
    );
    assert!(report(&mut s, "macro", "a", "start", "approval").is_err());
    assert!(report(&mut s, "chat", "a", "finish", "error").is_err());
    assert!(
        call(
            &mut s,
            "control",
            json!({"source":"chat","id":b,"action":"pause","revision":2})
        )
        .is_err()
    );
    assert!(
        call(
            &mut s,
            "control",
            json!({"source":"macro","id":a,"action":"pause","revision":0})
        )
        .is_err()
    );
    let stop = json!({"source":"macro","id":a,"action":"stop","revision":1});
    assert_eq!(call(&mut s, "control", stop.clone()).unwrap()["id"], a);
    report(&mut s, "macro", "a", "update", "stopping").unwrap();
    assert!(call(&mut s, "control", stop.clone()).is_err());
    assert_eq!(s.snapshot(None)["active"][1]["state"], "approval");
    report(&mut s, "macro", "a", "finish", "success").unwrap();
    assert!(call(&mut s, "control", stop).is_err());
    assert!(report(&mut s, "macro", "a", "finish", "stopped").is_err());
    let snapshot = s.snapshot(None);
    let known = snapshot["historyRevision"].as_u64();
    report(&mut s, "chat", "b", "update", "running").unwrap();
    assert!(s.snapshot(known).get("recent").is_none());
    report(&mut s, "chat", "b", "finish", "error").unwrap();
    assert_eq!(s.snapshot(known)["failures"][0]["id"], b);
    assert_eq!(snapshot["recent"][0]["state"], "success");
    for secret in ["secret", "private", "ticket", "args", "messages"] {
        assert!(!snapshot.to_string().contains(secret));
    }
    let revision = s.revision();
    let history = s.history_revision;
    s.begin("other");
    let delta = s.changes_since(revision).unwrap();
    assert_eq!(delta.revision, revision + 1);
    assert_eq!((delta.waiting, delta.errors), (0, 0));
    assert_eq!(s.snapshot(Some(history))["recent"], json!([]));
    let revision = s.revision();
    s.begin("other");
    assert!(s.changes_since(revision).is_none());
    assert!(call(&mut s, "snapshot", Value::Null).is_err());
    assert_eq!(s.counts(), (0, 0));
    assert!(s.active.is_empty() && s.recent.is_empty());
}

#[test]
fn failures_are_independent_of_recent_history_and_owner_namespaces() {
    let mut s = Service::default();
    s.begin("page");
    for (source, id) in [("chat", "a"), ("macro", "b")] {
        report(&mut s, source, id, "start", "running").unwrap();
        report(&mut s, source, id, "finish", "error").unwrap();
    }
    for _ in 0..500 {
        report(&mut s, "timer", "tick", "activity", "skipped").unwrap();
    }
    assert_eq!(s.snapshot(None)["recent"][0]["count"], 500);
    for i in 0..55 {
        report(&mut s, "timer", &format!("tick{i}"), "activity", "skipped").unwrap();
    }
    assert_eq!(s.recent.len(), 50);
    assert_eq!(s.counts(), (0, 2));
    call(
        &mut s,
        "rename",
        json!({"source":"chat","id":"owner","name":"新标题"}),
    )
    .unwrap();
    assert_eq!(s.failures[0].name, "新标题");
    assert_eq!(s.failures[1].name, "同名");
    call(&mut s, "remove", json!({"source":"chat","id":"owner"})).unwrap();
    assert_eq!(s.counts(), (0, 1));
    let id = s.failures[0].id.clone();
    assert!(call(&mut s, "ack", json!({"id":"b","count":1})).is_err());
    assert!(call(&mut s, "ack", json!({"id":id,"count":2})).is_err());
    call(&mut s, "ack", json!({"id":id,"count":1})).unwrap();
    assert_eq!(s.counts(), (0, 0));
}

#[test]
fn page_cannot_claim_reserved_service_task_origins() {
    let mut s = Service::default();
    s.begin("page");
    for source in ["service:north", "plugin:left", "process:app"] {
        assert!(report(&mut s, source, "a", "start", "running").is_err());
    }
    assert_eq!(s.counts(), (0, 0));
    report(&mut s, "meter", "a", "start", "running").unwrap();
}
