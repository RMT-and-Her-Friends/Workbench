//! Independent providers, same wire name and local task label. Holding one
//! client or process must not make it the implicit owner of the other.
use super::*;
mod channels;
mod clients;
mod skills;

fn home() -> Home {
    Home(
        dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "rmt-providers-{}",
                rmt_workbench::storage::unique()
            )),
    )
}

fn install_meter(home: &Home, name: &str, version: u64, publisher: &str) {
    let dir = package(
        home,
        name,
        json!({
            "requires":{"runtime":{"node":">=22"},"capabilities":["services.bindings.v1"]},
            "runtimeService":{
                "api":1, "script":"server.mjs", "provides":{"meter":version},"taskSource":"samples",
                "contract":{"publisher":publisher,"contractId":"meter","requires":["meter.read"],"toolSets":{"browse":"interactive"},
                    "operations":{"save":{"write":true},"read":{"result":{"type":"object","required":["site","n","pid"],"properties":{"site":{"type":"string"},"n":{"type":"integer"},"pid":{"type":"integer"}}}}}}
            }
        }),
    );
    fs::write(
        dir.join("service.mjs"),
        include_str!("../../../sdk/service.mjs"),
    )
    .unwrap();
    fs::write(
        dir.join("server.mjs"),
        format!(
            r#"
        import {{ serve }} from "./service.mjs"
        let n=0
        await serve("meter",{version},ctx=>{{
            ctx.register("save",()=>process.exit(19))
            ctx.register("read",()=>({{site:"{name}",n:++n,pid:process.pid}}))
        }})
    "#
        ),
    )
    .unwrap();
}

