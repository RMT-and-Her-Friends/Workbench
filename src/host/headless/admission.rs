//! Real transport, missing replies and a stalled window subscriber.
use super::*;

#[test]
fn admitted_service_reconciles_a_lost_receipt_without_starting_a_second_task() {
    run(
        r#"import {serve} from "./service.mjs"
        let actions=0
        await serve("echo",1,ctx=>ctx.register("say",async({id},{signal})=>{
          const task=await ctx.tasks.admit({id,name:"sample",stop(){}},{signal,timeout:600})
          actions++
          task.finish("success","done")
          return {id,actions,taskId:task.taskId}
        }))"#,
        |hub, req, rx| {
            let mut ledger = tasks::Service::default();
            ledger.begin("test");
            hub.call(&req);
            let mut order = Vec::new();
            let mut original = Value::Null;
            loop {
                match rx.recv_timeout(LIMIT).unwrap() {
                    Output::Packet(reply) => {
                        assert_eq!(reply["value"]["actions"], 1, "{reply}");
                        assert_eq!(reply["value"]["id"], "headless-run");
                        assert_eq!(reply["value"]["taskId"], original);
                        break;
                    }
                    Output::Task(mut report) => {
                        let frame = report.data.as_ref().unwrap();
                        if frame["start"] == true {
                            // Deliver the real registration to the ledger,
                            // but lose only the reply on the way back.
                            let (tx, _rx) = mpsc::sync_channel(0);
                            report.channel = tx.into();
                            order.push("register");
                        } else if frame["query"] == true {
                            order.push("query");
                        } else if frame["state"] == "running" {
                            order.push("running");
                        } else if frame["state"] == "success" {
                            order.push("success");
                        } else {
                            panic!("unexpected task report {frame}");
                        }
                        ledger.native(report);
                        let observed = ledger
                            .handle(request(
                                2,
                                "tasks.lookup",
                                json!({"source":"headless","id":"headless-run"}),
                            ))
                            .unwrap();
                        if original.is_null() {
                            original = observed["taskId"].clone();
                        }
                        assert!(original.is_string());
                        assert_eq!(observed["taskId"], original);
                        if order.len() <= 2 {
                            assert_eq!(observed["state"], "queued");
                        }
                    }
                }
            }
            assert_eq!(order, ["register", "query", "running", "success"]);
            let state = ledger
                .handle(request(3, "tasks.snapshot", json!({})))
                .unwrap();
            assert_eq!(state["recent"].as_array().unwrap().len(), 1);
            assert_eq!(state["recent"][0]["state"], "success");
        },
    );
}

#[test]
fn a_registration_that_never_reached_the_host_does_not_start_work() {
    run(
        r#"import {serve} from "./service.mjs"
        await serve("echo",1,ctx=>ctx.register("say",async({id},{signal})=>{
            try {
                const task=await ctx.tasks.admit({id,name:"sample",stop(){}},{signal,timeout:300})
                task.finish()
                return "started"
            } catch {return "refused"}
        }))"#,
        |hub, req, rx| {
            let mut ledger = tasks::Service::default();
            ledger.begin("test");
            hub.call(&req);
            let mut starts = 0;
            let mut queries = 0;
            loop {
                match rx.recv_timeout(LIMIT).unwrap() {
                    Output::Packet(reply) => {
                        assert_eq!(reply["value"], "refused", "{reply}");
                        break;
                    }
                    Output::Task(report) => {
                        let frame = report.data.as_ref().unwrap();
                        if frame["start"] == true {
                            starts += 1;
                            continue;
                        }
                        if frame["query"] == true {
                            queries += 1;
                        }
                        ledger.native(report);
                    }
                }
            }
            assert_eq!((starts, queries), (1, 1));
            assert_eq!(ledger.revision(), 0);
        },
    );
}

