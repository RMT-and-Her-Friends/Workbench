//! Deliver asynchronous messages to one approved window. This backend never
//! activates a window, moves the system pointer, or retries through SendInput.
use super::*;
use std::{
    mem::size_of,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
    System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON},
    UI::{
        HiDpi::{
            GetWindowDpiAwarenessContext, PhysicalToLogicalPointForPerMonitorDPI,
            SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::*,
    },
};

const POSITION: &str = "后台坐标无效，或无法定位目标窗口内的控件。";
const START: &str = "后台相对或平滑移动前，请在本次序列中先指定鼠标位置。";
const CHORD: &str = "窗口消息不能可靠设置修饰键状态，后台模式不支持组合键。";
const LOST: &str = "目标控件已变化，未继续发送后台消息。";

fn destination(previous: Option<POINT>, step: &Step) -> Result<Option<POINT>, String> {
    use Step::*;
    let p = match *step {
        ClickWindow { x, y, .. } | ScrollMouse { x, y, .. } => POINT { x, y },
        DragMouse {
            from_x,
            from_y,
            to_x,
            to_y,
            ..
        } => {
            packed(POINT {
                x: from_x,
                y: from_y,
            })?;
            POINT { x: to_x, y: to_y }
        }
        MoveMouse {
            x,
            y,
            relative,
            duration_ms,
        } => {
            if duration_ms > 0 && previous.is_none() {
                return Err(START.into());
            }
            if relative {
                let start = previous.ok_or(START)?;
                POINT {
                    x: start.x.checked_add(x).ok_or(POSITION)?,
                    y: start.y.checked_add(y).ok_or(POSITION)?,
                }
            } else {
                POINT { x, y }
            }
        }
        KeyChord { .. } => return Err(CHORD.into()),
        _ => return Ok(None),
    };
    if p.x < 0 || p.y < 0 {
        return Err(POSITION.into());
    }
    packed(p)?;
    Ok(Some(p))
}

pub(super) fn validate(steps: &[Step]) -> Result<(), String> {
    validate_positions(steps, |_, _| true)
}

pub(super) fn check_bounds(steps: &[Step], t: &Target) -> Result<(), String> {
    validate_positions(steps, |x, y| t.contains(x, y))
}

fn validate_positions(steps: &[Step], contains: impl Fn(i32, i32) -> bool) -> Result<(), String> {
    let mut previous = None;
    for step in steps {
        if let Some(p) = destination(previous, step)? {
            if !contains(p.x, p.y) {
                return Err(POSITION.into());
            }
            previous = Some(p);
        }
    }
    Ok(())
}

struct Guard<'a> {
    cancelled: &'a AtomicBool,
    started_in_background: bool,
}

fn check(t: &Target, c: &Guard<'_>) -> Result<(), String> {
    if c.cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    t.verify()?;
    t.check_size()?;
    // Some receivers activate themselves in response to a click. Stop any
    // further input rather than trying to restore focus in another process.
    if c.started_in_background && unsafe { GetForegroundWindow() } == t.hwnd() {
        return Err("目标已切换到前台，已停止后续后台操作。".into());
    }
    Ok(())
}

fn pause(t: &Target, c: &Guard<'_>, ms: u32) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(ms.into());
    loop {
        check(t, c)?;
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        thread::sleep(left.min(Duration::from_millis(10)));
    }
}

// Win32 stores signed 16-bit coordinates in LPARAM. A drag can leave the
// original child and still be inside the approved top-level client area.
fn packed(p: POINT) -> Result<LPARAM, String> {
    let x = i16::try_from(p.x).map_err(|_| POSITION)?;
    let y = i16::try_from(p.y).map_err(|_| POSITION)?;
    Ok(LPARAM(
        ((x as u16 as u32) | ((y as u16 as u32) << 16)) as isize,
    ))
}

fn screen(t: &Target, mut p: POINT) -> Result<POINT, String> {
    if !t.contains(p.x, p.y) || !unsafe { ClientToScreen(t.hwnd(), &mut p) }.as_bool() {
        return Err(POSITION.into());
    }
    Ok(p)
}

// ChildWindowFromPointEx descends one level at a time and ignores other
// applications that happen to cover this background window on the desktop.
fn mouse_target(t: &Target, point: POINT) -> Result<HWND, String> {
    let screen_point = screen(t, point)?;
    let mut window = t.hwnd();
    let mut local = point;
    for _ in 0..32 {
        let child = unsafe {
            ChildWindowFromPointEx(window, local, CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT)
        };
        if !t.owns_child(child) {
            return Err(POSITION.into());
        }
        if child == window {
            return Ok(window);
        }
        local = screen_point;
        if !unsafe { ScreenToClient(child, &mut local) }.as_bool() {
            return Err(POSITION.into());
        }
        window = child;
    }
    Err(POSITION.into())
}