fn wait_for_commands(hub: &mut Hub, count: usize) -> Vec<Value> {
    let limit = std::time::Instant::now() + LIMIT;
    loop {
        hub.poll();
        let Value::Array(rows) = hub.queries() else {
            panic!("invalid command directory")
        };
        if rows.len() >= count {
            return rows;
        }
        assert!(std::time::Instant::now() < limit, "{rows:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn command_target_preserves_the_approved_background_provider() {
    let home = home();
    for name in ["north", "south", "offline"] {
        let dir = package(
            &home,
            name,
            json!({
                "requires":{"runtime":{"node":">=22"},"capabilities":["services.bindings.v1"]},
                "runtimeService":{
                    "api":1, "script":"server.mjs", "provides":{"meter":1}, "background":true,
                    "contract":{"publisher":"sample.lab","contractId":"meter","requires":["meter.read"],
                        "operations":{
                            "read":{"requires":["headless.query"],"write":false,
                                "params":{"type":"null"},"result":{"type":"string"}},
                            "launch":{"requires":["headless.task.start"],"write":true,
                                "params":{"type":"null"},"result":{"type":"string"}},
                            "legacy":{"optional":true,"requires":["headless.query"],"write":false,
                                "params":{"type":"null"},"result":{"type":"string"}}
                        }}
                }
            }),
        );
        fs::write(
            dir.join("service.mjs"),
            include_str!("../../../sdk/service.mjs"),
        )
        .unwrap();
        fs::write(
            dir.join("server.mjs"),
            format!(
                r#"
          import {{serve}} from './service.mjs'
          await serve("meter",1,ctx=>{{
            let warming="{name}"==="north"
            ctx.register("launch",()=>"missing taskSource")
            ctx.register("read",()=>{{
              if(warming){{warming=false;throw ctx.failure("warmingUp","")}}
              return "{name}"
            }})
            ctx.on("background",()=>true)
          }})
        "#
            ),
        )
        .unwrap();
    }
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    enable(&ext, "north");
    enable(&ext, "south");
    let (tx, _rx) = mpsc::channel();
    let mut hub = Hub::new(
        home.0.clone(),
        ext.directory.clone(),
        ext.tools.clone(),
        Arc::new(Headless(tx)),
        Arc::new(Mutex::new(String::new())),
        true,
    );
    let rows = wait_for_commands(&mut hub, 2);
    assert_eq!(rows.len(), 2);
    let invoke = |hub: &mut Hub, site: &str| {
        let row = rows
            .iter()
            .find(|row| row["target"]["plugin"] == site)
            .unwrap();
        assert_eq!(row["target"]["operation"], "read");
        assert_eq!(row["write"], false);
        hub.query(json!({"target":row["target"],"params":null}))
    };
    // 服务可以只给出业务错误码，管理回执仍应清楚表示本次调用失败。
    let failure = invoke(&mut hub, "north").unwrap_err();
    assert!(failure.contains("warmingUp"), "{failure:?}");
    assert_eq!(invoke(&mut hub, "north").unwrap(), "north");
    assert_eq!(invoke(&mut hub, "south").unwrap(), "south");
    toggle(&ext, "north", false);
    assert!(invoke(&mut hub, "north").is_err());
    assert_eq!(invoke(&mut hub, "south").unwrap(), "south");
    hub.stop_all();
    ext.tools.shutdown();
}

#[test]
fn task_commands_bind_the_live_instance_and_return_the_hosts_admission() {
    let home = home();
    let dir = package(
        &home,
        "runner",
        json!({
            "requires":{"runtime":{"node":">=22"},"capabilities":["tasks.admission.v1"]},
            "runtimeService":{"api":1,"script":"server.mjs","provides":{"jobs":1},
                "background":true,"taskSource":"jobs",
                "contract":{"contractId":"jobs","requires":["jobs.read"],"operations":{
                    "launch":{"requires":["headless.task.start"],"write":true,
                        "params":{"type":"string"},"result":{"type":"string"}},
                    "check":{"requires":["headless.task.query"],"write":false,
                        "params":{"type":"null"},"result":{"type":"integer"}},
                    "read":{"requires":["headless.query"],"write":false,
                        "params":{"type":"null"},"result":{"type":"integer"}},
                    "legacy":{"requires":["headless.task.start"],"write":true,"optional":true,
                        "params":{"type":"string"},"result":{"type":"string"}}
                }}
            }
        }),
    );
    fs::write(
        dir.join("service.mjs"),
        include_str!("../../../sdk/service.mjs"),
    )
    .unwrap();
    fs::write(
        dir.join("server.mjs"),
        r#"
        import {serve} from "./service.mjs"
        await serve("jobs",1,ctx=>{
          let count=0
          ctx.on("background",()=>true)
          ctx.register("launch",async id=>{
            const task=await ctx.tasks.admit({id,name:"local",stop(){}})
            count++
            task.finish()
            return id==="bad-reply" ? 0 : task.taskId
          })
          ctx.register("check",()=>count)
          ctx.register("read",()=>count)
        })
    "#,
    )
    .unwrap();
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    enable(&ext, "runner");
    let (tx, rx) = mpsc::channel();
    let mut hub = Hub::new(
        home.0.clone(),
        ext.directory.clone(),
        ext.tools.clone(),
        Arc::new(Headless(tx)),
        Arc::new(Mutex::new(String::new())),
        true,
    );
    let rows = wait_for_commands(&mut hub, 2);
    // No publisher for a general query, no registration for legacy.
    assert_eq!(rows.len(), 2);
    let target = |method: &str| {
        let row = rows
            .iter()
            .find(|row| row["target"]["operation"] == method)
            .unwrap();
        assert_eq!(row["taskSource"], "jobs");
        assert_eq!(row["write"], method == "launch");
        assert_eq!(row["target"].get("publisher"), Some(&Value::Null));
        &row["target"]
    };
    let mut forged = target("launch").clone();
    forged["instance"] = json!("earlier");
    assert!(hub.query(json!({"target":forged,"params":"one"})).is_err());
    assert!(
        hub.query(json!({"target":target("launch"),"params":1}))
            .is_err()
    );
    let ledger = std::thread::spawn(move || {
        let mut tasks = tasks::Service::default();
        tasks.begin("test");
        loop {
            let Output::Task(report) = rx.recv_timeout(LIMIT).unwrap() else {
                continue;
            };
            let done = report
                .data
                .as_ref()
                .is_some_and(|d| d["state"] == "success" && d["runId"] == "bad-reply");
            tasks.native(report);
            if done {
                break tasks
                    .handle(request(
                        1,
                        "tasks.lookup",
                        json!({"source":"jobs","id":"one"}),
                    ))
                    .unwrap();
            }
        }
    });
    let id = hub
        .query(json!({"target":target("launch"),"params":"one"}))
        .unwrap();
    // The next admission and its side effect succeed, but its return value
    // violates the negotiated shape. Do not submit another start.
    let error = hub
        .query(json!({"target":target("launch"),"params":"bad-reply"}))
        .unwrap_err();
    assert!(error.contains("writeUnknown"), "{error}");
    assert_eq!(ledger.join().unwrap()["taskId"], id);
    assert_eq!(
        hub.query(json!({"target":target("check"),"params":null}))
            .unwrap(),
        2
    );
    hub.stop_all();
    ext.tools.shutdown();
}

fn install_reader(home: &Home, name: &str, version: u64) {
    let dir = package(
        home,
        name,
        json!({
            "requires":{"capabilities":["services.bindings.v1"]},
            "frontend":{"api":1,"permissions":(if name=="third"{json!([])}else{json!(["tools.catalog"])}),"views":["titlebar"],"requiresServices":{"meter":version},
                "serviceContracts":{"meter":{"publisher":"sample.lab","contractId":"meter"}},
                "servicePermissions":{"meter":["meter.read"]},"requiredOperations":{"meter":["read"]}}
        }),
    );
    fs::write(dir.join("main.js"), "export function activate() {}").unwrap();
}

#[test]
fn names_and_task_labels_do_not_override_explicit_contracts() {
    let home = home();
    for (name, version, publisher) in [
        ("north", 1, "sample.lab"),
        ("south", 1, "sample.lab"),
        ("east", 2, "sample.lab"),
        ("other", 1, "second.lab"),
    ] {
        install_meter(&home, name, version, publisher);
    }
    install_reader(&home, "left", 1);
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    for name in ["north", "south", "east", "other"] {
        enable(&ext, name);
    }
    let stamp = enable(&ext, "left");
    assert_eq!(ext.directory.snapshot().runtimes().len(), 4);
    let mut call = request(
        1,
        "services.call",
        json!({"caller":"left","stamp":stamp,"service":"meter","version":1,"operation":"read","params":{}}),
    );
    let gateway = services::Gateway::new(&ext.directory, &ext.tools, tasks::Registry::default());
    assert!(
        gateway.admit(&mut call).is_err(),
        "no choice, no candidate may be borrowed"
    );
    for name in ["south", "other", "east"] {
        let directory = ext.directory.snapshot();
        let provider = directory.plugins.iter().find(|p| p.name == name).unwrap();
        ext.reload(Some(
            serde_json::from_value(json!({"name":name,"stamp":provider.stamp,"enabled":false}))
                .unwrap(),
        ))
        .unwrap();
    }
    assert_eq!(ext.directory.snapshot().runtimes().len(), 1);
    assert!(
        gateway.admit(&mut call).is_err(),
        "a sole remaining provider is still not selected"
    );
    ext.tools.shutdown();
}

use crate::plugins::service::selection::Proposal;

fn installation(ext: &Extensions, name: &str) -> Value {
    let catalog = ext.directory.snapshot();
    let p = catalog.plugins.iter().find(|p| p.name == name).unwrap();
    json!({"plugin":p.name,"stamp":p.stamp})
}

fn propose(
    ext: &Extensions,
    consumer: &str,
    previous: Value,
    provider: Value,
) -> Result<Box<Proposal>, String> {
    let stamp = installation(ext, consumer)["stamp"].clone();
    Proposal::prepare(
        &ext.directory.snapshot(),
        &json!({"consumer":consumer,"stamp":stamp,"service":"meter","previous":previous,"provider":provider}),
    )
}

fn toggle(ext: &Extensions, name: &str, enabled: bool) {
    let stamp = installation(ext, name)["stamp"].clone();
    ext.reload(Some(
        serde_json::from_value(json!({"name":name,"stamp":stamp,"enabled":enabled})).unwrap(),
    ))
    .unwrap();
}

fn reader(ext: &Extensions, name: &str, version: u64) -> Request {
    request(
        1,
        "services.call",
        json!({"caller":name,"stamp":installation(ext,name)["stamp"],
        "service":"meter","version":version,"operation":"read","params":{}}),
    )
}

struct Desk {
    hub: Hub,
    rx: mpsc::Receiver<Output>,
    gateway: services::Gateway,
    seq: u64,
    closed: Vec<String>,
}
impl Desk {
    fn open(ext: &Extensions, home: &Home) -> Self {
        Self::with_tasks(ext, home, tasks::Registry::default())
    }
    fn with_tasks(ext: &Extensions, home: &Home, ledger: tasks::Registry) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            rx,
            closed: vec![],
            gateway: services::Gateway::new(&ext.directory, &ext.tools, ledger),
            seq: 0,
            hub: Hub::new(
                home.0.clone(),
                ext.directory.clone(),
                ext.tools.clone(),
                Arc::new(Headless(tx)),
                Arc::new(Mutex::new("test".into())),
                false,
            ),
        }
    }
    fn issue(&mut self, mut req: Request) -> Value {
        self.seq += 1;
        req.id = self.seq;
        let (admission, _) = self.gateway.admit(&mut req).unwrap();
        self.hub.route(&req, admission);
        let packet = loop {
            match self.rx.recv_timeout(LIMIT).unwrap() {
                Output::Packet(packet) => break packet,
                Output::Task(report) if report.data.is_none() => self.closed.push(report.instance),
                Output::Task(_) => panic!("unexpected task"),
            }
        };
        assert_eq!(packet["id"], self.seq, "{packet}");
        packet
    }
    fn diagnostic(&mut self, site: &str) -> Value {
        self.hub
            .catalog(&request(0, "services.list", json!({})))
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["plugin"] == site)
            .unwrap()
            .clone()
    }
    fn recovery(&mut self, site: &Value, action: &str, ticket: &Value) -> Value {
        self.seq += 1;
        self.hub.recovery(request(
            self.seq,
            "services.recover",
            json!({"service":site["name"],"action":action,
            "stamp":site["stamp"],"instance":site["health"]["instance"],"ticket":ticket}),
        ));
        let until = std::time::Instant::now() + LIMIT;
        loop {
            self.hub.poll();
            match self.rx.recv_timeout(Duration::from_millis(10)) {
                Ok(Output::Packet(packet)) => {
                    assert_eq!(packet["id"], self.seq, "{packet}");
                    return packet;
                }
                Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < until => {
                    continue;
                }
                _ => panic!("missing recovery response"),
            }
        }
    }
    fn read(&mut self, req: Request) -> Value {
        let packet = self.issue(req);
        assert!(packet.get("error").is_none(), "{packet}");
        packet["value"].clone()
    }
    fn list(&mut self, client: &Request) -> Vec<Value> {
        self.hub
            .catalog(&request(
                0,
                "services.list",
                json!({"caller":client.params["caller"],"stamp":client.params["stamp"]}),
            ))
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    }
}

