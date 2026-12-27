//! Spawn the test executable in both roles. The only backend available to
//! this fixture is a trace on stderr, even when running on a real desktop.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
};

const ROLE: &str = "RMT_INPUT_TEST_ROLE";
const TIMEOUT: Duration = Duration::from_secs(3);

fn fixture(role: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "input::native::disconnect::process_fixture",
        "--nocapture",
    ])
    .env(ROLE, role)
    .env_remove("RMT_HOST_PID")
    .creation_flags(0x08000000);
    cmd
}

#[test]
fn process_fixture() {
    match std::env::var(ROLE).as_deref() {
        Ok("relay") => {
            if crate::owner::relay(&mut fixture("owner")).is_err() {
                std::process::exit(1);
            }
        }
        Ok("owner") => {
            crate::owner::attach().unwrap();
            rmt_mcp_server::serve_connected(
                "fixture",
                "1",
                vec![json!({"name":"probe","risk":"localWrite","parameters":{"type":"object"}})],
                probe,
            )
        }
        _ => {}
    }
}

pub(super) fn record(event: &INPUT) -> Result<(), String> {
    if event.r#type == INPUT_KEYBOARD {
        let k = unsafe { event.Anonymous.ki };
        eprintln!("key {} {}", k.wVk.0, k.dwFlags.contains(KEYEVENTF_KEYUP));
    } else {
        let m = unsafe { event.Anonymous.mi };
        eprintln!("mouse {}", m.dwFlags.0);
    }
    Ok(())
}

fn probe(_: &str, args: &str, stop: &AtomicBool) -> Result<Value, String> {
    let args: Value = serde_json::from_str(args).unwrap();
    let output = Output::Probe(Box::new(record));
    if args["mixed"] == true {
        use crate::input::track::Action::{Down, Up};
        let mut owned = Releases {
            output: &output,
            pending: Vec::with_capacity(4),
        };
        for action in [
            Down(VK_CONTROL),
            Down(VK_A),
            Down(VK_LBUTTON),
            Down(VK_B),
            Up(VK_A),
        ] {
            owned.apply(action)?;
        }
        // No Drop. The relay must observe the updated, non-LIFO release set.
        std::process::exit(33);
    }
    let pairs = if args["drag"] == true {
        vec![button(Button::Left)]
    } else {
        vec![key(VK_CONTROL), key(VK_B)]
    };
    stroke(&output, &pairs, true, || {
        if args["crash"] == true {
            std::process::exit(33);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while args["hold"] == true && !stop.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(ms(5));
        }
        Ok(())
    })?;
    Ok(json!({"pid":std::process::id()}))
}

fn lines(stream: impl std::io::Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

#[test]
fn disconnect_and_force_kill_release_in_the_owner_and_exit() {
    for failure in ["eof", "kill", "owner", "mixed"] {
        let drag = failure == "eof";
        let mut child = fixture("relay")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let output = lines(child.stdout.take().unwrap());
        let trace = lines(child.stderr.take().unwrap());
        let response = || loop {
            let line = output.recv_timeout(TIMEOUT).unwrap();
            // libtest also writes a banner on stdout.
            if let Some(pos) = line.find('{') {
                let value: Value = serde_json::from_str(&line[pos..]).unwrap();
                assert!(value["error"].is_null(), "{value}");
                break value;
            }
        };
        let event = || trace.recv_timeout(TIMEOUT).unwrap();
        writeln!(
            input,
            "{}",
            json!({
                "jsonrpc":"2.0", "id":1, "method":"initialize",
                "params":{"protocolVersion":"2025-11-25","capabilities":{},
                    "clientInfo":{"name":"fixture","version":"1"}}
            })
        )
        .unwrap();
        assert_eq!(response()["id"], 1);
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        // Two completed strokes share one owner. Their ups must not be sent
        // again when the final, held request loses its connection.
        let mut pid = None;
        for id in 2..=4 {
            writeln!(
                input,
                "{}",
                json!({
                    "jsonrpc":"2.0","id":id,"method":"tools/call","params":{
                        "name":"probe","arguments":{"hold":id==4,"drag":id==4 && drag,
                            "crash":id==4 && failure=="owner","mixed":id==4 && failure=="mixed"}
                    }
                })
            )
            .unwrap();
            if id == 4 && drag {
                assert_eq!(event(), "mouse 2");
                break;
            }
            assert_eq!(event(), "key 17 false");
            if id == 4 && failure == "mixed" {
                assert_eq!(event(), "key 65 false");
                assert_eq!(event(), "mouse 2");
                assert_eq!(event(), "key 66 false");
                assert_eq!(event(), "key 65 true");
                break;
            }
            assert_eq!(event(), "key 66 false");
            if id != 4 {
                assert_eq!(event(), "key 66 true");
                assert_eq!(event(), "key 17 true");
                let reply = response();
                let owner = reply["result"]["structuredContent"]["pid"]
                    .as_u64()
                    .unwrap();
                assert_ne!(owner, u64::from(child.id()));
                assert_eq!(*pid.get_or_insert(owner), owner);
            }
        }
        if !drag {
            if failure == "kill" {
                child.kill().unwrap();
            }
            assert_eq!(event(), "key 66 true");
            if failure == "mixed" {
                assert_eq!(event(), "mouse 4");
            }
            assert_eq!(event(), "key 17 true");
        } else {
            drop(input);
            assert_eq!(event(), "mouse 4");
        }
        // Both the relay and the owner inherit stderr. EOF proves the
        // private service has exited as well and didn't emit extra events.
        assert_eq!(
            trace.recv_timeout(TIMEOUT),
            Err(RecvTimeoutError::Disconnected)
        );
        assert_eq!(child.wait().unwrap().success(), failure == "eof");
    }
}
