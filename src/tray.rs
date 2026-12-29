//! The Windows notification icon belongs to the same UI thread as the WebView.
use crate::host::Event;
use std::sync::OnceLock;
use tao::{event_loop::EventLoopProxy, platform::windows::WindowExtWindows, window::Window};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{Owned, w},
};

const CALLBACK: u32 = WM_APP + 0x617;
const ICON_ID: u32 = 1;
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
// Tao has a single process-wide event loop. No Rust pointer crosses the window
// procedure boundary or needs to stay borrowed during a modal menu.
static EVENTS: OnceLock<EventLoopProxy<Event>> = OnceLock::new();

#[derive(Debug)]
pub enum Action {
    Show,
    Tasks,
    Status(Status),
    Exit,
    TaskbarCreated,
}

// Only counts cross into the shell. Never put prompts, macro names or paths
// into Windows notification history or on the lock screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    waiting: u32,
    errors: u32,
}

impl Status {
    pub fn new(waiting: u32, errors: u32) -> Self {
        Self { waiting, errors }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let (waiting, errors) = raw.split_once(',')?;
        Some(Self {
            waiting: waiting.parse().ok()?,
            errors: errors.parse().ok()?,
        })
    }

    fn title(self) -> String {
        match (self.waiting, self.errors) {
            (0, 0) => "若梦兔 AI".into(),
            (n, 0) => format!("若梦兔 AI · {n} 项任务待确认"),
            (0, n) => format!("若梦兔 AI · {n} 项任务失败"),
            (n, m) => format!("若梦兔 AI · {n} 项待确认 · {m} 项失败"),
        }
    }
}

fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut result = [0; N];
    for (slot, unit) in result.iter_mut().take(N - 1).zip(text.encode_utf16()) {
        *slot = unit;
    }
    result
}

pub struct Tray {
    data: NOTIFYICONDATAW,
    status: Status,
    taskbar_created: usize,
    _icon: Owned<HICON>,
}

fn unavailable(stage: &str) {
    let os_code = std::io::Error::last_os_error().raw_os_error();
    crate::journal::record(
        "app",
        "warn",
        "",
        "系统托盘不可用，关闭按钮将退出工作台",
        serde_json::json!({"stage":stage,"osCode":os_code}),
    );
}

impl Tray {
    pub fn install(window: &Window, proxy: EventLoopProxy<Event>) -> Option<Self> {
        // Never publish a test notification to the user's Explorer. The full
        // tray integration test uses an independent Windows Sandbox session.
        #[cfg(feature = "distribution-test")]
        if std::env::var_os("RMT_ARCHITECTURE_DESKTOP").is_some() {
            crate::journal::record(
                "app",
                "info",
                "",
                "独立测试桌面系统托盘不可用，关闭按钮将退出工作台",
                serde_json::json!({"stage":"isolatedDesktop"}),
            );
            return None;
        }
        let hwnd = HWND(window.hwnd() as _);
        let icon = rabbit().inspect_err(|_| unavailable("CreateIcon")).ok()?;
        let data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            uCallbackMessage: CALLBACK,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            hIcon: *icon,
            szTip: wide(&Status::default().title()),
            ..Default::default()
        };
        EVENTS.set(proxy).ok()?;
        // Subclass only our own top-level window, on its owning thread.
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } as usize;
        if taskbar_created == 0
            || !unsafe { SetWindowSubclass(hwnd, Some(callback), taskbar_created, 0) }.as_bool()
        {
            unavailable("SetWindowSubclass");
            return None;
        }
        let tray = Self {
            data,
            status: Status::default(),
            taskbar_created,
            _icon: icon,
        };
        tray.add().then_some(tray)
    }

    pub fn update(&mut self, status: Status, background: bool) {
        if status == self.status {
            return;
        }
        let alert = background
            && (status.waiting > self.status.waiting
                || (status.errors > 0 && self.status.errors == 0));
        self.status = status;
        self.data.szTip = wide(&status.title());
        // Do not keep NIF_INFO on the persistent icon. Reinstallation after
        // Explorer restarts must not replay old notifications.
        let mut change = self.data;
        change.uFlags = NIF_TIP | NIF_SHOWTIP | NIF_INFO;
        if alert {
            change.szInfoTitle = wide(&status.title());
            change.szInfo = wide("点击打开任务中心，查看详情。");
            change.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &change);
        }
    }

    fn add(&self) -> bool {
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &self.data).as_bool() {
                unavailable("NIM_ADD");
                return false;
            }
            let mut version = self.data;
            version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if !Shell_NotifyIconW(NIM_SETVERSION, &version).as_bool() {
                unavailable("NIM_SETVERSION");
                return false;
            }
            true
        }
    }

    // Also called before hiding. Explorer may have been restarted since
    // registration, and an unreachable background window is worse than no tray.
    pub fn ensure_visible(&self) -> bool {
        (unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data).as_bool() }) || self.add()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = RemoveWindowSubclass(self.data.hWnd, Some(callback), self.taskbar_created);
        }
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    taskbar_created: usize,
    _: usize,
) -> LRESULT {
    let action = if msg as usize == taskbar_created {
        Some(Action::TaskbarCreated)
    } else if msg == CALLBACK && (lp.0 as u32) >> 16 == ICON_ID {
        match lp.0 as u32 & 0xffff {
            NIN_SELECT | KEY_SELECT => Some(Action::Show),
            NIN_BALLOONUSERCLICK => Some(Action::Tasks),
            WM_CONTEXTMENU => menu(hwnd, wp).unwrap_or(Some(Action::Show)),
            _ => None,
        }
    } else {
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    };
    if let (Some(action), Some(events)) = (action, EVENTS.get()) {
        let _ = events.send_event(Event::Tray(action));
    }
    LRESULT(0)
}

