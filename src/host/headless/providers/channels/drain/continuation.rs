//! A third-party service has two identical readers. A published task ID
//! must not let the other reader answer its business question.
use super::*;
mod handover;
mod visibility;

const EXPORT: &str = r#"
import {serve} from './service.mjs'
await serve('meter',1,ctx=>{
    const jobs=new Map()
    let decisions=0
    ctx.on('drain',()=>true)
    ctx.register('read',()=>decisions)
    for(const op of ['start','preview'])ctx.register(op,async(_,{admitTask})=>{
        const job=await admitTask({id:'reuse',name:'Pending',stop(){}})
        jobs.set(job.taskId,job)
        return {taskId:job.taskId}
    })
    for(const op of ['decide','accept','publish'])ctx.register(op,({job,finish=false},{task})=>{
        if(!task||task.taskId!==job||task.id!=='reuse')throw Error('not the original task')
        if(finish)jobs.get(job).finish()
        return ++decisions
    })
})
"#;

struct Session {
    ext: Arc<Extensions>,
    desk: Desk,
    ledger: tasks::Registry,
}

impl Session {
    fn open(home: &Home) -> Self {
        Self::install_service(home);
        for name in ["left", "right"] {
            install_reader(home, name, 1);
        }
        Self::connect(home, &["left", "right"])
    }

    fn install_service(home: &Home) {
        let follow = |group: &str| {
            json!({"write":true, "task":{"continues":group,"field":"job"},
            "params":{"type":"object","required":["job"],"properties":{"job":{"type":"string"},"finish":{"type":"boolean"}}}})
        };
        let mut extra = follow("export");
        extra["requires"] = json!(["meter.publish"]);
        let mut unavailable = follow("export");
        unavailable["optional"] = json!(true);
        let dir = package(
            home,
            "studio",
            json!({
                "requires":{"runtime":{"node":">=22"},"capabilities":[
                    "services.bindings.v1","tasks.admission.v1","services.drain.v1","tasks.continuation.v1"]},
                "runtimeService":{"api":1,"provides":{"meter":1},"script":"server.mjs","taskSource":"sample",
                    "contract":{"publisher":"sample.lab","contractId":"meter","requires":["meter.read"],"drain":true,
                        "operations":{"read":{},"start":{"task":{"opens":"export"}},"preview":{"task":{"opens":"preview"}},
                        "decide":follow("export"),"accept":follow("preview"),"publish":extra,"archive":unavailable}}}
            }),
        );
        fs::write(
            dir.join("service.mjs"),
            include_str!("../../../../../../sdk/service.mjs"),
        )
        .unwrap();
        fs::write(dir.join("server.mjs"), EXPORT).unwrap();
    }
    fn connect(home: &Home, readers: &[&str]) -> Self {
        let ext = Extensions::open(&home.0, Default::default(), |_| {});
        enable(&ext, "studio");
        for &name in readers {
            let proposal = propose(&ext, name, Value::Null, installation(&ext, "studio")).unwrap();
            ext.select_provider(*proposal).unwrap();
            enable(&ext, name);
        }
        let ledger = tasks::Registry::default();
        let desk = Desk::with_tasks(&ext, home, ledger.clone());
        ledger.begin("test");
        Self { ext, desk, ledger }
    }
    fn call(&self, who: &str, operation: &str, params: Value) -> Request {
        let mut req = reader(&self.ext, who, 1);
        req.params["operation"] = json!(operation);
        req.params["params"] = params;
        req
    }
    fn request(&mut self, op: &str, params: Value) -> Value {
        let req = self.call("left", op, params);
        let id = submit(&mut self.desk, req);
        loop {
            match self.desk.rx.recv_timeout(LIMIT).unwrap() {
                Output::Task(report) => self.ledger.native(report),
                Output::Packet(packet) => {
                    assert_eq!(packet["id"], id);
                    assert!(packet.get("error").is_none(), "{packet}");
                    return packet["value"].clone();
                }
            }
        }
    }
    fn rejected(&self, who: &str, op: &str, id: &Value) {
        let mut req = self.call(who, op, json!({"job":id,"finish":true}));
        assert!(
            self.desk.gateway.admit(&mut req).is_err(),
            "{who} must not gain {op}"
        );
    }
}