#[test]
fn unresponsive_view_cannot_block_registration_or_consume_an_interruption() {
    let home = Home(std::env::temp_dir().join(format!(
        "rmt-session-tasks-{}",
        rmt_workbench::storage::unique()
    )));
    fs::create_dir(&home.0).unwrap();
    let (wake, notifications) = mpsc::channel();
    let core = tasks::Registry::open(&home.0, move || wake.send(()).unwrap());
    core.begin("test");
    let (worker, controls) = mpsc::sync_channel(8);
    let producer = core.clone();
    let thread = std::thread::spawn(move || {
        let emit = |id: &str, value| {
            producer.native(Report {
                instance: id.into(),
                channel: worker.clone().into(),
                data: value,
            })
        };
        for instance in ["a", "b"] {
            emit(
                instance,
                Some(
                    json!({"id":1,"runId":"1","source":"sample","start":true,"name":"job","kind":"demo","state":"queued","canStop":true}),
                ),
            );
            let reply = controls.recv_timeout(LIMIT).unwrap();
            assert_eq!(reply["taskAdmission"]["state"], "active");
            for step in 1..=100 {
                emit(
                    instance,
                    Some(
                        json!({"id":1,"runId":"1","source":"sample","state":"running","step":step}),
                    ),
                );
            }
        }
        assert_eq!(
            controls.recv_timeout(LIMIT).unwrap(),
            json!({"control":"stop","run":1})
        );
        emit("a", None);
        emit("b", None);
    });
    // Leave the subscriber's notification unread throughout the test.
    let deadline = std::time::Instant::now() + LIMIT;
    let mut snapshot;
    loop {
        snapshot = core
            .handle(request(1, "tasks.snapshot", json!({})))
            .unwrap();
        if snapshot["active"][1]["step"] == 100 {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let old = &snapshot["active"][0];
    assert_ne!(old["id"], snapshot["active"][1]["id"]);
    let stopped = core
        .handle(request(
            2,
            "tasks.control",
            json!({"id":old["id"],"source":"sample","action":"stop"}),
        ))
        .unwrap();
    assert_eq!(stopped["dispatched"], true);
    thread.join().unwrap();
    assert_eq!(notifications.try_iter().count(), 1);
    let notice = core.take_notice().unwrap();
    assert!(notice.counts_changed);
    let event = json!(notice.change);
    assert_eq!(event["errors"], 2);
    assert_eq!(event["interrupted"].as_array().unwrap().len(), 2);
    for i in 0..2 {
        assert_eq!(
            event["interrupted"][i]["taskId"],
            snapshot["active"][i]["id"]
        );
    }
    assert!(core.take_notice().is_none());
    drop(core);
    let restored = tasks::Registry::open(&home.0, || {});
    restored.begin("test");
    let result = restored
        .handle(request(3, "tasks.snapshot", json!({})))
        .unwrap();
    assert_eq!(result["errors"], 2);
    assert_eq!(result["recent"].as_array().unwrap().len(), 2);
    assert_eq!(result["active"], json!([]));
}

#[test]
fn unconfirmed_project_registration_cannot_create_output_or_start_a_command() {
    project_interruption(Interrupt::LostReceipt);
}

#[test]
fn a_project_cannot_start_after_reactivation_during_admission() {
    project_interruption(Interrupt::DuringAdmission);
}

#[test]
fn a_project_cannot_spawn_a_stage_after_reactivation_during_progress_delivery() {
    project_interruption(Interrupt::BeforeSpawn);
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Interrupt {
    LostReceipt,
    DuringAdmission,
    BeforeSpawn,
}

fn project_interruption(when: Interrupt) {
    struct Observer {
        when: Interrupt,
        ext: Arc<Extensions>,
        stamp: Value,
        tasks: tasks::Registry,
        frames: Mutex<Vec<&'static str>>,
    }
    impl Delivery for Observer {
        fn packet(&self, _: Value) {
            panic!("unexpected business response")
        }
        fn task(&self, mut report: Report) {
            let kind = match &report.data {
                Some(data) if data["start"] == true => "start",
                Some(data) if data["query"] == true => "query",
                Some(data) if data["state"] == "stopped" => "stopped",
                Some(data) if data["step"] == 1 => "stage",
                Some(data) if data["state"] == "running" => "running",
                Some(_) => "other",
                None => "closed",
            };
            self.frames.lock().unwrap().push(kind);
            if self.when == Interrupt::LostReceipt {
                let (tx, _rx) = mpsc::sync_channel(0);
                report.channel = tx.into();
            }
            self.tasks.native(report);
            if matches!(
                (self.when, kind),
                (Interrupt::DuringAdmission, "start") | (Interrupt::BeforeSpawn, "stage")
            ) {
                let own = || {
                    let catalog = self.ext.directory.snapshot();
                    let activation = catalog
                        .activation("builder", self.stamp.as_str().unwrap())
                        .unwrap();
                    self.tasks.client(request(4,"tasks.client",json!({"op":"snapshot","params":{},
                        "client":{"caller":"builder","stamp":self.stamp,"callerActivation":activation.id()}})),&catalog).unwrap()
                };
                assert_eq!(own()["active"][0]["source"], "process:builder");
                super::activation::reactivate(&self.ext, "builder", &self.stamp);
                assert_eq!(own()["active"], json!([]));
            }
        }
        fn review(&self, _: &crate::plugins::service::Provider, _: &Value) {
            panic!("unexpected review")
        }
        #[cfg(windows)]
        fn pick(&self, _: String, _: u64, _: bool) -> Result<(), String> {
            Err("no desktop".into())
        }
    }
    let home = Home(
        dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "rmt-project-admission-{}",
                rmt_workbench::storage::unique()
            )),
    );
    let dir = package(
        &home,
        "builder",
        json!({"frontend":{"api":1,"views":["titlebar"],"permissions":["process.run","tasks.own"]}}),
    );
    fs::write(dir.join("main.js"), "export function activate(){}").unwrap();
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    let stamp = enable(&ext, "builder");
    let exe =
        rmt_workbench::platform::installed_program(if cfg!(windows) { "node.exe" } else { "node" })
            .unwrap();
    let grants = json!({"builder":{"stamp":stamp,"projects":{"demo":{"cwd":home.0,"stages":[{
        "name":"sample","exe":exe,"args":["-e","require('node:fs').writeFileSync('started.txt','wrong')"]
    }]}}}});
    fs::write(home.0.join("process-grants.json"), grants.to_string()).unwrap();
    let out = Arc::new(Observer {
        when,
        ext: ext.clone(),
        stamp: stamp.clone(),
        tasks: tasks::Registry::default(),
        frames: Default::default(),
    });
    out.tasks.begin("test");
    let mut hub = Hub::new(
        home.0.clone(),
        ext.directory.clone(),
        ext.tools.clone(),
        out.clone(),
        Arc::new(Mutex::new("test".into())),
        false,
    );
    let req = request(
        1,
        "process.run",
        json!({"caller":"builder","stamp":stamp,"project":"demo"}),
    );
    let result = hub.process(&req);
    let expected: &[&str] = match when {
        Interrupt::LostReceipt => {
            assert!(result.unwrap_err().contains("未确认任务登记"));
            &["start", "query", "stopped", "closed"]
        }
        Interrupt::DuringAdmission => {
            assert!(result.is_err(), "{result:?}");
            &["start", "stopped", "closed"]
        }
        Interrupt::BeforeSpawn => {
            result.unwrap();
            let start = std::time::Instant::now();
            while !out.frames.lock().unwrap().contains(&"closed") {
                assert!(start.elapsed() < LIMIT);
                std::thread::sleep(Duration::from_millis(5));
            }
            &["start", "running", "stage", "stopped", "closed"]
        }
    };
    drop(hub);
    ext.tools.shutdown();
    assert!(!home.0.join("started.txt").exists());
    assert_eq!(*out.frames.lock().unwrap(), expected);
    let state = out
        .tasks
        .handle(request(2, "tasks.snapshot", json!({})))
        .unwrap();
    assert_eq!(state["active"], json!([]));
    assert_eq!(state["recent"].as_array().unwrap().len(), 1);
    assert_eq!(state["recent"][0]["state"], "stopped");
    if when != Interrupt::BeforeSpawn {
        assert!(!home.0.join("builds").exists());
    }
}
