use super::*;
use std::time::{Duration, Instant};

fn guarded(n: u64) -> Value {
    let mut request = reservation(n);
    request["indicator"] = json!(true);
    request
}

#[test]
fn only_a_visible_entry_can_release_the_original_registration() {
    let mut s = begin();
    let p = Producer::new("a", "sample");
    p.event(&mut s, guarded(1));
    let id = s.active[0].id.clone();
    assert!(p.rx.try_recv().is_err());
    let query = json!({"id":1,"runId":"1","query":true});
    p.event(&mut s, query.clone());
    p.event(&mut s, guarded(1));
    p.event(&mut s, json!({"id":1,"runId":"1","state":"running"}));
    assert_eq!(s.active[0].state, State::Queued);
    let now = Instant::now();
    s.shown("one", &["unrelated"], now);
    assert!(p.rx.try_recv().is_err());
    s.shown("one", &[&id], now);
    let approved = p.rx.try_recv().unwrap()["taskAdmission"].clone();
    assert_eq!(approved, json!({"request":1,"state":"active","taskId":id}));
    assert_eq!(receipt(&p, &mut s, query), approved);
    assert_eq!(receipt(&p, &mut s, reservation(1))["state"], "rejected");
    p.event(
        &mut s,
        json!({"id":1,"runId":"1","state":"running","indicator":false}),
    );
    assert!(s.active[0].indicator);
    s.shown("two", &[&id], now);
    s.shown("one", &[], now);
    assert!(p.rx.try_recv().is_err());
    p.start(&mut s, "independent");
    s.shown("two", &[], now);
    assert_eq!(p.rx.try_recv().unwrap(), json!({"run":1,"control":"stop"}));
    assert_eq!(s.active[0].state, State::Stopping);
    assert_eq!(s.active[1].state, State::Running);
    assert!(s.recent.is_empty());
    s.shown("one", &[&id], now);
    s.check_indicators(now + Duration::from_secs(10));
    assert!(p.rx.try_recv().is_err());
    p.event(&mut s, json!({"id":1,"runId":"1","state":"stopped"}));
    assert_eq!(s.active.len(), 1);
    assert_eq!(s.recent[0].state, State::Stopped);
}

#[test]
fn missing_first_display_or_early_stop_rejects_before_effects() {
    for stop_now in [false, true] {
        let mut s = begin();
        let p = Producer::new("a", "sample");
        p.event(&mut s, guarded(1));
        let row = s.snapshot(None)["active"][0].clone();
        assert!(p.rx.try_recv().is_err());
        if stop_now {
            call(&mut s, "control", stop(&row)).unwrap();
        }
        let late = Instant::now() + Duration::from_secs(20);
        s.shown("one", &[row["id"].as_str().unwrap()], late);
        assert_eq!(
            p.rx.try_recv().unwrap()["taskAdmission"]["state"],
            "rejected"
        );
        assert_eq!(receipt(&p, &mut s, guarded(1))["state"], "terminal");
        assert!(s.active.is_empty());
        assert_eq!(s.recent.len(), 1);
        assert_eq!(s.recent[0].state, State::Stopped);
    }
}

#[test]
fn proof_expires_per_row_even_if_the_window_keeps_answering() {
    let mut s = begin();
    let p = Producer::new("a", "sample");
    for n in 1..=2 {
        p.event(&mut s, guarded(n));
    }
    let a = s.active[0].id.clone();
    let b = s.active[1].id.clone();
    let t = Instant::now();
    s.shown("one", &[&a, &b], t);
    for _ in 0..2 {
        assert_eq!(p.rx.try_recv().unwrap()["taskAdmission"]["state"], "active");
    }
    s.shown("one", &[&a], t);
    assert_eq!(p.rx.try_recv().unwrap(), json!({"run":2,"control":"stop"}));
    s.check_indicators(t + Duration::from_secs(20));
    assert_eq!(p.rx.try_recv().unwrap(), json!({"run":1,"control":"stop"}));
    assert!(s.active.iter().all(|t| t.state == State::Stopping));
}

#[test]
fn one_way_producers_cannot_create_a_display_requirement() {
    let mut s = begin();
    let p = Producer::new("one", "sample");
    let mut start = guarded(1);
    start["id"] = json!("uncertain");
    p.event(&mut s, start);
    assert!(s.active.is_empty());
    p.start(&mut s, "plain");
    p.event(&mut s, json!({"id":"plain","indicator":true}));
    assert!(!s.active[0].indicator);
}

#[test]
fn no_desktop_events_are_needed_to_expire_the_first_display() {
    let ledger = Registry::default();
    let p = Producer::new("reader", "transfer");
    let mut initial = guarded(1);
    initial["source"] = json!(p.source);
    ledger.native(crate::services::Report {
        instance: p.instance.into(),
        channel: p.tx.clone().into(),
        data: Some(initial),
    });
    let result =
        p.rx.recv_timeout(Duration::from_secs(7))
            .expect("independent watchdog");
    assert_eq!(result["taskAdmission"]["state"], "rejected");
    let snap = ledger
        .handle(crate::host::Request {
            epoch: String::new(),
            id: 0,
            method: "tasks.snapshot".into(),
            params: json!({}),
        })
        .unwrap();
    assert_eq!(snap["active"], json!([]));
    assert_eq!(snap["recent"][0]["state"], "stopped");
}
