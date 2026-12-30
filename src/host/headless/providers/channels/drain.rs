//! No private callbacks in the provider. Use real stdio, public SDK task
//! admission and the same dispatch/commit paths as the desktop driver.
use super::*;
mod continuation;
use std::time::Instant;

fn action(site: &Value, action: &str, wait: Option<&Value>) -> Request {
    let mut req = request(
        880,
        "services.drain",
        json!({
            "name":site["plugin"],"stamp":site["stamp"],"service":site["name"],
            "instance":site["health"]["instance"],"activationId":site["activationId"],
            "action":action
        }),
    );
    if let Some(wait) = wait {
        req.params["waitId"] = wait.clone();
    }
    req
}

fn reply(desk: &mut Desk) -> Value {
    let until = Instant::now() + LIMIT;
    loop {
        assert!(desk.hub.poll().is_none());
        match desk.rx.recv_timeout(Duration::from_millis(10)) {
            Ok(Output::Packet(packet)) => return packet,
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < until => {}
            _ => panic!("missing reply"),
        }
    }
}

fn begin(desk: &mut Desk, site: &Value) -> Value {
    let req = action(site, "begin", None);
    assert_eq!(desk.hub.drain(&req).unwrap(), None);
    let answer = reply(desk);
    assert_eq!(answer["id"], req.id);
    assert_eq!(answer["value"]["phase"], "waiting", "{answer}");
    let wait = answer["value"]["waitId"].clone();
    assert!(wait.is_string());
    wait
}

