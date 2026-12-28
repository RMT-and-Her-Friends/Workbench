//! Foreground-only observations, with a fresh gesture state per window.
use super::track::{Precision, reached_drag_threshold};
use super::{Binding, Content, State};
mod detail;
use rmt_window::{PixelContext, Target};
use serde_json::{Value, json};
use std::{
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, POINT},
        Graphics::Gdi::ScreenToClient,
        System::SystemServices::{SS_CENTER, SS_CENTERIMAGE},
        UI::{
            Input::{KeyboardAndMouse::*, *},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const MOUSE_ERROR: &str = "无法接收目标窗口的鼠标操作。";
const DEVICE_SIZE: u32 = size_of::<RAWINPUTDEVICE>() as u32;

// Raw Input permits one registration per device class per process. Borrow
// only the mouse registration while the target is active, then restore tao's.
struct MouseSink {
    hwnd: HWND,
    previous: RAWINPUTDEVICE,
}

fn registered_mouse() -> Result<Option<RAWINPUTDEVICE>, String> {
    let mut count = 0;
    unsafe {
        if GetRegisteredRawInputDevices(None, &mut count, DEVICE_SIZE) == u32::MAX {
            return Err(MOUSE_ERROR.into());
        }
        if count == 0 {
            return Ok(None);
        }
        let mut devices = vec![RAWINPUTDEVICE::default(); count as usize];
        let read =
            GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut count, DEVICE_SIZE);
        if read == u32::MAX {
            return Err(MOUSE_ERROR.into());
        }
        Ok(devices
            .into_iter()
            .take(read as usize)
            .find(|d| d.usUsagePage == 1 && d.usUsage == 2))
    }
}

impl MouseSink {
    fn open() -> Result<Self, String> {
        let remove = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        };
        let previous = registered_mouse()?.unwrap_or(remove);
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .map_err(|_| MOUSE_ERROR)?;
            let sink = Self { hwnd, previous };
            let mouse = RAWINPUTDEVICE {
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
                ..remove
            };
            RegisterRawInputDevices(&[mouse], DEVICE_SIZE).map_err(|_| MOUSE_ERROR)?;
            Ok(sink)
        }
    }
}

