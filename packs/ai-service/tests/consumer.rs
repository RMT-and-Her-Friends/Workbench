//! Independent v1 client. No service implementation, chat UI, or native
//! service SDK is imported. The installed protocol and stdio are the boundary.
use rmt_service_contract::{check, negotiate};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(12);
const JOB: &str = "187d732d-1701-434f-ba54-fa6f5da74680";
const CHAT: &str = "4d592778-bcfe-4501-a436-b47504593b0d";
const OP: &str = "f9ae1e22-cdcd-4d01-8fcb-f61725cd46f0";

struct Profile(PathBuf);
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Client {
    child: Child,
    input: Receiver<Value>,
    contract: Value,
    events: Vec<Value>,
    serial: u64,
    reject_next: bool,
    tasks: Vec<Value>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn launch(root: &Path) -> Self {
        let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        let service = &manifest["extensions"]["local.rmt.workbench"]["runtimeService"];
        let mut child = Command::new(env!("CARGO_BIN_EXE_rmt-ai-service"));
        child.arg("--serve").current_dir(root).env_clear();
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                child.env(key, value);
            }
        }
        let mut child = child
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, input) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if tx
                    .send(serde_json::from_str(&line.unwrap()).unwrap())
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input,
            contract: service["contract"].clone(),
            events: vec![],
            serial: 0,
            reject_next: false,
            tasks: vec![],
        };
        client.send(json!({"api":1,"service":"ai","version":1,"registration":1,
            "taskSource":"chat","taskIdentity":1,"taskAdmission":1,
            "providerStamp":"d".repeat(64),"permissions":service["permissions"],
            "storage":{"version":1,"id":"e".repeat(64),"directory":root}}));
        let ready = client.next();
        assert!(
            negotiate("ai", 1, &client.contract, &ready)
                .unwrap()
                .verified()
        );
        client
    }

    fn send(&mut self, frame: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{frame}").unwrap();
    }

    fn next(&mut self) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let frame = self
                .input
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!("waiting for service after request {}: {error}", self.serial)
                });
            match frame["op"].as_str() {
                Some("log") => continue,
                Some("task") => {
                    let n = frame["id"].as_u64().expect("missing admission number");
                    assert!(n > 0);
                    if frame["start"] == true {
                        assert_eq!(frame["state"], "queued");
                        assert_eq!(frame["owner"], CHAT);
                        assert!(!self.tasks.iter().any(|t| t["id"] == n));
                        let receipt = if std::mem::take(&mut self.reject_next) {
                            json!({"request":n,"state":"rejected"})
                        } else {
                            json!({"request":n,"state":"active","taskId":format!("host-{n}")})
                        };
                        self.send(json!({"taskAdmission":receipt}));
                    } else {
                        assert!(self.tasks.iter().any(|t| t["start"] == true
                            && t["id"] == n
                            && t["runId"] == frame["runId"]));
                    }
                    self.tasks.push(frame);
                }
                Some("snapshot") => self.send(
                    json!({"rpc":frame["rpc"],"result":{"tools":[],"plugins":[],"servers":[]}}),
                ),
                Some("ready") | None => return frame,
                _ => panic!("unexpected broker call: {}", frame["op"]),
            }
        }
    }

    fn event(&mut self, frame: Value) {
        let name = frame["event"]
            .as_str()
            .unwrap()
            .strip_prefix("ai.")
            .unwrap();
        let schema = &self.contract["events"][name];
        assert!(schema.is_object());
        check(schema, &frame["data"]).unwrap();
        assert_eq!(frame["data"]["id"], JOB);
        assert!(
            self.events.iter().all(|v| v["event"] != "ai.done"),
            "event after done"
        );
        self.events.push(frame);
    }

    fn call(&mut self, operation: &str, params: Value) -> Value {
        self.request(operation, params)
            .unwrap_or_else(|error| panic!("{operation}: {error}"))
    }

    fn request(&mut self, operation: &str, params: Value) -> Result<Value, Value> {
        let rule = &self.contract["operations"][operation];
        assert!(rule.is_object());
        check(&rule["params"], &params).unwrap();
        self.serial += 1;
        self.send(json!({"epoch":"runtime","id":self.serial,"method":format!("ai.{operation}"),"params":params}));
        loop {
            let frame = self.next();
            if frame.get("event").is_some() {
                assert_ne!(
                    operation, "generate",
                    "generation event preceded the admission receipt"
                );
                self.event(frame);
                continue;
            }
            assert_eq!(frame["id"], self.serial);
            if let Some(error) = frame.get("error") {
                return Err(error.clone());
            }
            let result = frame.get("value").expect("absent result");
            check(&self.contract["operations"][operation]["result"], result).unwrap();
            return Ok(result.clone());
        }
    }

    fn shutdown(mut self) {
        self.send(json!({"shutdown":true}));
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            assert!(Instant::now() < deadline, "AI process failed to shut down");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

// Release the first delta, then wait for the client to inspect the live
// snapshot before completing the stream or asking the service to stop it.
fn partial_response(listener: &TcpListener, client: &Client) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + WAIT;
    let mut socket = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                while let Ok(frame) = client.input.try_recv() {
                    assert!(
                        matches!(frame["op"].as_str(), Some("task" | "log")),
                        "provider ended before reaching model: {frame}"
                    );
                }
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("model request did not arrive: {e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(WAIT)).unwrap();
    let mut reader = BufReader::new(&socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(reader.read_line(&mut headers).unwrap() > 0);
    }
    assert!(headers.starts_with("POST /v1/chat/completions "));
    let length = headers
        .to_ascii_lowercase()
        .lines()
        .find_map(|s| {
            s.strip_prefix("content-length: ")
                .map(|n| n.parse::<usize>().unwrap())
        })
        .unwrap();
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(payload["messages"][0]["content"], "question");
    assert!(payload.get("tools").is_none());
    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n").unwrap();
    socket
}

#[test]
fn real_provider_admits_before_streaming_stops_once_and_restores_legacy_and_current_reads() {
    for ending in ["success", "stop", "host", "settings"] {
        let profile = Profile(
            std::env::temp_dir().join(format!("ai-client-{}", rmt_runtime::storage::unique())),
        );
        fs::create_dir(&profile.0).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let mut client = Client::launch(&profile.0);
        let mut settings = json!({"base":base,"model":"fixture","key":""});
        client.call("configure", settings.clone());
        assert_eq!(client.call("history", Value::Null)["chats"], json!([]));
        let mut turn = json!({"id":JOB,"chatId":CHAT,"forkId":"ffa3d5be-a51b-48f1-b51b-871413b9bda8",
            "kind":"ask","content":"question","base":base,"model":"fixture","tools":[],"updated":1});
        let mut blocked = turn.clone();
        blocked["id"] = json!("1ae58172-690b-4ab6-83c4-82e2523015c0");
        let blocked_proposal = client.call("prepare", blocked.clone());
        blocked["ticket"] = blocked_proposal["ticket"].clone();
        blocked["decision"] = json!("send");
        client.reject_next = true;
        client.request("generate", blocked.clone()).unwrap_err();
        assert_eq!(client.tasks.len(), 1);
        assert_eq!(client.tasks[0]["runId"], blocked["id"]);
        assert_eq!(client.call("history", Value::Null)["chats"], json!([]));
        assert_eq!(client.call("streams", Value::Null), json!([]));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let proposal = client.call("prepare", turn.clone());
        turn["ticket"] = proposal["ticket"].clone();
        turn["decision"] = json!("send");
        let admitted = client.call("generate", turn);
        assert_eq!(client.tasks[1]["runId"], JOB);
        let n = client.tasks[1]["id"].clone();
        assert_eq!(admitted["messageCount"], 2);
        let mut socket = partial_response(&listener, &client);
        let first = client.next();
        assert_eq!(first["event"], "ai.delta");
        client.event(first);
        let live = client.call("streams", json!({}));
        assert_eq!(live[0]["chat"]["revision"], admitted["revision"]);
        assert_eq!(live[0]["text"], "first");
        assert!(live[0]["done"].is_null());
        match ending {
            "success" => socket.write_all(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n").unwrap(),
            "host" => {
                client.send(json!({"control":"stop","run":n}));
                let done = client.next();
                client.event(done);
            }
            "stop" => assert_eq!(client.call("stop",json!({"id":JOB})),Value::Null),
            _ => {
                settings["model"]=json!("replacement");
                settings["checkRunning"]=json!(true);
                assert_eq!(client.call("configure",settings.clone())["interrupts"]["generating"],1);
                settings["confirmStop"]=json!(true);
                client.call("configure",settings);
            }
        }
        if ending == "success" {
            socket.shutdown(std::net::Shutdown::Write).unwrap();
        } else {
            // Keep the model connection open until the service has exited.
            // The terminal event and the checkpoint must not require a new
            // byte, acknowledgement or TCP close from this stalled peer.
            assert_eq!(client.events.last().unwrap()["event"], "ai.done");
            let snapshot = client.call("streams", Value::Null);
            assert_eq!(snapshot[0]["done"]["stopped"], true);
            assert_eq!(snapshot[0]["text"], "first");
            let eof = socket.read(&mut [0u8]);
            assert!(
                matches!(eof, Ok(0))
                    || eof.is_err_and(|e| matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset
                    )),
                "model connection was not cancelled"
            );
        }
        while client.events.last().unwrap()["event"] != "ai.done" {
            let event = client.next();
            client.event(event);
        }
        let done = &client.events.last().unwrap()["data"];
        assert_eq!(done["stopped"] == true, ending != "success");
        assert_eq!(done["error"].is_string(), ending == "settings");
        let last = client.tasks.last().unwrap();
        assert_eq!(last["id"], n);
        assert_eq!(
            last["state"],
            if ending == "success" {
                "success"
            } else {
                "stopped"
            }
        );
        assert_eq!(
            client
                .tasks
                .iter()
                .filter(|t| matches!(t["state"].as_str(), Some("success" | "stopped" | "error")))
                .count(),
            1
        );
        client.shutdown();
        drop(socket);

        let mut restored = Client::launch(&profile.0);
        assert_eq!(restored.call("streams", Value::Null), json!([]));
        let mut chat = restored.call("read", json!({"id":CHAT}));
        assert_eq!(chat["messages"][1]["content"], "first");
        assert_eq!(
            chat["messages"][1]["status"],
            if ending == "success" {
                "done"
            } else {
                "stopped"
            }
        );
        assert_eq!(restored.call("open", json!({}))["chats"][0], chat);
        assert_eq!(
            restored.call("search", json!({"query":"question"})),
            json!([CHAT])
        );
        chat["title"] = json!("saved");
        chat["operationId"] = json!(OP);
        let receipt = restored.call("put", chat);
        restored.shutdown();
        let mut after = Client::launch(&profile.0);
        let status = after.call("writeStatus", json!({"operationId":OP}));
        assert_eq!(status["current"], true);
        assert_eq!(status["value"], receipt);
        after.shutdown();
    }
}
