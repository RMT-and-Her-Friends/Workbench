//! Two contracts in one installed package. Both local task and operation
//! names deliberately collide, and one consumer has a narrower grant.
use super::*;
mod drain;

const INSTRUMENTS: &str = r#"
import {serveChannels} from './service.mjs'
let paused
const firstHold=new Promise(resolve=>{paused=resolve})
function ability(version,mode){
    return {version,activate(ctx){
        let serial=0
        if(mode==="missing")return
        if(mode==="stall")return new Promise(()=>{})
        if("MODE".startsWith("drain"))ctx.on('drain',({signal})=>{
            signal.addEventListener('abort',()=>{serial+=100},{once:true})
            if(ctx.id==="measure")paused()
            if(mode==="drain-stall")return new Promise(()=>{})
            if(mode==="drain-refuse")return firstHold.then(()=>false)
            return true
        })
        ctx.register('read',()=>({id:ctx.id,n:++serial,pid:process.pid}))
        ctx.register('save',()=>{
            if(mode!=="deferred")process.exit(23)
            ctx.tasks.start({id:'late',name:'deferred'}).finish()
            return true
        })
        ctx.register('start',async (_,{signal})=>{
            const task=await ctx.tasks.admit({id:'same',name:ctx.id,stop(){}},{signal})
            task.update({state:'running'})
            return {pid:process.pid,id:task.id,taskId:task.taskId}
        })
    }}
}
await serveChannels({measure:ability(1),export:ability(2,"MODE")})
"#;

fn instruments(home: &Home, mode: &str) {
    let channel = |id: &str| {
        let mut spec = json!({"taskSource":"shared",
        "contract":{"publisher":"sample.lab","contractId":id,"toolSets":{"browse":"interactive"},"requires":[format!("{id}.read")],
            "operations":{"read":{"result":{"type":"object","required":["pid","n","id"],
                "properties":{"pid":{"type":"integer"},"n":{"type":"integer"},"id":{"type":"string"}}}},
                "start":{},"save":{"write":true}}}});
        if mode.starts_with("drain") {
            spec["contract"]["drain"] = json!(true);
        }
        spec
    };
    let dir = package(
        home,
        "instruments",
        json!({
            "requires":{"runtime":{"node":">=22"},"capabilities":["services.bindings.v1","services.channels.v1","tasks.admission.v1","services.drain.v1"]},
            "runtimeService":{"api":1,"script":"server.mjs","provides":{"measure":1,"export":2},
                "channels":{"measure":channel("measure"),"export":channel("export")}}
        }),
    );
    fs::write(
        dir.join("service.mjs"),
        include_str!("../../../../sdk/service.mjs"),
    )
    .unwrap();
    fs::write(dir.join("server.mjs"), INSTRUMENTS.replace("MODE", mode)).unwrap();
    for (client, permit) in [("viewer", "measure.read"), ("report", "export.read")] {
        let dir = package(
            home,
            client,
            json!({
                "requires":{"capabilities":["services.bindings.v1"]},
                "frontend":{"api":1,"permissions":["tools.catalog"],"views":["titlebar"],
                    "uses":{"measure":1,"export":2},
                    "serviceContracts":{"measure":{"publisher":"sample.lab","contractId":"measure"},
                        "export":{"publisher":"sample.lab","contractId":"export"}},
                    "servicePermissions":{"measure":[permit],"export":[permit]}}
            }),
        );
        fs::write(dir.join("main.js"), "export function activate(){}").unwrap();
    }
}

fn instrument_desk(home: &Home, mode: &str) -> (Arc<Extensions>, Desk) {
    instruments(home, mode);
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    let stamp = enable(&ext, "instruments");
    assert_eq!(ext.directory.snapshot().runtimes().len(), 2);
    for (client, allowed, denied) in [
        ("viewer", "measure", "export"),
        ("report", "export", "measure"),
    ] {
        let select = |service: &str| {
            Proposal::prepare(
                &ext.directory.snapshot(),
                &json!({
                    "consumer":client,"stamp":installation(&ext,client)["stamp"],"service":service,
                    "previous":null,"provider":{"plugin":"instruments","stamp":stamp}
                }),
            )
        };
        assert!(select(denied).is_err());
        ext.select_provider(*select(allowed).unwrap()).unwrap();
        enable(&ext, client);
    }
    let desk = Desk::open(&ext, home);
    (ext, desk)
}

fn ask(ext: &Extensions, name: &str, op: &str) -> Request {
    let (scope, version) = if name == "viewer" {
        ("measure", 1)
    } else {
        ("export", 2)
    };
    request(
        0,
        "services.call",
        json!({"caller":name,"stamp":installation(ext,name)["stamp"],
        "service":scope,"version":version,"operation":op,"params":{}}),
    )
}

