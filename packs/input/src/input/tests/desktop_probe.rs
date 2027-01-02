//! P0.1. Run explicitly on an interactive Windows desktop. No host or global input.
use super::*;
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const END_BATCH: u32 = WM_APP + 41;
const CHILD: &str = "RMT_P0_RECEIVER";

struct Window(HWND);
impl Window {
    fn new(label: &str, x: i32) -> Self {
        let title: Vec<_> = format!("RMT-P0-{}-{label}\0", std::process::id())
            .encode_utf16()
            .collect();
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                x,
                80,
                250,
                130,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Self(hwnd)
        }
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn send(receiver: &str) {
    let (pid, handle) = receiver.split_once(':').unwrap();
    let hwnd = HWND(handle.parse::<usize>().unwrap() as *mut _);
    let mut owner = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
    }
    assert_eq!(owner, pid.parse::<u32>().unwrap());
    let stop = AtomicBool::new(false);
    let listing = list_windows("{}", &stop).unwrap();
    let title = format!("RMT-P0-{pid}-target");
    let row = listing["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["title"] == title)
        .expect("probe target not listed");
    let id = row["window_id"].as_str().unwrap();
    with_target(id, &stop, |target| {
        assert_eq!(target.hwnd(), hwnd);
        assert_ne!(unsafe { GetForegroundWindow() }, hwnd);
        Ok(())
    })
    .unwrap();
    for _ in 0..3 {
        crate::window_key(id, "F", &stop).unwrap();
    }
    with_target(id, &stop, |target| {
        // Cancel only when the receiver confirms the fourth down, never on a timer.
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        thread::spawn(move || {
            let mut buf = [0];
            if std::io::stdin().read_exact(&mut buf).is_ok() && buf == [1] {
                signal.store(true, Ordering::Release);
            }
        });
        let result = background::Session::new().run(
            target,
            &Step::PressKey {
                key: "F".into(),
                count: 2,
                hold_ms: 2000,
                interval_ms: 0,
            },
            &cancel,
        );
        assert_eq!(result.unwrap_err(), "已取消");
        Ok(())
    })
    .unwrap();
    // The receiver closes only after consuming all preceding posted messages.
    unsafe {
        PostMessageW(Some(hwnd), END_BATCH, WPARAM(0), LPARAM(0)).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while unsafe { IsWindow(Some(hwnd)).as_bool() } {
        assert!(Instant::now() < deadline, "target did not close");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        with_target(id, &stop, |_| -> Result<(), String> {
            panic!("closed target was accepted")
        })
        .is_err()
    );
}

#[test]
#[ignore = "creates two temporary Windows test windows"]
fn background_delivery() {
    if let Ok(receiver) = std::env::var(CHILD) {
        return send(&receiver);
    }
    let mut target = Some(Window::new("target", 80));
    let other = Window::new("control", 350);
    let handle = target.as_ref().unwrap().0;
    // Window enumeration intentionally excludes the sender's own process.
    let mut sender = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "input::tests::desktop_probe::background_delivery",
            "--nocapture",
        ])
        .env(
            CHILD,
            format!("{}:{}", std::process::id(), handle.0 as usize),
        )
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut events = Vec::new();
    let mut control = Vec::new();
    let mut cancelled = None;
    loop {
        let status = sender.try_wait().unwrap();
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                match msg.message {
                    END_BATCH if msg.hwnd == handle => drop(target.take()),
                    WM_KEYDOWN | WM_KEYUP if msg.wParam.0 == b'F' as usize => {
                        if msg.hwnd == handle {
                            events.push(msg.message);
                            if events.len() == 7 && msg.message == WM_KEYDOWN {
                                cancelled = Some(Instant::now());
                                sender.stdin.take().unwrap().write_all(&[1]).unwrap();
                            } else if let Some(start) = cancelled.take() {
                                let elapsed = start.elapsed();
                                eprintln!("Cancel request to observed release: {elapsed:?}");
                                assert!(elapsed < Duration::from_secs(1));
                            }
                        }
                        if msg.hwnd == other.0 {
                            control.push(msg.message);
                        }
                    }
                    _ => {
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
        if let Some(status) = status {
            assert!(status.success());
            break;
        }
        if Instant::now() >= deadline {
            let _ = sender.kill();
            let _ = sender.wait();
            panic!("sender timed out");
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert!(target.is_none());
    assert_eq!(events, [WM_KEYDOWN, WM_KEYUP].repeat(4));
    assert!(control.is_empty());
}
