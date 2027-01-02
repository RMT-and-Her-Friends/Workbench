use super::workspace::Store;
use rmt_desktop::Runtime;
use std::sync::{Mutex, atomic::Ordering};
use tauri::{AppHandle, Emitter, Manager, State};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_M, VK_R, VK_T};

fn held() -> bool {
    [VK_R, VK_M, VK_T]
        .iter()
        .all(|key| unsafe { GetAsyncKeyState(key.0.into()) < 0 })
}

pub struct Gate(Mutex<bool>);

#[tauri::command]
pub fn wait_safety(gate: State<Gate>, runtime: State<Runtime>) -> serde_json::Value {
    let blocked = gate.0.lock().unwrap();
    serde_json::json!({"blocked":*blocked,"ready":runtime.emergency_ready.load(Ordering::Acquire),"epoch":runtime.epoch.load(Ordering::Acquire)})
}

pub fn check(app: &AppHandle, epoch: u64) -> Result<(), String> {
    if *app.state::<Gate>().0.lock().unwrap()
        || app.state::<Runtime>().epoch.load(Ordering::Acquire) != epoch
    {
        return Err("已急停，启动已取消".into());
    }
    Ok(())
}

fn change(app: &AppHandle, blocked: bool) -> Result<(), String> {
    let gate = app.state::<Gate>();
    let mut guard = gate.0.lock().unwrap();
    if blocked {
        *guard = true;
        app.state::<Runtime>().cancel(None);
    }
    let result = app
        .state::<Store>()
        .0
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|db| db.set_paused(blocked));
    if result.is_ok() {
        *guard = blocked
    }
    drop(guard);
    let _ = app.emit_to("layout", "wait-safety", result.as_ref().err());
    result
}

#[tauri::command]
pub fn emergency_wait(app: AppHandle) -> Result<(), String> {
    change(&app, true)
}
#[tauri::command]
pub fn restore_wait(window: tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "layout" {
        return Err("请在工作台中恢复".into());
    }
    if held() {
        return Err("请先松开急停组合键".into());
    }
    change(window.app_handle(), false)
}

pub fn install(app: &AppHandle) {
    let paused = app
        .state::<Store>()
        .0
        .as_ref()
        .ok()
        .and_then(|db| db.paused().ok())
        .unwrap_or(true);
    app.manage(Gate(Mutex::new(paused)));
    let app = app.clone();
    // RegisterHotKey 只支持一个普通键加修饰键。只检查三个指定键的当前按下位。
    let _ = std::thread::Builder::new()
        .name("emergency".into())
        .spawn(move || {
            let rt = app.state::<Runtime>();
            rt.emergency_ready.store(true, Ordering::Release);
            let _ = app.emit_to("layout", "wait-safety", ());
            let mut down = false;
            loop {
                let now = held();
                if now && !down {
                    let _ = change(&app, true);
                }
                down = now;
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
        });
}