fn coordinates(t: &Target, recipient: HWND, point: POINT, wheel: bool) -> Result<LPARAM, String> {
    let mut p = screen(t, point)?;
    // Input points use physical pixels. The message recipient may be an
    // older, DPI-virtualized program. Wheel messages use screen coordinates.
    unsafe {
        if !PhysicalToLogicalPointForPerMonitorDPI(Some(t.hwnd()), &mut p).as_bool() {
            return Err(POSITION.into());
        }
        if !wheel {
            let context = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(t.hwnd()));
            if context.0.is_null() {
                return Err(POSITION.into());
            }
            let mapped = ScreenToClient(recipient, &mut p).as_bool();
            let _ = SetThreadDpiAwarenessContext(context);
            if !mapped {
                return Err(POSITION.into());
            }
        }
    }
    packed(p)
}

fn keyboard_target(t: &Target) -> Result<HWND, String> {
    let tid = unsafe { GetWindowThreadProcessId(t.hwnd(), None) };
    // Thread zero would query the foreground application.
    if tid == 0 {
        return Err(LOST.into());
    }
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(tid, &mut gui) }.map_err(|_| LOST)?;
    if !gui.hwndMenuOwner.is_invalid() || !gui.hwndMoveSize.is_invalid() {
        return Err(LOST.into());
    }
    if gui.hwndFocus.is_invalid() {
        return Ok(t.hwnd());
    }
    if t.owns_child(gui.hwndFocus) {
        Ok(gui.hwndFocus)
    } else {
        Err(LOST.into())
    }
}

fn post(t: &Target, recipient: HWND, msg: u32, w: usize, l: LPARAM) -> Result<(), String> {
    if !t.owns_child(recipient) || !unsafe { IsWindowVisible(recipient) }.as_bool() {
        return Err(LOST.into());
    }
    unsafe { PostMessageW(Some(recipient), msg, WPARAM(w), l) }
        .map_err(|_| "Windows 拒绝发送后台窗口消息。".into())
}

// Keep the original receiver, even if keyboard focus changes during a hold.
// Cancellation must not suppress an up event after a successful down.
type Identity = (usize, usize, u32, u32, usize);
static HOLDERS: crate::holds::Holds<Identity> = crate::holds::Holds::new();
pub struct Release {
    root: usize,
    recipient: usize,
    thread: u32,
    msg: u32,
    w: usize,
    l: LPARAM,
    armed: bool,
}
impl Release {
    fn press(
        t: &Target,
        recipient: HWND,
        down: (u32, usize, LPARAM),
        up: (u32, usize, LPARAM),
    ) -> Result<Self, String> {
        let thread = unsafe { GetWindowThreadProcessId(recipient, None) };
        if thread == 0 {
            return Err(LOST.into());
        }
        let root = t.hwnd().0 as usize;
        let owner = (root, recipient.0 as usize, thread, up.0, up.1);
        HOLDERS.down(owner, || post(t, recipient, down.0, down.1, down.2))?;
        Ok(Self {
            root,
            recipient: recipient.0 as usize,
            thread,
            msg: up.0,
            w: up.1,
            l: up.2,
            armed: true,
        })
    }

    fn identity(&self) -> Identity {
        (self.root, self.recipient, self.thread, self.msg, self.w)
    }
    fn receiver(&self) -> HWND {
        HWND(self.recipient as *mut _)
    }
    pub fn finish(&mut self) -> Result<(), String> {
        if self.armed {
            HOLDERS.up(self.identity(), || {
                // The down message can disable or hide a control. Still send
                // its up message, but never to another window, thread or root.
                if unsafe { GetWindowThreadProcessId(self.receiver(), None) } != self.thread
                    || unsafe { GetAncestor(self.receiver(), GA_ROOT) }.0 as usize != self.root
                {
                    return Err(LOST.into());
                }
                unsafe { PostMessageW(Some(self.receiver()), self.msg, WPARAM(self.w), self.l) }
                    .map_err(|_| "无法向原控件发送释放消息，请检查目标窗口。")?;
                Ok(())
            })?;
            self.armed = false;
        }
        Ok(())
    }
}
impl Drop for Release {
    fn drop(&mut self) {
        if self.finish().is_err() {
            HOLDERS.abandon(self.identity())
        }
    }
}

