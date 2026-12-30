//! Uses the production directory, hub, service SDK, and task ledger without a
//! desktop, WebView or event loop. No access to the user's installed plugins.
mod activation;
mod admission;
mod delegation;
mod providers;
mod storage;
use super::{Request, tasks};
use crate::{
    extensions::Extensions,
    services::{self, Delivery, Hub, Report},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

struct Home(PathBuf);
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
enum Output {
    Packet(Value),
    Task(Report),
}
struct Headless(mpsc::Sender<Output>);
impl Delivery for Headless {
    fn packet(&self, value: Value) {
        let _ = self.0.send(Output::Packet(value));
    }
    fn task(&self, report: Report) {
        let _ = self.0.send(Output::Task(report));
    }
    fn review(&self, _: &crate::plugins::service::Provider, _: &Value) {
        panic!("unexpected approval")
    }
    #[cfg(windows)]
    fn pick(&self, _: String, _: u64, _: bool) -> Result<(), String> {
        Err("no desktop".into())
    }
}

fn request(id: u64, method: &str, params: Value) -> Request {
    Request {
        epoch: "test".into(),
        id,
        method: method.into(),
        params,
    }
}
fn enable(ext: &Extensions, name: &str) -> Value {
    let snapshot = ext.tools.snapshot();
    let plugin = snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("cannot find {name} {snapshot}"));
    let stamp = plugin["stamp"].clone();
    let mut change = json!({"name":name,"stamp":stamp,"enabled":true});
    if let Some(roles) = plugin["runtimeService"]["channels"].as_object() {
        change["allowServices"] = json!(roles.keys().collect::<Vec<_>>());
    }
    ext.reload(Some(serde_json::from_value(change).unwrap()))
        .unwrap();
    stamp
}

fn package(home: &Home, name: &str, settings: Value) -> PathBuf {
    let dir = home.0.join("plugins").join(name);
    fs::create_dir_all(&dir).unwrap();
    let doc = json!({"$schema":"https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
        "name":name,"version":"1.0.0","extensions":{"local.rmt.workbench":settings}});
    fs::write(dir.join("plugin.json"), doc.to_string()).unwrap();
    dir
}

fn run(script: &str, check: impl FnOnce(&mut Hub, Request, &mpsc::Receiver<Output>)) {
    run_with_directory(script, |hub, req, rx, _, _| check(hub, req, rx))
}

fn run_with_directory(
    script: &str,
    check: impl FnOnce(&mut Hub, Request, &mpsc::Receiver<Output>, &Extensions, &Home),
) {
    run_with_service(script, |_| {}, check);
}

fn run_with_service(
    script: &str,
    configure: impl FnOnce(&mut Value),
    check: impl FnOnce(&mut Hub, Request, &mpsc::Receiver<Output>, &Extensions, &Home),
) {
    let home = Home(
        dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rmt-headless-{}", rmt_workbench::storage::unique())),
    );
    let plugin = home.0.join("plugins");
    let provider = plugin.join("example-service");
    let client = plugin.join("example-client");
    fs::create_dir_all(&provider).unwrap();
    fs::create_dir_all(&client).unwrap();
    let mut doc: Value = serde_json::from_str(include_str!(
        "../../packs/examples/service-provider/plugin.json"
    ))
    .unwrap();
    doc["extensions"]["local.rmt.workbench"]["runtimeService"]["taskSource"] = json!("headless");
    configure(&mut doc["extensions"]["local.rmt.workbench"]["runtimeService"]);
    fs::write(provider.join("plugin.json"), doc.to_string()).unwrap();
    fs::write(
        provider.join("service.mjs"),
        include_str!("../../sdk/service.mjs"),
    )
    .unwrap();
    fs::write(provider.join("server.mjs"), script).unwrap();
    fs::write(
        client.join("plugin.json"),
        include_str!("../../packs/examples/service-client/plugin.json"),
    )
    .unwrap();
    fs::write(
        client.join("main.js"),
        include_str!("../../packs/examples/service-client/main.js"),
    )
    .unwrap();
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    let source = enable(&ext, "example-service");
    let caller = enable(&ext, "example-client");
    let (tx, rx) = mpsc::channel();
    let mut hub = Hub::new(
        home.0.clone(),
        ext.directory.clone(),
        ext.tools.clone(),
        Arc::new(Headless(tx)),
        Arc::new(Mutex::new("test".into())),
        false,
    );
    let req = request(
        1,
        "services.call",
        json!({"caller":"example-client","stamp":caller,"providerStamp":source,
        "operation":"say","params":{"id":"headless-run"},"version":1,"service":"echo","admittedAt":services::tick()}),
    );
    check(&mut hub, req, &rx, &ext, &home);
    drop(hub);
    ext.tools.shutdown();
}
const LIMIT: Duration = Duration::from_secs(8);