fn wait_until(desk: &mut Desk, ledger: &mut tasks::Service, phase: &str) {
    let until = Instant::now() + LIMIT;
    loop {
        assert!(desk.hub.poll().is_none());
        while let Ok(output) = desk.rx.try_recv() {
            match output {
                Output::Task(report) => ledger.native(report),
                Output::Packet(p) => panic!("unexpected packet {p}"),
            }
        }
        let state = channel_health(desk, "measure");
        if state["drain"]["phase"] == phase {
            return;
        }
        assert!(Instant::now() < until, "{state}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn disable(site: &Value, wait: Option<&Value>) -> Request {
    let mut req = request(
        883,
        "plugins.setEnabled",
        json!({
            "name":site["plugin"],"stamp":site["stamp"],"enabled":false
        }),
    );
    if let Some(wait) = wait {
        req.params["waitId"] = wait.clone();
    }
    req
}

fn final_check(desk: &mut Desk, site: &Value, id: &Value) -> Request {
    desk.hub.prepare(disable(site, Some(id)));
    let until = Instant::now() + LIMIT;
    loop {
        if let Some((req, _holds)) = desk.hub.poll() {
            assert_eq!(req.id, 883);
            return req;
        }
        assert!(
            Instant::now() < until && desk.rx.try_recv().is_err(),
            "lost final check"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn finish(desk: &mut Desk, ext: &Extensions, site: &Value, id: &Value) {
    let req = final_check(desk, site, id);
    let retirement = desk
        .hub
        .retire(&req.params["name"], &req.params["stamp"])
        .unwrap();
    retirement
        .commit(|| ext.reload(Some(serde_json::from_value(req.params).unwrap())))
        .unwrap();
    assert!(ext.directory.snapshot().runtimes().is_empty());
    assert!(desk.hub.poll().is_none());
}

#[test]
fn two_consumers_cannot_bypass_a_wait_and_cancelling_does_not_revive_old_approvals() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "drain");
    let a = ask(&ext, "viewer", "read");
    let b = ask(&ext, "report", "read");
    let original = desk.read(a.clone());
    let other = desk.read(b.clone());
    let mut queued = b.clone();
    queued.id = 991;
    let (admission, _) = desk.gateway.admit(&mut queued).unwrap();
    let site = channel_health(&mut desk, "measure");
    assert_eq!(site["canDrain"], true, "{site}");
    let saved = fs::read(home.0.join("plugins.enabled.json")).unwrap();
    let id = begin(&mut desk, &site);
    for mut req in [a.clone(), b.clone()] {
        assert!(desk.gateway.admit(&mut req).is_err());
        assert!(
            desk.list(&req)
                .iter()
                .all(|item| item.get("drain").is_none())
        );
    }
    let mut spoof = action(&site, "cancel", Some(&id));
    spoof.params["caller"] = json!("viewer");
    assert!(desk.hub.drain(&spoof).is_err());
    assert!(desk.hub.drain(&action(&site, "begin", None)).is_err());
    assert!(desk.hub.drain(&action(&site, "extend", Some(&id))).is_err());
    assert!(
        desk.hub
            .drain(&action(&site, "prepareForce", Some(&id)))
            .is_err()
    );
    ext.reload(None).unwrap();
    assert_eq!(channel_health(&mut desk, "export")["drain"]["waitId"], id);
    for stale in [None, Some(&json!("other"))] {
        desk.hub.prepare(disable(&site, stale));
        assert!(reply(&mut desk).get("error").is_some());
    }
    desk.hub.prepare(request(886, "updates.restart", json!({})));
    assert!(reply(&mut desk).get("error").is_some());
    let cancel = action(&site, "cancel", Some(&id));
    assert!(desk.hub.drain(&cancel).unwrap().is_some());
    assert!(desk.hub.drain(&cancel).is_err());
    desk.hub.route(&queued, admission);
    let stale = reply(&mut desk);
    assert_eq!(stale["id"], 991);
    assert_eq!(stale["error"]["code"], "notDispatched", "{stale}");
    for (req, before) in [(a, original), (b, other)] {
        let after = desk.read(req);
        assert_eq!(after["pid"], before["pid"]);
        assert_eq!(after["n"], 102, "the pause was released exactly once");
    }
    assert_eq!(
        fs::read(home.0.join("plugins.enabled.json")).unwrap(),
        saved
    );
    drop(desk);
    ext.tools.shutdown();
}

#[test]
fn the_host_waits_for_terminal_admission_before_rechecking_both_channels_and_disabling() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "drain");
    let mut ledger = tasks::Service::default();
    ledger.begin("test");
    start_job(&mut desk, &mut ledger, ask(&ext, "report", "start"));
    let site = channel_health(&mut desk, "measure");
    let id = begin(&mut desk, &site);
    let before = snapshot(&mut ledger)["active"][0].clone();
    desk.hub.prepare(disable(&site, Some(&id)));
    assert!(reply(&mut desk).get("error").is_some());
    assert!(
        desk.recovery(&site, "prepare", &Value::Null)
            .get("error")
            .is_some()
    );
    stop_job(&mut ledger, &before).unwrap();
    wait_until(&mut desk, &mut ledger, "ready");
    let summary = snapshot(&mut ledger);
    assert!(summary["active"].as_array().unwrap().is_empty());
    assert_eq!(summary["recent"][0]["id"], before["id"]);
    assert_eq!(summary["recent"][0]["state"], "stopped");
    finish(&mut desk, &ext, &site, &id);
    let prefs: Value =
        serde_json::from_slice(&fs::read(home.0.join("plugins.enabled.json")).unwrap()).unwrap();
    assert_eq!(prefs["instruments"], "off");
    assert_ne!(prefs["report"], "off");
    drop(desk);
    ext.tools.shutdown();
}

#[test]
fn a_late_unconfirmed_exit_does_not_commit_disabled_preferences_or_claim_closure() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "drain");
    let mut ledger = tasks::Service::default();
    let _ = desk.read(ask(&ext, "viewer", "read"));
    let site = channel_health(&mut desk, "measure");
    let saved = fs::read(home.0.join("plugins.enabled.json")).unwrap();
    let id = begin(&mut desk, &site);
    wait_until(&mut desk, &mut ledger, "ready");
    let req = final_check(&mut desk, &site, &id);
    let retirement = desk
        .hub
        .retire(&req.params["name"], &req.params["stamp"])
        .unwrap();
    // The process failure is learned only after the last idle check.
    desk.hub.simulate_unconfirmed_exit(&site);
    let result =
        retirement.commit(|| ext.reload(Some(serde_json::from_value(req.params).unwrap())));
    assert!(
        result.is_err(),
        "must not report success after an uncertain exit"
    );
    assert_eq!(
        fs::read(home.0.join("plugins.enabled.json")).unwrap(),
        saved
    );
    wait_until(&mut desk, &mut ledger, "unconfirmed");
    desk.hub.prepare(disable(&site, Some(&id)));
    assert!(reply(&mut desk).get("error").is_some());
    assert_eq!(
        channel_health(&mut desk, "measure")["health"]["status"],
        "unconfirmed"
    );
    drop(desk);
    ext.tools.shutdown();
}

#[test]
fn refusal_or_timeout_rolls_back_every_lease_and_legacy_connections_are_never_claimed() {
    for mode in ["drain-refuse", "drain-stall", "normal"] {
        let home = home();
        let (ext, mut desk) = instrument_desk(&home, mode);
        let read = ask(&ext, "viewer", "read");
        let before = desk.read(read.clone());
        desk.read(ask(&ext, "report", "read"));
        let site = channel_health(&mut desk, "measure");
        let result = desk.hub.drain(&action(&site, "begin", None));
        if mode == "normal" {
            assert!(result.is_err());
            assert!(site.get("canDrain").is_none());
        } else {
            assert!(result.unwrap().is_none());
            let refused = reply(&mut desk);
            assert!(refused.get("error").is_some(), "{refused}");
        }
        let after = desk.read(read);
        assert_eq!(before["pid"], after["pid"]);
        assert_eq!(after["n"], if mode == "normal" { 2 } else { 102 });
        assert!(channel_health(&mut desk, "measure").get("drain").is_none());
        drop(desk);
        ext.tools.shutdown();
    }
}

