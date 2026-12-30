use super::*;
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    time::{Duration, Instant},
};
const PROFILE: &str = "fdfe39df-22bc-4e2d-b5a1-b44de62e3c88";
const WRITE: &str = "0c06325a-aefd-4624-8982-f5151693953d";
const ID: &str = "bdab9ea1-268c-47fe-a52b-381f24ba81a0";
const STREAM: &str = "1ce5341c-770e-46ca-a207-c169de4f130b";
struct Case {
    home: PathBuf,
    store: Store,
    server: TcpListener,
    edit: Value,
    params: Value,
    jobs: Jobs,
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}
impl Case {
    fn new() -> Self {
        let home = std::env::temp_dir().join(rmt_runtime::storage::unique());
        let store = Store::new(home.clone(), "bound".into());
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let mut edit = json!({"operationId":WRITE,"revision":"","profile":{"id":PROFILE,"label":"one",
            "base":format!("http://{}/v1",server.local_addr().unwrap()),
            "enabled":true,"models":[{"name":"local","images":false,"tools":false}],
            "defaultModel":"local"},"primary":true,"credential":{"mode":"none"}});
        let saved = store.change("save", edit.clone(), |_, _| Ok(())).unwrap();
        edit["revision"] = saved["revision"].clone();
        edit["credential"] = json!({"mode":"keep"});
        let target = store.targets().unwrap()["targets"][0]["target"].clone();
        let params = json!({"operationId":ID,"stream":STREAM,"target":target,"messages":[{"role":"user","text":"private phrase"}]});
        Self {
            store,
            server,
            params,
            edit,
            home,
            jobs: Jobs::default(),
        }
    }
    fn run(&mut self) -> Result<(), String> {
        self.jobs.start(
            &self.store,
            self.params.clone(),
            Some("page".into()),
            Arc::default(),
            Reply::new("test".into(), 1),
        )
    }
    fn until<T>(&mut self, mut f: impl FnMut(&mut Self) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = f(self) {
                return result;
            }
            assert!(Instant::now() < deadline, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn socket(&mut self) -> TcpStream {
        let mut socket = self.until(|t| {
            assert!(t.jobs.advance(&t.store).is_empty());
            t.server.accept().ok().map(|(s, _)| s)
        });
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        while !String::from_utf8_lossy(&bytes).contains("private phrase") {
            let n = socket.read(&mut chunk).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
        }
        let wire = String::from_utf8(bytes).unwrap();
        assert!(wire.starts_with("POST /v1/chat/completions "));
        assert!(!wire.contains(STREAM) && !wire.contains(ID) && !wire.contains("recipient"));
        socket
    }
    fn finish(&mut self) -> Result<Value, String> {
        self.until(|t| t.jobs.advance(&t.store).pop().map(|(_, v)| v))
    }
    fn change(&mut self, op: &str) -> Result<Value, String> {
        self.edit["operationId"] = json!(op);
        self.jobs.change(&self.store, "save", self.edit.clone())
    }
}
#[test]
fn the_original_request_gets_the_full_answer_only_scoped_readers_see_deltas() {
    let mut t = Case::new();
    t.run().unwrap();
    assert!(t.run().is_err());
    let mut socket = t.socket();
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"例\"}}}}]}}\n\n").unwrap();
    let query = json!({"operationId":ID,"stream":STREAM,"offset":0});
    let progress = t.until(|t| {
        let reply = t.jobs.progress(&query, Some("page"), false).unwrap();
        reply["text"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });
    assert_eq!(progress, "例");
    assert!(t.jobs.progress(&query, Some("other"), true).is_err());
    assert!(t.jobs.progress(&query, None, false).is_err());
    assert!(
        t.jobs
            .progress(
                &json!({"operationId":ID,"stream":WRITE,"offset":0}),
                Some("page"),
                true
            )
            .is_err()
    );
    assert!(
        t.jobs
            .progress(
                &json!({"operationId":ID,"stream":STREAM,"offset":1}),
                Some("page"),
                false
            )
            .is_err()
    );
    write!(socket,"data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"子\"}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n").unwrap();
    drop(socket);
    assert_eq!(t.finish().unwrap(), json!({"text":"例子","calls":[]}));
    assert_eq!(
        Submissions(&t.store).status(&query).unwrap()["state"],
        "committed"
    );
    assert!(t.jobs.progress(&query, Some("page"), false).is_err());
    assert!(t.run().is_err());
    for entry in fs::read_dir(&t.home).unwrap().flatten() {
        if entry.path().is_file() {
            let bytes = fs::read(entry.path()).unwrap();
            let data = String::from_utf8_lossy(&bytes);
            for secret in ["private phrase", "例子", STREAM] {
                assert!(!data.contains(secret))
            }
        }
    }
}
#[test]
fn closing_a_socket_does_not_authorize_resend_or_invent_a_confirmed_result() {
    let mut t = Case::new();
    t.run().unwrap();
    drop(t.socket());
    assert_eq!(t.finish().unwrap_err(), UNKNOWN);
    assert_eq!(
        Submissions(&t.store).status(&t.params).unwrap()["state"],
        "unknown"
    );
    assert!(t.run().is_err());
    assert!(t.server.accept().is_err());
}
#[test]
fn disconnect_needs_the_exact_affected_set_while_rename_leaves_a_request_running() {
    let mut t = Case::new();
    t.run().unwrap();
    let mut socket = t.socket();
    let active = t.jobs.activity(PROFILE);
    let token = active["requests"][0]["token"].clone();
    assert!(token.is_string());
    assert!(!active.to_string().contains(STREAM));
    t.edit["profile"]["label"] = json!("rename");
    t.edit["revision"] =
        t.change("7bcd37e1-88f1-47ed-9d13-b6c85be1acc1").unwrap()["revision"].clone();
    t.edit["profile"]["enabled"] = json!(false);
    t.edit["primary"] = json!(false);
    assert_eq!(
        t.change("424970e1-0888-4202-86c1-81058d0dcfda")
            .unwrap_err(),
        CHANGED
    );
    t.edit["stop"] = json!(["foreign"]);
    assert_eq!(
        t.change("b417e672-b9a9-4224-a5f6-6bc11891b651")
            .unwrap_err(),
        CHANGED
    );
    t.edit["stop"] = json!([token]);
    t.change("376bf9f0-0810-4e0c-8921-f0ab6c546cdb").unwrap();
    assert!(t.jobs.0[0].0.stop.load(Ordering::Acquire));
    let closed = socket.read(&mut [0]);
    assert!(
        matches!(closed, Ok(0))
            || closed.is_err_and(|e| matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ))
    );
    // Deliberately retain the other half of the socket. A non-cooperating peer must not keep the generation alive.
    assert!(t.finish().is_err());
    assert!(t.jobs.is_empty());
    assert!(t.run().is_err());
}
