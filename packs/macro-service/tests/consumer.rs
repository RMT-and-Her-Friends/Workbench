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
            events: Vec::new(),
        };
        client.send(
            json!({"api":1,"service":"macro","version":1,"registration":1,
            "providerStamp":stamp,"root":home.0,"permissions":["data.root"]}),
        );
        let ready = client.read();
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
    assert!(client.request("stop", json!({"id":id})).unwrap().is_null());
    let stopped = client.wait_for("macro.done");
    assert_eq!(stopped["cancelled"], true);
    assert_eq!(stopped["returned"], false);
    assert!(
        client
            .events
            .iter()
            .all(|e| e["data"]["id"] == id && e["event"] != "macro.step")
    );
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