#[test]
fn separate_clients_keep_their_selected_process_through_refresh_disable_and_restart() {
    let home = home();
    for (site, v) in [("north", 1), ("south", 1), ("east", 2)] {
        install_meter(&home, site, v, "sample.lab");
    }
    for (client, v) in [("left", 1), ("right", 1), ("third", 2)] {
        install_reader(&home, client, v);
    }
    for initial in [true, false] {
        let ext = Extensions::open(&home.0, Default::default(), |_| {});
        if initial {
            for site in ["north", "south", "east"] {
                enable(&ext, site);
            }
            for (client, site) in [("left", "north"), ("right", "south"), ("third", "east")] {
                let proposal =
                    propose(&ext, client, Value::Null, installation(&ext, site)).unwrap();
                assert!(proposal.text.contains(site) && proposal.text.contains(client));
                ext.select_provider(*proposal).unwrap();
                enable(&ext, client);
            }
        }
        let left = reader(&ext, "left", 1);
        let right = reader(&ext, "right", 1);
        let third = reader(&ext, "third", 2);
        let mut desk = Desk::open(&ext, &home);
        let domains = ext.tools.snapshot()["policyDomains"]
            .as_array()
            .unwrap()
            .clone();
        assert!(!domains.iter().any(|d| d["service"] == "meter"));
        for (client, site) in [(&left, "north"), (&right, "south"), (&third, "east")] {
            let list = desk.list(client);
            assert_eq!(list.len(), 1, "{list:?}");
            assert_eq!(list[0]["plugin"], site);
            assert_eq!(list[0]["publisher"], "sample.lab");
            let domain = domains
                .iter()
                .find(|d| d["caller"] == site && d["set"] == "interactive")
                .unwrap();
            assert_eq!(domain["endpoint"]["service"], "meter");
            if site == "east" {
                assert!(list[0].get("toolSources").is_none());
            } else {
                assert_eq!(list[0]["toolSources"]["interactive"], domain["id"]);
            }
        }
        let mut forged = left.clone();
        forged.params["expectedProvider"] = installation(&ext, "south")["stamp"].clone();
        assert!(desk.gateway.admit(&mut forged).is_err());
        let mut verify = request(
            11,
            "services.list",
            json!({"caller":"left","stamp":left.params["stamp"],
            "verify":{"service":"meter","stamp":installation(&ext,"south")["stamp"]}}),
        );
        assert!(desk.gateway.pin(&mut verify).is_err());
        let first = desk.read(left.clone());
        let second = desk.read(right.clone());
        assert_eq!(first["site"], "north");
        assert_eq!(second["site"], "south");
        assert_ne!(first["pid"], second["pid"]);
        assert_eq!(desk.read(third.clone())["site"], "east");
        ext.reload(None).unwrap();
        assert_eq!(desk.read(left.clone())["n"], 2);
        assert_eq!(desk.list(&right)[0]["registration"], "verified");
        toggle(&ext, "north", false);
        assert!(desk.list(&left).is_empty());
        assert!(desk.gateway.admit(&mut left.clone()).is_err());
        let after = desk.read(right.clone());
        assert_eq!(after["pid"], second["pid"]);
        assert_eq!(after["n"], 2);
        assert_eq!(desk.read(third)["n"], 2);
        toggle(&ext, "north", true);
        drop(desk);
        ext.tools.shutdown();
    }
}

