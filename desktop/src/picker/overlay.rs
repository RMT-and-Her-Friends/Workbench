use super::*;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

#[derive(Default, Debug, Clone, Copy)]
pub(super) struct Selection {
    pub x: i32,
    pub y: i32,
    pub anchor: Option<(i32, i32)>,
}
impl Selection {
    pub fn region(self) -> Region {
        let (a, b) = self.anchor.unwrap_or((self.x, self.y));
        Region {
            x: self.x.min(a) as u32,
            y: self.y.min(b) as u32,
            width: self.x.abs_diff(a) + 1,
            height: self.y.abs_diff(b) + 1,
        }
    }
    fn clamp(&mut self, f: &Frame) {
        self.x = self.x.clamp(0, f.width as i32 - 1);
        self.y = self.y.clamp(0, f.height as i32 - 1);
    }
}
struct Popup(HWND);
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
impl Surface {
    fn new(screen: HDC, w: i32, h: i32) -> Result<Self, String> {
        unsafe {
            let dc = CreateCompatibleDC(Some(screen));
            if dc.is_invalid() {
                return Err("无法创建拾取画布".into());
            }
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            if bitmap.is_invalid() {
                let _ = DeleteDC(dc);
                return Err("无法分配拾取画面".into());
            }
            let old = SelectObject(dc, bitmap.into());
            Ok(Self { dc, bitmap, old })
        }
    }
}
fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
fn draw(dc: HDC, source: HDC, f: &Frame, s: Selection, mode: &str) -> Result<(), String> {
    let (x, y) = (f.x + s.x, f.y + s.y);
    let i = ((s.y as u32 * f.width + s.x as u32) * 4) as usize;
    let rgba = &f.rgba[i..i + 4];
    let r = s.region();
    let hint = match mode {
        "image" | "region" => "拖动框选",
        "window" => "单击选窗口",
        _ => "单击确认",
    };
    unsafe {
        BitBlt(
            dc,
            0,
            0,
            f.width as i32,
            f.height as i32,
            Some(source),
            0,
            0,
            SRCCOPY,
        )
        .map_err(error)?;
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok().map_err(error)?;
        let a = if x + 285 > info.rcMonitor.right {
            s.x - 282
        } else {
            s.x + 22
        };
        let b = if y + 226 > info.rcMonitor.bottom {
            s.y - 222
        } else {
            s.y + 22
        };
        let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
        SetDCBrushColor(dc, COLORREF(0x231f1c));
        FillRect(dc, &rect(a, b, 260, 200), brush);
        SetDCBrushColor(dc, COLORREF(0xfab055));
        FrameRect(dc, &rect(s.x - 2, s.y - 2, 5, 5), brush);
        if s.anchor.is_some() {
            FrameRect(
                dc,
                &rect(
                    r.x as i32 - 1,
                    r.y as i32 - 1,
                    r.width as i32 + 2,
                    r.height as i32 + 2,
                ),
                brush,
            );
        }
        let (lx, ly) = (a + 75, b + 9);
        let sx = (s.x - 5).max(0);
        let sy = (s.y - 5).max(0);
        let w = (s.x + 6).min(f.width as i32) - sx;
        let h = (s.y + 6).min(f.height as i32) - sy;
        StretchBlt(
            dc,
            lx + (sx - s.x + 5) * 10,
            ly + (sy - s.y + 5) * 10,
            w * 10,
            h * 10,
            Some(source),
            sx,
            sy,
            w,
            h,
            SRCCOPY,
        )
        .ok()
        .map_err(error)?;
        FrameRect(dc, &rect(lx + 49, ly + 49, 12, 12), brush);
        SetTextColor(dc, COLORREF(0xffffff));
        SetBkMode(dc, TRANSPARENT);
        for (n, text) in [
            format!("{x}, {y}   #{:02X}{:02X}{:02X}", rgba[0], rgba[1], rgba[2]),
            if s.anchor.is_some() {
                format!("{} × {} px", r.width, r.height)
            } else {
                format!("{hint} · 方向键微调")
            },
            "Enter 确认 · Esc 取消".into(),
        ]
        .iter()
        .enumerate()
        {
            let mut line: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(
                dc,
                &mut line,
                &mut rect(a, b + 124 + 24 * n as i32, 260, 23),
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
        }
    }
    Ok(())
}

struct Screen(HWND, HDC);
impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(Some(self.0), self.1);
        }
    }
}