#[test]
fn timeout_never_ends_work_on_its_own_and_force_requires_current_consent_and_ledger_closure() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "drain");
    let mut ledger = tasks::Service::default();
    ledger.begin("test");
    for client in ["viewer", "report"] {
        start_job(&mut desk, &mut ledger, ask(&ext, client, "start"));
    }
    let site = channel_health(&mut desk, "measure");
    let id = begin(&mut desk, &site);
    let op = |kind: &str| action(&site, kind, Some(&id));
    let force = |desk: &mut Desk| {
        let summary = desk.hub.drain(&op("prepareForce")).unwrap().unwrap();
        assert_eq!(summary["affected"].as_array().unwrap().len(), 2);
        let mut confirm = op("confirm");
        confirm.params["ticket"] = summary["ticket"].clone();
        assert!(desk.hub.recovery_reviews.lookup(&confirm).is_some());
        confirm
    };
    desk.hub.elapse_drain("instruments");
    let pending = force(&mut desk);
    let mut misuse = pending.clone();
    misuse.method = "services.recover".into();
    assert!(desk.hub.recovery_reviews.lookup(&misuse).is_none());
    desk.hub.test_page("second");
    assert!(desk.hub.drain(&pending).is_err());
    let mut reused = pending.clone();
    reused.epoch = "second".into();
    assert!(desk.hub.recovery_reviews.lookup(&reused).is_none());
    assert!(desk.hub.drain(&reused).is_err());
    let mut extend = op("extend");
    extend.epoch = "second".into();
    let next = desk.hub.drain(&extend).unwrap().unwrap();
    assert_eq!(next["timedOut"], false);
    desk.hub.test_page("test");
    assert!(desk.hub.recovery_reviews.lookup(&pending).is_none());
    assert!(desk.hub.drain(&pending).is_err());
    assert_eq!(snapshot(&mut ledger)["active"].as_array().unwrap().len(), 2);
    desk.hub.elapse_drain("instruments");
    let pending = force(&mut desk);
    let mut denied = pending.clone();
    denied.params["action"] = json!("cancelForce");
    let active = desk.hub.drain(&denied).unwrap().unwrap();
    assert_eq!(active["waitId"], id);
    assert_eq!(active["timedOut"], true);
    assert!(desk.hub.drain(&pending).is_err());
    let stale = force(&mut desk);
    let job = snapshot(&mut ledger)["active"][0].clone();
    stop_job(&mut ledger, &job).unwrap();
    while snapshot(&mut ledger)["active"].as_array().unwrap().len() == 2 {
        let Output::Task(report) = desk.rx.recv_timeout(LIMIT).unwrap() else {
            panic!("missing task")
        };
        ledger.native(report);
    }
    assert!(desk.hub.drain(&stale).is_err());
    assert_eq!(channel_health(&mut desk, "measure")["online"], true);
    let current = force(&mut desk);
    let stopped = desk.hub.drain(&current).unwrap().unwrap();
    assert_eq!(stopped["phase"], "closing");
    assert!(desk.hub.drain(&current).is_err());
    let mut held = vec![];
    for _ in 0..2 {
        let Output::Task(r) = desk.rx.recv_timeout(LIMIT).unwrap() else {
            panic!("expected disconnect")
        };
        assert!(r.data.is_none());
        held.push(r);
    }
    let limit = Instant::now() + LIMIT;
    loop {
        assert!(desk.hub.poll().is_none());
        let remaining = channel_health(&mut desk, "measure");
        if remaining["health"]["phase"] == "terminated" {
            assert!(desk.hub.poll().is_none());
            let waiting = channel_health(&mut desk, "export");
            assert_eq!(
                waiting["drain"]["phase"], "closing",
                "process exit cannot acknowledge a delayed ledger"
            );
            break;
        }
        assert!(Instant::now() < limit);
        std::thread::sleep(Duration::from_millis(10));
    }
    for r in held {
        ledger.native(r);
    }
    wait_until(&mut desk, &mut ledger, "closed");
    let history = snapshot(&mut ledger);
    assert_eq!(history["recent"].as_array().unwrap().len(), 2);
    assert_eq!(history["recent"][0]["state"], "error");
    assert_eq!(history["recent"][1]["state"], "stopped");
    finish(&mut desk, &ext, &site, &id);
    drop(desk);
    ext.tools.shutdown();
}