#[test]
fn selection_requires_the_reviewed_pair_and_cannot_erase_unreadable_records() {
    let home = home();
    for (site, v, publisher) in [
        ("north", 1, "sample.lab"),
        ("south", 1, "sample.lab"),
        ("east", 2, "sample.lab"),
        ("other", 1, "second.lab"),
    ] {
        install_meter(&home, site, v, publisher);
    }
    install_reader(&home, "left", 1);
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    for site in ["north", "south", "east", "other"] {
        enable(&ext, site);
    }
    let pick = |site| propose(&ext, "left", Value::Null, installation(&ext, site));
    assert!(pick("other").is_err());
    assert!(pick("east").is_err());
    let stale = pick("north").unwrap();
    toggle(&ext, "north", false);
    toggle(&ext, "north", true);
    assert!(ext.select_provider(*stale).is_err());
    let path = home.0.join("service-bindings.json");
    assert!(!path.exists());
    let a = pick("north").unwrap();
    let b = pick("south").unwrap();
    ext.select_provider(*a).unwrap();
    let original = fs::read(&path).unwrap();
    assert!(ext.select_provider(*b).is_err());
    assert!(pick("south").is_err());
    enable(&ext, "left");
    let clear = || propose(&ext, "left", installation(&ext, "north"), Value::Null);
    assert!(clear().is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    toggle(&ext, "left", false);
    for invalid in ["{", r#"{"schema":2,"entries":{}}"#] {
        let pending = clear().unwrap();
        fs::write(&path, invalid).unwrap();
        assert!(ext.select_provider(*pending).is_err());
        ext.reload(None).unwrap();
        let attempted = pick("south").unwrap();
        assert!(ext.select_provider(*attempted).is_err());
        enable(&ext, "left");
        let desk = Desk::open(&ext, &home);
        assert!(desk.gateway.admit(&mut reader(&ext, "left", 1)).is_err());
        toggle(&ext, "left", false);
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        fs::write(&path, &original).unwrap();
        ext.reload(None).unwrap();
    }
    ext.select_provider(*clear().unwrap()).unwrap();
    enable(&ext, "left");
    let desk = Desk::open(&ext, &home);
    assert!(desk.gateway.admit(&mut reader(&ext, "left", 1)).is_err());
    ext.tools.shutdown();
}

#[test]
fn same_contract_cannot_share_recovery_tickets_or_unconfirmed_writes() {
    let home = home();
    let pairs = [("left", "north"), ("right", "south")];
    for (client, site) in pairs {
        install_meter(&home, site, 1, "sample.lab");
        install_reader(&home, client, 1);
    }
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    for (client, site) in pairs {
        enable(&ext, site);
        ext.select_provider(*propose(&ext, client, Value::Null, installation(&ext, site)).unwrap())
            .unwrap();
        enable(&ext, client);
    }
    let mut desk = Desk::open(&ext, &home);
    let mut left = reader(&ext, "left", 1);
    let right = reader(&ext, "right", 1);
    desk.read(left.clone());
    let peer = desk.read(right.clone());
    let north = desk.diagnostic("north");
    let south = desk.diagnostic("south");
    assert_ne!(north["health"]["instance"], south["health"]["instance"]);
    let a = desk.recovery(&north, "prepare", &Value::Null);
    let b = desk.recovery(&south, "prepare", &Value::Null);
    let a = &a["value"]["ticket"];
    let b = &b["value"]["ticket"];
    assert!(a.is_string() && b.is_string() && a != b);
    assert!(desk.recovery(&south, "confirm", a).get("error").is_some());
    assert_eq!(
        desk.recovery(&north, "cancel", a)["value"]["state"],
        "cancelled"
    );
    assert_eq!(
        desk.recovery(&south, "cancel", b)["value"]["state"],
        "cancelled"
    );
    left.params["operation"] = json!("save");
    let lost = desk.issue(left);
    assert_eq!(lost["error"]["code"], "writeUnknown", "{lost}");
    assert_eq!(desk.diagnostic("north")["health"]["unknownWrites"], 1);
    assert_eq!(desk.diagnostic("south")["health"]["unknownWrites"], 0);
    let live = desk.read(right);
    assert_eq!(live["pid"], peer["pid"]);
    assert_eq!(live["n"], 2);
    assert_eq!(json!(desk.closed), json!([north["health"]["instance"]]));
    drop(desk);
    ext.tools.shutdown();
}

fn change_package(home: &Home, name: &str, change: impl FnOnce(&mut Value)) {
    let file = home.0.join("plugins").join(name).join("plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    change(&mut manifest);
    fs::write(file, manifest.to_string()).unwrap();
}

#[test]
fn changing_either_installation_requires_a_new_choice() {
    let home = home();
    install_meter(&home, "north", 1, "sample.lab");
    install_reader(&home, "left", 1);
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    enable(&ext, "north");
    let initial = installation(&ext, "north");
    let old = installation(&ext, "left");
    let choose = |previous| propose(&ext, "left", previous, installation(&ext, "north")).unwrap();
    ext.select_provider(*choose(Value::Null)).unwrap();
    enable(&ext, "left");
    let mut desk = Desk::open(&ext, &home);
    assert_eq!(desk.list(&reader(&ext, "left", 1)).len(), 1);
    toggle(&ext, "north", false);
    change_package(&home, "north", |m| m["version"] = json!("1.1.0"));
    ext.reload(None).unwrap();
    enable(&ext, "north");
    assert_ne!(initial, installation(&ext, "north"));
    assert!(desk.list(&reader(&ext, "left", 1)).is_empty());
    assert!(desk.gateway.admit(&mut reader(&ext, "left", 1)).is_err());
    toggle(&ext, "left", false);
    ext.select_provider(*choose(initial)).unwrap();
    enable(&ext, "left");
    assert_eq!(desk.list(&reader(&ext, "left", 1)).len(), 1);
    toggle(&ext, "left", false);
    change_package(&home, "left", |m| m["version"] = json!("1.1.0"));
    ext.reload(None).unwrap();
    enable(&ext, "left");
    assert_ne!(old, installation(&ext, "left"));
    assert!(desk.list(&reader(&ext, "left", 1)).is_empty());
    assert!(desk.gateway.admit(&mut reader(&ext, "left", 1)).is_err());
    toggle(&ext, "left", false);
    ext.select_provider(*choose(Value::Null)).unwrap();
    enable(&ext, "left");
    assert_eq!(desk.read(reader(&ext, "left", 1))["site"], "north");
    drop(desk);
    ext.tools.shutdown();
}

#[test]
fn a_contract_name_alone_grants_neither_methods_nor_scopes() {
    let home = home();
    install_meter(&home, "north", 1, "sample.lab");
    for name in ["wrong", "denied"] {
        install_reader(&home, name, 1);
        change_package(&home, name, |m| {
            let frontend = &mut m["extensions"]["local.rmt.workbench"]["frontend"];
            if name == "wrong" {
                frontend["requiredOperations"]["meter"] = json!(["missing"]);
            } else {
                frontend["servicePermissions"]["meter"] = json!(["other.read"]);
            }
        });
    }
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    enable(&ext, "north");
    for name in ["wrong", "denied"] {
        let err = propose(&ext, name, Value::Null, installation(&ext, "north")).unwrap_err();
        assert!(err.contains("方法"), "{err}");
    }
    ext.tools.shutdown();
}

#[cfg(windows)]
#[test]
#[ignore = "仅在全新 Windows 沙盒内运行两个独立快捷键服务"]
fn sandbox_priority_processes() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F18, VK_F19};
    assert!(
        std::env::var("USERNAME")
            .unwrap()
            .eq_ignore_ascii_case("WDAGUtilityAccount")
    );
    let home = home();
    let sites = [("north", "left"), ("south", "right")];
    for (site, consumer) in sites {
        install_meter(&home, site, 1, "sample.lab");
        change_package(&home, site, |p| {
            let ext = &mut p["extensions"]["local.rmt.workbench"];
            ext["requires"]["capabilities"] =
                json!(["services.bindings.v1", "services.shortcuts.v2"]);
            ext["runtimeService"]["contract"]["shortcuts"] = json!(true);
        });
        fs::write(
            home.0.join("plugins").join(site).join("server.mjs"),
            r#"
            import {serve} from "./service.mjs"
            await serve("meter",1,ctx=>{
                let n=0,active=false
                ctx.on("emergency",()=>{n++})
                ctx.register("save",()=>true)
                ctx.register("read",async()=>{
                    if(!active){
                        await ctx.shortcuts.arm("F18")
                        await ctx.shortcuts.arm("F19")
                        active=true
                    }
                    return {site:"SITE",n,pid:process.pid}
                })
            })
        "#
            .replace("SITE", site),
        )
        .unwrap();
        install_reader(&home, consumer, 1);
    }
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    for (site, _) in sites {
        enable(&ext, site);
    }
    for (site, consumer) in sites {
        let proposal = propose(&ext, consumer, Value::Null, installation(&ext, site)).unwrap();
        ext.select_provider(*proposal).unwrap();
        enable(&ext, consumer);
    }
    let mut desk = Desk::open(&ext, &home);
    let left = reader(&ext, "left", 1);
    let right = reader(&ext, "right", 1);
    let first = desk.read(left.clone());
    let second = desk.read(right.clone());
    assert_ne!(first["pid"], second["pid"]);
    let verify = |desk: &mut Desk, key, expected: &[&str]| {
        services::sandbox_press(key);
        let mut received = Vec::new();
        let start = std::time::Instant::now();
        while received.len() < expected.len() {
            desk.hub.maintain();
            if let Ok(Output::Packet(packet)) = desk.rx.recv_timeout(Duration::from_millis(50)) {
                assert_eq!(packet["event"], "services.priorityStop", "{packet}");
                assert_eq!(packet["data"]["status"], "received");
                received.push(packet["data"]["plugin"].as_str().unwrap().to_string());
            }
            assert!(
                start.elapsed() < Duration::from_secs(6),
                "回执不完整 {received:?}"
            );
        }
        received.sort();
        assert_eq!(received, expected);
    };
    verify(&mut desk, VK_F18, &["north", "south"]);
    assert_eq!(desk.read(left.clone())["n"], 1);
    assert_eq!(desk.read(right)["n"], 1);
    toggle(&ext, "south", false);
    let start = std::time::Instant::now();
    loop {
        desk.hub.maintain();
        if let Ok(Output::Task(report)) = desk.rx.recv_timeout(Duration::from_millis(50))
            && report.data.is_none()
        {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(8), "停用后连接未关闭");
    }
    verify(&mut desk, VK_F19, &["north"]);
    let remaining = desk.read(left);
    assert_eq!(remaining["pid"], first["pid"]);
    assert_eq!(remaining["n"], 2);
    drop(desk);
    ext.tools.shutdown();
}
