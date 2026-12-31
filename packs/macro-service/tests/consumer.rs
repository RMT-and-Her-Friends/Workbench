//! A v1 client using JSON lines, with no dependencies on the macro frontend,
//! the workbench or the service implementation. No tool or shortcut is run.
use rmt_service_contract::{check, negotiate};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{LazyLock, mpsc},
    thread,
    time::{Duration, Instant},
};

static CONTRACT: LazyLock<Value> = LazyLock::new(|| {
    let mut manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
    manifest["extensions"]["local.rmt.workbench"]["runtimeService"]["contract"].take()
});

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let root = std::env::temp_dir().join(rmt_runtime::storage::unique());
        fs::create_dir(&root).unwrap();
        let home = Self(dunce::canonicalize(root).unwrap());
        // A running service or worker must not lock Cargo's binary on Windows.
        fs::copy(env!("CARGO_BIN_EXE_rmt-macro-service"), home.binary()).unwrap();
        home
    }
    fn binary(&self) -> PathBuf {
        self.0
            .join(format!("fixture{}", std::env::consts::EXE_SUFFIX))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Client {
    child: Child,
    frames: mpsc::Receiver<String>,
    deadline: Instant,
    serial: u64,
    reject_owner: Option<&'static str>,
    tasks: Vec<Value>,
    events: Vec<Value>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn connect(home: &Home, stamp: &str) -> Self {
        Self::handshake(home, stamp, false)
    }
    fn handshake(home: &Home, stamp: &str, emergency: bool) -> Self {
        let mut command = Command::new(home.binary());
        command.current_dir(&home.0).env_clear();
        for key in ["SystemRoot", "TEMP", "TMP", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, frames) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            frames,
            deadline: Instant::now() + Duration::from_secs(30),
            serial: 0,
            reject_owner: None,
            tasks: vec![],
            events: Vec::new(),
        };
        client.send(
            json!({"api":1,"service":"macro","version":1,"registration":1,
            "taskSource":"macro","taskIdentity":1,"taskAdmission":1,"emergencyReceipts":emergency,
            "providerStamp":stamp,"storage":{"version":1,"id":"e".repeat(64),"directory":home.0,
                "exchange":home.0.join("exchange")},"permissions":["data.private","data.exchange"]}),
        );
        let ready = client.read();
        if emergency {
            assert_eq!(ready["emergencyReceipts"], true);
        }
        assert!(negotiate("macro", 1, &CONTRACT, &ready).unwrap().verified());
        client
    }
    fn send(&mut self, msg: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{msg}").unwrap();
    }
    fn read(&mut self) -> Value {
        let line = self
            .frames
            .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    // Replies and events may interleave, including a step before the run reply.
    fn receive(&mut self) -> Option<Value> {
        let frame = self.read();
        if let Some(rpc) = frame.get("rpc") {
            assert!(matches!(
                frame["op"].as_str(),
                Some("entries" | "shortcuts")
            ));
            self.send(json!({"rpc":rpc,"result":[]}));
        } else if frame["op"] == "task" && frame["activity"] != true {
            let n = frame["id"].as_u64().expect("missing admission number");
            assert!(n > 0);
            if frame["start"] == true {
                assert_eq!(frame["state"], "queued");
                assert_eq!(frame["canStop"], true);
                assert!(!self.tasks.iter().any(|t| t["id"] == n));
                let receipt = if self
                    .reject_owner
                    .is_some_and(|owner| frame["owner"] == owner)
                {
                    self.reject_owner = None;
                    json!({"request":n,"state":"rejected"})
                } else {
                    json!({"request":n,"state":"active","taskId":format!("host-{n}")})
                };
                self.send(json!({"taskAdmission":receipt}));
            } else {
                assert!(
                    self.tasks.iter().any(|t| t["start"] == true
                        && t["id"] == n
                        && t["runId"] == frame["runId"])
                );
            }
            self.tasks.push(frame);
        } else if let Some(topic) = frame["event"].as_str() {
            let name = topic.strip_prefix("macro.").unwrap();
            let shape = &CONTRACT["events"][name];
            assert!(shape.is_object(), "undeclared {topic}");
            check(shape, &frame["data"]).unwrap_or_else(|e| panic!("{topic}: {e}"));
            self.events.push(frame);
        } else if frame["epoch"] == "runtime" && frame["id"].is_u64() {
            return Some(frame);
        }
        None
    }
    fn request(&mut self, name: &str, params: Value) -> Result<Value, Value> {
        let rule = &CONTRACT["operations"][name];
        check(&rule["params"], &params).unwrap_or_else(|e| panic!("{name} params: {e}"));
        self.serial += 1;
        self.send(json!({"epoch":"runtime","id":self.serial,"method":format!("macro.{name}"),"params":params}));
        loop {
            if let Some(mut msg) = self.receive() {
                assert_eq!(msg["id"], self.serial);
                if let Some(error) = msg.get("error") {
                    return Err(error.clone());
                }
                let value = msg.get_mut("value").expect("missing result").take();
                check(&rule["result"], &value).unwrap_or_else(|e| panic!("{name} result: {e}"));
                return Ok(value);
            }
        }
    }
    fn wait_for(&mut self, topic: &str) -> Value {
        loop {
            if let Some(event) = self.events.iter().find(|frame| frame["event"] == topic) {
                return event["data"].clone();
            }
            assert!(self.receive().is_none());
        }
    }
    fn finish(mut self) {
        self.send(json!({"shutdown":true}));
        self.child.stdin.take();
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < self.deadline, "service did not exit");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn acknowledged_emergency_survives_process_loss_while_the_scheduler_is_blocked() {
    let home = Home::new();
    let stamp = &"a".repeat(64);
    let mut client = Client::handshake(&home, stamp, true);
    let book = client.request("open", Value::Null).unwrap();
    assert_eq!(book["triggers"]["paused"], false);

    // 暂不答复目录查询，保证调度器仍在等待原请求，不依赖杀进程的时序。
    client.send(json!({"epoch":"runtime","id":2,"method":"macro.open","params":null}));
    let query = client.read();
    assert_eq!(query["op"], "entries", "{query}");
    client.send(json!({"emergency":true,"emergencyReceipt":"1"}));
    assert_eq!(
        client.read(),
        json!({"emergencyReceipt":"1","accepted":true})
    );
    drop(client);

    let mut recovered = Client::connect(&home, stamp);
    let book = recovered.request("open", Value::Null).unwrap();
    assert_eq!(book["triggers"]["paused"], true);
    let resumed = recovered
        .request("pauseTriggers", json!({"paused":false}))
        .unwrap();
    assert_eq!(resumed["paused"], false);
    recovered.finish();

    let mut next = Client::connect(&home, stamp);
    assert_eq!(
        next.request("open", Value::Null).unwrap()["triggers"]["paused"],
        false
    );
    next.finish();
}

#[test]
fn emergency_does_not_claim_success_if_pause_cannot_be_published() {
    let home = Home::new();
    let mut client = Client::handshake(&home, &"a".repeat(64), true);
    client.request("open", Value::Null).unwrap();
    let file = home.0.join("macros/trigger-pause.json");
    fs::create_dir(&file).unwrap();
    client.send(json!({"emergency":true,"emergencyReceipt":"2"}));
    assert_eq!(
        client.read(),
        json!({"emergencyReceipt":"2","accepted":false})
    );
    let status = client.request("open", Value::Null).unwrap();
    assert_eq!(status["triggers"]["paused"], true);
    assert_eq!(status["triggers"]["pauseWriteFailed"], true);
    assert!(file.is_dir());
    client.finish();
}

#[test]
fn old_and_current_clients_see_one_execution_and_can_stop_before_the_first_step() {
    let home = Home::new();
    let stamp = &"a".repeat(64);
    let mut client = Client::connect(&home, stamp);
    let book = client.request("open", Value::Null).unwrap();
    let item = json!({"id":"demo","kind":"macro","name":"Fixture",
        "steps":[{"id":"ret","kind":"return","value":42}],
        "triggers":[{"id":"t","kind":"startup","enabled":true}]});
    // Pre-receipt clients can still write an explicit reference-versioned book.
    let saved = client
        .request(
            "put",
            json!({"revision":book["revision"],"referenceVersion":2,
        "library":{"version":1,"items":[item]},"created":["demo"]}),
        )
        .unwrap();
    let revision = &saved["revision"];
    let stale = client
        .request(
            "run",
            json!({"id":"denied","macroId":"demo","revision":"stale"}),
        )
        .unwrap_err();
    assert_eq!(stale["code"], "macroConflict");
    assert!(
        client.tasks.is_empty(),
        "conflicting revision reached admission"
    );
    client.reject_owner = Some("demo");
    client
        .request(
            "run",
            json!({"id":"blocked","macroId":"demo","revision":revision}),
        )
        .unwrap_err();
    assert_eq!(client.tasks.len(), 1);
    assert_eq!(client.tasks[0]["runId"], "blocked");
    assert_eq!(client.request("instances", Value::Null).unwrap(), json!([]));
    assert!(client.events.is_empty());
    let id = "10000000-0000-4000-8000-000000000001";
    client
        .request(
            "run",
            json!({"id":id,"macroId":"demo","revision":revision,"debug":true}),
        )
        .unwrap();
    let paused = client.wait_for("macro.debug");
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["id"], id);
    let snapshot = client.request("instances", json!({})).unwrap();
    assert_eq!(snapshot[0]["debug"], paused);
    let registered = &client.tasks[1];
    assert_eq!(registered["runId"], id);
    assert_eq!(registered["kind"], "调试");
    assert_eq!(registered["owner"], "demo");
    let n = registered["id"].clone();
    client.send(json!({"control":"stop","run":n}));
    let stopped = client.wait_for("macro.done");
    assert_eq!(stopped["cancelled"], true);
    assert_eq!(stopped["returned"], false);
    assert!(
        client
            .events
            .iter()
            .all(|e| e["data"]["id"] == id && e["event"] != "macro.step")
    );
    let result = client.tasks.last().unwrap();
    assert_eq!(result["state"], "stopped");
    assert_eq!(result["id"], n);
    client.events.clear();
    let another = "10000000-0000-4000-8000-000000000002";
    client
        .request(
            "run",
            json!({"id":another,"macroId":"demo","revision":revision,"debug":true}),
        )
        .unwrap();
    assert_eq!(client.wait_for("macro.debug")["id"], another);
    client.send(json!({"control":"stop","run":n}));
    client.send(json!({"control":"stop","run":another}));
    assert_eq!(
        client.request("instances", Value::Null).unwrap()[0]["start"]["id"],
        another
    );
    assert!(
        client
            .request("stop", json!({"id":another}))
            .unwrap()
            .is_null()
    );
    assert_eq!(client.wait_for("macro.done")["cancelled"], true);
    client.finish();

    for legacy in [true, false] {
        let mut client = Client::connect(&home, stamp);
        assert_eq!(
            client.request("open", json!({})).unwrap()["revision"],
            *revision
        );
        let mut ready = json!({"revision":revision});
        if !legacy {
            ready["blocked"] = json!(false);
        }
        let response = client.request("ready", ready).unwrap();
        let first = if legacy {
            "macro.trigger"
        } else {
            "macro.started"
        };
        let start = client.wait_for(first);
        assert_eq!(start["triggerId"], "t");
        assert_eq!(start["macroId"], "demo");
        let run =
            json!({"id":start["id"],"macroId":"demo","trigger":start["id"],"revision":revision});
        if legacy {
            assert!(response.is_null());
            assert!(client.request("run", run.clone()).unwrap().is_null());
        } else {
            assert_eq!(response["hostTriggers"], true);
            assert_eq!(&start["revision"], revision);
        }
        let done = client.wait_for("macro.done");
        assert_eq!(client.tasks[0]["runId"], start["id"]);
        assert_eq!(client.tasks[0]["kind"], "自动触发");
        assert_eq!(client.tasks.last().unwrap()["state"], "success");
        assert_eq!(
            client.tasks.iter().filter(|t| t["start"] == true).count(),
            1
        );
        assert_eq!(done["returnValue"], "42");
        assert_eq!(done["returned"], true);
        assert_eq!(done["cancelled"], false);
        assert!(client.request("run", run).is_err(), "trigger replay");
        assert_eq!(client.request("instances", Value::Null).unwrap(), json!([]));
        let sequence: Vec<_> = client
            .events
            .iter()
            .filter(|e| e["data"]["id"] == start["id"] && e["event"] != "macro.hotkey")
            .map(|e| {
                (
                    e["event"].as_str().unwrap(),
                    e["data"]["step"]["state"].as_str(),
                )
            })
            .collect();
        assert_eq!(
            sequence,
            [
                (first, None),
                ("macro.step", Some("running")),
                ("macro.step", Some("success")),
                ("macro.done", None)
            ]
        );
        client.finish();
    }
    // A replacement binary with access to the same storage gets no old trust.
    let mut replacement = Client::connect(&home, &"b".repeat(64));
    let reopened = replacement.request("open", json!({})).unwrap();
    assert_eq!(&reopened["revision"], revision);
    assert!(reopened["triggers"]["errors"]["t"].is_string());
    replacement
        .request("ready", json!({"revision":revision,"blocked":false}))
        .unwrap();
    assert!(
        replacement
            .request(
                "run",
                json!({"id":"untrusted","macroId":"demo","revision":revision})
            )
            .is_err()
    );
    assert_eq!(
        replacement.request("instances", json!({})).unwrap(),
        json!([])
    );
    assert!(!replacement.events.iter().any(|e| matches!(
        e["event"].as_str(),
        Some("macro.started" | "macro.step" | "macro.done" | "macro.trigger")
    )));
    replacement.finish();
}

#[test]
fn asynchronous_child_needs_its_own_admission_before_publication_or_execution() {
    for reject in [true, false] {
        let home = Home::new();
        let mut client = Client::connect(&home, &"c".repeat(64));
        let book = client.request("open", Value::Null).unwrap();
        let items = json!([
            {"kind":"macro","id":"parent","name":"Parent","steps":[
                {"kind":"call","id":"launch","macroId":"child","args":{},"mode":"async","saveAs":"task"},
                {"kind":"task","id":"wait","op":"wait","taskId":{"$var":"task"},"timeoutMs":0,"saveAs":"answer"},
                {"kind":"return","id":"result","value":{"$var":"answer"}}
            ]},
            {"kind":"macro","id":"child","name":"Child","steps":[
                {"kind":"return","id":"ret","value":42}
            ], "action":{"enabled":true,"inputs":[]}}
        ]);
        let saved = client
            .request(
                "put",
                json!({"revision":book["revision"],"referenceVersion":2,
            "library":{"version":1,"items":items},"created":["parent","child"]}),
            )
            .unwrap();
        if reject {
            client.reject_owner = Some("child");
        }
        client
            .request(
                "run",
                json!({"id":"test","macroId":"parent","revision":saved["revision"]}),
            )
            .unwrap();
        let terminal = loop {
            if let Some(e) = client
                .events
                .iter()
                .find(|e| e["event"] == "macro.done" && e["data"]["id"] == "test")
            {
                break e["data"].clone();
            }
            assert!(client.receive().is_none());
        };
        let starts: Vec<_> = client.tasks.iter().filter(|t| t["start"] == true).collect();
        assert_eq!(starts.len(), 2, "{:?}", client.events);
        let child = starts[1];
        assert_eq!(child["parentId"], "test");
        assert_eq!(child["owner"], "child");
        assert_eq!(child["kind"], "跟随父任务");
        assert_eq!(child["saveAs"], "task");
        let child_id = child["runId"].clone();
        assert_ne!(starts[0]["id"], child["id"]);
        if reject {
            assert!(terminal["error"].is_string());
            assert!(
                !client
                    .events
                    .iter()
                    .any(|e| e["event"] == "macro.task" || e["data"]["id"] == child_id)
            );
            assert_eq!(
                client
                    .tasks
                    .iter()
                    .filter(|t| t["runId"] == child_id)
                    .count(),
                1
            );
        } else {
            assert_eq!(terminal["returnValue"], "42");
            let child_done = client.wait_for("macro.task");
            assert_eq!(child_done["id"], child_id);
            while !client
                .events
                .iter()
                .any(|e| e["event"] == "macro.done" && e["data"]["id"] == child_id)
            {
                assert!(client.receive().is_none());
            }
            assert_eq!(
                client
                    .tasks
                    .iter()
                    .filter(|t| t["state"] == "success")
                    .count(),
                2
            );
        }
        assert_eq!(client.request("instances", Value::Null).unwrap(), json!([]));
        client.finish();
    }
}

#[test]
fn paused_parent_keeps_sync_values_and_starts_one_fresh_async_worker() {
    let home = Home::new();
    let mut client = Client::connect(&home, &"d".repeat(64));
    let revision = client.request("open", Value::Null).unwrap()["revision"].clone();
    let mut library = json!({"version":1,"items":[
        {"kind":"macro","id":"root","name":"原运行","steps":[
            {"kind":"call","id":"first","macroId":"leaf","linkedPresetId":"link","args":{},"saveAs":"old"},
            {"kind":"call","id":"second","macroId":"leaf","linkedPresetId":"link","args":{},"mode":"async","saveAs":"task"},
            {"kind":"task","id":"wait","op":"wait","taskId":{"$var":"task"},"timeoutMs":5000,"saveAs":"new"},
            {"kind":"return","id":"result","value":[{"$var":"old"},{"$var":"new"}]}
        ]},
        {"kind":"macro","id":"leaf","name":"读数","action":{"enabled":false,
            "inputs":[{"id":"i","name":"x","type":"number","default":3}],
            "presets":[{"id":"link","name":"常用","args":{"x":11}}]},
            "steps":[{"kind":"return","id":"value","value":{"$var":"参数.x"}}]}
    ]});
    let saved = client
        .request(
            "put",
            json!({"revision":revision,"referenceVersion":2,
        "library":library,"created":["root","leaf"]}),
        )
        .unwrap();
    client
        .request(
            "run",
            json!({"id":"parent","macroId":"root","revision":saved["revision"],"debug":true}),
        )
        .unwrap();
    let paused = client.wait_for("macro.debug");
    assert_eq!(paused["state"], "paused");
    library["items"][1]["action"]["presets"][0]["args"]["x"] = json!(23);
    client
        .request(
            "put",
            json!({"revision":saved["revision"],"referenceVersion":2,"library":library}),
        )
        .unwrap();
    client
        .request(
            "debug",
            json!({"id":"parent","action":"continue","pauseId":paused["pauseId"]}),
        )
        .unwrap();
    loop {
        if let Some(frame) = client
            .events
            .iter()
            .find(|frame| frame["event"] == "macro.done" && frame["data"]["id"] == "parent")
        {
            assert_eq!(frame["data"]["error"], Value::Null, "{frame}");
            assert_eq!(
                serde_json::from_str::<Value>(frame["data"]["returnValue"].as_str().unwrap())
                    .unwrap(),
                json!([11, 23])
            );
            break;
        }
        assert!(client.receive().is_none());
    }
    assert_eq!(
        client
            .tasks
            .iter()
            .filter(|t| t["start"] == true && t["owner"] == "leaf")
            .count(),
        1
    );
    client.finish();
}

#[test]
fn offline_form_survives_restart_without_becoming_a_provider() {
    let home = Home::new();
    let stamp = &"a".repeat(64);
    let mut client = Client::connect(&home, stamp);
    let revision = client.request("open", Value::Null).unwrap()["revision"].clone();
    let step = json!({"kind":"tool","id":"missing","plugin":"absent","server":"s",
        "rawName":"type","definition":"d","args":{"text":"原值"},
        "actionForm":{"plugin":"absent","server":"s","rawName":"type","definition":"d",
        "parameters":{"properties":{"text":{"type":"string"}},"required":["text"]}}});
    client
        .request(
            "put",
            json!({"revision":revision,"referenceVersion":2,
        "library":{"version":1,"items":[{"kind":"macro","id":"demo","name":"离线","steps":[step]}]},
        "created":["demo"]}),
        )
        .unwrap();
    drop(client);
    let mut client = Client::connect(&home, stamp);
    let book = client.request("open", Value::Null).unwrap();
    assert_eq!(book["library"]["items"][0]["steps"][0], step);
    client
        .request(
            "run",
            json!({"id":"offline","macroId":"demo","revision":book["revision"]}),
        )
        .unwrap_err();
    assert!(client.tasks.is_empty());
}
