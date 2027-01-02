mod archive;
mod condition_plugins;
mod conditions;
mod data_home;
mod engine;
mod expression;
mod instructions;
mod pad;
mod picker;
mod quick;
mod recorder;
mod runtime;
mod shortcuts;
mod storage;
mod strategy;
mod tools;
mod variables;
mod vision;
mod webview;
pub use runtime::Runtime;
pub use webview::prepare as prepare_webview;
pub use storage::{Library, Snapshot};
use tauri::{Manager, State};

struct Data(Result<Library, String>);
impl Data {
    fn library(&self) -> Result<&Library, String> {
        self.0.as_ref().map_err(Clone::clone)
    }
}

#[tauri::command]
fn global_values(state: State<Data>) -> Result<variables::Values, String> {
    let db = state.library()?;
    let mut vars =
        variables::Vars::from_item(&serde_json::Value::Null, &db.load()?.document["globals"])?;
    db.refresh_globals(&mut vars)?;
    Ok(vars.values)
}

#[tauri::command]
fn load_library(state: State<Data>) -> Result<Snapshot, String> {
    state.library()?.load()
}

#[tauri::command]
fn save_library(
    state: State<Data>,
    keys: State<shortcuts::Keys>,
    operation: String,
    revision: i64,
    document: serde_json::Value,
) -> Result<i64, String> {
    let revision = state
        .library()?
        .save_operation(revision, &document, &operation)?;
    keys.refresh(&document);
    Ok(revision)
}

#[tauri::command]
async fn diagnostics(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
        let mut result = app.state::<Data>().library()?.diagnostic()?;
        result["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
        result["webview"] = webview::diagnostic();
        result["portable"] = std::env::args_os().any(|a| a == "--portable").into();
        result["monitors"] = serde_json::json!(
            app.available_monitors()
                .map_err(|e| e.to_string())?
                .iter()
                .map(|m| m.scale_factor())
                .collect::<Vec<_>>()
        );
        result["pads"] = serde_json::json!(
            (0..4)
                .filter(|&index| unsafe {
                    XInputGetState(index, &mut XINPUT_STATE::default()) == 0
                })
                .collect::<Vec<u32>>()
        );
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}
pub fn open_library(app: &tauri::App) -> Result<Library, String> {
    let mut args = std::env::args_os().skip(1);
    let root = if args.any(|arg| arg == "--portable") {
        let folder = args
            .next()
            .filter(|s| !s.is_empty())
            .ok_or("请指定便携数据目录")?;
        std::path::PathBuf::from(folder)
    } else {
        let home = app.path().home_dir().map_err(|e| e.to_string())?;
        let local = app.path().local_data_dir().map_err(|e| e.to_string())?;
        data_home::default_root(&home, &local)?
    };
    data_home::open(&root).map_err(|e| format!("无法打开自动化库（{}） {e}", root.display()))
}

pub fn run() {
    webview::prepare();
    tauri::Builder::default()
        .setup(|app| {
            app.manage(Data(open_library(app)));
            shortcuts::listen(app.handle().clone());
            Ok(())
        })
        .manage(runtime::Runtime::default())
        .manage(quick::Quick::default())
        .on_window_event(|window, event| {
            if window.label() == "main"
                && matches!(event, tauri::WindowEvent::Destroyed)
                && let Some(overlay) = window.app_handle().get_webview_window("quick")
            {
                let _ = overlay.destroy();
            }
        })
        .manage(archive::Staging::default())
        .manage(shortcuts::Keys::default())
        .invoke_handler(tauri::generate_handler![
            instructions::instruction_catalog,
            instructions::run_image_instruction,
            conditions::condition_catalog,
            strategy::strategy_catalog,
            load_library,
            diagnostics,
            pad::pad_buttons,
            archive::export_archive,
            archive::preview_archive,
            archive::apply_archive,
            archive::cancel_archive,
            global_values,
            tools::pick_frame,
            picker::desktop_pick,
            tools::button_state,
            tools::tool_ocr,
            quick::show_quick,
            quick::quick_start,
            quick::quick_state,
            vision::import_image,
            vision::preview_image,
            vision::capture_image,
            save_library,
            engine::inspect_macro,
            shortcuts::trigger_status,
            shortcuts::rules::test_rule,
            shortcuts::rules::send_phrase,
            shortcuts::record_session,
            recorder::record_target,
            shortcuts::resume_triggers,
            shortcuts::pause_triggers,
            shortcuts::emergency_stop,
            runtime::windows_list,
            runtime::start_macro,
            runtime::runs,
            runtime::pause_macro,
            runtime::debug_control,
            runtime::stop_macro,
            runtime::history,
            runtime::run_details
        ])
        .build(tauri::generate_context!())
        .expect("工作台启动失败")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<runtime::Runtime>().drain();
            }
        });
}
