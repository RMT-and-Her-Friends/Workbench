use super::*;
pub(super) mod desktop;
#[cfg(test)]
mod disconnect;
pub(super) mod playback;
use std::{
    mem::size_of,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{POINT, RECT},
    UI::WindowsAndMessaging::*,
};

const REFUSED: &str = "Windows 未能完整发送输入，已停止，请检查目标窗口。";
const LOST: &str = "目标窗口已失去焦点或捕获已变化，已停止输入。";

#[cfg(test)]
type Recorder = Box<dyn Fn(&INPUT) -> Result<(), String>>;

// One invocation owns one backend, including every release even after
// a partial failure. Never replay a down through another driver.
pub(super) enum Output {
    SendInput,
    WindowsEvent,
    Ahi(ahi::Ahi),
    Viiper(Box<viiper::Viiper>),
    #[cfg(test)]
    Probe(Recorder),
}

impl Output {
    fn batch(&self, events: &[INPUT]) -> (usize, Option<String>) {
        if matches!(self, Self::SendInput) {
            let count = unsafe { SendInput(events, size_of::<INPUT>() as i32) as usize };
            return (count, None);
        }
        for (index, event) in events.iter().enumerate() {
            let result = match self {
                Self::SendInput => unreachable!(),
                Self::WindowsEvent => legacy_event(event),
                Self::Ahi(device) => device.send(event),
                Self::Viiper(device) => device.send(event),
                #[cfg(test)]
                Self::Probe(record) => record(event),
            };
            if let Err(e) = result {
                return (index, Some(e));
            }
        }
        (events.len(), None)
    }
}

fn legacy_event(event: &INPUT) -> Result<(), String> {
    // INPUTs come from our keyboard/mouse constructors, validated as a
    // complete sequence before focus changes. Legacy APIs have no receipt.
    unsafe {
        match event.r#type {
            INPUT_KEYBOARD => {
                let ki = event.Anonymous.ki;
                if ki.dwFlags.contains(KEYEVENTF_UNICODE) {
                    return Err(BAD.into());
                }
                let vk = ki.wVk.0;
                let scan = MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC);
                keybd_event(vk as u8, scan as u8, ki.dwFlags, 0);
            }
            INPUT_MOUSE => {
                let mi = event.Anonymous.mi;
                mouse_event(mi.dwFlags, mi.dx, mi.dy, mi.mouseData as i32, 0);
            }
            _ => return Err(BAD.into()),
        }
    }
    Ok(())
}

// This guard owns only the downs that Windows actually accepted. Its
// release path never checks cancellation, target existence or focus.
struct Releases<'a> {
    pending: Vec<INPUT>,
    output: &'a Output,
}