pub fn hold_key(token: &str, key: &str, cancel: &AtomicBool) -> Result<Release, String> {
    let vk = virtual_key(key)?;
    with_target(token, cancel, |t| {
        t.verify()?;
        t.check_size()?;
        let recipient = keyboard_target(t)?;
        let tid = unsafe { GetWindowThreadProcessId(recipient, None) };
        if tid == 0 {
            return Err(LOST.into());
        }
        let scan = unsafe {
            MapVirtualKeyExW(
                vk.0.into(),
                MAPVK_VK_TO_VSC_EX,
                Some(GetKeyboardLayout(tid)),
            )
        };
        if cancel.load(Ordering::Acquire) {
            return Err("已停止".into());
        }
        let w = vk.0 as usize;
        Release::press(
            t,
            recipient,
            (WM_KEYDOWN, w, key_flags(scan, false)),
            (WM_KEYUP, w, key_flags(scan, true)),
        )
    })
}

fn key_flags(scan: u32, up: bool) -> LPARAM {
    let extended = u32::from(scan >> 8 == 0xe0) << 24;
    let release = if up { 0xc0000000 } else { 0 };
    LPARAM((1 | ((scan & 255) << 16) | extended | release) as isize)
}

fn button_messages(button: Button) -> (u32, u32, u32, usize) {
    match button {
        Button::Left => (
            WM_LBUTTONDOWN,
            WM_LBUTTONUP,
            WM_LBUTTONDBLCLK,
            MK_LBUTTON.0 as usize,
        ),
        Button::Middle => (
            WM_MBUTTONDOWN,
            WM_MBUTTONUP,
            WM_MBUTTONDBLCLK,
            MK_MBUTTON.0 as usize,
        ),
        Button::Right => (
            WM_RBUTTONDOWN,
            WM_RBUTTONUP,
            WM_RBUTTONDBLCLK,
            MK_RBUTTON.0 as usize,
        ),
    }
}

fn button_down(t: &Target, p: POINT, button: Button, double: bool) -> Result<Release, String> {
    let recipient = mouse_target(t, p)?;
    let l = coordinates(t, recipient, p, false)?;
    let (down, up, dbl, mask) = button_messages(button);
    let double = double && unsafe { GetClassLongW(recipient, GCL_STYLE) } & CS_DBLCLKS.0 != 0;
    Release::press(
        t,
        recipient,
        (if double { dbl } else { down }, mask, l),
        (up, 0, l),
    )
}

fn glide(
    t: &Target,
    c: &Guard<'_>,
    start: POINT,
    end: POINT,
    duration_ms: u32,
    mut held: Option<(&mut Release, usize)>,
) -> Result<(), String> {
    let duration = Duration::from_millis(duration_ms.into());
    let begin = Instant::now();
    loop {
        check(t, c)?;
        let elapsed = begin.elapsed().min(duration);
        let p = if elapsed == duration {
            end
        } else {
            let progress = elapsed.as_secs_f64() / duration.as_secs_f64();
            let mix = |a: i32, b: i32| a + ((b - a) as f64 * progress).round() as i32;
            POINT {
                x: mix(start.x, end.x),
                y: mix(start.y, end.y),
            }
        };
        if let Some((release, mask)) = &mut held {
            let l = coordinates(t, release.receiver(), p, false)?;
            post(t, release.receiver(), WM_MOUSEMOVE, *mask, l)?;
            release.l = l;
        } else {
            let recipient = mouse_target(t, p)?;
            post(
                t,
                recipient,
                WM_MOUSEMOVE,
                0,
                coordinates(t, recipient, p, false)?,
            )?;
        }
        if elapsed == duration {
            return Ok(());
        }
        thread::sleep((duration - elapsed).min(Duration::from_millis(8)));
    }
}

pub(super) struct Session {
    pointer: Option<POINT>,
    started_in_background: Option<bool>,
}
impl Session {
    pub(super) fn new() -> Self {
        Self {
            pointer: None,
            started_in_background: None,
        }
    }

