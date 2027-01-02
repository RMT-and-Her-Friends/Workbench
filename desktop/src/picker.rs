//! Explicit user-initiated desktop picking. Only the selected rectangle leaves this module.
use crate::{runtime, shortcuts::Keys, storage::Library};
use base64::prelude::*;
use rmt_vision_source::{Frame, Region};
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::Manager;
use windows::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect},
};
mod overlay;

#[test]
fn negative_desktop_origin_and_client_limits() {
    let mut f = Frame {
        x: -1920,
        y: -20,
        width: 8,
        height: 6,
        rgba: [0x34, 0x72, 0xb4, 255].repeat(48),
    };
    let target = Some(Bounds {
        origin: (-1919, -19),
        window: (-1923, -43),
        size: (6, 5),
    });
    let mut s = overlay::Selection {
        x: 2,
        y: 1,
        anchor: Some((6, 5)),
    };
    let v = result(&f, s, "image", target, POINT { x: -1915, y: 5 }).unwrap();
    assert_eq!(v["screen"], "-1918,-19");
    assert_eq!(v["window"], "5,24");
    assert_eq!(v["point"], "1,0");
    assert_eq!(v["cursor"], "-3,-24");
    assert_eq!(v["region"], "1,0,5,5");
    assert_eq!(v["color"], "#3472B4");
    let tile = crate::vision::decode(
        &BASE64_STANDARD
            .decode(v["image"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!((tile.width, tile.height), (5, 5));
    s.anchor = Some((7, 1));
    assert!(result(&f, s, "region", target, POINT::default()).is_err());
    s.anchor = None;
    f.rgba[43] = 0;
    assert!(result(&f, s, "point", None, POINT::default()).is_err());
}

static SESSION: Mutex<()> = Mutex::new(());
struct Restore(tauri::AppHandle, Vec<tauri::WebviewWindow>);
impl Drop for Restore {
    fn drop(&mut self) {
        for w in self.1.iter().rev() {
            let _ = w.show();
        }
        if let Some(main) = self.0.get_webview_window("main") {
            let _ = main.set_focus();
        }
        self.0
            .state::<Keys>()
            .picking
            .store(false, Ordering::Release);
    }
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[derive(PartialEq, Debug, Clone, Copy)]
struct Bounds {
    origin: (i32, i32),
    window: (i32, i32),
    size: (i32, i32),
}
fn bounds(token: &str) -> Result<Bounds, String> {
    rmt_window::with_target(token, &AtomicBool::new(false), |t| {
        let mut client = POINT::default();
        let mut rect = RECT::default();
        let mut area = RECT::default();
        unsafe {
            ClientToScreen(t.hwnd(), &mut client).ok().map_err(error)?;
            GetWindowRect(t.hwnd(), &mut rect).map_err(error)?;
            windows::Win32::UI::WindowsAndMessaging::GetClientRect(t.hwnd(), &mut area)
                .map_err(error)?;
        }
        Ok(Bounds {
            origin: (client.x, client.y),
            window: (rect.left, rect.top),
            size: (area.right, area.bottom),
        })
    })
}

fn result(
    frame: &Frame,
    selection: overlay::Selection,
    mode: &str,
    bound: Option<Bounds>,
    cursor: POINT,
) -> Result<Value, String> {
    let (x, y) = (selection.x + frame.x, selection.y + frame.y);
    if mode == "window" {
        return rmt_window::selector_at(x, y).ok_or_else(|| "此处没有可绑定的窗口".into());
    }
    let r = selection.region();
    let (left, top) = (frame.x + r.x as i32, frame.y + r.y as i32);
    let (cx, cy) = bound.map_or((0, 0), |b| b.origin);
    let (wx, wy) = bound.map_or((0, 0), |b| b.window);
    if let Some(b) = bound
        && (left < cx
            || top < cy
            || left - cx + r.width as i32 > b.size.0
            || top - cy + r.height as i32 > b.size.1)
    {
        return Err("选区超出绑定窗口客户区，请在窗口内拾取或使用窗口快照".into());
    }
    let i = ((selection.y as u32 * frame.width + selection.x as u32) * 4) as usize;
    let rgb = &frame.rgba[i..i + 4];
    if rgb[3] == 0 {
        return Err("拾取位置不在显示器内".into());
    }
    let image = if mode == "image" {
        if r.width as u64 * r.height as u64 > 16_000_000 {
            return Err("框选区域超过 1600 万像素".into());
        }
        let tile = frame.tile(r, &AtomicBool::new(false))?;
        Some(BASE64_STANDARD.encode(Library::encode(&tile)?))
    } else {
        None
    };
    Ok(
        json!({"screen":format!("{x},{y}"),"point":format!("{},{}",x-cx,y-cy),
        "window":format!("{},{}",x-wx,y-wy),"cursor":format!("{},{}",x-cursor.x,y-cursor.y),
        "region":format!("{},{},{},{}",left-cx,top-cy,r.width,r.height),
        "color":format!("#{:02X}{:02X}{:02X}",rgb[0],rgb[1],rgb[2]),"image":image}),
    )
}

#[tauri::command]
pub async fn desktop_pick(
    app: tauri::AppHandle,
    mode: String,
    target: Option<Value>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _session = SESSION.try_lock().map_err(|_| "正在拾取")?;
        let _dpi = rmt_window::PixelContext::enter()?;
        let keys = app.state::<Keys>();
        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor) }.map_err(error)?;
        let token = target
            .map(|t| {
                runtime::bind(
                    &t,
                    runtime::windows_list()?.as_array().ok_or("没有可用窗口")?,
                )
            })
            .transpose()?;
        let mut restore = Restore(app.clone(), vec![]);
        keys.picking.store(true, Ordering::Release);
        for name in ["main", "quick"] {
            if let Some(window) = app.get_webview_window(name)
                && window.is_visible().map_err(error)?
            {
                window.hide().map_err(error)?;
                restore.1.push(window);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(140));
        let bound = token.as_deref().map(bounds).transpose()?;
        let mut frame = rmt_vision_source::load(None, None, true, None, &AtomicBool::new(false))?;
        let Some(selection) = overlay::pick(&mut frame, &mode, &keys.picking)? else {
            return Ok(Value::Null);
        };
        if token.as_deref().map(bounds).transpose()? != bound {
            return Err("窗口已移动或缩放，请重新拾取".into());
        }
        result(&frame, selection, &mode, bound, cursor)
    })
    .await
    .map_err(error)?
}