pub(super) fn pick(
    f: &mut Frame,
    mode: &str,
    active: &AtomicBool,
) -> Result<Option<Selection>, String> {
    let (width, height) = (f.width as i32, f.height as i32);
    // All handles are owned by this thread. Messages are scoped to this popup.
    unsafe {
        let popup = Popup(
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("若梦兔 · 桌面拾取"),
                WS_POPUP,
                f.x,
                f.y,
                width,
                height,
                None,
                None,
                None,
                None,
            )
            .map_err(error)?,
        );
        let hwnd = popup.0;
        let screen = Screen(hwnd, GetDC(Some(hwnd)));
        if screen.1.is_invalid() {
            return Err("无法获取拾取画面".into());
        }
        let source = Surface::new(screen.1, width, height)?;
        let buffer = Surface::new(screen.1, width, height)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        for p in f.rgba.as_chunks_mut::<4>().0 {
            p.swap(0, 2)
        }
        let lines = SetDIBitsToDevice(
            source.dc,
            0,
            0,
            f.width,
            f.height,
            0,
            0,
            0,
            f.height,
            f.rgba.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
        for p in f.rgba.as_chunks_mut::<4>().0 {
            p.swap(0, 2)
        }
        if lines == 0 {
            return Err("无法绘制桌面画面".into());
        }
        let cross = LoadCursorW(None, IDC_CROSS).map_err(error)?;
        let mut pos = POINT::default();
        GetCursorPos(&mut pos).map_err(error)?;
        let mut s = Selection {
            x: pos.x - f.x,
            y: pos.y - f.y,
            anchor: None,
        };
        s.clamp(f);
        let region = matches!(mode, "image" | "region");
        if SetTimer(Some(hwnd), 1, 150, None) == 0 {
            return Err("无法启动拾取计时器".into());
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let mut dirty = true;
        let mut nudged = false;
        let mut pressed = false;
        loop {
            if !active.load(Ordering::Acquire) || GetForegroundWindow() != hwnd {
                return Ok(None);
            }
            if dirty {
                SetCursor(Some(cross));
                draw(buffer.dc, source.dc, f, s, mode)?;
                BitBlt(
                    screen.1,
                    0,
                    0,
                    width,
                    height,
                    Some(buffer.dc),
                    0,
                    0,
                    SRCCOPY,
                )
                .map_err(error)?;
                dirty = false;
            }
            let mut m = MSG::default();
            if GetMessageW(&mut m, Some(hwnd), 0, 0).0 <= 0 {
                return Ok(None);
            }
            match m.message {
                WM_PAINT => {
                    let _ = ValidateRect(Some(hwnd), None);
                    dirty = true;
                }
                WM_RBUTTONDOWN | WM_CLOSE | WM_DISPLAYCHANGE => return Ok(None),
                WM_KEYDOWN => match m.wParam.0 {
                    27 => return Ok(None),
                    13 if region && s.anchor.is_none() => {
                        s.anchor = Some((s.x, s.y));
                        dirty = true;
                    }
                    13 => return Ok(Some(s)),
                    n @ 37..=40 => {
                        s.x += i32::from(n == 39) - i32::from(n == 37);
                        s.y += i32::from(n == 40) - i32::from(n == 38);
                        s.clamp(f);
                        dirty = true;
                        nudged = true;
                    }
                    _ => {}
                },
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                    if !nudged || m.message == WM_MOUSEMOVE {
                        s.x = m.lParam.0 as i16 as i32;
                        s.y = (m.lParam.0 >> 16) as i16 as i32;
                        s.clamp(f);
                        nudged = false;
                    }
                    if m.message == WM_LBUTTONDOWN {
                        pressed = true;
                        if region {
                            s.anchor = Some((s.x, s.y))
                        }
                    }
                    if m.message == WM_LBUTTONUP && pressed {
                        return Ok(Some(s));
                    }
                    dirty = true;
                }
                _ => {
                    DispatchMessageW(&m);
                }
            }
        }
    }
}