    pub(super) fn run(&mut self, t: &Target, step: &Step, c: &AtomicBool) -> Result<Value, String> {
        use Step::*;
        let c = &Guard {
            cancelled: c,
            started_in_background: *self
                .started_in_background
                .get_or_insert_with(|| unsafe { GetForegroundWindow() } != t.hwnd()),
        };
        check(t, c)?;
        let dest = destination(self.pointer, step)?;
        if let Some(p) = dest
            && !t.contains(p.x, p.y)
        {
            return Err(POSITION.into());
        }
        let value = match *step {
            KeyChord { .. } => return Err(CHORD.into()),
            PressKey {
                ref key,
                count,
                hold_ms,
                interval_ms,
            } => {
                let vk = virtual_key(key)?;
                let recipient = keyboard_target(t)?;
                let tid = unsafe { GetWindowThreadProcessId(recipient, None) };
                if tid == 0 {
                    return Err(LOST.into());
                }
                let scan = unsafe {
                    MapVirtualKeyExW(
                        vk.0.into(),
                        MAPVK_VK_TO_VSC_EX,
                        Some(GetKeyboardLayout(tid)),
                    )
                };
                for n in 0..count {
                    if n != 0 {
                        pause(t, c, interval_ms)?;
                    }
                    if keyboard_target(t)? != recipient {
                        return Err(LOST.into());
                    }
                    let w = vk.0 as usize;
                    let mut release = Release::press(
                        t,
                        recipient,
                        (WM_KEYDOWN, w, key_flags(scan, false)),
                        (WM_KEYUP, w, key_flags(scan, true)),
                    )?;
                    if hold_ms > 0 {
                        pause(t, c, hold_ms)?;
                    }
                    release.finish()?;
                }
                json!({"pressed":true,"key":key,"count":count})
            }
            TypeText {
                ref text,
                interval_ms,
            } => {
                let recipient = keyboard_target(t)?;
                if !unsafe { IsWindowUnicode(recipient) }.as_bool() {
                    return Err("后台文本输入要求目标控件支持 Unicode。".into());
                }
                for (i, ch) in text.chars().enumerate() {
                    if i != 0 {
                        pause(t, c, interval_ms)?;
                    }
                    if keyboard_target(t)? != recipient {
                        return Err(LOST.into());
                    }
                    for &unit in ch.encode_utf16(&mut [0; 2]).iter() {
                        post(t, recipient, WM_CHAR, unit as usize, LPARAM(1))?;
                    }
                }
                json!({"characters":text.chars().count()})
            }
            MoveMouse { duration_ms, .. } => {
                let p = dest.ok_or(POSITION)?;
                glide(t, c, self.pointer.unwrap_or(p), p, duration_ms, None)?;
                json!({"moved":true,"x":p.x,"y":p.y})
            }
            ScrollMouse { x, y, steps, axis } => {
                let p = POINT { x, y };
                let recipient = mouse_target(t, p)?;
                let msg = match axis {
                    Axis::Horizontal => WM_MOUSEHWHEEL,
                    Axis::Vertical => WM_MOUSEWHEEL,
                };
                let delta = (steps * WHEEL_DELTA as i32) as u16;
                post(
                    t,
                    recipient,
                    msg,
                    (delta as usize) << 16,
                    coordinates(t, recipient, p, true)?,
                )?;
                json!({"steps":steps,"x":x,"y":y})
            }
            ClickWindow {
                x,
                y,
                button,
                count,
                hold_ms,
                interval_ms,
            } => {
                let p = POINT { x, y };
                for n in 0..count {
                    if n != 0 {
                        pause(t, c, interval_ms)?;
                    }
                    let mut release = button_down(t, p, button, count == 2 && n == 1)?;
                    if hold_ms > 0 {
                        pause(t, c, hold_ms)?;
                    }
                    release.finish()?;
                }
                json!({"clicked":true,"x":x,"y":y,"count":count})
            }
            DragMouse {
                from_x,
                from_y,
                to_x,
                to_y,
                button,
                duration_ms,
            } => {
                let start = POINT {
                    x: from_x,
                    y: from_y,
                };
                let end = POINT { x: to_x, y: to_y };
                let mut release = button_down(t, start, button, false)?;
                glide(
                    t,
                    c,
                    start,
                    end,
                    duration_ms,
                    Some((&mut release, button_messages(button).3)),
                )?;
                release.finish()?;
                json!({"dragged":true,"x":to_x,"y":to_y})
            }
            Wait { milliseconds } => {
                pause(t, c, milliseconds)?;
                return Ok(json!({"milliseconds":milliseconds}));
            }
        };
        if let Some(p) = dest {
            self.pointer = Some(p);
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_coordinates_and_extended_key_flags() {
        assert_eq!(packed(POINT { x: -2, y: 35 }).unwrap().0, 0x23fffe);
        assert_eq!(packed(POINT { x: 6, y: -1 }).unwrap().0 as u32, 0xffff0006);
        assert!(packed(POINT { x: 32768, y: 0 }).is_err());
        assert_eq!(key_flags(0x1e, false).0, 0x1e0001);
        assert_eq!(key_flags(0xe04d, true).0 as u32, 0xc14d0001);
    }
    #[test]
    fn reject_impossible_steps_before_start() {
        let relative = |x| Step::MoveMouse {
            x,
            y: 2,
            relative: true,
            duration_ms: 0,
        };
        let point = || Step::MoveMouse {
            x: 4,
            y: 7,
            relative: false,
            duration_ms: 0,
        };
        assert!(validate(&[relative(1)]).is_err());
        assert!(validate(&[point(), relative(-4)]).is_ok());
        assert!(validate(&[point(), relative(-5)]).is_err());
        assert!(validate(&[point(), relative(i32::MAX)]).is_err());
        assert!(
            validate(&[
                point(),
                Step::KeyChord {
                    modifiers: vec![Modifier::Ctrl],
                    key: "A".into(),
                    hold_ms: 0
                }
            ])
            .is_err()
        );
    }
}