fn release_code(event: &INPUT) -> Option<VIRTUAL_KEY> {
    match event.r#type {
        INPUT_KEYBOARD => Some(unsafe { event.Anonymous.ki.wVk }),
        INPUT_MOUSE => match unsafe { event.Anonymous.mi.dwFlags } {
            MOUSEEVENTF_LEFTUP => Some(VK_LBUTTON),
            MOUSEEVENTF_RIGHTUP => Some(VK_RBUTTON),
            MOUSEEVENTF_MIDDLEUP => Some(VK_MBUTTON),
            _ => None,
        },
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Device {
    System,
    Legacy,
    Driver(i32),
    #[cfg(test)]
    Session(usize),
}
type Held = (Device, u16);
static HOLDS: crate::holds::Holds<Held> = crate::holds::Holds::new();

impl Output {
    fn identity(&self, event: &INPUT) -> Option<Held> {
        let vk = release_code(event)?.0;
        if vk == 0 {
            return None;
        }
        let device = match self {
            Self::SendInput => Device::System,
            Self::WindowsEvent => Device::Legacy,
            Self::Ahi(device) => Device::Driver(device.device(event.r#type == INPUT_KEYBOARD)?),
            // Each session creates its own bus and has its own HID report.
            Self::Viiper(_) => return None,
            #[cfg(test)]
            Self::Probe(_) => Device::Session(std::ptr::from_ref(self) as usize),
        };
        Some((device, vk))
    }
    fn remember(&self, key: Held, held: bool) {
        let relay = matches!(self, Self::SendInput);
        #[cfg(test)]
        let relay = relay || matches!(self, Self::Probe(_));
        if relay && let Ok(code) = u8::try_from(key.1) {
            crate::owner::remember(code, held);
        }
    }
    fn one(&self, event: INPUT) -> Result<(), String> {
        let (sent, error) = self.batch(&[event]);
        if sent == 1 {
            Ok(())
        } else {
            Err(error.unwrap_or_else(|| REFUSED.into()))
        }
    }
    fn owns(&self, vk: VIRTUAL_KEY) -> bool {
        self.identity(&key(vk).1).is_some_and(|k| HOLDS.held(k))
    }
}

impl Releases<'_> {
    fn acquire(&mut self, down: INPUT, up: INPUT) -> Result<(), String> {
        if let Some(k) = self.output.identity(&up) {
            HOLDS.down(k, || {
                self.output.one(down)?;
                self.output.remember(k, true);
                Ok(())
            })?;
        } else {
            self.output.one(down)?;
        }
        self.pending.insert(0, up);
        Ok(())
    }
    fn send(&mut self, pairs: &[Pair], held: bool) -> Result<(), String> {
        if matches!(self.output, Output::SendInput) {
            let keys: Vec<_> = pairs
                .iter()
                .map(|(_, up)| self.output.identity(up))
                .collect();
            let mut batch: Vec<_> = pairs.iter().map(|p| p.0).collect();
            if !held {
                batch.extend(pairs.iter().rev().map(|p| p.1));
            }
            let mut complete = false;
            if let Some(left) = HOLDS.batch(&keys, || {
                let (sent, _) = self.output.batch(&batch);
                complete = sent == batch.len();
                let pending = sent.min(2 * pairs.len() - sent);
                for k in keys[..pending].iter().flatten() {
                    self.output.remember(*k, true);
                }
                pending
            }) {
                self.pending.extend(pairs[..left].iter().rev().map(|p| p.1));
                return if complete {
                    Ok(())
                } else {
                    Err(REFUSED.into())
                };
            }
        }
        for &(down, up) in pairs {
            self.acquire(down, up)?;
        }
        Ok(())
    }
    fn release_one(&mut self, i: usize) -> Result<(), String> {
        let up = self.pending[i];
        if let Some(k) = self.output.identity(&up) {
            HOLDS.up(k, || {
                // Never let the relay race an already attempted up.
                self.output.remember(k, false);
                self.output.one(up)
            })?;
        } else {
            self.output.one(up)?;
        }
        self.pending.remove(i);
        Ok(())
    }
    fn release(&mut self) -> Result<(), String> {
        while !self.pending.is_empty() {
            self.release_one(0)?;
        }
        Ok(())
    }
}
impl Drop for Releases<'_> {
    fn drop(&mut self) {
        while !self.pending.is_empty() {
            if self.release_one(0).is_err() {
                let up = self.pending.remove(0);
                if let Some(k) = self.output.identity(&up) {
                    HOLDS.abandon(k);
                }
            }
        }
    }
}

type Pair = (INPUT, INPUT);
fn stroke(
    output: &Output,
    pairs: &[Pair],
    held: bool,
    during: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut releases = Releases {
        output,
        pending: Vec::with_capacity(pairs.len()),
    };
    let result = releases
        .send(pairs, held)
        .and_then(|_| if held { during() } else { Ok(()) });
    releases.release()?;
    result
}

fn keyboard(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> Pair {
    let event = |dw_flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: dw_flags,
                ..Default::default()
            },
        },
    };
    (event(flags), event(flags | KEYEVENTF_KEYUP))
}

