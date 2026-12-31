//! Physical virtual-desktop pixels, independent of window identity and DPI.
use super::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Move {
        x: i32,
        y: i32,
    },
    Click {
        x: i32,
        y: i32,
        // A restriction supplied only by the host's locator, after approval.
        // It isn't part of the public screen_mouse schema.
        #[serde(rename = "_rmt_target")]
        target: Option<String>,
        #[serde(default)]
        button: Button,
        #[serde(default)]
        duration_ms: u32,
    },
    Drag {
        x: i32,
        y: i32,
        to_x: i32,
        to_y: i32,
        #[serde(default)]
        button: Button,
        #[serde(default = "drag_duration")]
        duration_ms: u32,
    },
    Scroll {
        x: i32,
        y: i32,
        steps: i32,
        #[serde(default)]
        axis: Axis,
    },
}

fn parse(raw: &str) -> Result<(POINT, Action), String> {
    let action = serde_json::from_str(raw).map_err(|_| BAD)?;
    let (x, y) = match action {
        Action::Move { x, y } => (x, y),
        Action::Click {
            x, y, duration_ms, ..
        }
        | Action::Drag {
            x, y, duration_ms, ..
        } if duration_ms <= 5000 => (x, y),
        Action::Scroll { x, y, steps, .. } if (-100..=100).contains(&steps) && steps != 0 => (x, y),
        _ => return Err(BAD.into()),
    };
    Ok((POINT { x, y }, action))
}

fn check_target(
    action: &Action,
    current: impl FnOnce(i32, i32) -> Result<String, String>,
) -> Result<(), String> {
    if let Action::Click {
        x,
        y,
        target: Some(expected),
        ..
    } = action
        && current(*x, *y)? != *expected
    {
        return Err("桌面点击目标、位置或前台窗口已变化，未点击。".into());
    }
    Ok(())
}

pub(super) fn valid(p: POINT) -> bool {
    !unsafe { MonitorFromPoint(p, MONITOR_DEFAULTTONULL) }.is_invalid()
}

pub(super) fn place_pointer(p: POINT) -> Result<(), String> {
    unsafe { SetCursorPos(p.x, p.y) }.map_err(|_| REFUSED)?;
    if cursor()? != p {
        return Err("鼠标位置已变化。".into());
    }
    Ok(())
}

fn interpolate(a: POINT, b: POINT, fraction: f64) -> POINT {
    let at =
        |a: i32, b: i32| (f64::from(a) + (f64::from(b) - f64::from(a)) * fraction).round() as i32;
    POINT {
        x: at(a.x, b.x),
        y: at(a.y, b.y),
    }
}

fn check_input(
    stop: &AtomicBool,
    pending: &[INPUT],
    pressed: impl Fn(VIRTUAL_KEY) -> bool,
) -> Result<(), String> {
    if stop.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if playback::interference(pending, None, pressed) {
        return Err("检测到其他按键或鼠标键正在按下，已停止屏幕鼠标操作。".into());
    }
    Ok(())
}

