use crate::{Data, runtime, vision};
use base64::prelude::*;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use tauri::Manager;
use windows::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect},
};

fn offsets(t: &rmt_window::Target, mode: &str) -> Result<POINT, String> {
    let mut origin = POINT::default();
    if mode == "client" {
        return Ok(origin);
    }
    let mut client = POINT::default();
    unsafe { ClientToScreen(t.hwnd(), &mut client).ok() }.map_err(|e| e.to_string())?;
    match mode {
        "window" => {
            let mut rect = RECT::default();
            unsafe { GetWindowRect(t.hwnd(), &mut rect) }.map_err(|e| e.to_string())?;
            origin = POINT {
                x: rect.left,
                y: rect.top,
            };
        }
        "cursor" => unsafe { GetCursorPos(&mut origin) }.map_err(|e| e.to_string())?,
        "screen" => (),
        _ => return Err("无效坐标系".into()),
    }
    Ok(POINT {
        x: origin.x - client.x,
        y: origin.y - client.y,
    })
}
pub fn coordinates(
    token: &str,
    action: &Value,
    cancel: &AtomicBool,
    spread: i64,
) -> Result<Value, String> {
    let mut args = action["args"].clone();
    if args.get("x").is_none() && args.get("from_x").is_none() {
        return Ok(args);
    }
    rmt_window::with_target(token, cancel, |t| {
        let base = offsets(t, action["space"].as_str().unwrap_or("client"))?;
        let random = || {
            if spread == 0 {
                0
            } else {
                (uuid::Uuid::new_v4().as_u128() % ((spread * 2 + 1) as u128)) as i64 - spread
            }
        };
        let (dx, dy) = (random(), random());
        for (x, y) in [("x", "y"), ("from_x", "from_y"), ("to_x", "to_y")] {
            if args.get(x).is_none() {
                continue;
            }
            let convert = |field: &str, offset: &str, origin: i32| -> Result<i32, String> {
                let n = args[field].as_i64().ok_or("无效坐标")?
                    + origin as i64
                    + if offset == "x" { dx } else { dy }
                    + action["offset"][offset].as_i64().unwrap_or_default();
                i32::try_from(n).map_err(|_| "坐标溢出".into())
            };
            let (px, py) = (convert(x, "x", base.x)?, convert(y, "y", base.y)?);
            if !t.contains(px, py) {
                return Err("坐标超出目标客户区".into());
            }
            args[x] = json!(px);
            args[y] = json!(py);
        }
        Ok(args)
    })
}

#[tauri::command]
pub async fn pick_frame(target: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move||{
        let stop=AtomicBool::new(false);
        let token=runtime::bind(&target,runtime::windows_list()?.as_array().ok_or("未找到窗口")?)?;
        let info=desktop_device::execute("get_window_info",&json!({"window_id":token}).to_string(),&stop)?;
        let frame=rmt_vision_source::load(Some(&token),None,false,None,&stop)?;
        let data=BASE64_STANDARD.encode(crate::storage::Library::encode(&frame)?);
        let origin=rmt_window::with_target(&token,&stop,|t|offsets(t,"screen"))?;
        Ok(json!({"url":format!("data:image/png;base64,{data}"),"left":-origin.x,"top":-origin.y,"bounds":info}))
    }).await.map_err(|e|e.to_string())?
}
#[tauri::command]
pub async fn tool_ocr(app: tauri::AppHandle, asset: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        vision::process(
            app.state::<Data>().library()?,
            None,
            &json!({"kind":"ocr","source":asset}),
            &AtomicBool::new(false),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub fn button_state(name: String) -> Option<bool> {
    crate::shortcuts::rules::button(&name)
}