fn key(vk: VIRTUAL_KEY) -> Pair {
    let flags = if matches!(
        vk,
        VK_DELETE
            | VK_INSERT
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
    ) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        KEYBD_EVENT_FLAGS::default()
    };
    keyboard(vk, 0, flags)
}
fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}
fn button(b: Button) -> Pair {
    let (down, up) = match b {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    };
    (mouse(down, 0), mouse(up, 0))
}

pub(crate) fn recover(keys: [u8; 4]) {
    #[cfg(not(test))]
    let (output, pressed) = (Output::SendInput, |vk: VIRTUAL_KEY| unsafe {
        GetAsyncKeyState(vk.0.into()) < 0
    });
    #[cfg(test)]
    let (output, pressed) = (
        Output::Probe(Box::new(disconnect::record)),
        |_: VIRTUAL_KEY| true,
    );
    let events = recovery_inputs(keys, pressed);
    if !events.is_empty() {
        output.batch(&events);
    }
}

// Tracks can leave any combination of up to four supported inputs held.
// Both replay and recovery use the same restricted set of virtual keys.
fn track_pair(vk: VIRTUAL_KEY) -> Option<Pair> {
    Some(match vk {
        VK_LBUTTON => button(Button::Left),
        VK_RBUTTON => button(Button::Right),
        VK_MBUTTON => button(Button::Middle),
        VK_CONTROL | VK_SHIFT | VK_MENU => key(vk),
        VIRTUAL_KEY(0x30..=0x39 | 0x41..=0x5a | 0x70..=0x87) => key(vk),
        _ if KEY_NAMES.iter().any(|&(_, k)| k == vk) => key(vk),
        _ => return None,
    })
}

// SendInput uses the left side for generic modifiers. A physical right
// modifier is never ours, including during crash recovery.
fn physical_key(vk: VIRTUAL_KEY) -> VIRTUAL_KEY {
    match vk {
        VK_CONTROL => VK_LCONTROL,
        VK_SHIFT => VK_LSHIFT,
        VK_MENU => VK_LMENU,
        _ => vk,
    }
}

fn recovery_inputs(keys: [u8; 4], pressed: impl Fn(VIRTUAL_KEY) -> bool) -> Vec<INPUT> {
    let mut events = Vec::with_capacity(4);
    for (index, &code) in keys.iter().enumerate() {
        if code == 0 {
            if keys[index..].iter().any(|&k| k != 0) {
                return vec![];
            }
            break;
        }
        let vk = VIRTUAL_KEY(code.into());
        if keys[..index].contains(&code) {
            return vec![];
        }
        let Some((_, up)) = track_pair(vk) else {
            return vec![];
        };
        if pressed(physical_key(vk)) {
            events.push(up);
        }
    }
    events
}

fn cursor() -> Result<POINT, String> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.map_err(|_| BAD_POINT)?;
    Ok(p)
}

// with_target runs per-monitor DPI aware. Use the physical client rectangle
// for both directions: mapping individual points through a DPI-virtualized
// window can round two adjacent screen pixels to the same client point.
struct ClientPixels(RECT);

impl ClientPixels {
    fn read(t: &Target) -> Result<Self, String> {
        let mut info = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowInfo(t.hwnd(), &mut info) }.map_err(|_| BAD_POINT)?;
        Ok(Self(info.rcClient))
    }

    fn contains(&self, p: POINT) -> bool {
        (self.0.left..self.0.right).contains(&p.x) && (self.0.top..self.0.bottom).contains(&p.y)
    }

    fn to_client(&self, p: POINT) -> Result<POINT, String> {
        if !self.contains(p) {
            return Err(BAD_POINT.into());
        }
        Ok(POINT {
            x: p.x.checked_sub(self.0.left).ok_or(BAD_POINT)?,
            y: p.y.checked_sub(self.0.top).ok_or(BAD_POINT)?,
        })
    }

    fn to_screen(&self, p: POINT) -> Result<POINT, String> {
        let dest = POINT {
            x: self.0.left.checked_add(p.x).ok_or(BAD_POINT)?,
            y: self.0.top.checked_add(p.y).ok_or(BAD_POINT)?,
        };
        if !self.contains(dest) {
            return Err(BAD_POINT.into());
        }
        Ok(dest)
    }
}