impl Drop for MouseSink {
    fn drop(&mut self) {
        unsafe {
            // Don't overwrite a newer registration if another component took over.
            if matches!(registered_mouse(), Ok(Some(d)) if d.hwndTarget == self.hwnd) {
                let _ = RegisterRawInputDevices(&[self.previous], DEVICE_SIZE);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn mouse_packet(msg: &MSG) -> Option<(u32, i32)> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    unsafe {
        let read = GetRawInputData(
            HRAWINPUT(msg.lParam.0 as _),
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if read != size_of::<RAWINPUT>() as u32 || raw.header.dwType != RIM_TYPEMOUSE.0 {
            return None;
        }
        let buttons = raw.data.mouse.Anonymous.Anonymous;
        Some((
            buttons.usButtonFlags.into(),
            buttons.usButtonData as i16 as i32,
        ))
    }
}

pub(super) fn hit(target: &Target, mut point: POINT) -> Option<(i32, i32)> {
    unsafe {
        if !target.owns_child(WindowFromPoint(point))
            || !ScreenToClient(target.hwnd(), &mut point).as_bool()
            || !target.contains(point.x, point.y)
        {
            return None;
        }
    }
    Some((point.x, point.y))
}

fn screen_point(p: POINT) -> Option<(i32, i32)> {
    let mut pid = 0;
    unsafe {
        let hwnd = WindowFromPoint(p);
        GetWindowThreadProcessId(GetAncestor(hwnd, GA_ROOT), Some(&mut pid));
    }
    (pid != std::process::id()).then_some((p.x, p.y))
}

struct Press {
    button: &'static str,
    x: i32,
    y: i32,
    time: u32,
    dragged: bool,
}

#[derive(Default)]
struct Mouse {
    press: Option<Press>,
    wheel: [i32; 2],
}

type Action = (&'static str, Value);

impl Mouse {
    fn update(&mut self, (x, y): (i32, i32), flags: u32, delta: i32, time: u32) -> Option<Action> {
        // Observe every packet even when free movement or drags are filtered out.
        if let Some(press) = &mut self.press {
            press.dragged |= reached_drag_threshold((press.x, press.y), (x, y));
        }
        for (button, down, up) in [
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
        ] {
            if flags & down != 0 {
                if self.press.take().is_some() || flags & up != 0 {
                    return None;
                }
                self.press = Some(Press {
                    button,
                    x,
                    y,
                    time,
                    dragged: false,
                });
                return Some(("pointer_down", json!({"x":x,"y":y,"button":button})));
            }
            if flags & up != 0 {
                let start = self.press.take()?;
                if start.button != button {
                    return None;
                }
                let ms = time.wrapping_sub(start.time).min(5000);
                if reached_drag_threshold((start.x, start.y), (x, y)) {
                    return Some((
                        "drag_mouse",
                        json!({
                            "from_x":start.x,"from_y":start.y,"to_x":x,"to_y":y,
                            "button":button,"duration_ms":ms.max(1)
                        }),
                    ));
                }
                if start.dragged {
                    // A straight line back to the same point would replay as a click.
                    return Some(("pointer_cancel", Value::Null));
                }
                return Some((
                    "click_window",
                    json!({
                        "x":start.x,"y":start.y,"button":button,"hold_ms":ms
                    }),
                ));
            }
        }
        for (index, (axis, flag)) in [
            ("vertical", RI_MOUSE_WHEEL),
            ("horizontal", RI_MOUSE_HWHEEL),
        ]
        .into_iter()
        .enumerate()
        {
            if flags & flag != 0 {
                let total = self.wheel[index] + delta;
                self.wheel[index] = total % WHEEL_DELTA as i32;
                let steps = (total / WHEEL_DELTA as i32).clamp(-100, 100);
                return (steps != 0).then(|| {
                    (
                        "scroll_mouse",
                        json!({
                            "x":x,"y":y,"steps":steps,"axis":axis
                        }),
                    )
                });
            }
        }
        None
    }
}

const NAVIGATION: &[(VIRTUAL_KEY, &str)] = &[
    (VK_TAB, "Tab"),
    (VK_RETURN, "Enter"),
    (VK_ESCAPE, "Escape"),
    (VK_HOME, "Home"),
    (VK_END, "End"),
    (VK_INSERT, "Insert"),
    (VK_DELETE, "Delete"),
    (VK_PRIOR, "PageUp"),
    (VK_NEXT, "PageDown"),
    (VK_LEFT, "ArrowLeft"),
    (VK_RIGHT, "ArrowRight"),
    (VK_UP, "ArrowUp"),
    (VK_DOWN, "ArrowDown"),
    (VK_BACK, "Backspace"),
];

pub(super) const ORDINARY: &[(VIRTUAL_KEY, &str)] = &[
    (VK_SPACE, "Space"),
    (VK_OEM_MINUS, "Minus"),
    (VK_OEM_PLUS, "Equal"),
    (VK_OEM_COMMA, "Comma"),
    (VK_OEM_PERIOD, "Period"),
    (VK_OEM_2, "Slash"),
    (VK_OEM_1, "Semicolon"),
    (VK_OEM_7, "Quote"),
    (VK_OEM_3, "Backquote"),
    (VK_OEM_5, "Backslash"),
    (VK_OEM_4, "BracketLeft"),
    (VK_OEM_6, "BracketRight"),
];

#[derive(Default)]
struct Keys {
    // A new focus, a resumed recording or a changed shortcut modifier must
    // first see the main keys released. Never adopt a key held before capture.
    modifiers: Option<[bool; 3]>,
    held: Option<(String, Instant)>,
    ready: bool,
}

impl Keys {
    fn sample(&mut self, content: Content, down: impl Fn(VIRTUAL_KEY) -> bool) -> Option<Action> {
        let unsupported = || down(VK_LWIN) || down(VK_RWIN) || down(VK_RMENU);
        if unsupported() {
            // Right Alt may be AltGr, used for ordinary text.
            *self = Self::default();
            return None;
        }
        let modifiers = || [down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT)];
        let mods = modifiers();
        let [ctrl, alt, shift] = mods;
        let enabled = |single| {
            if ctrl || alt || shift {
                content.shortcut
            } else {
                single
            }
        };
        let key = NAVIGATION
            .iter()
            .find(|(vk, _)| enabled(content.navigation) && down(*vk))
            .map(|(_, name)| name.to_string())
            .or_else(|| {
                (VK_F1.0..=VK_F24.0)
                    .find(|&n| enabled(content.function) && down(VIRTUAL_KEY(n)))
                    .map(|n| format!("F{}", n - VK_F1.0 + 1))
            })
            .or_else(|| {
                let printable = if ctrl || alt {
                    content.shortcut
                } else {
                    content.ordinary
                };
                if !printable {
                    return None;
                }
                ('A'..='Z')
                    .chain('0'..='9')
                    .find(|&c| down(VIRTUAL_KEY(c as u16)))
                    .map(|c| c.to_string())
                    .or_else(|| {
                        ORDINARY
                            .iter()
                            .find(|(vk, _)| down(*vk))
                            .map(|(_, name)| name.to_string())
                    })
            });
        // A modifier may have been released during this sample. Discard the
        // transition instead of interpreting the next typed letter as a chord.
        if mods != modifiers() || unsupported() {
            *self = Self::default();
            return None;
        }
        let old = self.modifiers.replace(mods);
        if old != Some(mods) {
            self.ready = key.is_none();
            return self.release(old?);
        }
        match key {
            None => {
                self.ready = true;
                self.release(mods)
            }
            Some(key) if self.ready => {
                self.ready = false;
                if !(ctrl && alt && key == "End" || alt && matches!(key.as_str(), "Tab" | "Escape"))
                {
                    self.held = Some((key, Instant::now()));
                }
                None
            }
            _ => None,
        }
    }

    fn release(&mut self, mods: [bool; 3]) -> Option<Action> {
        let (key, start) = self.held.take()?;
        let hold = start.elapsed().as_millis().min(5000);
        let modifiers: Vec<_> = ["Ctrl", "Alt", "Shift"]
            .into_iter()
            .zip(mods)
            .filter_map(|(name, pressed)| pressed.then_some(name))
            .collect();
        if modifiers.is_empty() {
            Some(("press_key", json!({"key":key,"hold_ms":hold})))
        } else {
            Some((
                "key_chord",
                json!({"key":key,"modifiers":modifiers,"hold_ms":hold}),
            ))
        }
    }
}

fn keyboard_focus(target: &Target) -> bool {
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetGUIThreadInfo(0, &mut gui).is_err()
            || gui.hwndActive != target.hwnd()
            || !target.owns_child(gui.hwndFocus)
            || !gui.hwndMenuOwner.is_invalid()
            || !gui.hwndMoveSize.is_invalid()
        {
            return false;
        }
        let mut class = [0u16; 256];
        let n = GetClassNameW(gui.hwndFocus, &mut class);
        if n <= 0 {
            return false;
        }
        let name = String::from_utf16_lossy(&class[..n as usize]).to_ascii_lowercase();
        !(name.contains("edit") && GetWindowLongW(gui.hwndFocus, GWL_STYLE) & ES_PASSWORD != 0)
    }
}

pub(super) fn watch(
    state: &State,
    mut lost_focus: impl FnMut(),
    mut emit: impl FnMut(&str, Value) -> bool,
) -> Result<(), String> {
    let State {
        stop,
        paused,
        content,
        ..
    } = state;
    // Discard is asynchronous. Wait for the previous session to restore
    // process-wide mouse registration before borrowing it again.
    static REGISTRATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _registration = REGISTRATION.lock().unwrap_or_else(|e| e.into_inner());
    let _dpi = PixelContext::enter()?;
    let mut indicator = state.fixed.is_none().then(Indicator::show).transpose()?;
    // A desktop gesture can start on the shell and finish in a different
    // process. Keep the pointer stream intact across foreground changes.
    let mut screen_sink = None;
    let mut mouse = Mouse::default();
    let detailed = state.precision != Precision::Smart;
    let mut gestures = detail::Detail::default();
    let mut desktop_keys = detail::Detail::default();
    let screen_cursor = || {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p) }.ok()?;
        screen_point(p)
    };
    while !stop.load(Ordering::Acquire) {
        if let Some(badge) = &mut indicator {
            badge.update(paused.load(Ordering::Acquire))
        }
        if paused.load(Ordering::Acquire) {
            gestures.reset(state);
            desktop_keys.reset(state);
            screen_sink = None;
            mouse = Mouse::default();
            thread::sleep(Duration::from_millis(15));
            continue;
        }
        let foreground_hwnd = unsafe { GetForegroundWindow() };
        let window = if let Some(fixed) = &state.fixed {
            if !unsafe { IsWindow(Some(fixed.target.hwnd())) }.as_bool() {
                return Err("录制窗口已关闭。".into());
            }
            Some(fixed.clone())
        } else if let Ok((target, window_id)) = rmt_window::foreground_target(state.session) {
            let title = target.recording_title();
            let selector = if state.precise {
                target.recording_selector()
            } else {
                serde_json::json!(title)
            };
            Some(Arc::new(Binding {
                target,
                window_id,
                title,
                selector,
            }))
        } else if state.desktop {
            None
        } else {
            thread::sleep(Duration::from_millis(25));
            continue;
        };
        let target = window.as_ref().map(|w| &w.target);
        let active = || {
            !stop.load(Ordering::Acquire)
                && !paused.load(Ordering::Acquire)
                && unsafe { GetForegroundWindow() == target.map_or(foreground_hwnd, Target::hwnd) }
        };
        if !active() {
            thread::sleep(Duration::from_millis(15));
            continue;
        }
        if let Some(target) = target
            && state.fixed.is_some()
        {
            target.verify()?;
            target.check_size()?;
        }
        if let Some(w) = &window
            && !state.bind(w.clone())
        {
            return Ok(());
        }
        if !state.desktop {
            mouse = Mouse::default()
        }
        let sink = if content.mouse() {
            Some(match screen_sink.take() {
                Some(s) => s,
                None => MouseSink::open()?,
            })
        } else {
            None
        };
        let mut keys = Keys::default();
        let mut next_sample = Instant::now();
        let mut movement = None;
        let mut last_move = if state.desktop && content.movement {
            screen_cursor()
        } else {
            None
        };
        let mut next_move = Instant::now();
        // Key presses never span a change of focus.
        'watch: while active() {
            let mut msg = MSG::default();
            for _ in 0..64 {
                let Some(sink) = &sink else { break };
                if !unsafe {
                    PeekMessageW(&mut msg, Some(sink.hwnd), WM_INPUT, WM_INPUT, PM_REMOVE)
                }
                .as_bool()
                {
                    break;
                }
                if msg.message != WM_INPUT {
                    return Ok(());
                }
                let foreground = active() || state.desktop && !paused.load(Ordering::Acquire);
                let packet = foreground
                    .then(|| {
                        if state.desktop {
                            screen_point(msg.pt)
                        } else {
                            target.and_then(|t| hit(t, msg.pt))
                        }
                    })
                    .flatten()
                    .and_then(|point| mouse_packet(&msg).map(|p| (point, p)));
                unsafe {
                    DefWindowProcW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
                }
                if !foreground {
                    break 'watch;
                }
                let Some((point, (flags, delta))) = packet else {
                    if detailed {
                        gestures.reset(state)
                    }
                    mouse = Mouse::default();
                    movement = None;
                    continue;
                };
                if content.ordinary
                    && flags
                        & (RI_MOUSE_LEFT_BUTTON_DOWN
                            | RI_MOUSE_RIGHT_BUTTON_DOWN
                            | RI_MOUSE_MIDDLE_BUTTON_DOWN)
                        != 0
                {
                    state.data().revoke_typing()
                }
                if detailed {
                    if !state.desktop
                        && (!active() || !target.is_some_and(Target::recording_foreground))
                    {
                        break 'watch;
                    }
                    if state.desktop && desktop_keys.active() && (flags != 0 || content.movement) {
                        gestures.conflict(&mut desktop_keys, state);
                        continue;
                    }
                    if !gestures.mouse(state, point, flags, delta, msg.time, &mut emit) {
                        return Ok(());
                    }
                    continue;
                }
                if content.movement {
                    movement = (flags == 0 && mouse.press.is_none() && last_move != Some(point))
                        .then_some(point);
                    if flags != 0 {
                        last_move = Some(point);
                    }
                }
                if let Some((name, args)) = mouse.update(point, flags, delta, msg.time) {
                    let selected = match name {
                        "pointer_down" | "pointer_cancel" => content.click || content.drag,
                        "click_window" => content.click,
                        "drag_mouse" => content.drag,
                        "scroll_mouse" => content.wheel,
                        _ => false,
                    };
                    if !selected {
                        continue;
                    }
                    if !state.desktop
                        && (!active() || !target.is_some_and(Target::recording_foreground))
                    {
                        break 'watch;
                    }
                    if !emit(name, args) {
                        return Ok(());
                    }
                }
            }
            // High-polling-rate mice can wake this thread thousands of times
            // per second. Don't repeat process inspection and key scans then.
            if Instant::now() >= next_sample {
                next_sample = Instant::now() + Duration::from_millis(8);
                if !active() {
                    break;
                }
                if let Some(badge) = &mut indicator {
                    badge.update(false)
                }
                if let Some(target) = target
                    && let Err(error) = target.verify().and_then(|_| target.check_size())
                {
                    if state.fixed.is_some() {
                        return Err(error);
                    }
                    break;
                }
                if !detailed && state.desktop && content.movement && mouse.press.is_none() {
                    movement = screen_cursor().filter(|point| last_move != Some(*point));
                }
                if Instant::now() >= next_move
                    && let Some((x, y)) = movement.take()
                {
                    if !active() {
                        break;
                    }
                    if !emit("move_mouse", json!({"x":x,"y":y})) {
                        return Ok(());
                    }
                    last_move = Some((x, y));
                    next_move = Instant::now() + Duration::from_millis(80);
                }
                if content.keyboard() && target.is_some_and(keyboard_focus) && active() {
                    let mut filter = *content;
                    if filter.ordinary && unsafe { GetAsyncKeyState(VK_TAB.0.into()) < 0 } {
                        state.data().revoke_typing()
                    }
                    if filter.ordinary && !state.data().typing.allowed {
                        filter.ordinary = false;
                    }
                    if detailed {
                        let track = if state.desktop {
                            &mut desktop_keys
                        } else {
                            &mut gestures
                        };
                        if !track.keyboard(state, filter, &mut emit) {
                            return Ok(());
                        }
                        if state.desktop && gestures.active() && desktop_keys.active() {
                            gestures.conflict(&mut desktop_keys, state)
                        }
                    } else {
                        let action =
                            keys.sample(filter, |vk| unsafe { GetAsyncKeyState(vk.0.into()) < 0 });
                        if !active() {
                            break;
                        }
                        if let Some((name, args)) = action
                            && target.is_some_and(Target::recording_foreground)
                            && !emit(name, args)
                        {
                            return Ok(());
                        }
                    }
                } else {
                    if content.ordinary {
                        state.data().revoke_typing()
                    }
                    if detailed {
                        if state.desktop {
                            desktop_keys.focus_lost(state)
                        } else {
                            gestures.focus_lost(state)
                        }
                    }
                    keys = Keys::default();
                }
            }
            if sink.is_none() {
                thread::sleep(Duration::from_millis(if content.keyboard() {
                    8
                } else {
                    15
                }));
            } else {
                unsafe {
                    MsgWaitForMultipleObjectsEx(None, 8, QS_RAWINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
        if state.desktop {
            screen_sink = sink;
            desktop_keys.reset(state);
        } else {
            gestures.reset(state);
        }
        lost_focus();
    }
    gestures.reset(state);
    Ok(())
}

// Keep the session visible when the user switches applications. This
// non-activating, click-through label never takes input or becomes a target.
struct Indicator {
    hwnd: HWND,
    paused: bool,
}

impl Indicator {
    fn show() -> Result<Self, String> {
        const ERROR: &str = "无法显示跨窗口录制提示。";
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                w!("STATIC"),
                w!("● 若梦兔  录制中"),
                WS_POPUP | WINDOW_STYLE(SS_CENTER.0 | SS_CENTERIMAGE.0),
                (GetSystemMetrics(SM_CXSCREEN) - 186).max(0),
                12,
                170,
                32,
                None,
                None,
                None,
                None,
            )
            .map_err(|_| ERROR)?;
            let badge = Self {
                hwnd,
                paused: false,
            };
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 225, LWA_ALPHA).map_err(|_| ERROR)?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Ok(badge)
        }
    }

    fn update(&mut self, paused: bool) {
        unsafe {
            if self.paused != paused {
                let _ = SetWindowTextW(
                    self.hwnd,
                    if paused {
                        w!("Ⅱ 若梦兔  已暂停")
                    } else {
                        w!("● 若梦兔  录制中")
                    },
                );
                self.paused = paused;
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(self.hwnd), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }
}

impl Drop for Indicator {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_click_drag_and_interrupted_gestures() {
        let mut mouse = Mouse::default();
        let point = (70, 90);
        assert_eq!(
            mouse.update(point, RI_MOUSE_LEFT_BUTTON_DOWN, 0, 1),
            Some(("pointer_down", json!({"button":"left","x":70,"y":90})))
        );
        assert_eq!(
            mouse.update((72, 91), RI_MOUSE_LEFT_BUTTON_UP, 0, 1),
            Some((
                "click_window",
                json!({"button":"left","x":70,"y":90,"hold_ms":0})
            ))
        );
        mouse.update(point, RI_MOUSE_RIGHT_BUTTON_DOWN, 0, 5);
        assert_eq!(
            mouse.update((100, 120), RI_MOUSE_RIGHT_BUTTON_UP, 0, 7000),
            Some((
                "drag_mouse",
                json!({"button":"right","from_x":70,"from_y":90,
                "to_x":100,"to_y":120,"duration_ms":5000})
            ))
        );
        mouse.update(point, RI_MOUSE_MIDDLE_BUTTON_DOWN, 0, 7010);
        mouse = Mouse::default();
        assert!(
            mouse
                .update(point, RI_MOUSE_MIDDLE_BUTTON_UP, 0, 7020)
                .is_none()
        );
    }

    #[test]
    fn smart_recording_never_turns_a_returning_drag_into_a_click() {
        for far in [(-76, 90), (-80, 86)] {
            let mut mouse = Mouse::default();
            let origin = (-80, 90);
            mouse.update(origin, RI_MOUSE_LEFT_BUTTON_DOWN, 0, 0);
            assert!(mouse.update(far, 0, 0, 15).is_none());
            assert!(mouse.update(origin, 0, 0, 20).is_none());
            assert_eq!(
                mouse.update((-79, 89), RI_MOUSE_LEFT_BUTTON_UP, 0, 30),
                Some(("pointer_cancel", Value::Null))
            );
            mouse.update(origin, RI_MOUSE_LEFT_BUTTON_DOWN, 0, 31);
            assert!(mouse.update((-77, 93), 0, 0, 32).is_none());
            assert_eq!(
                mouse
                    .update(origin, RI_MOUSE_LEFT_BUTTON_UP, 0, 33)
                    .unwrap()
                    .0,
                "click_window"
            );
        }
    }

    #[test]
    fn high_resolution_wheel_accumulates_each_axis_independently() {
        let mut mouse = Mouse::default();
        let mut wheel = |flag, delta| mouse.update((4, 3), flag, delta, 0);
        assert!(wheel(RI_MOUSE_WHEEL, -60).is_none());
        assert_eq!(
            wheel(RI_MOUSE_HWHEEL, 240),
            Some((
                "scroll_mouse",
                json!({"axis":"horizontal","steps":2,"x":4,"y":3})
            ))
        );
        assert_eq!(
            wheel(RI_MOUSE_WHEEL, -60),
            Some((
                "scroll_mouse",
                json!({"axis":"vertical","steps":-1,"x":4,"y":3})
            ))
        );
    }

    #[test]
    fn typing_shift_text_and_altgr_never_query_printable_keys() {
        let mut keys = Keys::default();
        for mods in [&[][..], &[VK_SHIFT], &[VK_RMENU, VK_CONTROL, VK_MENU]] {
            assert!(
                keys.sample(
                    Content {
                        shortcut: true,
                        ..Default::default()
                    },
                    |vk| {
                        assert!(!(VK_A.0..=VK_Z.0).contains(&vk.0));
                        assert!(!(VK_0.0..=VK_9.0).contains(&vk.0));
                        assert_ne!(vk, VK_SPACE);
                        mods.contains(&vk)
                    }
                )
                .is_none()
            );
        }
    }

    #[test]
    fn keyboard_categories_can_be_selected_independently() {
        let ordinary = Content {
            ordinary: true,
            ..Default::default()
        };
        let function = Content {
            function: true,
            ..Default::default()
        };
        let navigation = Content {
            navigation: true,
            ..Default::default()
        };
        let shortcut = Content {
            shortcut: true,
            ..Default::default()
        };
        for (filter, expected) in [
            (ordinary, vec!["A", "Space", "Comma", "Shift+A"]),
            (function, vec!["F8"]),
            (navigation, vec!["Backspace", "Enter"]),
            (shortcut, vec!["Ctrl+A", "Shift+Enter"]),
        ] {
            let mut keys = Keys::default();
            let mut sample = |down: &[VIRTUAL_KEY]| keys.sample(filter, |vk| down.contains(&vk));
            let mut seen = vec![];
            for (modifier, key, label) in [
                (None, VK_A, "A"),
                (None, VK_SPACE, "Space"),
                (None, VK_OEM_COMMA, "Comma"),
                (None, VK_F8, "F8"),
                (None, VK_BACK, "Backspace"),
                (None, VK_RETURN, "Enter"),
                (Some(VK_CONTROL), VK_A, "Ctrl+A"),
                (Some(VK_SHIFT), VK_A, "Shift+A"),
                (Some(VK_SHIFT), VK_RETURN, "Shift+Enter"),
            ] {
                let mut down: Vec<_> = modifier.into_iter().collect();
                sample(&down);
                down.push(key);
                sample(&down);
                down.pop();
                if sample(&down).is_some() {
                    seen.push(label)
                }
                sample(&[]);
            }
            assert_eq!(seen, expected);
        }
    }

    #[test]
    fn shortcuts_require_a_complete_press_and_exclude_emergency_stop() {
        let mut keys = Keys::default();
        let mut sample = |down: &[VIRTUAL_KEY]| {
            keys.sample(
                Content {
                    shortcut: true,
                    function: true,
                    ..Default::default()
                },
                |vk| down.contains(&vk),
            )
        };
        assert!(sample(&[VK_F2]).is_none());
        assert!(sample(&[]).is_none());
        assert!(sample(&[VK_F2]).is_none());
        let (name, args) = sample(&[]).unwrap();
        assert_eq!(name, "press_key");
        assert_eq!(args["key"], "F2");
        assert!(sample(&[VK_CONTROL]).is_none());
        assert!(sample(&[VK_CONTROL, VK_A]).is_none());
        assert!(sample(&[VK_CONTROL, VK_A]).is_none());
        let (name, args) = sample(&[]).unwrap();
        assert_eq!(name, "key_chord");
        assert_eq!(args["key"], "A");
        assert_eq!(args["modifiers"], json!(["Ctrl"]));
        assert!(sample(&[VK_CONTROL, VK_MENU]).is_none());
        assert!(sample(&[VK_CONTROL, VK_MENU, VK_END]).is_none());
        assert!(sample(&[]).is_none());
    }
}
