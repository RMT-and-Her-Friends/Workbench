//! The same service, task label, job ID and business permissions do not
//! make a second client the initiator of an admitted run.
use super::*;

fn readers(home: &Home) -> Session {
    Session::install_service(home);
    let mut names = Vec::new();
    for (name, permissions) in [
        ("left", json!(["tasks.own"])),
        ("right", json!(["tasks.own", "tasks.control"])),
        ("watch", json!(["tasks.summary"])),
        ("inspect", json!(["tasks.read"])),
        ("panel", json!(["tasks.service"])),
        ("none", json!([])),
        ("page", json!(["tasks.own", "tasks.provide"])),
    ] {
        let mut ui = json!({"api":1,"permissions":permissions,"views":["titlebar"],
            "requiresServices":{"meter":1},"serviceContracts":{"meter":{"publisher":"sample.lab","contractId":"meter"}},
            "servicePermissions":{"meter":["meter.read"]},"requiredOperations":{"meter":["read"]}});
        if name == "page" {
            ui["taskSource"] = json!("page.download");
        }
        if name == "panel" {
            ui["taskSource"] = json!("sample");
            ui["taskService"] = json!("meter");
        }
        let dir = package(
            home,
            name,
            json!({"requires":{"capabilities":["services.bindings.v1","tasks.visibility.v1"]},"frontend":ui}),
        );
        fs::write(dir.join("main.js"), "export function activate(){}").unwrap();
        names.push(name);
    }
    Session::connect(home, &names)
}

impl Session {
    fn viewer(&self, name: &str) -> Value {
        let catalog = self.desk.gateway.snapshot().unwrap();
        let stamp = installation(&self.ext, name)["stamp"].clone();
        let caller = catalog.activation(name, stamp.as_str().unwrap()).unwrap();
        let mut identity = json!({"caller":name,"stamp":stamp,"callerActivation":caller.id()});
        if name == "panel" {
            let provider = catalog.serving(caller, "meter").unwrap();
            identity["providerActivation"] = json!(provider.activation.id());
        }
        identity
    }
    fn view_as(&self, identity: Value, op: &str, params: Value) -> Result<Value, String> {
        let catalog = self.desk.gateway.snapshot().unwrap();
        self.ledger.client(
            request(
                12,
                "tasks.client",
                json!({"client":identity,"op":op,"params":params}),
            ),
            &catalog,
        )
    }
    fn snapshot(&self, name: &str) -> Value {
        self.view_as(self.viewer(name), "snapshot", json!({}))
            .unwrap()
    }
}

#[test]
fn visibility_is_checked_against_the_real_initiator_bound_service_and_operation() {
    let home = home();
    let mut session = readers(&home);
    let id = session.request("start", json!({}))["taskId"].clone();
    let left = session.viewer("left");
    let right = session.viewer("right");
    let panel = session.viewer("panel");
    let source = "service:studio";
    let control = json!({"id":id,"source":source,"action":"stop"});
    for name in ["left", "panel", "inspect"] {
        let row = session.snapshot(name)["active"][0].clone();
        assert_eq!(row["id"], id);
        assert_eq!(row["runId"], "reuse");
        assert!(row.get("audience").is_none());
        assert!(
            session
                .view_as(session.viewer(name), "control", control.clone())
                .is_err()
        );
    }
    let brief = session.snapshot("watch");
    assert_eq!(brief["active"][0]["id"], id);
    assert_eq!(brief["active"][0]["canStop"], false);
    for field in [
        "runId",
        "owner",
        "traceId",
        "result",
        "timeline",
        "artifacts",
    ] {
        assert!(brief["active"][0].get(field).is_none(), "{field}");
    }
    assert!(brief.get("failures").is_none());
    assert!(
        session
            .view_as(
                session.viewer("none"),
                "snapshot",
                json!({"permissions":["tasks.read"]})
            )
            .is_err()
    );
    assert_eq!(session.snapshot("right")["active"], json!([]));
    assert!(session.view_as(right.clone(), "control", control).is_err());
    assert!(
        session
            .view_as(
                right,
                "lookup",
                json!({"source":source,"id":"reuse","taskId":id})
            )
            .is_err()
    );
    session.rejected("panel", "decide", &id);
    session.rejected("inspect", "decide", &id);
    assert_eq!(
        session.request("decide", json!({"job":id,"finish":true})),
        1
    );
    assert_eq!(session.snapshot("left")["recent"][0]["id"], id);
    assert_eq!(session.snapshot("right")["recent"], json!([]));
    assert_eq!(
        session
            .view_as(
                panel.clone(),
                "lookup",
                json!({"source":source,"id":"reuse","taskId":id})
            )
            .unwrap()["state"],
        "success"
    );
    let mut forged = panel;
    forged["providerActivation"] = json!("other");
    assert!(session.view_as(forged, "snapshot", json!({})).is_err());
    let mut retired = left;
    retired["callerActivation"] = json!("retired");
    assert!(session.view_as(retired, "snapshot", json!({})).is_err());
}

#[test]
fn a_retired_page_can_only_be_closed_by_the_bridge_for_its_original_wire() {
    let home = home();
    let session = readers(&home);
    let page = session.viewer("page");
    let report = json!({"op":"start","source":"page.download","id":"private-wire","runId":"public-run",
        "kind":"file","name":"sample","state":"running","audience":{"initiator":session.viewer("right")["callerActivation"]}});
    let id = session.view_as(page.clone(), "report", report).unwrap()["taskId"].clone();
    assert_eq!(session.snapshot("page")["active"][0]["id"], id);
    assert_eq!(session.snapshot("right")["active"], json!([]));
    let detach =
        json!({"source":"page.download","id":"private-wire","activation":page["callerActivation"]});
    assert!(
        session
            .view_as(page.clone(), "detach", detach.clone())
            .is_err()
    );
    for forged in [
        json!({"activation":"new"}),
        json!({"id":id}),
        json!({"source":"other"}),
    ] {
        let mut wrong = detach.clone();
        wrong
            .as_object_mut()
            .unwrap()
            .extend(forged.as_object().unwrap().clone());
        session
            .ledger
            .handle(request(10, "tasks.detach", wrong))
            .unwrap();
        assert_eq!(session.snapshot("page")["active"][0]["id"], id);
    }
    for _ in 0..2 {
        session
            .ledger
            .handle(request(10, "tasks.detach", detach.clone()))
            .unwrap();
    }
    let snapshot = session.snapshot("page");
    assert_eq!(snapshot["active"], json!([]));
    assert_eq!(snapshot["recent"][0]["state"], "error");
    assert_eq!(snapshot["errors"], 1);
    assert_eq!(session.snapshot("right")["errors"], 0);
    assert_eq!(session.snapshot("right")["failures"], json!([]));
    assert!(
        session
            .view_as(page, "ack", json!({"id":id,"count":1}))
            .is_err()
    );
}