fn client_cursor(t: &Target) -> Result<POINT, String> {
    let pos = cursor()?;
    let p = ClientPixels::read(t)?.to_client(pos)?;
    if !t.owns_child(unsafe { WindowFromPoint(pos) }) || !t.contains(p.x, p.y) {
        return Err(BAD_POINT.into());
    }
    Ok(p)
}

fn screen(t: &Target, p: POINT) -> Result<POINT, String> {
    t.check_size()?;
    let dest = ClientPixels::read(t)?.to_screen(p)?;
    if !t.contains(p.x, p.y) || !t.owns_child(unsafe { WindowFromPoint(dest) }) {
        return Err(BAD_POINT.into());
    }
    Ok(dest)
}

fn active(t: &Target, cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if unsafe { GetForegroundWindow() } != t.hwnd() {
        return Err(LOST.into());
    }
    t.check_size()
}

fn place(output: &Output, t: &Target, point: POINT, cancelled: &AtomicBool) -> Result<(), String> {
    let dest = screen(t, point)?;
    active(t, cancelled)?;
    match output {
        Output::Ahi(device) => device.position(dest)?,
        _ => unsafe { SetCursorPos(dest.x, dest.y) }.map_err(|_| BAD_POINT)?,
    }
    if cursor()? != dest || screen(t, point)? != dest {
        return Err(BAD_POINT.into());
    }
    active(t, cancelled)
}

fn holding(t: &Target, keyboard: bool) -> Result<(), String> {
    t.verify()?;
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(0, &mut gui) }.map_err(|_| LOST)?;
    if gui.hwndActive != t.hwnd()
        || !gui.hwndMenuOwner.is_invalid()
        || !gui.hwndMoveSize.is_invalid()
        || (keyboard && !t.owns_child(gui.hwndFocus))
        || (!gui.hwndCapture.is_invalid() && !t.owns_child(gui.hwndCapture))
    {
        return Err(LOST.into());
    }
    Ok(())
}

fn ms(n: u32) -> Duration {
    Duration::from_millis(n.into())
}