#[test]
fn starts_and_settles_one_run_without_a_window() {
    run(
        r#"import {serve} from "./service.mjs"
      await serve("echo",1,ctx=>ctx.register("say",({id})=>{
        const job=ctx.tasks.start({id,name:"Headless",stop(){}})
        job.finish("success","done")
        return id
      }))"#,
        |hub, req, rx| {
            let mut ledger = tasks::Service::default();
            ledger.begin("test");
            hub.call(&req);
            let mut reports = 0;
            loop {
                match rx.recv_timeout(LIMIT).unwrap() {
                    Output::Packet(value) => {
                        assert_eq!(value["value"], "headless-run", "{value}");
                        break;
                    }
                    Output::Task(report) => {
                        ledger.native(report);
                        reports += 1;
                    }
                }
            }
            assert_eq!(reports, 2);
            let lookup = ledger
                .handle(request(
                    2,
                    "tasks.lookup",
                    json!({"source":"headless","id":"headless-run"}),
                ))
                .unwrap();
            assert_eq!(lookup["state"], "success");
            let view = hub
                .catalog(&request(3, "services.list", Value::Null))
                .unwrap();
            assert_eq!(view[0]["health"]["runs"], 0);
            assert_eq!(view[0]["health"]["status"], "available");
        },
    );
}

#[test]
fn portable_provider_computes_and_isolates_consecutive_calls() {
    run(
        r#"import {serve} from "./service.mjs"
        await serve("echo",1,ctx=>ctx.register("say",({items})=>{
            const byName = new Map()
            for(const {name,count} of items){
                const key=name.normalize("NFC")
                byName.set(key,(byName.get(key)??0)+count)
            }
            return Object.fromEntries(byName)
        }))"#,
        |hub, mut req, rx| {
            for (id, items, expected) in [
                (
                    1,
                    json!([{"name":"é","count":2},{"name":"e\u{301}","count":5},{"name":"便签","count":-3}]),
                    json!({"é":7,"便签":-3}),
                ),
                (2, json!([{"name":"便签","count":42}]), json!({"便签":42})),
            ] {
                req.id = id;
                req.params["params"] = json!({"items":items});
                req.params["admittedAt"] = json!(services::tick());
                hub.call(&req);
                let Output::Packet(value) = rx.recv_timeout(LIMIT).unwrap() else {
                    panic!("unexpected task or provider exit")
                };
                assert_eq!(value["value"], expected, "{value}");
            }
        },
    );
}

#[test]
fn rejected_handshake_never_sends_a_business_request_or_raw_stderr() {
    run(
        r#"process.stderr.write("SyntaxError: private-key\n")
       process.stdout.write(JSON.stringify({op:"ready",api:99,service:"echo"})+"\n")
       process.stdin.resume()"#,
        |hub, req, rx| {
            hub.call(&req);
            let Output::Task(end) = rx.recv_timeout(LIMIT).unwrap() else {
                panic!("connection must be retired before rejecting pending calls")
            };
            assert!(end.data.is_none());
            let Output::Packet(reply) = rx.recv_timeout(LIMIT).unwrap() else {
                panic!("missing handshake rejection")
            };
            assert_eq!(reply["error"]["code"], "notDispatched", "{reply}");
            let view = hub
                .catalog(&request(2, "services.list", Value::Null))
                .unwrap();
            assert_eq!(view[0]["health"]["reason"], "handshakeRejected", "{view}");
            assert_eq!(view[0]["health"]["phase"], "terminated");
            assert_eq!(view[0]["health"]["diagnostics"], json!(["脚本语法错误"]));
            assert!(!view.to_string().contains("private-key"));
        },
    );
}

#[test]
fn blocked_first_write_obeys_the_handshake_deadline() {
    // A short real-world greeting will usually fit the OS pipe. Enlarge it
    // to force backpressure before the first byte can be acknowledged.
    run("setTimeout(()=>process.exit(0),12000)", |hub, req, rx| {
        hub.start_fixture("echo", |p| {
            p.permissions.insert("x".repeat(2 * 1024 * 1024));
        });
        hub.call(&req);
        let Output::Task(end) = rx.recv_timeout(LIMIT).expect("supervisor stalled in hello") else {
            panic!("expected termination before pending callbacks")
        };
        assert!(end.data.is_none());
        let Output::Packet(reply) = rx.recv_timeout(LIMIT).unwrap() else {
            panic!("missing reply")
        };
        assert_eq!(reply["error"]["code"], "notDispatched", "{reply}");
        let view = hub
            .catalog(&request(2, "services.list", Value::Null))
            .unwrap();
        assert_eq!(view[0]["health"]["reason"], "handshakeTimeout", "{view}");
        assert_eq!(view[0]["health"]["phase"], "terminated");
    });
}
