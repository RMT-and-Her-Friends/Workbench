//! A short-lived, click-through sight around a physical screen pixel.

#[cfg(not(windows))]
pub(super) fn highlight(_: i32, _: i32) -> Result<(), String> {
    Err("当前系统不支持定位高亮，仅适用于 Windows。".into())
}

#[cfg(windows)]
pub(super) fn highlight(x: i32, y: i32) -> Result<(), String> {
    use std::sync::{atomic::Ordering, mpsc};

    // Wait for creation errors, but keep the marker's message loop off the caller.
    let (ready, result) = mpsc::channel();
    let id = native::LATEST.fetch_add(1, Ordering::Relaxed) + 1;
    std::thread::Builder::new()
        .name("macro-marker".into())
        .spawn(move || match native::Marker::show(x, y) {
            Ok(marker) => {
                if ready.send(Ok(())).is_ok() {
                    marker.display(id);
                }
            }
            Err(error) => {
                let _ = ready.send(Err(error));
            }
        })
        .map_err(|_| native::ERROR)?;
    result.recv().map_err(|_| native::ERROR)?
}

#[cfg(windows)]
mod native {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Foundation::{COLORREF, HWND, LPARAM, POINT},
            Graphics::Gdi::{
                CreateBitmap, DeleteObject, HBITMAP, MONITOR_DEFAULTTONULL, MonitorFromPoint,
                UpdateWindow,
            },
            System::SystemServices::SS_BITMAP,
            UI::WindowsAndMessaging::*,
        },
        core::w,
    };

    pub(super) const ERROR: &str = "无法显示定位标记。";
    pub(super) static LATEST: AtomicUsize = AtomicUsize::new(0);
    const RADIUS: i32 = 26;
    const SIZE: i32 = 2 * RADIUS + 1;

    // Black is the transparency key. White borders keep the red sight visible
    // on both bright and dark targets. Leave the center completely uncovered.
    fn pixel(x: i32, y: i32) -> u32 {
        let d = x * x + y * y;
        let (near, far) = (x.abs().min(y.abs()), x.abs().max(y.abs()));
        if (16 * 16..19 * 19).contains(&d) || (near <= 1 && (9..=25).contains(&far)) {
            0xff3048
        } else if (15 * 15..20 * 20).contains(&d) || (near <= 2 && (8..=26).contains(&far)) {
            0xffffff
        } else {
            0
        }
    }

    pub(super) struct Marker {
        hwnd: HWND,
        bitmap: HBITMAP,
        _dpi: rmt_window::PixelContext,
    }

    impl Marker {
        pub(super) fn show(x: i32, y: i32) -> Result<Self, String> {
            let dpi = rmt_window::PixelContext::enter()?;
            unsafe {
                if MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_invalid() {
                    return Err("定位点不在任何显示器范围内。".into());
                }
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE
                        | WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_TRANSPARENT
                        | WS_EX_LAYERED,
                    w!("STATIC"),
                    None,
                    WS_POPUP | WINDOW_STYLE(SS_BITMAP.0),
                    x - RADIUS,
                    y - RADIUS,
                    SIZE,
                    SIZE,
                    None,
                    None,
                    None,
                    None,
                )
                .map_err(|_| ERROR)?;
                let pixels: Vec<u32> = (-RADIUS..=RADIUS)
                    .flat_map(|y| (-RADIUS..=RADIUS).map(move |x| pixel(x, y)))
                    .collect();
                let bitmap = CreateBitmap(SIZE, SIZE, 1, 32, Some(pixels.as_ptr().cast()));
                let marker = Self {
                    hwnd,
                    bitmap,
                    _dpi: dpi,
                };
                if bitmap.is_invalid() {
                    return Err(ERROR.into());
                }
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_COLORKEY)
                    .map_err(|_| ERROR)?;
                SendMessageW(hwnd, STM_SETIMAGE, None, Some(LPARAM(bitmap.0 as isize)));
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(hwnd);
                Ok(marker)
            }
        }

        pub(super) fn display(&self, id: usize) {
            let end = Instant::now() + Duration::from_millis(1200);
            let mut msg = MSG::default();
            while Instant::now() < end && LATEST.load(Ordering::Relaxed) == id {
                unsafe {
                    MsgWaitForMultipleObjectsEx(None, 32, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
    }

    impl Drop for Marker {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
                let _ = DeleteObject(self.bitmap.into());
            }
        }
    }
}