#[test]
fn only_the_original_consumer_and_group_may_complete_a_job_during_the_wait() {
    let home = home();
    let mut session = Session::open(&home);
    let id = session.request("start", json!({}))["taskId"].clone();
    assert!(id.is_string());
    session.rejected("right", "decide", &id);
    session.rejected("left", "accept", &id);
    session.rejected("left", "publish", &id);
    session.rejected("left", "archive", &id);
    let mut invalid = session.call("left", "decide", json!({"job":id,"finish":"yes"}));
    assert!(session.desk.gateway.admit(&mut invalid).is_err());
    session.rejected("left", "decide", &json!("reuse"));
    let site = session.desk.diagnostic("studio");
    let wait = begin(&mut session.desk, &site);
    session.rejected("left", "start", &id);
    session.rejected("right", "decide", &id);
    let mut before = session.call("left", "decide", json!({"job":id}));
    before.id = 121;
    let (admission, _) = session.desk.gateway.admit(&mut before).unwrap();
    // A plain refresh preserves the original activation. A follow-up can
    // finish but cannot be replayed after its admission has been released.
    session.ext.reload(None).unwrap();
    assert_eq!(
        session.request("decide", json!({"job":id,"finish":true})),
        1
    );
    session.rejected("left", "decide", &id);
    session.desk.hub.route(&before, admission);
    let denied = reply(&mut session.desk);
    assert_eq!(denied["error"]["code"], "notDispatched", "{denied}");
    let snapshot = session
        .ledger
        .handle(request(92, "tasks.snapshot", json!({})))
        .unwrap();
    assert_eq!(snapshot["recent"][0]["id"], id);
    assert_eq!(snapshot["recent"][0]["state"], "success");
    assert!(!snapshot.to_string().contains("fromCall"));
    session
        .desk
        .hub
        .drain(&action(&site, "cancel", Some(&wait)))
        .unwrap();
    let second = session.request("start", json!({}))["taskId"].clone();
    assert_ne!(id, second);
    session.rejected("left", "decide", &id);
    assert_eq!(
        session.request("decide", json!({"job":second,"finish":true})),
        2
    );
    assert_eq!(session.request("read", json!({})), 2);
    drop(session.desk);
    session.ext.tools.shutdown();
}

#[test]
fn re_enabling_the_same_consumer_does_not_inherit_interaction_rights() {
    let home = home();
    let mut session = Session::open(&home);
    let id = session.request("start", json!({}))["taskId"].clone();
    let mut queued = session.call("left", "decide", json!({"job":id,"finish":true}));
    let (admission, _) = session.desk.gateway.admit(&mut queued).unwrap();
    toggle(&session.ext, "left", false);
    toggle(&session.ext, "left", true);
    session.rejected("left", "decide", &id);
    session.desk.hub.route(&queued, admission);
    let denied = reply(&mut session.desk);
    assert_eq!(denied["error"]["code"], "notDispatched");
    assert_eq!(session.request("read", json!({})), 0);
    let snapshot = session
        .ledger
        .handle(request(92, "tasks.snapshot", json!({})))
        .unwrap();
    let row = &snapshot["active"][0];
    assert_eq!(row["id"], id);
    let response = session
        .ledger
        .handle(request(
            93,
            "tasks.control",
            json!({
        "id":id,"revision":row["revision"],"source":row["source"],"action":"stop"}),
        ))
        .unwrap();
    assert_eq!(response["dispatched"], true);
    loop {
        let Output::Task(report) = session.desk.rx.recv_timeout(LIMIT).unwrap() else {
            panic!("missing task report")
        };
        session.ledger.native(report);
        let latest = session
            .ledger
            .handle(request(94, "tasks.snapshot", json!({})))
            .unwrap();
        if latest["active"].as_array().unwrap().is_empty() {
            assert_eq!(latest["recent"][0]["state"], "stopped");
            break;
        }
    }
    drop(session.desk);
    session.ext.tools.shutdown();
}

#[test]
fn a_task_cannot_start_if_its_caller_was_replaced_while_registration_was_queued() {
    let home = home();
    let mut session = Session::open(&home);
    let start = session.call("left", "start", json!({}));
    let id = submit(&mut session.desk, start);
    let Output::Task(report) = session.desk.rx.recv_timeout(LIMIT).unwrap() else {
        panic!("missing registration")
    };
    assert!(report.data.as_ref().unwrap()["fromCall"].is_u64());
    toggle(&session.ext, "left", false);
    toggle(&session.ext, "left", true);
    session.ledger.native(report);
    loop {
        match session.desk.rx.recv_timeout(LIMIT).unwrap() {
            Output::Task(r) => session.ledger.native(r),
            Output::Packet(reply) => {
                assert_eq!(reply["id"], id);
                assert!(
                    reply.get("error").is_some(),
                    "registration from the old caller started work"
                );
                break;
            }
        }
    }
    let state = session
        .ledger
        .handle(request(1, "tasks.snapshot", json!({})))
        .unwrap();
    assert!(state["active"].as_array().unwrap().is_empty());
    assert!(state["recent"].as_array().unwrap().is_empty());
    drop(session.desk);
    session.ext.tools.shutdown();
}

#[test]
fn cancelling_a_wait_discards_a_queued_decision_without_revoking_the_live_task() {
    let home = home();
    let mut session = Session::open(&home);
    let id = session.request("start", json!({}))["taskId"].clone();
    let site = session.desk.diagnostic("studio");
    let wait = begin(&mut session.desk, &site);
    let mut queued = session.call("left", "decide", json!({"job":id,"finish":true}));
    let (admission, _) = session.desk.gateway.admit(&mut queued).unwrap();
    session
        .desk
        .hub
        .drain(&action(&site, "cancel", Some(&wait)))
        .unwrap();
    let later = begin(&mut session.desk, &site);
    assert_ne!(wait, later);
    session.desk.hub.route(&queued, admission);
    assert_eq!(reply(&mut session.desk)["error"]["code"], "notDispatched");
    assert_eq!(
        session.request("decide", json!({"job":id,"finish":true})),
        1
    );
    session
        .desk
        .hub
        .drain(&action(&site, "cancel", Some(&later)))
        .unwrap();
    drop(session.desk);
    session.ext.tools.shutdown();
}