#[test]
fn independent_registrations_use_one_process_and_keep_separate_method_grants() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "normal");
    let first = ask(&ext, "viewer", "read");
    let second = ask(&ext, "report", "read");
    assert_eq!(desk.list(&first).len(), 1);
    assert_eq!(desk.list(&second).len(), 1);
    let a = desk.read(first.clone());
    let b = desk.read(second.clone());
    assert_eq!(a["pid"], b["pid"]);
    assert_eq!(a["id"], "measure");
    assert_eq!(b["id"], "export");
    assert_eq!(a["n"], 1);
    assert_eq!(b["n"], 1);
    ext.reload(None).unwrap();
    assert_eq!(desk.read(first)["n"], 2);
    assert_eq!(desk.read(second)["n"], 2);
    drop(desk);
    ext.tools.shutdown();
}

#[test]
fn one_rejected_registration_does_not_close_the_other_channel() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "missing");
    let first = ask(&ext, "viewer", "read");
    let second = ask(&ext, "report", "read");
    let start = desk.read(first.clone());
    let failure = desk.issue(second.clone());
    assert!(failure.get("error").is_some(), "{failure}");
    assert_eq!(desk.list(&second)[0]["registration"], "rejected");
    let next = desk.read(first);
    assert_eq!(next["pid"], start["pid"]);
    assert_eq!(next["n"], 2);
    drop(desk);
    ext.tools.shutdown();
}

fn submit(desk: &mut Desk, mut req: Request) -> u64 {
    desk.seq += 1;
    req.id = desk.seq;
    let (grant, _) = desk.gateway.admit(&mut req).unwrap();
    desk.hub.route(&req, grant);
    req.id
}

#[test]
fn a_stalled_registration_cannot_hold_a_ready_sibling_or_consume_its_request() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "stall");
    let stalled = ask(&ext, "report", "save");
    let pending = submit(&mut desk, stalled.clone());
    let healthy = ask(&ext, "viewer", "read");
    let first = desk.read(healthy.clone());
    let Output::Packet(reply) = desk.rx.recv_timeout(LIMIT).unwrap() else {
        panic!("no reply")
    };
    assert_eq!(reply["id"], pending);
    assert_eq!(reply["error"]["code"], "notDispatched", "{reply}");
    assert_eq!(desk.list(&stalled)[0]["registration"], "rejected");
    let second = desk.read(healthy);
    assert_eq!(first["pid"], second["pid"]);
    assert_eq!(second["n"], 2);
    drop(desk);
    ext.tools.shutdown();
}

fn start_job(desk: &mut Desk, ledger: &mut tasks::Service, req: Request) -> Value {
    let expected = submit(desk, req);
    loop {
        match desk.rx.recv_timeout(LIMIT).unwrap() {
            Output::Task(report) => ledger.native(report),
            Output::Packet(reply) => {
                assert_eq!(reply["id"], expected);
                assert!(reply["value"]["taskId"].is_string(), "{reply}");
                return reply["value"].clone();
            }
        }
    }
}

fn snapshot(ledger: &mut tasks::Service) -> Value {
    ledger
        .handle(request(99, "tasks.snapshot", json!({})))
        .unwrap()
}

fn stop_job(ledger: &mut tasks::Service, row: &Value) -> Result<Value, String> {
    ledger.handle(request(
        100,
        "tasks.control",
        json!({"id":row["id"],"revision":row["revision"],
        "source":row["source"],"action":"stop"}),
    ))
}