pub(in crate::input) fn run(raw: &str, stop: &AtomicBool) -> Result<Value, String> {
    let (start, action) = parse(raw)?;
    let _dpi = rmt_window::PixelContext::enter()?;
    if !valid(start) || matches!(action,Action::Drag{to_x,to_y,..} if !valid(POINT{x:to_x,y:to_y}))
    {
        return Err("坐标不在当前显示器范围内。".into());
    }
    let check = |pending: &[INPUT]| {
        check_input(stop, pending, |vk| unsafe {
            GetAsyncKeyState(vk.0.into()) < 0
        })
    };
    let place = |p: POINT, pending: &[INPUT]| {
        check(pending)?;
        place_pointer(p)?;
        check(pending)
    };
    let output = Output::SendInput;
    check(&[])?;
    // Check after transport and again after moving, since hovering can
    // open or dismiss a popup.
    check_target(&action, rmt_window::desktop_click_target)?;
    place(start, &[])?;
    let mut end = start;
    match action {
        Action::Move { .. } => {}
        Action::Scroll { steps, axis, .. } => {
            let flag = match axis {
                Axis::Vertical => MOUSEEVENTF_WHEEL,
                Axis::Horizontal => MOUSEEVENTF_HWHEEL,
            };
            if output.batch(&[mouse(flag, steps * 120)]).0 != 1 {
                return Err(REFUSED.into());
            }
        }
        Action::Click {
            button: b,
            duration_ms,
            ..
        }
        | Action::Drag {
            button: b,
            duration_ms,
            ..
        } => {
            if let Action::Drag { to_x, to_y, .. } = action {
                end = POINT { x: to_x, y: to_y }
            }
            check_target(&action, rmt_window::desktop_click_target)?;
            if cursor()? != start {
                return Err("鼠标位置已变化。".into());
            }
            check(&[])?;
            let pair = button(b);
            stroke(&output, &[pair], duration_ms > 0 || start != end, || {
                // stroke enters this callback only after the down was accepted.
                let held = &[pair.1];
                let now = Instant::now();
                let duration = Duration::from_millis(duration_ms.into());
                loop {
                    check(held)?;
                    let elapsed = now.elapsed();
                    if elapsed >= duration {
                        break;
                    }
                    if start != end {
                        place(
                            interpolate(start, end, elapsed.as_secs_f64() / duration.as_secs_f64()),
                            held,
                        )?
                    }
                    thread::sleep((duration - elapsed).min(Duration::from_millis(8)));
                }
                if start != end {
                    place(end, held)?
                }
                Ok(())
            })?;
        }
    }
    Ok(json!({"x":end.x,"y":end.y,"space":"screen"}))
}

#[test]
fn desktop_stops_for_foreign_inputs_and_releases_its_own_drag() {
    use std::{cell::RefCell, rc::Rc};

    let stop = AtomicBool::new(false);
    let pair = button(Button::Left);
    for other in [
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LMENU,
        VK_RMENU,
        VK_LWIN,
        VK_RWIN,
        VK_RBUTTON,
        VK_MBUTTON,
        VK_XBUTTON1,
        VK_XBUTTON2,
    ] {
        assert!(check_input(&stop, &[], |vk| vk == other).is_err());
        assert!(check_input(&stop, &[pair.1], |vk| vk == other || vk == VK_LBUTTON).is_err());
    }
    let left = |vk| vk == VK_LBUTTON;
    assert!(check_input(&stop, &[], left).is_err());
    let events = Rc::new(RefCell::new(Vec::new()));
    let trace = events.clone();
    let probe = Output::Probe(Box::new(move |event| {
        trace
            .borrow_mut()
            .push(unsafe { event.Anonymous.mi.dwFlags });
        Ok(())
    }));
    let result = stroke(&probe, &[pair], true, || {
        check_input(&stop, &[pair.1], left).unwrap();
        check_input(&stop, &[pair.1], |vk| left(vk) || vk == VK_RCONTROL)
    });
    assert!(result.is_err());
    assert_eq!(*events.borrow(), [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP]);
}

