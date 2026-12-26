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
    Exit,
    TaskbarCreated,
}

pub struct Tray {
    data: NOTIFYICONDATAW,
    taskbar_created: usize,
    _icon: Owned<HICON>,
}

impl Tray {
    pub fn install(window: &Window, proxy: EventLoopProxy<Event>) -> Option<Self> {
        let hwnd = HWND(window.hwnd() as _);
        let icon = rabbit().ok()?;
        let mut tip = [0; 128];
        for (slot, unit) in tip.iter_mut().zip("若梦兔 AI".encode_utf16()) {
            *slot = unit;
        }
        let data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            uCallbackMessage: CALLBACK,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            hIcon: *icon,
            szTip: tip,
            Anonymous: NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            },
            ..Default::default()
        };
        EVENTS.set(proxy).ok()?;
        // Subclass only our own top-level window, on its owning thread.
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } as usize;
        if taskbar_created == 0
            || !unsafe { SetWindowSubclass(hwnd, Some(callback), taskbar_created, 0) }.as_bool()
        {
            return None;
        }
        let tray = Self {
            data,
            taskbar_created,
            _icon: icon,
        };
        tray.ensure_visible().then_some(tray)
    }

    // Also called before hiding. Explorer may have been restarted since
    // registration, and an unreachable background window is worse than no tray.
    pub fn ensure_visible(&self) -> bool {
        unsafe {
            (Shell_NotifyIconW(NIM_MODIFY, &self.data).as_bool()
                || Shell_NotifyIconW(NIM_ADD, &self.data).as_bool())
                && Shell_NotifyIconW(NIM_SETVERSION, &self.data).as_bool()
        }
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
            2 => Some(Action::Exit),
            _ => None,
        })
    }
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
