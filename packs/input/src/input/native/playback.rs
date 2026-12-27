//! Exact event order on a single clock. A missed deadline must not shift the
//! rest of the recording or cause a key release to be skipped.
use super::*;
use crate::input::track::{Action, Frame};

fn check(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    Ok(())
}

fn send(output: &Output, event: INPUT) -> Result<(), String> {
    let (sent, error) = output.batch(&[event]);
    if sent == 1 {
        Ok(())
    } else {
        Err(error.unwrap_or_else(|| REFUSED.into()))
    }
}

impl Releases<'_> {
    pub(super) fn apply(&mut self, action: Action) -> Result<(), String> {
        match action {
            Action::Down(vk) => {
                let (down, up) = track_pair(vk).ok_or(BAD)?;
                send(self.output, down)?;
                self.pending.insert(0, up);
                self.arm_backup(None);
            }
            Action::Up(vk) => {
                let i = self
                    .pending
                    .iter()
                    .position(|v| release_code(v) == Some(vk))
                    .ok_or(BAD)?;
                // Revoke only this up before the OS call. An owner crash
                // must still release unrelated keys, even for non-LIFO ups.
                self.arm_backup(Some(i));
                if let Err(error) = send(self.output, self.pending[i]) {
                    self.arm_backup(None);
                    return Err(error);
                }
                self.pending.remove(i);
            }
            Action::Scroll(axis, steps) => {
                let flag = match axis {
                    Axis::Vertical => MOUSEEVENTF_WHEEL,
                    Axis::Horizontal => MOUSEEVENTF_HWHEEL,
                };
                send(self.output, mouse(flag, steps * 120))?;
            }
            Action::Move => {} // The position was verified before dispatch.
        }
        Ok(())
    }
}

fn play(
    frames: &[Frame],
    output: &Output,
    stop: &AtomicBool,
    mut prepare: impl FnMut(&[INPUT], Option<&Frame>) -> Result<(), String>,
) -> Result<(), String> {
    let mut owned = Releases {
        output,
        pending: Vec::with_capacity(4),
    };
    let start = Instant::now();
    let result = frames.iter().try_for_each(|frame| {
        let due = start + ms(frame.at_ms);
        while Instant::now() < due {
            check(stop)?;
            prepare(&owned.pending, None)?;
            thread::sleep(due.saturating_duration_since(Instant::now()).min(ms(8)));
        }
        check(stop)?;
        prepare(&owned.pending, Some(frame))?;
        check(stop)?;
        owned.apply(frame.action)
    });
    owned.release()?;
    result
}

pub(super) fn interference(
    pending: &[INPUT],
    next: Option<VIRTUAL_KEY>,
    pressed: impl Fn(VIRTUAL_KEY) -> bool,
) -> bool {
    // Check both sides independently so holding our own Ctrl does not
    // suppress detection of the operator pressing RightCtrl or AltGr.
    [
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LMENU,
        VK_RMENU,
        VK_LWIN,
        VK_RWIN,
        VK_LBUTTON,
        VK_RBUTTON,
        VK_MBUTTON,
        VK_XBUTTON1,
        VK_XBUTTON2,
    ]
    .into_iter()
    .chain(next.map(physical_key))
    .any(|vk| {
        pressed(vk)
            && !pending
                .iter()
                .any(|e| release_code(e).map(physical_key) == Some(vk))
    })
}