#[test]
fn only_guarded_clicks_recheck_the_desktop_before_mouse_down() {
    let tools = crate::input::catalog();
    let schema = &tools
        .iter()
        .find(|tool| tool["name"] == "screen_mouse")
        .unwrap()["parameters"];
    assert_eq!(schema["additionalProperties"], false);
    assert!(schema["properties"].get("_rmt_target").is_none());
    let (_, action) = parse(r#"{"action":"click","x":-50,"y":3,"_rmt_target":"old"}"#).unwrap();
    assert!(
        check_target(&action, |x, y| {
            assert_eq!((x, y), (-50, 3));
            Ok("old".into())
        })
        .is_ok()
    );
    assert!(check_target(&action, |_, _| Ok("changed".into())).is_err());
    assert!(check_target(&action, |_, _| Err("unavailable".into())).is_err());
    let (_, plain) = parse(r#"{"action":"click","x":-50,"y":3}"#).unwrap();
    check_target(&plain, |_, _| {
        panic!("ordinary desktop clicks remain independent")
    })
    .unwrap();
    assert!(parse(r#"{"action":"move","x":1,"y":2,"_rmt_target":"old"}"#).is_err());
}

#[test]
#[ignore = "仅允许在空白 Windows Sandbox 桌面发送 F15"]
fn desktop_shared_key_releases_last_holder() {
    assert!(
        std::env::var("USERNAME")
            .unwrap()
            .eq_ignore_ascii_case("WDAGUtilityAccount")
    );
    let vk = VIRTUAL_KEY(0x7e);
    let held = || unsafe { GetAsyncKeyState(vk.0.into()) } < 0;
    let check = |expected| {
        let until = Instant::now() + Duration::from_millis(750);
        while held() != expected && Instant::now() < until {
            thread::sleep(Duration::from_millis(5))
        }
        assert_eq!(held(), expected);
    };
    check(false);
    let (ready, ready_rx) = std::sync::mpsc::channel();
    let (cancel, cancel_rx) = std::sync::mpsc::channel();
    thread::scope(|scope| {
        let first = scope.spawn(move || {
            stroke(&Output::SendInput, &[key(vk)], true, || {
                ready.send(()).unwrap();
                cancel_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                Err("已取消".into())
            })
        });
        ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        check(true);
        stroke(&Output::SendInput, &[key(vk)], true, || {
            cancel.send(()).unwrap();
            assert_eq!(first.join().unwrap().unwrap_err(), "已取消");
            thread::sleep(Duration::from_millis(100));
            check(true);
            Ok(())
        })
        .unwrap();
    });
    check(false);
}

#[test]
#[ignore = "sends real mouse input on an empty Windows Sandbox desktop"]
fn desktop_cancel_releases_drag() {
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
    let stop = AtomicBool::new(false);
    let held = || unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } < 0;
    assert!(!held());
    thread::scope(|s| {
        let cancel = s.spawn(|| {
            let until = Instant::now() + Duration::from_secs(2);
            while !held() && Instant::now() < until {
                thread::sleep(Duration::from_millis(5))
            }
            let down = held();
            stop.store(true, Ordering::Release);
            down
        });
        let args = json!({"action":"drag","x":x,"y":y,"to_x":x+90,"to_y":y-75,"duration_ms":4000});
        let result = run(&args.to_string(), &stop);
        assert!(cancel.join().unwrap());
        assert_eq!(result.unwrap_err(), "已取消");
    });
    thread::sleep(Duration::from_millis(100));
    assert!(!held());
    assert_ne!(
        cursor().unwrap(),
        POINT {
            x: x + 90,
            y: y - 75
        }
    );
}

#[test]
fn screen_mouse_form_matches_the_native_parser_for_each_action() {
    let hints: Value = serde_json::from_str(include_str!("../../../workbench.json")).unwrap();
    let rules = &hints["toolMetadata"]["local.rmt.actions.v1"]["input/screen_mouse"]["fieldWhen"];
    let tool = crate::input::catalog()
        .into_iter()
        .find(|tool| tool["name"] == "screen_mouse")
        .unwrap();
    let schema = &tool["parameters"];
    let fields = schema["properties"].as_object().unwrap();
    for action in fields["action"]["enum"].as_array().unwrap() {
        let mut args = json!({"action":action,"x":-10,"y":20});
        for (key, field) in fields {
            if schema["required"].as_array().unwrap().contains(&json!(key)) {
                continue;
            }
            let rule = &rules[key];
            assert_eq!(rule["field"], "action");
            if rule["values"].as_array().unwrap().contains(action) {
                args[key] = field
                    .get("default")
                    .or_else(|| field["enum"].get(0))
                    .cloned()
                    .unwrap_or(json!(1));
            }
        }
        assert!(parse(&args.to_string()).is_ok(), "{args}");
        for (key, rule) in rules.as_object().unwrap() {
            let mut reduced = args.clone();
            if reduced.as_object_mut().unwrap().remove(key).is_some() {
                assert_eq!(
                    parse(&reduced.to_string()).is_err(),
                    rule["required"] == true,
                    "{action} / {key}"
                );
            }
        }
    }
}

#[test]
fn desktop_path_needs_no_window_and_preserves_negative_monitor_positions() {
    let (p, _) = parse(r#"{"action":"drag","x":-100,"y":-50,"to_x":300,"to_y":150}"#).unwrap();
    let end = POINT { x: 300, y: 150 };
    assert_eq!(interpolate(p, end, 0.5), POINT { x: 100, y: 50 });
    assert_eq!(interpolate(p, end, 1.0), end);
    for raw in [
        r#"{"action":"drag","x":0,"y":1}"#,
        r#"{"action":"scroll","x":0,"y":1,"steps":0}"#,
        r#"{"action":"click","x":0,"y":1,"duration_ms":5001}"#,
    ] {
        assert!(parse(raw).is_err());
    }
}
