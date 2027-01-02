#![windows_subsystem = "windows"]

mod emergency;
mod workspace;

use tauri::Manager;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos,
};

// 原子更新灵动岛的窗口范围。窗口之外的桌面始终可以点击。
#[tauri::command]
fn dock_island(
    window: tauri::WebviewWindow,
    edge: String,
    ratio: f64,
    width: f64,
    height: f64,
    gap: f64,
) -> Result<(), String> {
    if window.label() != "island" {
        return Err("仅灵动岛可用".into());
    }
    let monitor = window
        .current_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("未找到显示器")?;
    let work = monitor.work_area();
    let scale = monitor.scale_factor();
    let pixels = |v: f64| (v * scale).round() as i32;
    let w = pixels(width.clamp(4., 640.)).min(work.size.width as i32);
    let h = pixels(height.clamp(4., 720.)).min(work.size.height as i32);
    let max_x = work.size.width as i32 - w;
    let max_y = work.size.height as i32 - h;
    let gap = pixels(gap.clamp(0., 7.));
    let ratio = ratio.clamp(0., 1.);
    let x = match edge.as_str() {
        "左侧" => gap,
        "右侧" => max_x - gap,
        _ => (work.size.width as f64 * ratio).round() as i32 - w / 2,
    };
    let y = match edge.as_str() {
        "顶部" => gap,
        "底部" => max_y - gap,
        _ => (work.size.height as f64 * ratio).round() as i32 - h / 2,
    };
    let hwnd = window.hwnd().map_err(|e| e.to_string())?;
    // SAFETY: HWND 属于本次调用的窗口，宽高和位置限制在当前显示器工作区。
    unsafe {
        SetWindowPos(
            windows::Win32::Foundation::HWND(hwnd.0),
            Some(HWND_TOPMOST),
            work.position.x + x.clamp(0, max_x),
            work.position.y + y.clamp(0, max_y),
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    }
    .map_err(|e| e.to_string())
}

fn restore(app: &tauri::AppHandle) {
    if let Some(main) = app.get_webview_window("layout") {
        let _ = main.show();
        let _ = main.unminimize();
        let _ = main.set_focus();
    }
}

fn tray(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let show = MenuItem::with_id(app, "show", "打开若梦兔", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().ok_or("缺少工作台图标")?.clone())
        .tooltip("若梦兔工作台")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                restore(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => restore(app),
            "quit" => {
                if let Some(main) = app.get_webview_window("layout") {
                    let _ = main.close();
                }
            }
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[tauri::command]
fn fullscreen_cover(window: tauri::WebviewWindow) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    };
    let Ok(Some(monitor)) = window.current_monitor() else {
        return false;
    };
    let mut rect = RECT::default();
    let mut pid = 0;
    // SAFETY: 仅查询前台窗口边界，窗口消失时返回未遮挡。
    unsafe {
        let hwnd = GetForegroundWindow();
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() || GetWindowRect(hwnd, &mut rect).is_err() {
            return false;
        }
    }
    let origin = monitor.position();
    let size = monitor.size();
    rect.left <= origin.x
        && rect.top <= origin.y
        && rect.right >= origin.x + size.width as i32
        && rect.bottom >= origin.y + size.height as i32
}

fn main() {
    rmt_desktop::prepare_webview();
    tauri::Builder::default()
        .setup(|app| {
            app.manage(rmt_desktop::Runtime::default());
            app.manage(workspace::Store(rmt_desktop::open_library(app)));
            emergency::install(app.handle());
            tray(app)
        })
        .invoke_handler(tauri::generate_handler![
            dock_island,
            fullscreen_cover,
            workspace::load_workspace,
            emergency::wait_safety,
            emergency::emergency_wait,
            emergency::restore_wait,
            workspace::run_wait,
            workspace::stop_wait,
            workspace::wait_history,
            workspace::save_preferences,
            workspace::save_workspace
        ])
        .on_window_event(|window, event| match (window.label(), event) {
            ("layout", tauri::WindowEvent::Destroyed) => {
                window.state::<rmt_desktop::Runtime>().drain();
                window.app_handle().exit(0)
            }
            ("island", tauri::WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                restore(window.app_handle());
            }
            _ => {}
        })
        .run(tauri::generate_context!("layout/tauri.conf.json"))
        .expect("工作台启动失败");
}