#[test]
fn stopping_one_task_is_local_but_process_loss_interrupts_every_channel() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "normal");
    let mut ledger = tasks::Service::default();
    ledger.begin("test");
    let first = start_job(&mut desk, &mut ledger, ask(&ext, "viewer", "start"));
    let second = start_job(&mut desk, &mut ledger, ask(&ext, "report", "start"));
    let active = desk
        .hub
        .catalog(&request(
            0,
            "services.list",
            json!({"reviewPlugin":"instruments"}),
        ))
        .unwrap();
    for (name, job) in [("measure", &first), ("export", &second)] {
        let row = active
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .unwrap();
        assert_eq!(
            row["health"]["tasks"],
            json!([{"id":job["taskId"],"name":name}])
        );
        assert!(
            channel_health(&mut desk, name)["health"]
                .get("tasks")
                .is_none()
        );
    }
    let mut client = ask(&ext, "viewer", "read");
    client.params["reviewPlugin"] = json!("instruments");
    let list = desk.hub.catalog(&client).unwrap();
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .all(|s| s.get("health").is_none())
    );
    assert_eq!(first["pid"], second["pid"]);
    assert_eq!(first["id"], second["id"]);
    assert_ne!(first["taskId"], second["taskId"]);
    let active = snapshot(&mut ledger)["active"].clone();
    assert_eq!(active.as_array().unwrap().len(), 2);
    let row = active
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == first["taskId"])
        .unwrap();
    assert_eq!(row["source"], "service:instruments:measure");
    stop_job(&mut ledger, row).unwrap();
    while snapshot(&mut ledger)["active"].as_array().unwrap().len() == 2 {
        let Output::Task(report) = desk.rx.recv_timeout(LIMIT).unwrap() else {
            panic!("missing stop response")
        };
        ledger.native(report);
    }
    let state = snapshot(&mut ledger);
    assert_eq!(state["active"][0]["id"], second["taskId"]);
    assert_eq!(state["recent"][0]["state"], "stopped");
    let third = start_job(&mut desk, &mut ledger, ask(&ext, "viewer", "start"));
    assert_ne!(first["taskId"], third["taskId"]);
    assert!(stop_job(&mut ledger, row).is_err());
    let expected = submit(&mut desk, ask(&ext, "report", "save"));
    let mut closed = std::collections::BTreeSet::new();
    let mut outcome = None;
    while closed.len() < 2 || outcome.is_none() {
        match desk.rx.recv_timeout(LIMIT).unwrap() {
            Output::Task(report) => {
                if report.data.is_none() {
                    assert!(closed.insert(report.instance.clone()));
                }
                ledger.native(report);
            }
            Output::Packet(reply) => {
                assert_eq!(reply["id"], expected);
                assert!(outcome.replace(reply).is_none());
            }
        }
    }
    assert_eq!(outcome.unwrap()["error"]["code"], "writeUnknown");
    let state = snapshot(&mut ledger);
    assert_eq!(state["active"], json!([]));
    let failed = state["failures"].as_array().unwrap();
    assert_eq!(failed.len(), 2, "{state}");
    for record in [&second, &third] {
        assert!(failed.iter().any(|r| r["id"] == record["taskId"]
            && r["state"] == "error"
            && r["result"].as_str().unwrap().contains("中断")));
    }
    let statuses = desk
        .hub
        .catalog(&request(0, "services.list", json!({})))
        .unwrap();
    for service in statuses.as_array().unwrap() {
        assert_eq!(
            service["health"]["unknownWrites"],
            u64::from(service["name"] == "export"),
            "{service}"
        );
    }
    drop(desk);
    ext.tools.shutdown();
}

#[test]
fn same_package_and_tool_use_cannot_merge_the_two_authorization_sources() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "normal");
    let domains = ext.tools.snapshot()["policyDomains"]
        .as_array()
        .unwrap()
        .clone();
    let source = |client: &str, service: &str, desk: &mut Desk| {
        let list = desk.list(&ask(&ext, client, "read"));
        let selected = &list[0]["toolSources"]["interactive"];
        let row = domains
            .iter()
            .find(|d| d["caller"] == "instruments" && d["id"] == *selected)
            .expect("a granted channel must have its own tool source");
        assert_eq!(row["endpoint"]["service"], service);
        let origin: crate::tool_grants::Source = serde_json::from_value(selected.clone()).unwrap();
        assert_eq!(json!(origin), *selected);
        origin
    };
    let a = source("viewer", "measure", &mut desk);
    let b = source("report", "export", &mut desk);
    assert_ne!(a, b);
    assert!(!a.same_caller(&b));
    assert!(a.review().contains("measure") && b.review().contains("export"));
    drop(desk);
    ext.tools.shutdown();
}

fn channel_health(desk: &mut Desk, name: &str) -> Value {
    desk.hub
        .catalog(&request(0, "services.list", json!({})))
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap()
        .clone()
}

