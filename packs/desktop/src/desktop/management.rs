use super::{BAD_ARGS, WindowArgs, check, tool};
use rmt_window::{Target, window_exists, with_target};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{LPARAM, RECT, WPARAM},
    Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect},
    UI::WindowsAndMessaging::*,
};

const FAILED: &str = "Windows 或目标程序拒绝了窗口操作。";

pub(super) fn catalog() -> Vec<Value> {
    let mut specs = vec![tool(
        "window_exists",
        "localRead",
        "窗口是否存在",
        "判断是否存在满足全部条件的窗口（含最小化）。至少填写一项，完整标题与标题片段互斥。只返回判断结果。",
        json!({
            "title":{"type":"string","title":"完整窗口标题","minLength":1,"maxLength":512},
            "titleContains":{"type":"string","title":"标题片段","minLength":1,"maxLength":512},
            "process":{"type":"string","title":"进程名","minLength":1,"maxLength":512},
            "class":{"type":"string","title":"窗口类","minLength":1,"maxLength":512}
        }),
        json!({"exists":{"type":"boolean","title":"窗口存在"}}),
    )];
    specs[0]["parameters"]["required"] = json!([]);
    specs[0]["parameters"]["minProperties"] = json!(1);
    let info = json!({
        "x":{"type":"integer","title":"外框左边位置"},"y":{"type":"integer","title":"外框上边位置"},
        "width":{"type":"integer","title":"外框宽度"},"height":{"type":"integer","title":"外框高度"},
        "minimized":{"type":"boolean","title":"已最小化"},"maximized":{"type":"boolean","title":"已最大化"},
        "topmost":{"type":"boolean","title":"已置顶"},"foreground":{"type":"boolean","title":"在前台"}
    });
    for (name, risk, title, description) in [
        (
            "get_window_info",
            "localRead",
            "查询窗口信息",
            "读取窗口外框的屏幕位置、宽高（物理像素）及窗口状态。最小化时位置由系统分配。",
        ),
        (
            "move_window",
            "localWrite",
            "移动窗口",
            "按屏幕物理像素移动窗口外框左上角，副屏可用负坐标。最大化或最小化时请先还原。",
        ),
        (
            "resize_window",
            "localWrite",
            "调整窗口大小",
            "按物理像素设置窗口外框宽高。最大化或最小化时请先还原。尺寸变化后需重新列出窗口。",
        ),
        (
            "minimize_window",
            "localWrite",
            "最小化窗口",
            "最小化目标窗口，操作后请重新列出窗口。",
        ),
        (
            "maximize_window",
            "localWrite",
            "最大化窗口",
            "最大化目标窗口，可能切换前台。操作后请重新列出窗口。",
        ),
        (
            "restore_window",
            "localWrite",
            "还原窗口",
            "将窗口还原为常规大小，可能切换前台。操作后请重新列出窗口。",
        ),
        (
            "set_window_topmost",
            "localWrite",
            "设置窗口置顶",
            "将目标窗口置顶或取消置顶。",
        ),
        (
            "close_window",
            "localWrite",
            "请求关闭窗口",
            "仅向目标窗口发送关闭请求，程序可能提示保存或拒绝关闭。未保存内容可能丢失。",
        ),
    ] {
        let mut fields = json!({"window_id":{"type":"string","description":"最近一次 list_windows 返回的窗口编号"}});
        match name {
            "move_window" => {
                for key in ["x", "y"] {
                    fields[key] = json!({"type":"integer","minimum":i16::MIN,"maximum":i16::MAX});
                }
            }
            "resize_window" => {
                for (key, label) in [("width", "外框宽度 (px)"), ("height", "外框高度 (px)")]
                {
                    fields[key] =
                        json!({"title":label,"type":"integer","minimum":1,"maximum":i16::MAX});
                }
            }
            "set_window_topmost" => {
                fields["topmost"] = json!({"type":"boolean","title":"置顶窗口"});
            }
            _ => {}
        }
        let outputs = if name == "close_window" {
            json!({"requested":{"type":"boolean","title":"已发送关闭请求"}})
        } else {
            info.clone()
        };
        specs.push(tool(name, risk, title, description, fields, outputs));
    }
    specs
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    window_id: String,
    x: i16,
    y: i16,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Size {
    window_id: String,
    width: i16,
    height: i16,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Topmost {
    window_id: String,
    topmost: bool,
}

#[derive(Clone, Copy)]
enum Action {
    Info,
    Move(i32, i32),
    Resize(i32, i32),
    Minimize,
    Maximize,
    Restore,
    Topmost(bool),
    Close,
}

pub(super) fn execute(name: &str, arguments: &str, stop: &AtomicBool) -> Result<Value, String> {
    let (id, action) = match name {
        "window_exists" => {
            let selector: Value = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if !selector.is_object() {
                return Err(BAD_ARGS.into());
            }
            return Ok(json!({"exists":window_exists(&selector,stop)?}));
        }
        "move_window" => {
            let Position { window_id, x, y } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            (window_id, Action::Move(x.into(), y.into()))
        }
        "resize_window" => {
            let Size {
                window_id,
                width,
                height,
            } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if width <= 0 || height <= 0 {
                return Err("宽高应在 1 到 32767 像素之间。".into());
            }
            (window_id, Action::Resize(width.into(), height.into()))
        }
        "set_window_topmost" => {
            let Topmost { window_id, topmost } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            (window_id, Action::Topmost(topmost))
        }
        _ => {
            let WindowArgs { window_id } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            let action = match name {
                "get_window_info" => Action::Info,
                "minimize_window" => Action::Minimize,
                "maximize_window" => Action::Maximize,
                "restore_window" => Action::Restore,
                "close_window" => Action::Close,
                _ => return Err(BAD_ARGS.into()),
            };
            (window_id, action)
        }
    };
    with_target(&id, stop, |target| apply(target, action, stop))
}

#[derive(Serialize)]
struct State {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    minimized: bool,
    maximized: bool,
    topmost: bool,
    foreground: bool,
}

impl State {
    fn read(target: &Target) -> Result<Self, String> {
        let hwnd = target.hwnd();
        let mut info = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowInfo(hwnd, &mut info) }.map_err(|_| "无法读取窗口状态。")?;
        let r = info.rcWindow;
        target.verify()?;
        Ok(Self {
            x: r.left,
            y: r.top,
            width: r.right.checked_sub(r.left).ok_or(FAILED)?,
            height: r.bottom.checked_sub(r.top).ok_or(FAILED)?,
            minimized: info.dwStyle.contains(WS_MINIMIZE),
            maximized: info.dwStyle.contains(WS_MAXIMIZE),
            topmost: info.dwExStyle.contains(WS_EX_TOPMOST),
            foreground: unsafe { GetForegroundWindow() == hwnd },
        })
    }

    fn satisfies(&self, action: Action) -> bool {
        let normal = !self.minimized && !self.maximized;
        match action {
            Action::Info => true,
            Action::Move(x, y) => normal && (self.x, self.y) == (x, y),
            Action::Resize(w, h) => normal && (self.width, self.height) == (w, h),
            Action::Minimize => self.minimized,
            Action::Maximize => !self.minimized && self.maximized,
            Action::Restore => normal,
            Action::Topmost(flag) => self.topmost == flag,
            Action::Close => false,
        }
    }

    fn bounds(&self, action: Action) -> Result<RECT, String> {
        if self.minimized || self.maximized {
            return Err("请先还原窗口再移动或调整大小。".into());
        }
        let (left, top, w, h) = match action {
            Action::Move(x, y) => (x, y, self.width, self.height),
            Action::Resize(w, h) => (self.x, self.y, w, h),
            _ => return Err(BAD_ARGS.into()),
        };
        Ok(RECT {
            left,
            top,
            right: left.checked_add(w).ok_or(FAILED)?,
            bottom: top.checked_add(h).ok_or(FAILED)?,
        })
    }
}

fn apply(target: &Target, action: Action, stop: &AtomicBool) -> Result<Value, String> {
    let hwnd = target.hwnd();
    let state = State::read(target)?;
    check(stop)?;
    if state.satisfies(action) {
        return Ok(json!(state));
    }
    let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    unsafe {
        match action {
            Action::Info => unreachable!(),
            Action::Close => {
                // Never terminate the process or bypass an application's save prompt.
                PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|_| FAILED)?;
                return Ok(json!({"requested":true}));
            }
            Action::Minimize | Action::Maximize | Action::Restore => {
                let cmd = match action {
                    Action::Minimize => SW_MINIMIZE,
                    Action::Maximize => SW_MAXIMIZE,
                    _ => SW_SHOWNORMAL,
                };
                ShowWindowAsync(hwnd, cmd).ok().map_err(|_| FAILED)?;
            }
            Action::Topmost(flag) => {
                let z = if flag { HWND_TOPMOST } else { HWND_NOTOPMOST };
                SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, flags | SWP_NOMOVE | SWP_NOSIZE)
                    .map_err(|_| FAILED)?;
            }
            Action::Move(..) | Action::Resize(..) => {
                let r = state.bounds(action)?;
                if MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() {
                    return Err("指定位置会让整个窗口移出屏幕。".into());
                }
                let keep = if matches!(action, Action::Move(..)) {
                    SWP_NOSIZE
                } else {
                    SWP_NOMOVE
                };
                target.verify()?;
                target.check_size()?;
                check(stop)?;
                SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    flags | SWP_NOZORDER | keep,
                )
                .map_err(|_| FAILED)?;
            }
        }
    }
    // The async request may have been accepted even if the application clamps
    // the requested size or ignores the command. Verify without resending.
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        check(stop)?;
        let current = State::read(target)?;
        if current.satisfies(action) {
            return Ok(json!(current));
        }
        if Instant::now() >= deadline {
            return Err(match action {
                Action::Move(x, y) => format!(
                    "已请求移动到 ({x}, {y})，但窗口仍位于 ({}, {})。请重新查询窗口信息。",
                    current.x, current.y
                ),
                Action::Resize(w, h) => format!(
                    "已请求调整为 {w}×{h}，但窗口实际为 {}×{}。请检查程序的尺寸限制。",
                    current.width, current.height
                ),
                _ => "已发送请求，但未确认窗口达到指定状态。请重新查询窗口信息。".into(),
            });
        }
        thread::sleep(Duration::from_millis(15));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn movement_preserves_size_and_refuses_overflow_or_minimized_coordinates() {
        let mut state = State {
            x: -1920,
            y: 100,
            width: 900,
            height: 500,
            minimized: false,
            maximized: false,
            topmost: false,
            foreground: false,
        };
        let moved = state.bounds(Action::Move(-900, -50)).unwrap();
        assert_eq!((moved.right, moved.bottom), (0, 450));
        let resized = state.bounds(Action::Resize(400, 300)).unwrap();
        assert_eq!((resized.right, resized.bottom), (-1520, 400));
        assert!(!state.satisfies(Action::Resize(400, 300)));
        assert!(state.satisfies(Action::Move(-1920, 100)));
        state.x = i32::MAX;
        assert!(state.bounds(Action::Resize(100, 100)).is_err());
        state.minimized = true;
        assert!(state.bounds(Action::Move(0, 0)).is_err());
        assert!(!state.satisfies(Action::Resize(900, 500)));
        assert!(state.satisfies(Action::Minimize));
        assert!(!state.satisfies(Action::Restore));
    }

    #[test]
    fn no_raw_handles_or_extra_fields_are_accepted() {
        let stop = AtomicBool::new(false);
        for (name, args) in [
            ("move_window", json!({"window_id":"123","x":32768,"y":0})),
            (
                "resize_window",
                json!({"window_id":"123","width":1,"height":0}),
            ),
            ("set_window_topmost", json!({"window_id":"123","topmost":1})),
            ("window_exists", json!({"title":"示例","window_id":"123"})),
            ("close_window", json!({"window_id":"123","force":true})),
        ] {
            let error = execute(name, &args.to_string(), &stop).unwrap_err();
            assert!(!error.contains("编号"));
        }
        for name in [
            "get_window_info",
            "minimize_window",
            "maximize_window",
            "restore_window",
            "close_window",
        ] {
            assert!(
                execute(name, r#"{"window_id":"0x123456"}"#, &stop)
                    .unwrap_err()
                    .contains("编号")
            );
        }
    }
}
