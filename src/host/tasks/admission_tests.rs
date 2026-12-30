use super::*;
use std::sync::mpsc::{self, Receiver, SyncSender};

mod indicator;

struct Producer {
    instance: &'static str,
    source: &'static str,
    tx: SyncSender<Value>,
    rx: Receiver<Value>,
}

impl Producer {
    fn new(instance: &'static str, source: &'static str) -> Self {
        let (tx, rx) = mpsc::sync_channel(8);
        Self {
            instance,
            source,
            tx,
            rx,
        }
    }
    fn event(&self, tasks: &mut Service, mut data: Value) {
        if !data.is_null() {
            data["source"] = json!(self.source);
        }
        tasks.native(crate::services::Report {
            instance: self.instance.into(),
            channel: self.tx.clone().into(),
            data: (!data.is_null()).then_some(data),
        });
    }
    fn start(&self, tasks: &mut Service, id: &str) {
        self.event(tasks, json!({"id":id, "start":true, "name":"worker", "kind":"test", "state":"running", "canStop":true, "canPause":true}));
    }
    fn finish(&self, tasks: &mut Service, id: &str) {
        self.event(tasks, json!({"id":id, "state":"success"}));
    }
}

fn begin() -> Service {
    let mut s = Service::default();
    s.begin("view");
    s
}
fn call(s: &mut Service, method: &str, params: Value) -> Result<Value, String> {
    s.handle(crate::host::Request {
        epoch: "view".into(),
        id: 9,
        method: format!("tasks.{method}"),
        params,
    })
}
fn stop(t: &Value) -> Value {
    json!({"id":t["id"], "source":t["source"], "action":"stop", "revision":t["revision"]})
}

#[test]
fn identical_local_ids_are_independently_admitted_updated_and_controlled() {
    let mut s = begin();
    let a = Producer::new("one", "alpha");
    let b = Producer::new("two", "beta");
    a.start(&mut s, "1");
    b.start(&mut s, "1");
    let active = s.snapshot(None)["active"].clone();
    assert_eq!(active.as_array().unwrap().len(), 2);
    assert_ne!(active[0]["id"], active[1]["id"]);
    for row in active.as_array().unwrap() {
        assert_eq!(row["runId"], "1");
        assert_ne!(row["id"], "1");
        let lookup = call(&mut s, "lookup", json!({"source":row["source"],"id":"1"})).unwrap();
        assert_eq!(lookup["taskId"], row["id"]);
        assert_eq!(lookup["state"], "running");
    }
    a.event(&mut s, json!({"id":"1","step":3,"sequence":9}));
    b.event(&mut s, json!({"id":"1","step":4,"sequence":1}));
    a.event(&mut s, json!({"id":"1","step":9,"sequence":8}));
    assert_eq!(s.snapshot(None)["active"][0]["step"], 3);
    assert_eq!(s.snapshot(None)["active"][1]["step"], 4);
    assert!(
        call(
            &mut s,
            "control",
            json!({"id":"1","source":"alpha","action":"stop"})
        )
        .is_err()
    );
    assert!(
        call(
            &mut s,
            "control",
            json!({"id":active[0]["id"],"source":"beta","action":"stop"})
        )
        .is_err()
    );
    assert!(call(&mut s,"control",json!({"id":active[0]["id"],"source":"alpha","action":"pause","revision":active[0]["revision"]})).is_err());
    call(&mut s, "control", stop(&active[0])).unwrap();
    assert_eq!(
        a.rx.try_recv().unwrap(),
        json!({"run":"1","control":"stop"})
    );
    assert!(b.rx.try_recv().is_err());
    a.event(&mut s, Value::Null);
    b.finish(&mut s, "1");
    let state = s.snapshot(None);
    assert!(s.active.is_empty());
    assert_eq!(state["recent"][0]["id"], active[1]["id"]);
    assert_eq!(state["recent"][0]["state"], "success");
    assert_eq!(state["failures"][0]["id"], active[0]["id"]);
}

