//! Each blocking worker owns one window and pumps only its own messages.
//! Notifications that outlive the invocation get a short-lived UI thread.
use super::*;
use std::{
    cell::Cell,
    sync::{Mutex, OnceLock, mpsc},
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_SETLIMITTEXT, Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

const CLASS: PCWSTR = w!("RmtMacroDialog");
thread_local! {static ANSWER:Cell<usize>=const {Cell::new(0)};}

unsafe extern "system" fn events(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if matches!(w.0, 1 | 2) => ANSWER.set(w.0),
        WM_CLOSE => ANSWER.set(2),
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}

struct Window {
    hwnd: HWND,
    font: HFONT,
}

impl Drop for Window {
    fn drop(&mut self) {
        // Only this worker creates and destroys these handles.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(self.font.into());
        }
    }
}

impl Window {
    fn open(height: i32, slot: Option<usize>) -> Result<Self, String> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        ANSWER.set(0);
        unsafe {
            let module: HINSTANCE = GetModuleHandleW(None).map_err(|_| FAILED)?.into();
            if !REGISTERED.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    hInstance: module,
                    lpszClassName: CLASS,
                    lpfnWndProc: Some(events),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                    ..Default::default()
                }) != 0
            }) {
                return Err(FAILED.into());
            }
            let mut area = RECT::default();
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut area as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .map_err(|_| FAILED)?;
            let width = 510;
            let (x, y, ex, title) = match slot {
                Some(i) => (
                    area.right - width - 12,
                    area.bottom - (i as i32 + 1) * (height + 8),
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("若梦兔 · 宏通知"),
                ),
                None => (
                    (area.left + area.right - width) / 2,
                    (area.top + area.bottom - height) / 2,
                    WS_EX_TOPMOST,
                    w!("若梦兔 · 宏输入"),
                ),
            };
            let hwnd = CreateWindowExW(
                ex,
                CLASS,
                title,
                WS_CAPTION | WS_SYSMENU,
                x.max(area.left),
                y.max(area.top),
                width,
                height,
                None,
                None,
                Some(module),
                None,
            )
            .map_err(|_| FAILED)?;
            let font = CreateFontW(
                -16,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Microsoft YaHei UI"),
            );
            Ok(Self { hwnd, font })
        }
    }
    fn field(
        &self,
        class: PCWSTR,
        text: &str,
        id: usize,
        style: WINDOW_STYLE,
        rect: [i32; 4],
    ) -> Result<HWND, String> {
        let [x, y, width, height] = rect;
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                &HSTRING::from(text),
                style | WS_VISIBLE | WS_CHILD,
                x,
                y,
                width,
                height,
                Some(self.hwnd),
                Some(HMENU(id as *mut _)),
                None,
                None,
            )
            .map_err(|_| FAILED)?;
            SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(self.font.0 as usize)), None);
            Ok(hwnd)
        }
    }
    fn label(&self, text: &str, rect: [i32; 4]) -> Result<HWND, String> {
        self.field(w!("STATIC"), text, 0, WINDOW_STYLE(0x80), rect) // SS_NOPREFIX
    }
    fn show(&self, focus: Option<HWND>) -> Result<(), String> {
        unsafe {
            // Some stdio launchers supply SW_HIDE for the first ShowWindow.
            // Explicitly show this UI without activating passive notifications.
            let mut flags = SWP_SHOWWINDOW | SWP_NOSIZE | SWP_NOMOVE;
            if focus.is_none() {
                flags |= SWP_NOACTIVATE;
            }
            SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags).map_err(|_| FAILED)?;
            if let Some(hwnd) = focus {
                let _ = SetFocus(Some(hwnd));
            }
            Ok(())
        }
    }
    fn poll(&self, interactive: bool) -> usize {
        let mut msg = MSG::default();
        unsafe {
            for _ in 0..64 {
                if !PeekMessageW(&mut msg, Some(self.hwnd), 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                if interactive && msg.message == WM_KEYDOWN && matches!(msg.wParam.0, 13 | 27) {
                    // Enter activates the button that received the key. Input
                    // fields and lists use the default confirmation button.
                    let cancel = msg.wParam.0 == 27 || GetDlgCtrlID(msg.hwnd) == IDCANCEL.0;
                    ANSWER.set(if cancel { 2 } else { 1 });
                } else if !interactive || !IsDialogMessageW(self.hwnd, &msg).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if ANSWER.get() != 0 {
                    break;
                }
            }
        }
        let command = ANSWER.replace(0);
        if command == 0 {
            thread::sleep(Duration::from_millis(20))
        }
        command
    }
}

