//! Single-window PNG viewer. Only the parent drives the browser.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    io::{self, BufRead, Cursor, Read, Write},
    sync::Mutex,
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

const CLASS: PCWSTR = w!("RmtMoliBrowserView");
const WIDTH: i32 = 1280;
const HEIGHT: i32 = 720;
const FRAME: u32 = WM_APP + 1;
const STOP: u32 = WM_APP + 2;

#[derive(Deserialize)]
struct Tab {
    id: String,
    title: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Frame {
    #[serde(rename = "type")]
    kind: String,
    title: String,
    status: String,
    tabs: Vec<Tab>,
    current: String,
    image: String,
    #[serde(skip)]
    pixels: Vec<u8>,
}

fn decode(encoded: &str) -> Option<Vec<u8>> {
    let bytes = STANDARD.decode(encoded).ok()?;
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: 16 * 1024 * 1024,
        },
    );
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let header = decoder.read_header_info().ok()?;
    if header.width != WIDTH as u32 || header.height != HEIGHT as u32 {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    let channels = info.color_type.samples();
    if !matches!(channels, 3 | 4) || pixels.len() != (WIDTH * HEIGHT) as usize * channels {
        return None;
    }
    // RGB(A) to top-down BGR(A). At 1280 pixels both strides are DWORD-aligned.
    for pixel in pixels.chunks_exact_mut(channels) {
        pixel.swap(0, 2);
    }
    Some(pixels)
}

// At most one pending frame at each boundary. A blocked paint or slow decoder
// must never build up a queue of old screenshots or delay a close command.
static INPUT: Mutex<Option<Frame>> = Mutex::new(None);
static OUTPUT: Mutex<Option<Frame>> = Mutex::new(None);
thread_local! {
    static CURRENT: RefCell<Frame> = RefCell::new(Frame::default());
    static HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
}

fn read_frames(window: usize) {
    let post = move |message| unsafe {
        PostMessageW(Some(HWND(window as *mut _)), message, WPARAM(0), LPARAM(0))
    };
    let decoder = thread::spawn(move || {
        loop {
            thread::park();
            let next = INPUT.lock().unwrap().take();
            let Some(mut frame) = next else { continue };
            if frame.kind == "frame" {
                let Some(pixels) = decode(&frame.image) else {
                    continue;
                };
                frame.pixels = pixels;
            }
            frame.image = String::new();
            if OUTPUT.lock().unwrap().replace(frame).is_none() && post(FRAME).is_err() {
                return;
            }
        }
    });
    let mut input = io::stdin().lock();
    let mut line = String::new();
    loop {
        line.clear();
        if input
            .by_ref()
            .take(8 * 1024 * 1024)
            .read_line(&mut line)
            .is_err()
            || !line.ends_with('\n')
        {
            break;
        }
        let Ok(frame) = serde_json::from_str::<Frame>(&line) else {
            continue;
        };
        match frame.kind.as_str() {
            "close" => break,
            "frame" | "empty" => {
                *INPUT.lock().unwrap() = Some(frame);
                decoder.thread().unpark();
            }
            _ => {}
        }
    }
    let _ = post(STOP);
}

fn send(message: Value) {
    let mut out = io::stdout().lock();
    if writeln!(out, "{message}")
        .and_then(|_| out.flush())
        .is_err()
    {
        unsafe { PostQuitMessage(0) };
    }
}

struct Layout {
    width: i32,
    height: i32,
    top: i32,
    bottom: i32,
    page: RECT,
}

impl Layout {
    fn new(width: i32, height: i32, dpi: i32) -> Self {
        let top = 36 * dpi / 96;
        let bottom = (height - 28 * dpi / 96).max(top);
        let w = width.min((bottom - top) * WIDTH / HEIGHT);
        let h = w * HEIGHT / WIDTH;
        let x = (width - w) / 2;
        let y = (top + bottom - h) / 2;
        Self {
            width,
            height,
            top,
            bottom,
            page: RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
        }
    }

    fn measure(hwnd: HWND) -> Self {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
            Self::new(rect.right, rect.bottom, GetDpiForWindow(hwnd) as i32)
        }
    }

    fn tab_width(&self, frame: &Frame) -> i32 {
        (self.width / frame.tabs.len().max(1) as i32).clamp(1, self.top * 7)
    }

    fn click(&self, frame: &Frame, x: i32, y: i32) -> Option<Value> {
        if !(0..self.width).contains(&x) || !(0..self.height).contains(&y) {
            return None;
        }
        if y < self.top {
            let tab = frame.tabs.get((x / self.tab_width(frame)) as usize)?;
            return Some(json!({"type":"switch", "id":tab.id}));
        }
        let p = self.page;
        if frame.pixels.is_empty()
            || !(p.left..p.right).contains(&x)
            || !(p.top..p.bottom).contains(&y)
        {
            return None;
        }
        let x = (x - p.left) * WIDTH / (p.right - p.left);
        let y = (y - p.top) * HEIGHT / (p.bottom - p.top);
        Some(json!({"type":"click", "x":x, "y":y}))
    }
}