#[test]
fn stale_controls_never_target_reused_numbers_even_after_history_eviction() {
    for count in [0, HISTORY] {
        let mut s = begin();
        let a = Producer::new("old", "alpha");
        let b = Producer::new("new", "alpha");
        a.start(&mut s, "1");
        let old = s.snapshot(None)["active"][0].clone();
        a.finish(&mut s, "1");
        for n in 0..count {
            let id = format!("roll{n}");
            b.start(&mut s, &id);
            b.finish(&mut s, &id);
        }
        b.start(&mut s, "1");
        let current = s.snapshot(None)["active"][0].clone();
        assert!(current.is_object());
        assert_ne!(old["id"], current["id"]);
        a.event(&mut s, json!({"id":"1","state":"stopped"}));
        assert!(call(&mut s, "control", stop(&old)).is_err());
        assert!(a.rx.try_recv().is_err() && b.rx.try_recv().is_err());
        let original = call(
            &mut s,
            "lookup",
            json!({"source":"alpha","taskId":old["id"]}),
        )
        .unwrap();
        if count == 0 {
            assert_eq!(original["state"], "success");
        } else {
            assert!(original.is_null());
        }
        call(&mut s, "control", stop(&current)).unwrap();
        assert_eq!(b.rx.try_recv().unwrap()["run"], "1");
    }
}

#[test]
fn transport_handles_stay_private_and_late_commands_cannot_cross_executions() {
    let mut s = begin();
    let p = Producer::new("same", "alpha");
    let start = |wire: &str| json!({"id":wire,"runId":"1","start":true,"state":"running","canStop":true,"source":"alpha","name":"job","kind":"test"});
    p.event(&mut s, start("wire-a"));
    let first = s.snapshot(None)["active"][0].clone();
    assert_ne!(first["id"], "wire-a");
    call(&mut s, "control", stop(&first)).unwrap();
    p.finish(&mut s, "wire-a");
    p.event(&mut s, start("wire-b"));
    p.event(&mut s, json!({"id":"wire-a","state":"error"}));
    let current = s.snapshot(None)["active"][0].clone();
    assert_eq!(current["runId"], "1");
    assert_ne!(first["id"], current["id"]);
    assert!(!s.snapshot(None).to_string().contains("wire-"));
    assert_eq!(p.rx.try_recv().unwrap()["run"], "wire-a");
    assert!(
        call(&mut s, "lookup", json!({"source":"alpha","id":"1"}))
            .unwrap()
            .is_null()
    );
    call(&mut s, "control", stop(&current)).unwrap();
    assert_eq!(p.rx.try_recv().unwrap()["run"], "wire-b");
}

fn reservation(number: u64) -> Value {
    json!({"id":number,"runId":"1","start":true,
        "name":"sample","kind":"test","state":"queued","canStop":true})
}
fn receipt(p: &Producer, s: &mut Service, event: Value) -> Value {
    let request = event["id"].clone();
    p.event(s, event);
    let reply =
        p.rx.try_recv()
            .expect("registration must produce a receipt");
    assert_eq!(reply["taskAdmission"]["request"], request);
    reply["taskAdmission"].clone()
}
#[test]
fn identical_registration_returns_the_original_receipt_and_conflicts_cannot_change_it() {
    let mut s = begin();
    let p = Producer::new("conn", "sample");
    let mut first = reservation(1);
    let accepted = receipt(&p, &mut s, first.clone());
    assert_eq!(accepted["state"], "active");
    assert!(accepted["taskId"].is_string());
    let rev = s.revision();
    assert_eq!(receipt(&p, &mut s, first.clone()), accepted);
    first["name"] = json!("different");
    assert_eq!(receipt(&p, &mut s, first)["state"], "rejected");
    let query = json!({"id":1,"runId":"1","query":true});
    assert_eq!(receipt(&p, &mut s, query.clone()), accepted);
    assert_eq!(s.revision(), rev);
    let peer = Producer::new("other", "sample");
    assert_eq!(receipt(&peer, &mut s, query.clone())["state"], "unknown");
    assert_eq!(s.active.len(), 1);
    let row = s.snapshot(None)["active"][0].clone();
    call(&mut s, "control", stop(&row)).unwrap();
    assert_eq!(p.rx.try_recv().unwrap()["run"], 1);
    assert_eq!(receipt(&p, &mut s, query.clone())["state"], "stopping");
    p.event(&mut s, json!({"id":1,"runId":"1","state":"stopped"}));
    let done = receipt(&p, &mut s, query);
    assert_eq!(done["state"], "terminal");
    assert_eq!(done["taskId"], accepted["taskId"]);
    assert_eq!(receipt(&p, &mut s, reservation(1)), done);
    assert!(s.active.is_empty());
    assert_eq!(s.recent.len(), 1);
}

