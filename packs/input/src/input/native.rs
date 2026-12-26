use super::*;
use std::{
    mem::size_of,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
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
impl Releases<'_> {
    fn release(&mut self) -> Result<(), String> {
        if !self.pending.is_empty() {
            let (sent, _) = self.output.batch(&self.pending);
            self.pending.drain(..sent);
        }
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err("未能确认所有按键释放，请检查按键状态。".into())
        }
    }
}
impl Drop for Releases<'_> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

type Pair = (INPUT, INPUT);
fn stroke(
    output: &Output,
    pairs: &[Pair],
    held: bool,
    during: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut batch: Vec<_> = pairs.iter().map(|p| p.0).collect();
    let mut releases = Releases {
        output,
        pending: pairs.iter().rev().map(|p| p.1).collect(),
    };
    if !held {
        batch.extend_from_slice(&releases.pending);
    }
    let (sent, error) = output.batch(&batch);
    // Down order is forward, up order is reversed. The unpaired downs
    // after a partial batch are always a prefix of the original keys.
    let left = sent.min(2 * pairs.len() - sent);
    releases.pending.drain(..pairs.len() - left);
    let result = if sent != batch.len() {
        Err(error.unwrap_or_else(|| REFUSED.into()))
    } else if held {
        during()
    } else {
        Ok(())
    };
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

fn cursor() -> Result<POINT, String> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.map_err(|_| BAD_POINT)?;
    Ok(p)
}

fn client_cursor(t: &Target) -> Result<POINT, String> {
    let mut p = cursor()?;
    if !t.owns_child(unsafe { WindowFromPoint(p) })
        || !unsafe { ScreenToClient(t.hwnd(), &mut p) }.as_bool()
        || !t.contains(p.x, p.y)
    {
        return Err(BAD_POINT.into());
    }
    Ok(p)
}

fn screen(t: &Target, mut p: POINT) -> Result<POINT, String> {
    t.check_size()?;
    if !t.contains(p.x, p.y)
        || !unsafe { ClientToScreen(t.hwnd(), &mut p) }.as_bool()
        || !t.owns_child(unsafe { WindowFromPoint(p) })
    {
        return Err(BAD_POINT.into());
    }
    Ok(p)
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
                t.input_ready(Some(vk))?;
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
            t.input_ready(Some(vk))?;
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