#[test]
fn recovery_reserves_and_restarts_the_process_only_after_all_channels_are_idle() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "normal");
    let mut ledger = tasks::Service::default();
    ledger.begin("test");
    let a = ask(&ext, "viewer", "read");
    let b = ask(&ext, "report", "read");
    let before = desk.read(a.clone());
    start_job(&mut desk, &mut ledger, ask(&ext, "report", "start"));
    let measure = channel_health(&mut desk, "measure");
    let export = channel_health(&mut desk, "export");
    let denied = desk.recovery(&measure, "prepare", &Value::Null);
    assert!(denied.get("error").is_some(), "{denied}");
    assert_eq!(desk.read(a.clone())["pid"], before["pid"]);
    let active = snapshot(&mut ledger);
    stop_job(&mut ledger, &active["active"][0]).unwrap();
    while snapshot(&mut ledger)["active"] != json!([]) {
        let Output::Task(report) = desk.rx.recv_timeout(LIMIT).unwrap() else {
            panic!("missing stop")
        };
        ledger.native(report);
    }
    let review = desk.recovery(&measure, "prepare", &Value::Null);
    let plan = &review["value"];
    assert_eq!(plan["force"], false, "{review}");
    assert_eq!(plan["affected"].as_array().unwrap().len(), 2);
    let mut confirm = request(
        31,
        "services.recover",
        json!({
            "action":"confirm","ticket":plan["ticket"],"instance":measure["health"]["instance"],
            "stamp":measure["stamp"],"service":"measure","affected":[],"force":true
        }),
    );
    let review = desk.hub.recovery_reviews.lookup(&confirm).unwrap();
    assert_eq!(review["affected"], plan["affected"]);
    assert_eq!(review["force"], false);
    confirm.params["service"] = json!("export");
    assert!(desk.hub.recovery_reviews.lookup(&confirm).is_none());
    confirm.params["service"] = json!("measure");
    for (index, original) in [&export, &measure].iter().enumerate() {
        let impact = &plan["affected"][index];
        assert_eq!(impact["service"], original["name"]);
        assert_eq!(impact["instance"], original["health"]["instance"]);
        assert_eq!(impact["tasks"], json!([]));
        assert_eq!(impact["calls"], 0);
    }
    assert_eq!(
        channel_health(&mut desk, "export")["health"]["recovery"],
        "awaitingConfirmation"
    );
    assert!(
        desk.recovery(&export, "prepare", &Value::Null)
            .get("error")
            .is_some()
    );
    assert!(
        desk.recovery(&export, "confirm", &plan["ticket"])
            .get("error")
            .is_some()
    );
    assert_eq!(
        desk.recovery(&measure, "cancel", &plan["ticket"])["value"]["state"],
        "cancelled"
    );
    assert!(desk.hub.recovery_reviews.lookup(&confirm).is_none());
    assert_eq!(desk.read(b.clone())["pid"], before["pid"]);
    let next = desk.recovery(&export, "prepare", &Value::Null);
    assert_eq!(
        desk.recovery(&export, "confirm", &next["value"]["ticket"])["value"]["state"],
        "recovering"
    );
    let until = std::time::Instant::now() + LIMIT;
    loop {
        desk.hub.poll();
        match desk.rx.recv_timeout(Duration::from_millis(10)) {
            Ok(Output::Task(report)) => ledger.native(report),
            Ok(Output::Packet(event)) => {
                assert_eq!(event["event"], "services.recovered", "{event}");
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < until => (),
            _ => panic!("recovery did not finish"),
        }
    }
    for original in [&measure, &export] {
        let now = channel_health(&mut desk, original["name"].as_str().unwrap());
        assert_ne!(now["health"]["instance"], original["health"]["instance"]);
        assert_eq!(now["health"]["phase"], "online");
    }
    assert!(
        desk.recovery(&export, "confirm", &next["value"]["ticket"])
            .get("error")
            .is_some()
    );
    let after = desk.read(a);
    assert_eq!(after["n"], 1);
    assert_eq!(desk.read(b)["pid"], after["pid"]);
    drop(desk);
    ext.tools.shutdown();
}

