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

pub(in crate::input) fn run(raw: &str, stop: &AtomicBool) -> Result<Value, String> {
    let (start, action) = parse(raw)?;
    // A cancelled sequence can still be releasing keys. Do not queue an
    // already rechecked locator here: this process cannot rerun its detector.
    let _physical = if matches!(
        action,
        Action::Click {
            target: Some(_),
            ..
        }
    ) {
        PHYSICAL
            .try_lock()
            .map_err(|_| "上一次输入尚未结束，请重新定位。")?
    } else {
        PHYSICAL.lock().map_err(|_| "前台输入服务异常。")?
    };
    let _dpi = rmt_window::PixelContext::enter()?;
    if !valid(start) || matches!(action,Action::Drag{to_x,to_y,..} if !valid(POINT{x:to_x,y:to_y}))
    {
        return Err("坐标不在当前显示器范围内。".into());
    }
    let check = || {
        if stop.load(Ordering::Acquire) {
            Err("已取消".to_string())
        } else {
            Ok(())
        }
    };
    let place = |p: POINT| {
        check()?;
        place_pointer(p)?;
        check()
    };
    let output = Output::SendInput;
    check()?;
    if [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        .any(|k| unsafe { GetAsyncKeyState(k.0.into()) } < 0)
    {
        return Err("请先松开鼠标键。".into());
    }
    // Check after transport and again after moving, since hovering can
    // open or dismiss a popup.
    check_target(&action, rmt_window::desktop_click_target)?;
    place(start)?;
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
            check()?;
            stroke(
                &output,
                &[button(b)],
                duration_ms > 0 || start != end,
                || {
                    let now = Instant::now();
                    let duration = Duration::from_millis(duration_ms.into());
                    loop {
                        check()?;
                        let elapsed = now.elapsed();
                        if elapsed >= duration {
                            break;
                        }
                        if start != end {
                            place(interpolate(
                                start,
                                end,
                                elapsed.as_secs_f64() / duration.as_secs_f64(),
                            ))?
                        }
                        thread::sleep((duration - elapsed).min(Duration::from_millis(8)));
                    }
                    if start != end {
                        place(end)?
                    }
                    Ok(())
                },
            )?;
        }
    }
    Ok(json!({"x":end.x,"y":end.y,"space":"screen"}))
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