fn pause(t: &Target, c: &AtomicBool, delay: u32, held: Option<bool>) -> Result<(), String> {
    let end = Instant::now() + ms(delay);
    loop {
        active(t, c)?;
        if let Some(keyboard) = held {
            holding(t, keyboard)?;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        thread::sleep(left.min(ms(10)));
    }
}

fn glide(
    output: &Output,
    t: &Target,
    c: &AtomicBool,
    from: POINT,
    to: POINT,
    duration: u32,
    dragging: bool,
) -> Result<(), String> {
    let started = Instant::now();
    let mut previous = from;
    // Interpolate from elapsed time. A late frame should not shift the rest
    // of the drag or create a burst of backlogged movements.
    loop {
        let elapsed = started.elapsed().min(ms(duration));
        let fraction = elapsed.as_secs_f64() / ms(duration).as_secs_f64();
        let blend = |a: i32, b: i32| a + ((b - a) as f64 * fraction).round() as i32;
        let current = POINT {
            x: blend(from.x, to.x),
            y: blend(from.y, to.y),
        };
        if dragging {
            holding(t, false)?;
        } else {
            t.input_ready(None)?;
        }
        // Compare in the same screen coordinates used by place(). A DPI
        // conversion to client coordinates can round to an adjacent pixel.
        if screen(t, previous)? != cursor()? {
            return Err("检测到鼠标移离计划轨迹，已停止移动。".into());
        }
        place(output, t, current, c)?;
        if elapsed == ms(duration) {
            return Ok(());
        }
        previous = current;
        thread::sleep((ms(duration) - elapsed).min(ms(8)));
    }
}

fn repeat(
    count: u32,
    interval: u32,
    t: &Target,
    c: &AtomicBool,
    mut action: impl FnMut() -> Result<(), String>,
) -> Result<(), String> {
    for n in 0..count {
        if n > 0 && interval > 0 {
            pause(t, c, interval, None)?;
        }
        action()?;
    }
    Ok(())
}

pub(super) fn run(
    output: &Output,
    t: &Target,
    step: &Step,
    c: &AtomicBool,
) -> Result<Value, String> {
    use Step::*;
    active(t, c)?;
    match *step {
        PressKey {
            ref key,
            count,
            hold_ms,
            interval_ms,
        } => {
            let vk = virtual_key(key)?;
            let pairs = [self::key(vk)];
            repeat(count, interval_ms, t, c, || {
                t.input_ready_with(Some(vk), |k| output.owns(k))?;
                active(t, c)?;
                stroke(output, &pairs, hold_ms > 0, || {
                    pause(t, c, hold_ms, Some(true))
                })
            })?;
            Ok(json!({"pressed":true,"key":key,"count":count}))
        }
        KeyChord {
            ref key,
            ref modifiers,
            hold_ms,
        } => {
            let vk = virtual_key(key)?;
            let pairs: Vec<_> = modifiers
                .iter()
                .map(|m| match m {
                    Modifier::Ctrl => VK_CONTROL,
                    Modifier::Shift => VK_SHIFT,
                    Modifier::Alt => VK_MENU,
                })
                .chain([vk])
                .map(self::key)
                .collect();
            t.input_ready_with(Some(vk), |k| output.owns(k))?;
            active(t, c)?;
            stroke(output, &pairs, hold_ms > 0, || {
                pause(t, c, hold_ms, Some(true))
            })?;
            Ok(json!({"pressed":true,"key":key}))
        }
        TypeText {
            ref text,
            interval_ms,
        } => {
            let mut chars = text.chars();
            let count = text.chars().count() as u32;
            repeat(count, interval_ms, t, c, || {
                t.input_ready(Some(VK_PACKET))?;
                let ch = chars.next().ok_or(BAD)?;
                for &unit in ch.encode_utf16(&mut [0; 2]).iter() {
                    active(t, c)?;
                    stroke(
                        output,
                        &[keyboard(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE)],
                        false,
                        || Ok(()),
                    )?;
                }
                Ok(())
            })?;
            Ok(json!({"characters":count}))
        }
        MoveMouse {
            x,
            y,
            relative,
            duration_ms,
        } => {
            t.input_ready(None)?;
            let mut dest = POINT { x, y };
            if relative || duration_ms > 0 {
                let start = client_cursor(t)?;
                if relative {
                    dest = POINT {
                        x: start.x.checked_add(x).ok_or(BAD_POINT)?,
                        y: start.y.checked_add(y).ok_or(BAD_POINT)?,
                    };
                }
                screen(t, dest)?;
                if duration_ms > 0 {
                    glide(output, t, c, start, dest, duration_ms, false)?;
                } else {
                    place(output, t, dest, c)?;
                }
            } else {
                place(output, t, dest, c)?;
            }
            Ok(json!({"x":dest.x,"y":dest.y,"moved":true}))
        }
        ScrollMouse { x, y, steps, axis } => {
            let flags = match axis {
                Axis::Vertical => MOUSEEVENTF_WHEEL,
                Axis::Horizontal => MOUSEEVENTF_HWHEEL,
            };
            t.input_ready(None)?;
            place(output, t, POINT { x, y }, c)?;
            t.input_ready(None)?;
            if client_cursor(t)? != (POINT { x, y }) {
                return Err(BAD_POINT.into());
            }
            active(t, c)?;
            let (sent, error) = output.batch(&[mouse(flags, steps * 120)]);
            if sent != 1 {
                return Err(error.unwrap_or_else(|| REFUSED.into()));
            }
            Ok(json!({"x":x,"y":y,"steps":steps}))
        }
        ClickWindow {
            x,
            y,
            button: b,
            count,
            hold_ms,
            interval_ms,
        } => {
            let point = POINT { x, y };
            t.input_ready(None)?;
            place(output, t, point, c)?;
            repeat(count, interval_ms, t, c, || {
                t.input_ready(None)?;
                if client_cursor(t)? != point {
                    return Err(BAD_POINT.into());
                }
                active(t, c)?;
                stroke(output, &[button(b)], hold_ms > 0, || {
                    pause(t, c, hold_ms, Some(false))
                })
            })?;
            Ok(json!({"x":x,"y":y,"clicked":true,"count":count}))
        }
        DragMouse {
            from_x,
            from_y,
            to_x,
            to_y,
            button: b,
            duration_ms,
        } => {
            let (start, end) = (
                POINT {
                    x: from_x,
                    y: from_y,
                },
                POINT { x: to_x, y: to_y },
            );
            t.input_ready(None)?;
            screen(t, end)?;
            place(output, t, start, c)?;
            t.input_ready(None)?;
            if client_cursor(t)? != start {
                return Err(BAD_POINT.into());
            }
            active(t, c)?;
            stroke(output, &[button(b)], true, || {
                glide(output, t, c, start, end, duration_ms, true)
            })?;
            Ok(json!({"x":to_x,"y":to_y,"dragged":true}))
        }
        Wait { milliseconds } => {
            pause(t, c, milliseconds, None)?;
            Ok(json!({"milliseconds":milliseconds}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    #[test]
    fn physical_pixels_round_trip_without_hiding_one_pixel_motion() {
        // At 125% the fixture's cursor at (720, 441) used to map back to
        // (720, 440) on the first frame of the next relative move.
        for dpi in [96, 120, 144, 168, 192] {
            let scale = |n| (n * dpi + 48) / 96;
            for left in [660, -980] {
                let pixels = ClientPixels(RECT {
                    left,
                    top: 392,
                    right: left + scale(320),
                    bottom: 392 + scale(180),
                });
                for offset in 0..8 {
                    let x = scale(48) + offset;
                    let y = scale(39) + offset;
                    let client = POINT { x, y };
                    let pos = POINT {
                        x: left + x,
                        y: 392 + y,
                    };
                    assert_eq!(pixels.to_screen(client).unwrap(), pos);
                    assert_eq!(pixels.to_client(pos).unwrap(), client);
                    for adjacent in [
                        POINT {
                            x: pos.x + 1,
                            ..pos
                        },
                        POINT {
                            y: pos.y - 1,
                            ..pos
                        },
                    ] {
                        assert_ne!(pixels.to_client(adjacent).unwrap(), client);
                    }
                    let dest = pixels.to_screen(POINT { x: x + 4, y: y + 3 }).unwrap();
                    assert_eq!((dest.x - pos.x, dest.y - pos.y), (4, 3));
                }
            }
        }
    }

    #[test]
    fn physical_client_bounds_exclude_edges_and_overflow() {
        let pixels = ClientPixels(RECT {
            left: -8,
            top: 10,
            right: 2,
            bottom: 30,
        });
        for (x, y) in [(0, 0), (9, 19)] {
            let p = POINT { x, y };
            assert_eq!(pixels.to_client(pixels.to_screen(p).unwrap()).unwrap(), p);
        }
        for (x, y) in [(-1, 0), (0, -1), (10, 0), (0, 20)] {
            assert!(pixels.to_screen(POINT { x, y }).is_err());
            assert!(
                pixels
                    .to_client(POINT {
                        x: x - 8,
                        y: y + 10
                    })
                    .is_err()
            );
        }
        assert!(pixels.to_screen(POINT { x: 0, y: i32::MAX }).is_err());
    }

    #[test]
    fn recovery_only_releases_recorded_inputs_still_held_on_the_same_side() {
        let chord = [b'B', VK_CONTROL.0 as u8, 0, 0];
        let events = recovery_inputs(chord, |k| matches!(k, VK_B | VK_RCONTROL | VK_SHIFT));
        assert_eq!(events.len(), 1);
        let key = unsafe { events[0].Anonymous.ki };
        assert_eq!(key.wVk, VK_B);
        assert!(key.dwFlags.contains(KEYEVENTF_KEYUP));
        let drag = [VK_LBUTTON.0 as u8, 0, 0, 0];
        assert!(recovery_inputs(drag, |k| k == VK_RBUTTON).is_empty());
        let events = recovery_inputs(drag, |_| true);
        assert_eq!(events.len(), 1);
        assert_eq!(
            unsafe { events[0].Anonymous.mi.dwFlags },
            MOUSEEVENTF_LEFTUP
        );
        for invalid in [
            [0; 4],
            [b'B', b'B', 0, 0],
            [b'B', 0, VK_CONTROL.0 as u8, 0],
            [VK_LBUTTON.0 as u8, VK_XBUTTON1.0 as u8, 0, 0],
            [VK_LWIN.0 as u8, 0, 0, 0],
        ] {
            assert!(recovery_inputs(invalid, |_| true).is_empty());
        }
    }

    #[test]
    fn panic_during_a_driver_batch_only_releases_accepted_downs() {
        let chord = [key(VK_CONTROL), key(VK_B)];
        for (panic_at, expected) in [
            (0, vec![]),
            (1, vec![(VK_CONTROL, false), (VK_CONTROL, true)]),
            (
                3,
                vec![
                    (VK_CONTROL, false),
                    (VK_B, false),
                    (VK_B, true),
                    (VK_CONTROL, true),
                ],
            ),
        ] {
            let trace = Rc::new(RefCell::new(Vec::new()));
            let events = Rc::clone(&trace);
            let index = Cell::new(0);
            let output = Output::Probe(Box::new(move |event| {
                let i = index.get();
                index.set(i + 1);
                assert_ne!(i, panic_at, "driver panic");
                let key = unsafe { event.Anonymous.ki };
                events
                    .borrow_mut()
                    .push((key.wVk, key.dwFlags.contains(KEYEVENTF_KEYUP)));
                Ok(())
            }));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                stroke(&output, &chord, false, || Ok(()))
            }));
            assert!(result.is_err());
            assert_eq!(*trace.borrow(), expected);
        }
    }

    #[test]
    fn cancellation_and_short_writes_release_only_owned_keys_on_the_same_backend() {
        let chord = [key(VK_CONTROL), key(VK_SHIFT), key(VK_B)];
        let expected = [
            (VK_CONTROL, false),
            (VK_SHIFT, false),
            (VK_B, false),
            (VK_B, true),
            (VK_SHIFT, true),
            (VK_CONTROL, true),
        ];
        for fail_at in 0..=expected.len() {
            let trace = Rc::new(RefCell::new(Vec::new()));
            let events = Rc::clone(&trace);
            let index = Cell::new(0);
            let output = Output::Probe(Box::new(move |event| {
                let i = index.get();
                index.set(i + 1);
                if i == fail_at {
                    return Err("short write".into());
                }
                assert_eq!(event.r#type, INPUT_KEYBOARD);
                let ki = unsafe { event.Anonymous.ki };
                events
                    .borrow_mut()
                    .push((ki.wVk, ki.dwFlags.contains(KEYEVENTF_KEYUP)));
                Ok(())
            }));
            let cancelled = fail_at == expected.len();
            let error = stroke(&output, &chord, cancelled, || Err("cancelled".into())).unwrap_err();
            assert_eq!(
                error,
                if cancelled {
                    "cancelled"
                } else {
                    "short write"
                }
            );
            let n = fail_at.min(chord.len());
            let wanted: Vec<_> = expected[..n]
                .iter()
                .chain(&expected[expected.len() - n..])
                .copied()
                .collect();
            assert_eq!(*trace.borrow(), wanted);
        }
    }
}