pub(in crate::input) fn run(
    target: Option<&Target>,
    frames: &[Frame],
    stop: &AtomicBool,
) -> Result<(), String> {
    let _physical = PHYSICAL.lock().map_err(|_| "前台输入服务异常。")?;
    check(stop)?;
    let pressed = |vk: VIRTUAL_KEY| unsafe { GetAsyncKeyState(vk.0.into()) < 0 };
    let busy = "检测到其他按键或鼠标键正在按下，已停止轨迹。";
    if interference(&[], None, pressed) {
        return Err(busy.into());
    }
    for frame in frames {
        if let Some(p) = frame.point
            && !target.map_or_else(|| desktop::valid(p), |t| t.contains(p.x, p.y))
        {
            return Err("轨迹坐标超出目标区域。".into());
        }
        if let Action::Down(vk) = frame.action
            && pressed(vk)
        {
            return Err(busy.into());
        }
    }
    if let Some(t) = target {
        t.verify()?;
        t.check_size()?;
        t.activate(stop)?;
        for p in frames.iter().filter_map(|f| f.point) {
            active(t, stop)?;
            screen(t, p)?;
        }
    }

    let output = Output::SendInput;
    let mut previous = None;
    play(frames, &output, stop, |pending, event| {
        let next = event.and_then(|f| match f.action {
            Action::Down(vk) => Some(vk),
            _ => None,
        });
        let key = next.filter(|_| event.is_some_and(|f| f.point.is_none()));
        let check_input = || -> Result<(), String> {
            check(stop)?;
            if let Some(t) = target {
                active(t, stop)?;
                if pending.is_empty() && event.is_some() {
                    t.input_ready(key)?;
                } else {
                    holding(
                        t,
                        key.is_some() || pending.iter().any(|e| e.r#type == INPUT_KEYBOARD),
                    )?;
                }
                active(t, stop)?;
            }
            if interference(pending, next, pressed) {
                return Err(busy.into());
            }
            Ok(())
        };
        check_input()?;
        if let Some(last) = previous {
            let expected = if let Some(t) = target {
                screen(t, last)?
            } else {
                last
            };
            if cursor()? != expected {
                return Err("检测到鼠标移离计划轨迹，已停止移动。".into());
            }
        }
        if let Some(p) = event.and_then(|f| f.point) {
            if let Some(t) = target {
                place(&output, t, p, stop)?;
            } else {
                if !desktop::valid(p) {
                    return Err("坐标不在当前显示器范围内。".into());
                }
                check(stop)?;
                desktop::place_pointer(p)?;
            }
            check_input()?;
            let expected = if let Some(t) = target {
                screen(t, p)?
            } else {
                p
            };
            if cursor()? != expected {
                return Err(BAD_POINT.into());
            }
            previous = Some(p);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::{Down, Up};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    fn frames(actions: &[Action]) -> Vec<Frame> {
        actions
            .iter()
            .map(|&action| Frame {
                at_ms: 0,
                point: None,
                action,
            })
            .collect()
    }

    fn describe(event: &INPUT) -> &'static str {
        if event.r#type == INPUT_MOUSE {
            let mouse = unsafe { event.Anonymous.mi };
            return match mouse.dwFlags {
                MOUSEEVENTF_LEFTDOWN => "left+",
                MOUSEEVENTF_LEFTUP => "left-",
                MOUSEEVENTF_HWHEEL if mouse.mouseData as i32 == -240 => "scroll",
                _ => panic!("unexpected mouse event"),
            };
        }
        let k = unsafe { event.Anonymous.ki };
        match (k.wVk, k.dwFlags.contains(KEYEVENTF_KEYUP)) {
            (VK_CONTROL, false) => "ctrl+",
            (VK_CONTROL, true) => "ctrl-",
            (VK_A, false) => "a+",
            (VK_A, true) => "a-",
            _ => panic!("unexpected key event"),
        }
    }

    #[test]
    fn mixed_short_writes_release_only_accepted_and_still_owned_keys() {
        let events = frames(&[
            Down(VK_CONTROL),
            Down(VK_A),
            Down(VK_LBUTTON),
            Up(VK_A),
            Action::Move,
            Action::Scroll(Axis::Horizontal, -2),
            Up(VK_CONTROL),
            Up(VK_LBUTTON),
        ]);
        let expected: &[&[&str]] = &[
            &[],
            &["ctrl+", "ctrl-"],
            &["ctrl+", "a+", "a-", "ctrl-"],
            &["ctrl+", "a+", "left+", "left-", "a-", "ctrl-"],
            &["ctrl+", "a+", "left+", "a-", "left-", "ctrl-"],
            &["ctrl+", "a+", "left+", "a-", "scroll", "left-", "ctrl-"],
            &["ctrl+", "a+", "left+", "a-", "scroll", "ctrl-", "left-"],
            &["ctrl+", "a+", "left+", "a-", "scroll", "ctrl-", "left-"],
        ];
        for (fail_at, wanted) in expected.iter().enumerate() {
            let trace = Rc::new(RefCell::new(Vec::new()));
            let recorded = trace.clone();
            let calls = Cell::new(0);
            let probe = Output::Probe(Box::new(move |event| {
                let index = calls.get();
                calls.set(index + 1);
                if index == fail_at {
                    return Err("refused".into());
                }
                recorded.borrow_mut().push(describe(event));
                Ok(())
            }));
            let result = play(&events, &probe, &AtomicBool::new(false), |_, _| Ok(()));
            assert_eq!(result.is_ok(), fail_at == expected.len() - 1);
            assert_eq!(&*trace.borrow(), wanted);
        }
    }

    #[test]
    fn cancellation_or_lost_window_mid_hold_cleans_up_even_if_unwinding() {
        let mut events = frames(&[
            Down(VK_CONTROL),
            Down(VK_LBUTTON),
            Up(VK_LBUTTON),
            Up(VK_CONTROL),
        ]);
        events[2].at_ms = 10000;
        events[3].at_ms = 10000;
        for reason in ["cancel", "focus", "panic"] {
            let trace = Rc::new(RefCell::new(Vec::new()));
            let recorded = trace.clone();
            let probe = Output::Probe(Box::new(move |event| {
                recorded.borrow_mut().push(describe(event));
                Ok(())
            }));
            let stop = AtomicBool::new(false);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                play(&events, &probe, &stop, |pending, event| {
                    if event.is_none() {
                        assert!(!interference(pending, None, |k| matches!(
                            k,
                            VK_LCONTROL | VK_LBUTTON
                        )));
                        assert!(interference(pending, None, |k| k == VK_RCONTROL));
                        assert!(interference(pending, Some(VK_A), |k| k == VK_A));
                        match reason {
                            "cancel" => stop.store(true, Ordering::Release),
                            "focus" => return Err(LOST.into()),
                            _ => panic!("failure while waiting"),
                        }
                    }
                    Ok(())
                })
            }));
            match reason {
                "cancel" => assert_eq!(result.unwrap().unwrap_err(), "已取消"),
                "focus" => assert_eq!(result.unwrap().unwrap_err(), LOST),
                _ => assert!(result.is_err()),
            }
            assert_eq!(*trace.borrow(), ["ctrl+", "left+", "left-", "ctrl-"]);
        }
    }
}
