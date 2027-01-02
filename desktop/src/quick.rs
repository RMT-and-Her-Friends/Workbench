use crate::{
    Data,
    runtime::{self, Runtime},
    shortcuts::{Keys, rules::allowed},
};
use serde_json::{Value, json};
use std::sync::{Mutex, atomic::Ordering};
use tauri::{Manager, State, WebviewUrl, WebviewWindowBuilder};

#[derive(Default)]
pub struct Quick(Mutex<(String, String)>);

#[tauri::command]
pub async fn show_quick(app: tauri::AppHandle, mode: String, folder: String) -> Result<(), String> {
    let (width, height) = match mode.as_str() {
        "wheel" => (360., 365.),
        "panel" => (280., 250.),
        "island" => (310., 225.),
        _ => return Err("无效快捷入口".into()),
    };
    *app.state::<Quick>().0.lock().unwrap() = (mode, folder);
    let mini = if let Some(window) = app.get_webview_window("quick") {
        window
            .set_size(tauri::LogicalSize::new(width, height))
            .map_err(|e| e.to_string())?;
        window
    } else {
        WebviewWindowBuilder::new(&app, "quick", WebviewUrl::App("index.html".into()))
            .title("若梦兔 · 快捷操作")
            .inner_size(width, height)
            .decorations(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .resizable(true)
            .build()
            .map_err(|e| e.to_string())?
    };
    mini.show().map_err(|e| e.to_string())
}
#[tauri::command]
pub fn quick_state(
    state: State<Data>,
    quick: State<Quick>,
    keys: State<Keys>,
    rt: State<Runtime>,
) -> Result<Value, String> {
    let doc = state.library()?.load()?.document;
    let (mode, folder) = quick.0.lock().unwrap().clone();
    let items = doc["items"].as_array().ok_or("缺少清单")?;
    let panel = items
        .iter()
        .find(|i| i["id"] == folder && i["kind"] == "folder");
    let list = panel.and_then(|p| p[&mode].as_array());
    let mut buttons = vec![];
    let runs = runtime::run_summary(&rt);
    for it in items {
        let Some(id) = it["id"].as_str() else {
            continue;
        };
        if it["kind"] != "macro" {
            continue;
        }
        if mode == "island" && runs.contains_key(id) || list.is_some_and(|l| l.contains(&it["id"]))
        {
            buttons.push(json!({"id":id,"name":it["name"],"live":runs.get(id),"enabled":keys.enabled()&&allowed(&doc,it)&&panel.is_some_and(|f|allowed(&doc,f))}))
        }
    }
    Ok(
        json!({"mode":mode,"name":panel.map(|p|&p["name"]),"buttons":buttons,"light":doc["workspace"]["light"]}),
    )
}
#[tauri::command]
pub async fn quick_start(app: tauri::AppHandle, id: String) -> Result<Value, String> {
    let epoch = app.state::<Runtime>().epoch.load(Ordering::Acquire);
    let snapshot = app.state::<Data>().library()?.load()?;
    let (mode, folder) = app.state::<Quick>().0.lock().unwrap().clone();
    let doc = snapshot.document;
    let it = crate::engine::macro_item(&doc, &id)?;
    if !app.state::<Keys>().enabled()
        || !allowed(&doc, it)
        || !doc["items"].as_array().unwrap().iter().any(|f| {
            f["kind"] == "folder"
                && f["id"] == folder
                && allowed(&doc, f)
                && f[&mode].as_array().is_some_and(|l| l.contains(&it["id"]))
        })
    {
        return Err("入口已停用".into());
    }
    let panel = doc["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == folder)
        .ok_or("入口不存在")?;
    crate::conditions::require(
        app.state::<Data>().library()?,
        &doc,
        panel,
        panel["quickGuards"].get(&mode),
    )?;
    runtime::launch(
        app,
        id,
        Some(snapshot.revision),
        false,
        epoch,
        None,
        Some(if mode == "wheel" { "轮盘" } else { "浮窗" }),
    )
    .await
}

#[derive(Clone)]
pub struct Mapping {
    folder: String,
    pub gate: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub source: u32,
    target: Value,
    key: String,
}
impl Mapping {
    pub fn parse(folder: &Value) -> Option<Self> {
        let row = &folder["mapping"];
        if row["enabled"] != true || !folder["target"].is_object() {
            return None;
        }
        let source = row["from"]
            .as_str()?
            .strip_prefix('F')?
            .parse::<u32>()
            .ok()?;
        let key = row["to"].as_str()?;
        if !(1..=12).contains(&source)
            || key.len() != 1
            || !key.as_bytes()[0].is_ascii_alphanumeric()
        {
            return None;
        }
        Some(Self {
            folder: folder["id"].as_str()?.into(),
            gate: folder["quickGuards"]
                .get("mapping")
                .map(|_| Default::default()),
            source,
            target: folder["target"].clone(),
            key: key.into(),
        })
    }
    pub fn refresh_gate(&self, db: &crate::Library, doc: &Value) -> Result<(), String> {
        let Some(gate) = &self.gate else {
            return Ok(());
        };
        let result = doc["items"]
            .as_array()
            .and_then(|v| v.iter().find(|f| f["id"] == self.folder))
            .ok_or_else(|| "映射不存在".to_owned())
            .and_then(|f| {
                crate::conditions::sample(db, doc, f, &f["quickGuards"]["mapping"], false)
            });
        gate.store(result.as_ref().is_ok_and(|v| *v == true), Ordering::Release);
        result.map(|_| ())
    }
    pub fn active(&self) -> bool {
        self.gate.as_ref().is_none_or(|g| g.load(Ordering::Acquire))
    }
    pub fn focused(&self, fg: &Value) -> bool {
        ["title", "process", "class"]
            .iter()
            .all(|&field| fg[field].is_string() && fg[field] == self.target[field])
    }
    pub fn send(self, app: tauri::AppHandle, epoch: u64) {
        tauri::async_runtime::spawn_blocking(move || {
            let result = (|| {
                let rt = app.state::<Runtime>();
                let data = app.state::<Data>();
                let db = data.library()?;
                let doc = db.load()?.document;
                let folder = doc["items"]
                    .as_array()
                    .and_then(|items| items.iter().find(|f| f["id"] == self.folder))
                    .ok_or("映射不存在")?;
                if !allowed(&doc, folder)
                    || Self::parse(folder).is_none_or(|m| {
                        m.source != self.source || m.key != self.key || m.target != self.target
                    })
                {
                    return Ok(());
                }
                crate::conditions::require(db, &doc, folder, folder["quickGuards"].get("mapping"))?;
                let token = runtime::bind(
                    &self.target,
                    runtime::windows_list()?.as_array().ok_or("没有可用窗口")?,
                )?;
                if epoch != rt.epoch.load(Ordering::Acquire)
                    || !app.state::<Keys>().enabled()
                    || !self.focused(&rmt_window::foreground().unwrap_or_default())
                {
                    return Ok(());
                }
                rmt_input::window_key(
                    &token,
                    &self.key,
                    &std::sync::atomic::AtomicBool::new(false),
                )
            })();
            if let Err(e) = result {
                app.state::<Keys>().report(e)
            }
        });
    }
}
