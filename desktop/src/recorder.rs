//! A segment is bound to one verified visible foreground client. No text stream is collected.
mod device;
use crate::{
    pad, runtime,
    shortcuts::{Keys, rules},
};
use rmt_window::{PixelContext, Target};
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};
use tauri::Manager;
use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        Graphics::Gdi::*,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

// The application can identify its own foreground playback even when it begins and
// ends between two input polls. Interrupt only the recording segment in that case.
static OUTPUTS: AtomicUsize = AtomicUsize::new(0);
static GENERATION: AtomicUsize = AtomicUsize::new(0);
pub struct Playback;
impl Playback {
    pub fn begin() -> Self {
        OUTPUTS.fetch_add(1, Ordering::SeqCst);
        GENERATION.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        OUTPUTS.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Badge(HWND);
impl Badge {
    fn show(t: &Target) -> Result<Self, String> {
        unsafe {
            let monitor = MonitorFromWindow(t.hwnd(), MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(monitor, &mut info)
                .ok()
                .map_err(|e| e.to_string())?;
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("BUTTON"),
                w!("请切换至目标窗口 · 单击取消"),
                WS_POPUP,
                info.rcWork.right - 250,
                info.rcWork.top + 12,
                235,
                38,
                None,
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Ok(Self(hwnd))
        }
    }
    fn visible(&self) -> bool {
        unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, Some(self.0), 0, 0, PM_REMOVE).as_bool() {
                if matches!(m.message, WM_LBUTTONDOWN | WM_CLOSE) {
                    return false;
                }
                DispatchMessageW(&m);
            }
            IsWindowVisible(self.0).as_bool()
        }
    }
}
impl Drop for Badge {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn hit(t: &Target, mut p: POINT) -> Option<String> {
    unsafe {
        if t.owns_child(WindowFromPoint(p))
            && ScreenToClient(t.hwnd(), &mut p).as_bool()
            && t.contains(p.x, p.y)
        {
            return Some(format!("{},{}", p.x, p.y));
        }
    }
    None
}

fn appropriate(t: &Target) -> bool {
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetGUIThreadInfo(0, &mut gui).is_err()
            || gui.hwndActive != t.hwnd()
            || !t.owns_child(gui.hwndFocus)
            || !gui.hwndMenuOwner.is_invalid()
            || !gui.hwndMoveSize.is_invalid()
        {
            return false;
        }
        let mut name = [0_u16; 128];
        let n = GetClassNameW(gui.hwndFocus, &mut name);
        n > 0
            && !String::from_utf16_lossy(&name[..n as usize])
                .to_ascii_lowercase()
                .contains("edit")
    }
}

#[derive(Default)]
struct Segment {
    samples: Vec<Value>,
    last: Option<(String, u64)>,
    wheel: [i32; 2],
    held: [bool; 3],
}
impl Segment {
    fn mouse(&mut self, at: u64, point: Option<String>, flags: u32, delta: i32) {
        let Some(pos) = point else {
            self.last = None;
            self.wheel = [0; 2];
            if self.held.iter().any(|v| *v) {
                self.samples.push(json!({"type":"pointerCancel","at":at}));
                self.held = [false; 3];
            }
            return;
        };
        if flags == 0
            && self
                .last
                .as_ref()
                .is_none_or(|(p, time)| p != &pos && at.saturating_sub(*time) >= 16)
        {
            self.samples
                .push(json!({"type":"move","point":pos,"at":at}));
            self.last = Some((pos.clone(), at));
        }
        for (i, (key, down, up)) in [
            ("left", RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP),
            (
                "right",
                RI_MOUSE_RIGHT_BUTTON_DOWN,
                RI_MOUSE_RIGHT_BUTTON_UP,
            ),
            (
                "middle",
                RI_MOUSE_MIDDLE_BUTTON_DOWN,
                RI_MOUSE_MIDDLE_BUTTON_UP,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            for (flag, on) in [(down, true), (up, false)] {
                if flags & flag != 0 && self.held[i] != on {
                    self.held[i] = on;
                    self.samples.push(
                        json!({"type":if on{"down"}else{"up"},"point":pos,"at":at,"key":key}),
                    );
                }
            }
        }
        for (axis, flag) in [RI_MOUSE_WHEEL, RI_MOUSE_HWHEEL].into_iter().enumerate() {
            if flags & flag == 0 {
                continue;
            }
            self.wheel[axis] += delta;
            let ticks = self.wheel[axis] / 120;
            self.wheel[axis] %= 120;
            if ticks != 0 {
                self.samples.push(
                    json!({"type":"wheel","delta":ticks,"horizontal":axis==1,"at":at,"point":pos}),
                );
            }
        }
    }
}

fn combo(key: &str) -> String {
    let mut s = String::new();
    for (vk, name) in [
        (VK_CONTROL, "Ctrl+"),
        (VK_MENU, "Alt+"),
        (VK_SHIFT, "Shift+"),
    ] {
        if device::down(vk) {
            s.push_str(name)
        }
    }
    s.push_str(key);
    s
}

fn record(
    app: &tauri::AppHandle,
    token: &str,
    target: &Value,
    buttons: Vec<String>,
    gamepad: bool,
) -> Result<Value, String> {
    let keys = app.state::<Keys>();
    let active = || keys.is_recording(token) && app.get_webview_window("main").is_some();
    if !active() {
        return Err("录制会话已结束".into());
    }
    if buttons.len() > 4
        || buttons.iter().any(|key| {
            !(matches!(key.as_str(), "Space" | "Enter")
                || key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric()
                || key
                    .strip_prefix('F')
                    .and_then(|n| n.parse::<u8>().ok())
                    .is_some_and(|n| (1..=24).contains(&n)))
        })
    {
        return Err("请指定最多四个操作键".into());
    }
    let _guard = device::acquire();
    let _dpi = PixelContext::enter()?;
    let stop = AtomicBool::new(false);
    let id = runtime::bind(
        target,
        runtime::windows_list()?.as_array().ok_or("没有窗口")?,
    )?;
    let t = rmt_window::with_target(&id, &stop, |t| Ok(t.clone()))?;
    if !active() {
        return Err("录制已取消".into());
    }
    let badge = Badge::show(&t)?;
    if t.focus_window(&stop).is_err() {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !t.recording_foreground() {
            if !active() || !badge.visible() || device::down(VK_ESCAPE) {
                return Err("已取消等待目标窗口".into());
            }
            t.verify()?;
            if Instant::now() >= deadline {
                return Err("未切换至目标窗口，本次没有录制".into());
            }
            thread::sleep(Duration::from_millis(35));
        }
    }
    if !active() || !badge.visible() || !t.recording_foreground() {
        return Err("目标窗口未就绪".into());
    }
    unsafe { SetWindowTextW(badge.0, w!("● 若梦兔录制中 · 单击暂停")) }
        .map_err(|e| e.to_string())?;
    let generation = GENERATION.load(Ordering::SeqCst);
    let playback =
        || OUTPUTS.load(Ordering::SeqCst) > 0 || GENERATION.load(Ordering::SeqCst) != generation;
    if playback() {
        return Err("工作台正在输出前台输入，请稍后再试".into());
    }
    let sink = device::MouseSink::open()?;
    let mut segment = Segment::default();
    let mut hotkeys: Vec<_> = buttons.into_iter().map(|name| (name, None, true)).collect();
    let mut previous = None::<Vec<String>>;
    let start = Instant::now();
    let elapsed = || start.elapsed().as_millis() as u64;
    let reason = 'session: loop {
        if !active() {
            break "已停止录制";
        }
        if !badge.visible() || device::down(VK_ESCAPE) {
            break "已暂停";
        }
        if !t.recording_foreground() {
            break "目标失焦或尺寸变化，已暂停";
        }
        if !appropriate(&t) {
            break "焦点位于编辑框、菜单或不可识别区域，已暂停";
        }
        if segment.samples.len() >= 30000 || elapsed() >= 600000 {
            break "达到单段上限，已暂停";
        }
        let checkpoint = segment.samples.len();
        if playback() {
            break "检测到工作台前台回放，已暂停";
        }
        let mut msg = MSG::default();
        for _ in 0..128 {
            if !unsafe { PeekMessageW(&mut msg, Some(sink.hwnd), 0, 0, PM_REMOVE) }.as_bool() {
                break;
            }
            if msg.message == WM_INPUT
                && let Some((flags, delta)) = device::mouse_packet(&msg)
            {
                if playback() {
                    segment.samples.truncate(checkpoint);
                    break 'session "检测到工作台前台回放，已暂停";
                }
                if !active() || !t.recording_foreground() {
                    break 'session "目标失焦或尺寸变化，已暂停";
                }
                segment.mouse(elapsed(), hit(&t, msg.pt), flags, delta);
            }
            unsafe {
                DispatchMessageW(&msg);
            }
        }
        if !active() || !t.recording_foreground() || !appropriate(&t) {
            break "目标失焦或尺寸变化，已暂停";
        }
        let at = elapsed();
        for (name, held, prior) in &mut hotkeys {
            let down = rules::button(name) == Some(true);
            if down != *prior {
                if down {
                    let key = combo(name);
                    segment
                        .samples
                        .push(json!({"at":at,"type":"down","key":key}));
                    *held = Some(key);
                } else if let Some(key) = held.take() {
                    segment.samples.push(json!({"at":at,"type":"up","key":key}));
                }
                *prior = down;
            }
        }
        if gamepad {
            let next = pad::pad_buttons();
            if let Some(old) = &previous {
                let Some(now) = next.as_ref() else {
                    break "手柄已断开，已暂停";
                };
                for (before, after, kind) in [(old, now, "up"), (now, old, "down")] {
                    for key in before.iter().filter(|k| !after.contains(k)) {
                        segment.samples.push(json!({"at":at,"type":kind,"key":key}));
                    }
                }
            }
            previous = next;
        }
        if playback() {
            segment.samples.truncate(checkpoint);
            break "检测到工作台前台回放，已暂停";
        }
        if !active() || !t.recording_foreground() || !appropriate(&t) {
            segment.samples.truncate(checkpoint);
            break "目标失焦或尺寸变化，已暂停";
        }
        thread::sleep(Duration::from_millis(8));
    };
    drop(sink);
    drop(badge);
    Ok(json!({"samples":segment.samples,"reason":reason,"elapsed":elapsed()}))
}

#[test]
fn pointer_boundary_and_wheel_resolution() {
    let mut s = Segment::default();
    let point = || Some("5,6".to_string());
    s.mouse(1, point(), RI_MOUSE_LEFT_BUTTON_DOWN, 0);
    s.mouse(2, None, 0, 0);
    s.mouse(3, point(), RI_MOUSE_LEFT_BUTTON_UP, 0);
    s.mouse(4, point(), RI_MOUSE_WHEEL, 60);
    s.mouse(5, point(), RI_MOUSE_HWHEEL, -120);
    s.mouse(6, point(), RI_MOUSE_WHEEL, 60);
    assert_eq!(s.samples.len(), 4);
    assert_eq!(s.samples[1]["type"], "pointerCancel");
    assert_eq!(s.samples[2]["delta"], -1);
    assert_eq!(s.samples[2]["horizontal"], true);
    assert_eq!(s.samples[3]["delta"], 1);
    assert_eq!(s.samples[3]["horizontal"], false);
}

#[tauri::command]
pub async fn record_target(
    app: tauri::AppHandle,
    token: String,
    target: Value,
    buttons: Vec<String>,
    gamepad: bool,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || record(&app, &token, &target, buttons, gamepad))
        .await
        .map_err(|e| e.to_string())?
}