fn selected(q: &Question, field: HWND) -> Result<Value, &'static str> {
    if let Some(items) = &q.options {
        if q.mode() == "单选" {
            let i = unsafe { SendMessageW(field, LB_GETCURSEL, None, None) }.0;
            return items
                .get(i as usize)
                .map(|s| json!(s))
                .ok_or("请选择一项。");
        }
        let checked: Vec<_> = items
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let hit = unsafe { SendMessageW(field, LB_GETSEL, Some(WPARAM(i)), None) }.0;
                (hit == 1).then_some(s)
            })
            .collect();
        return if checked.is_empty() {
            Err("请至少选择一项。")
        } else {
            Ok(json!(checked))
        };
    }
    if q.mode() == "确认" {
        return Ok(json!(true));
    }
    let mut buf = [0u16; 1025];
    let len = unsafe { GetWindowTextW(field, &mut buf) };
    let text = String::from_utf16(&buf[..len as usize]).map_err(|_| "无效文本。")?;
    if q.mode() == "数字" {
        let n = text.trim().parse::<f64>().map_err(|_| "请输入有效数字。")?;
        if !n.is_finite() || n.abs() > 9_007_199_254_740_991.0 {
            return Err("数字超出有效范围。");
        }
        return Ok(if n.fract() == 0.0 {
            json!(n as i64)
        } else {
            json!(n)
        });
    }
    if text.chars().count() > 512 {
        return Err("输入最多 512 个字符。");
    }
    Ok(json!(text))
}

pub(super) fn ask(q: &Question, limit: Limit) -> Result<Value, String> {
    let h = match q.mode() {
        "确认" => 0,
        "多选" | "单选" => 166,
        _ => 32,
    };
    let form = Window::open(246 + h, None)?;
    form.label(&q.prompt, [18, 14, 460, 92])?;
    let button = form.field(
        w!("BUTTON"),
        "确认",
        1,
        WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        [272, 150 + h, 96, 34],
    )?;
    form.field(w!("BUTTON"), "取消", 2, WS_TABSTOP, [380, 150 + h, 96, 34])?;
    let field = if let Some(items) = &q.options {
        let multi = if q.mode() == "多选" {
            LBS_MULTIPLESEL
        } else {
            0
        };
        let list = form.field(
            w!("LISTBOX"),
            "",
            3,
            WS_TABSTOP
                | WS_BORDER
                | WS_VSCROLL
                | WINDOW_STYLE((multi | LBS_NOINTEGRALHEIGHT) as u32),
            [18, 107, 458, h],
        )?;
        for text in items {
            let s = HSTRING::from(text);
            if unsafe { SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(s.as_ptr() as isize))) }
                .0
                < 0
            {
                return Err(FAILED.into());
            }
        }
        list
    } else if h != 0 {
        let edit = form.field(
            w!("EDIT"),
            q.initial.as_deref().unwrap_or(""),
            3,
            WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            [18, 107, 458, h],
        )?;
        unsafe {
            SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(1024)), None);
        }
        edit
    } else {
        button
    };
    let label = form.label(
        if q.options.is_some() {
            q.mode()
        } else {
            "请勿填写密码或密钥"
        },
        [18, 154 + h, 246, 44],
    )?;
    form.show(Some(field))?;
    while !limit.expired() {
        match form.poll(true) {
            2 => return Ok(dismissed(false)),
            1 => match selected(q, field) {
                Ok(value) => return Ok(accepted(value)),
                Err(hint) => unsafe {
                    let _ = SetWindowTextW(label, &HSTRING::from(hint));
                    let _ = SetFocus(Some(field));
                },
            },
            _ => {}
        }
    }
    Ok(dismissed(true))
}

// A small bounded stack avoids accumulating windows on a fast macro loop.
static SLOTS: Mutex<[bool; 3]> = Mutex::new([false; 3]);
struct Slot(usize);
impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut slots) = SLOTS.lock() {
            slots[self.0] = false
        }
    }
}
fn notice(
    n: Notice,
    stop: Arc<AtomicBool>,
    slot: Slot,
    ready: Option<mpsc::Sender<()>>,
) -> Result<(), String> {
    let form = Window::open(184, Some(slot.0))?;
    form.label(&n.text, [16, 12, 458, 88])?;
    let count = form.label("", [16, 103, 448, 26])?;
    let limit = Limit {
        stop,
        end: Instant::now() + Duration::from_millis(n.duration_ms.unwrap_or(3000)),
    };
    form.show(None)?;
    if let Some(tx) = ready {
        tx.send(()).map_err(|_| CANCELLED)?;
    }
    let mut shown = 0;
    while !limit.expired() {
        let seconds = limit
            .end
            .saturating_duration_since(Instant::now())
            .as_millis()
            .div_ceil(1000);
        if n.countdown && shown != seconds {
            unsafe {
                let _ = SetWindowTextW(count, &HSTRING::from(format!("剩余 {seconds} 秒")));
            }
            shown = seconds;
        }
        if form.poll(false) == 2 {
            break;
        }
    }
    Ok(())
}
pub(super) fn notify(n: Notice, stop: Arc<AtomicBool>) -> Result<Value, String> {
    let slot = {
        let mut slots = SLOTS.lock().map_err(|_| FAILED)?;
        let i = slots
            .iter()
            .position(|v| !*v)
            .ok_or("已有三条通知，请稍后重试。")?;
        slots[i] = true;
        Slot(i)
    };
    if n.wait {
        notice(n, stop, slot, None)?;
    } else {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || {
                let _ = notice(n, Arc::default(), slot, Some(tx));
            })
            .map_err(|_| FAILED)?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| FAILED)?;
    }
    Ok(json!({"shown":true}))
}