#[test]
fn denied_capability_never_activates_or_inherits_a_tool_source_after_restart() {
    let home = home();
    instruments(&home, "normal");
    let path = home.0.join("plugins/instruments/server.mjs");
    fs::write(
        &path,
        INSTRUMENTS.replace("MODE", "normal").replace(
            "let serial=0",
            "if(ctx.id==='export')process.exit(17);let serial=0",
        ),
    )
    .unwrap();
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    let stamp = installation(&ext, "instruments")["stamp"].clone();
    let catalog = ext.directory.snapshot();
    let change = json!({
        "name":"instruments","stamp":stamp,"enabled":true,"allowServices":["measure"]
    });
    let projected = catalog.review_change(&change).unwrap();
    assert_eq!(projected["runtime"]["provides"], json!({"measure":1}));
    assert!(projected["runtime"]["channels"].get("export").is_none());
    for (field, value) in [
        ("stamp", json!("other")),
        ("name", json!("other")),
        ("enabled", json!(false)),
        ("unexpected", json!(true)),
        ("allowServices", json!(["missing"])),
    ] {
        let mut invalid = change.clone();
        invalid[field] = value;
        assert!(catalog.review_change(&invalid).is_err());
    }
    let select = |channels: Value| {
        let change =
            serde_json::from_value(json!({"name":"instruments","stamp":stamp,"enabled":true,
            "allowServices":channels}))
            .map_err(|e| e.to_string())?;
        ext.reload(Some(change))
    };
    for bad in [
        json!([]),
        json!(["ghost"]),
        json!(["export", "export"]),
        Value::Null,
    ] {
        assert!(select(bad).is_err());
    }
    select(json!(["measure"])).unwrap();
    assert!(
        select(json!(["export", "measure"])).is_err(),
        "must disable before widening access"
    );
    let proposal = |client: &str, id: &str| {
        Proposal::prepare(
            &ext.directory.snapshot(),
            &json!({
                "consumer":client,"stamp":installation(&ext,client)["stamp"],"service":id,
                "previous":null,"provider":{"plugin":"instruments","stamp":stamp}
            }),
        )
    };
    assert!(proposal("report", "export").is_err());
    ext.select_provider(*proposal("viewer", "measure").unwrap())
        .unwrap();
    enable(&ext, "viewer");
    ext.tools.shutdown();
    drop(ext);

    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    let mut desk = Desk::open(&ext, &home);
    let active = ext.directory.snapshot().runtimes();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, "measure");
    let catalog = ext.tools.snapshot();
    let domains = catalog["policyDomains"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["caller"] == "instruments")
        .collect::<Vec<_>>();
    assert_eq!(domains.len(), 1);
    assert_eq!(domains[0]["endpoint"]["service"], "measure");
    assert_eq!(desk.read(ask(&ext, "viewer", "read"))["id"], "measure");
    drop(desk);
    ext.tools.shutdown();
    drop(ext);

    // A plain pre-channel stamp or a corrupt scope is never consent.
    let path = home.0.join("plugins.enabled.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let encoded = saved["instruments"].as_str().unwrap().to_owned();
    for invalid in [
        json!(stamp),
        json!(format!("{encoded}/ghost")),
        json!(format!("{encoded}/measure")),
    ] {
        saved["instruments"] = invalid;
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        let ext = Extensions::open(&home.0, Default::default(), |_| {});
        assert!(ext.directory.snapshot().runtimes().is_empty());
        ext.tools.shutdown();
    }
}

#[test]
fn delayed_ledger_admission_invalidates_the_other_channels_review_before_shutdown() {
    let home = home();
    let (ext, mut desk) = instrument_desk(&home, "deferred");
    let mut ledger = tasks::Service::default();
    ledger.begin("test");
    let peer = ask(&ext, "viewer", "read");
    let sample = desk.read(peer.clone());
    let expected = submit(&mut desk, ask(&ext, "report", "save"));
    let mut reports = Vec::new();
    loop {
        match desk.rx.recv_timeout(LIMIT).unwrap() {
            Output::Task(report) => reports.push(report),
            Output::Packet(result) => {
                assert_eq!(result["id"], expected);
                assert_eq!(result["value"], true, "{result}");
                break;
            }
        }
    }
    // Hold both legacy frames until after the SDK truthfully reports idle.
    // Only the ledger can determine which host admissions still need closure.
    assert_eq!(reports.len(), 2);
    let measure = channel_health(&mut desk, "measure");
    let review = desk.recovery(&measure, "prepare", &Value::Null);
    assert_eq!(review["value"]["force"], false, "{review}");
    ledger.native(reports.remove(0));
    assert_eq!(channel_health(&mut desk, "export")["health"]["runs"], 1);
    let reply = desk.recovery(&measure, "confirm", &review["value"]["ticket"]);
    assert!(reply.get("error").is_some(), "{reply}");
    assert_eq!(desk.read(peer)["pid"], sample["pid"]);
    desk.hub.prepare(request(
        99,
        "plugins.setEnabled",
        json!({
            "name":"instruments","stamp":measure["stamp"],"enabled":false
        }),
    ));
    let until = std::time::Instant::now() + LIMIT;
    loop {
        assert!(
            desk.hub.poll().is_none(),
            "a host admission outlived the reported idle state"
        );
        match desk.rx.recv_timeout(Duration::from_millis(10)) {
            Ok(Output::Packet(reply)) => {
                assert_eq!(reply["id"], 99);
                assert!(reply.get("error").is_some(), "{reply}");
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < until => (),
            _ => panic!("missing refusal"),
        }
    }
    ledger.native(reports.remove(0));
    assert_eq!(snapshot(&mut ledger)["recent"][0]["state"], "success");
    drop(desk);
    ext.tools.shutdown();
}
