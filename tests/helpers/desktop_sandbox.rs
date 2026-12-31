//! Opt-in Windows Sandbox exercise. Copy this test binary and rmt-input.exe
//! side by side into an empty sandbox with the shell visible. No test window.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};
use windows::Win32::{
    Foundation::POINT,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

#[test]
#[ignore = "sends real mouse input on an empty Windows Sandbox desktop"]
fn desktop_roundtrip() {
    assert!(
        std::env::var("USERNAME")
            .unwrap()
            .eq_ignore_ascii_case("WDAGUtilityAccount")
    );
    let _dpi = rmt_window::PixelContext::enter().unwrap();
    let (x, y) = unsafe {
        (
            GetSystemMetrics(SM_CXSCREEN) / 2,
            GetSystemMetrics(SM_CYSCREEN) / 2,
        )
    };
    assert!(x > 200 && y > 180);
    let mut service = Command::new(
        std::env::current_exe()
            .unwrap()
            .with_file_name("rmt-input.exe"),
    )
    .creation_flags(0x08000000)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()
    .unwrap();
    let mut input = service.stdin.take().unwrap();
    let mut lines = BufReader::new(service.stdout.take().unwrap()).lines();
    let mut request = |id: u32, method: &str, params: Value| {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .unwrap();
        let response: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(response["id"], id, "{response}");
        assert!(
            response["error"].is_null() && response["result"]["isError"] != true,
            "{response}"
        );
        if id == 1 {
            writeln!(
                input,
                "{}",
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .unwrap();
        }
        response
    };
    request(
        1,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    let tools = request(2, "tools/list", json!({}));
    let schema = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "screen_mouse")
        .unwrap();
    let entry = Entry {
        spec: json!({"group":"input","plugin":"rmt-input","server":"input","rawName":"screen_mouse","name":"screen_mouse","definition":"test","title":"屏幕鼠标","parameters":schema["inputSchema"]}),
        invoke: Arc::new(|_, _| panic!()),
        remember: None,
    };
    // This process is the fixture, without a host stdio connection. Pass a
    // local window namespace only to the desktop recorder under test.
    let session = Session::start(
        &json!({"id":"test","windowId":"desktop","content":{"click":true,"drag":true,"wheel":true,"movement":true},"sources":[]}),
        vec![entry.clone()],
        "sandbox-owner",
        "sandbox-desktop",
        |_| Ok(None), // 仅验证空白沙箱内的底层采集和回放。
    ).unwrap();
    let sleep = |ms| thread::sleep(Duration::from_millis(ms));
    sleep(400);
    let mut id = 2;
    let mut send = |args: Value| {
        id += 1;
        request(
            id,
            "tools/call",
            json!({"name":"screen_mouse","arguments":args}),
        );
        sleep(150);
    };
    send(json!({"action":"move","x":x-60,"y":y-35}));
    send(json!({"action":"click","x":x,"y":y,"duration_ms":80}));
    send(json!({"action":"scroll","x":x,"y":y,"steps":-2}));
    send(json!({"action":"drag","x":x,"y":y,"to_x":x+90,"to_y":y+75,"duration_ms":250}));
    session.state.stop(None);
    let events = session.state.data().events.clone();
    let steps = events
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut step = e["variants"][0]["step"].clone();
            step["id"] = json!(i.to_string());
            step
        })
        .collect::<Vec<_>>();
    println!(
        "desktop actions {}",
        json!(steps.iter().map(|s| &s["args"]).collect::<Vec<_>>())
    );
    crate::macro_engine::Engine::new(&json!(steps), vec![entry]).unwrap();
    for action in ["move", "click", "scroll", "drag"] {
        assert!(
            steps.iter().any(|s| s["args"]["action"] == action),
            "missing {action}"
        );
    }
    for step in steps {
        assert_eq!(step["rawName"], "screen_mouse");
        assert!(step["args"].get("window_id").is_none());
        send(step["args"].clone());
    }
    let mut pos = POINT::default();
    unsafe { GetCursorPos(&mut pos).unwrap() };
    assert_eq!(
        pos,
        POINT {
            x: x + 90,
            y: y + 75
        }
    );
    assert!(unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } >= 0);
    drop(input);
    assert!(service.wait().unwrap().success());
}