#[test]
fn queries_verify_the_original_run_and_a_rejected_start_is_never_recycled() {
    let mut s = begin();
    let p = Producer::new("conn", "sample");
    let first = receipt(&p, &mut s, reservation(1));
    assert_eq!(first["state"], "active");
    let wrong = json!({"id":1,"runId":"other","query":true});
    for state in ["active", "terminal"] {
        assert_eq!(
            receipt(&p, &mut s, wrong.clone()),
            json!({"request":1,"state":"rejected"})
        );
        let found = receipt(&p, &mut s, json!({"id":1,"runId":"1","query":true}));
        assert_eq!(found["state"], state);
        assert_eq!(found["taskId"], first["taskId"]);
        p.event(&mut s, json!({"id":1,"runId":"1","state":"success"}));
    }
    let mut invalid = reservation(2);
    invalid["canStop"] = json!(false);
    assert_eq!(receipt(&p, &mut s, invalid)["state"], "rejected");
    assert_eq!(receipt(&p, &mut s, reservation(2))["state"], "rejected");
    assert!(s.active.is_empty());
    assert_eq!(receipt(&p, &mut s, reservation(3))["state"], "active");
}

#[test]
fn compacted_registration_cannot_be_replayed_or_replaced_with_a_legacy_frame() {
    let mut s = begin();
    let p = Producer::new("conn", "sample");
    for n in 1..=150 {
        assert_eq!(receipt(&p, &mut s, reservation(n))["state"], "active");
        p.event(&mut s, json!({"id":n,"runId":"1","state":"success"}));
    }
    let rev = s.revision();
    let query = json!({"id":1,"runId":"1","query":true});
    assert_eq!(receipt(&p, &mut s, query)["state"], "unknown");
    assert_ne!(receipt(&p, &mut s, reservation(1))["state"], "active");
    p.finish(&mut s, "1");
    assert!(s.active.is_empty());
    assert_eq!(s.revision(), rev);
    assert_eq!(receipt(&p, &mut s, reservation(151))["state"], "active");
    p.finish(&mut s, "151");
    assert_eq!(s.active.len(), 1);
    p.event(&mut s, Value::Null);
    assert!(s.active.is_empty());
    assert_eq!(s.failures.len(), 1);
}

#[test]
fn numeric_and_textual_addresses_do_not_share_a_control_destination() {
    let mut s = begin();
    let p = Producer::new("one", "sample");
    p.start(&mut s, "1");
    p.start(&mut s, "admit/1");
    let admitted = receipt(&p, &mut s, reservation(1));
    let active = s.snapshot(None)["active"].clone();
    assert_eq!(active.as_array().unwrap().len(), 3);
    assert_eq!(admitted["taskId"], active[2]["id"]);
    for (i, expected) in [json!("1"), json!("admit/1"), json!(1)]
        .into_iter()
        .enumerate()
    {
        call(&mut s, "control", stop(&active[i])).unwrap();
        assert_eq!(p.rx.try_recv().unwrap()["run"], expected);
    }
}

#[test]
fn a_retired_plugin_cannot_publish_a_late_start_or_borrow_a_new_channel() {
    let mut s = begin();
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    drop(rx);
    s.plugin(crate::mcp::tasks::Report {
        plugin: "transfer".into(),
        instance: "retired".into(),
        control: tx.downgrade(),
        data: Some(json!({"id":"a","op":"start","state":"running","name":"late","canStop":true})),
    });
    assert!(s.active.is_empty());
    assert_eq!(s.revision(), 0);
}

#[test]
fn missing_visible_identity_cannot_reserve_a_controllable_task() {
    let mut s = begin();
    let p = Producer::new("conn", "sample");
    for (n, field) in [(1, "name"), (2, "kind")] {
        let mut request = reservation(n);
        request[field] = json!("  ");
        assert_eq!(receipt(&p, &mut s, request)["state"], "rejected");
        assert_eq!(receipt(&p, &mut s, reservation(n))["state"], "rejected");
    }
    assert!(s.active.is_empty());
}

#[test]
fn task_numbers_cannot_attach_an_invented_service_call_or_relabel_an_existing_receipt() {
    let mut s = begin();
    let p = Producer::new("conn", "sample");
    let mut claimed = reservation(1);
    claimed["fromCall"] = json!(17);
    assert_eq!(receipt(&p, &mut s, claimed)["state"], "rejected");
    assert_eq!(receipt(&p, &mut s, reservation(1))["state"], "rejected");
    let accepted = receipt(&p, &mut s, reservation(2));
    assert_eq!(accepted["state"], "active");
    let mut changed = reservation(2);
    changed["fromCall"] = json!(18);
    assert_eq!(receipt(&p, &mut s, changed)["state"], "rejected");
    assert_eq!(receipt(&p, &mut s, reservation(2)), accepted);
    assert_eq!(s.active.len(), 1);
}