fn fill(dc: HDC, rect: RECT, rgb: u32) {
    unsafe {
        SetDCBrushColor(dc, COLORREF(rgb.swap_bytes() >> 8));
        FillRect(dc, &rect, HBRUSH(GetStockObject(DC_BRUSH).0));
    }
}

fn label(dc: HDC, mut rect: RECT, text: &str, active: bool) {
    rect.left += 10;
    rect.right -= 8;
    let mut wide: Vec<_> = text.encode_utf16().take(512).collect();
    unsafe {
        SetTextColor(dc, COLORREF(if active { 0xffffff } else { 0xe5d8cc }));
        DrawTextW(
            dc,
            &mut wide,
            &mut rect,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }
}

fn draw(dc: HDC, layout: &Layout, frame: &Frame) {
    let Layout {
        width,
        height,
        top,
        bottom,
        page: p,
    } = *layout;
    fill(
        dc,
        RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        },
        0x141922,
    );
    unsafe {
        let font = CreateFontW(
            -top * 2 / 5,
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
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        let tab_width = layout.tab_width(frame);
        for (i, tab) in frame.tabs.iter().enumerate() {
            let left = i as i32 * tab_width;
            let rect = RECT {
                left,
                top: 0,
                right: left + tab_width - 1,
                bottom: top,
            };
            let active = tab.id == frame.current;
            fill(dc, rect, if active { 0x2556a5 } else { 0x283244 });
            label(
                dc,
                rect,
                if tab.title.is_empty() {
                    "新标签页"
                } else {
                    &tab.title
                },
                active,
            );
        }
        let bar = RECT {
            left: 0,
            top: bottom,
            right: width,
            bottom: height,
        };
        fill(dc, bar, 0x242c39);
        let status = if !frame.status.is_empty() {
            &frame.status
        } else {
            match frame.kind.as_str() {
                "empty" => "未选择页面",
                "frame" => "已连接",
                _ => "正在连接浏览器…",
            }
        };
        label(dc, bar, &format!("Moli   ·   {status}"), false);
        if frame.pixels.is_empty() {
            let hint = if frame.kind != "empty" {
                "等待首帧…"
            } else if frame.tabs.is_empty() {
                "暂无打开的页面"
            } else {
                "请从上方选择标签页"
            };
            label(dc, p, hint, false);
        } else {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: WIDTH,
                    biHeight: -HEIGHT,
                    biPlanes: 1,
                    biBitCount: (frame.pixels.len() / (WIDTH * HEIGHT) as usize * 8) as u16,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetStretchBltMode(dc, HALFTONE);
            let _ = SetBrushOrgEx(dc, 0, 0, None);
            StretchDIBits(
                dc,
                p.left,
                p.top,
                p.right - p.left,
                p.bottom - p.top,
                0,
                0,
                WIDTH,
                HEIGHT,
                Some(frame.pixels.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
}

fn paint(hwnd: HWND) {
    let layout = Layout::measure(hwnd);
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let buffer = CreateCompatibleDC(Some(dc));
        let bitmap = CreateCompatibleBitmap(dc, layout.width, layout.height);
        let old = SelectObject(buffer, bitmap.into());
        CURRENT.with_borrow(|frame| draw(buffer, &layout, frame));
        let _ = BitBlt(
            dc,
            0,
            0,
            layout.width,
            layout.height,
            Some(buffer),
            0,
            0,
            SRCCOPY,
        );
        SelectObject(buffer, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(buffer);
        let _ = EndPaint(hwnd, &ps);
    }
}

fn key_name(key: usize) -> Option<&'static str> {
    Some(match key {
        8 => "Backspace",
        9 => "Tab",
        13 => "Enter",
        27 => "Escape",
        33 => "PageUp",
        34 => "PageDown",
        35 => "End",
        36 => "Home",
        37 => "ArrowLeft",
        38 => "ArrowUp",
        39 => "ArrowRight",
        40 => "ArrowDown",
        46 => "Delete",
        _ => return None,
    })
}

fn character(unit: u16) -> Option<char> {
    let high = HIGH_SURROGATE.replace(0);
    match unit {
        0xd800..=0xdbff => {
            HIGH_SURROGATE.set(unit);
            None
        }
        0xdc00..=0xdfff if high != 0 => char::decode_utf16([high, unit]).next()?.ok(),
        _ => char::from_u32(unit as u32).filter(|c| !c.is_control()),
    }
}

unsafe extern "system" fn events(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            FRAME => {
                let next = OUTPUT.lock().unwrap().take();
                if let Some(frame) = next {
                    let title = CURRENT.with_borrow(|current| {
                        (frame.title != current.title).then(|| {
                            let text = if frame.title.is_empty() {
                                "若梦兔浏览器"
                            } else {
                                &frame.title
                            };
                            format!("Moli · {}", text.chars().take(160).collect::<String>())
                        })
                    });
                    CURRENT.replace(frame);
                    // SetWindowTextW dispatches messages synchronously. Release the
                    // frame borrow before letting Windows re-enter this callback.
                    if let Some(title) = title {
                        let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            WM_PAINT => paint(hwnd),
            WM_LBUTTONDOWN => {
                let layout = Layout::measure(hwnd);
                let x = l.0 as i16 as i32;
                let y = (l.0 >> 16) as i16 as i32;
                if let Some(event) = CURRENT.with_borrow(|frame| layout.click(frame, x, y)) {
                    send(event);
                }
            }
            WM_MOUSEWHEEL | WM_KEYDOWN | WM_CHAR
                if CURRENT.with_borrow(|frame| frame.pixels.is_empty()) => {}
            WM_MOUSEWHEEL => send(json!({"type":"wheel","delta":-((w.0 >> 16) as i16 as i32)})),
            WM_KEYDOWN => {
                if let Some(key) = key_name(w.0) {
                    let key = if key == "Tab" && GetKeyState(VK_SHIFT.0 as i32) < 0 {
                        "Shift+Tab"
                    } else {
                        key
                    };
                    send(json!({"type":"key","key":key}));
                }
            }
            WM_CHAR if w.0 == 32 => send(json!({"type":"key","key":"Space"})),
            WM_CHAR => {
                if let Some(text) = character(w.0 as u16) {
                    send(json!({"type":"text","text":text}));
                }
            }
            STOP | WM_CLOSE => {
                if msg == WM_CLOSE {
                    send(json!({"type":"close"}));
                }
                let _ = DestroyWindow(hwnd);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
    }
    LRESULT(0)
}

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDPIAware();
        let instance = GetModuleHandleW(None)?.into();
        if RegisterClassW(&WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(events),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            style: CS_HREDRAW | CS_VREDRAW,
            ..Default::default()
        }) == 0
        {
            return Err(Error::from_thread());
        }
        let mut area = RECT::default();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut area as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
        let width = ((area.right - area.left) * 9 / 10).min(1300);
        let height = ((area.bottom - area.top) * 9 / 10).min(840);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            w!("Moli · 若梦兔浏览器"),
            WS_OVERLAPPEDWINDOW,
            (area.left + area.right - width) / 2,
            (area.top + area.bottom - height) / 2,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        // The parent can start us with SW_HIDE to suppress a console.
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        )?;
        let _ = UpdateWindow(hwnd);
        send(json!({"type":"ready"}));
        let window = hwnd.0 as usize;
        thread::spawn(move || read_frames(window));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resized_clicks_respect_tabs_and_letterboxing() {
        let mut frame = Frame::default();
        let wide = Layout::new(1000, 424, 96);
        assert!(wide.click(&frame, 500, 216).is_none());
        frame.tabs.push(Tab {
            id: "a".into(),
            title: "一".into(),
        });
        frame.tabs.push(Tab {
            id: "b".into(),
            title: "二".into(),
        });
        assert_eq!(
            wide.click(&frame, 300, 12),
            Some(json!({"type":"switch","id":"b"}))
        );
        frame.pixels.push(0);
        assert_eq!(
            wide.click(&frame, 500, 216),
            Some(json!({"type":"click","x":640,"y":360}))
        );
        assert!(wide.click(&frame, 179, 216).is_none());
        assert!(wide.click(&frame, 820, 216).is_none());
        assert!(wide.click(&frame, 500, 396).is_none());
        let tall = Layout::new(640, 1000, 144);
        assert!(tall.click(&frame, 320, 90).is_none());
        assert_eq!(
            tall.click(&frame, 320, 506),
            Some(json!({"type":"click","x":640,"y":360}))
        );
        assert!(Layout::new(0, 0, 96).click(&frame, 0, 20).is_none());
    }

    #[test]
    fn keydown_and_utf16_text_do_not_duplicate_control_keys() {
        assert_eq!(key_name(13), Some("Enter"));
        assert_eq!(key_name(37), Some("ArrowLeft"));
        assert_eq!(key_name(65), None);
        let result: String = "a\t\r兔🐇".encode_utf16().filter_map(character).collect();
        assert_eq!(result, "a兔🐇");
    }
}