fn menu(hwnd: HWND, point: WPARAM) -> windows::core::Result<Option<Action>> {
    // Version 4 packs signed screen coordinates into wParam.
    let x = point.0 as i16 as i32;
    let y = (point.0 >> 16) as i16 as i32;
    unsafe {
        let menu = Owned::new(CreatePopupMenu()?);
        AppendMenuW(*menu, MF_STRING, 1, w!("打开工作台"))?;
        AppendMenuW(*menu, MF_STRING, 3, w!("任务中心"))?;
        AppendMenuW(*menu, MF_SEPARATOR, 0, None)?;
        AppendMenuW(*menu, MF_STRING, 2, w!("退出若梦兔"))?;
        // A tray menu needs a foreground owner and a posted message on dismissal.
        let _ = SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            *menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            x,
            y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        Ok(match command.0 {
            1 => Some(Action::Show),
            3 => Some(Action::Tasks),
            2 => Some(Action::Exit),
            _ => None,
        })
    }
}

#[test]
fn tray_accepts_only_task_counts() {
    assert!(Status::parse("1,2,3").is_none());
    assert!(Status::parse("1,private").is_none());
    assert_eq!(Status::parse("0,0").unwrap().title(), "若梦兔 AI");
    assert_eq!(
        Status::parse("2,1").unwrap().title(),
        "若梦兔 AI · 2 项待确认 · 1 项失败"
    );
}

// Mint rabbit silhouette from the wordmark, in the icon's native BGRA format.
fn rabbit() -> windows::core::Result<Owned<HICON>> {
    let mut pixels = [[0u8; 4]; 32 * 32];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let x = (i % 32) as f32 - 15.5;
        let y = (i / 32) as f32;
        let ear = ((x.abs() - 8.0 + (y - 8.0) * 0.45) / 3.1).powi(2) + ((y - 8.0) / 7.7).powi(2);
        let head = (x / 12.6).powi(2) + ((y - 20.0) / 10.2).powi(2);
        if head <= 1.0 || ear <= 1.0 {
            *pixel = if (x.abs() - 4.5).abs() < 1.1 && (18.0..=21.0).contains(&y) {
                [0x2c, 0x36, 0x14, 255]
            } else {
                [0xbf, 0xdb, 0x8b, 255]
            };
        }
    }
    let mask = [0u8; 32 * 4];
    // The 1-bit mask and the 32-bit pixel buffer are copied by CreateIcon.
    unsafe {
        Ok(Owned::new(CreateIcon(
            None,
            32,
            32,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr().cast(),
        )?))
    }
}
