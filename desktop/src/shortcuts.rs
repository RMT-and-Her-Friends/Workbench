pub mod rules;
use crate::Data;
use crate::runtime::Runtime;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{Manager, State};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_END, VK_F1,
    },
    WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
};

#[derive(Default)]
pub struct Keys {
    pub(crate) picking: AtomicBool,
    mappings: Mutex<Vec<crate::quick::Mapping>>,
    paused: AtomicBool,
    scheduler: Mutex<rules::Scheduler>,
    recording: Mutex<Option<String>>,
    bindings: Mutex<HashMap<u32, Vec<String>>>,
    error: Mutex<String>,
    persist: Mutex<()>,
}
impl Keys {
    pub fn is_recording(&self, token: &str) -> bool {
        self.recording
            .lock()
            .is_ok_and(|current| current.as_deref() == Some(token))
    }
    pub fn report(&self, error: String) {
        *self.error.lock().unwrap() = error
    }
    pub fn suspend(&self) {
        self.paused.store(true, Ordering::Release)
    }
    pub fn enabled(&self) -> bool {
        !self.paused.load(Ordering::Acquire)
            && !self.picking.load(Ordering::Acquire)
            && self.recording.lock().unwrap().is_none()
    }
    pub fn refresh(&self, doc: &Value) {
        *self.mappings.lock().unwrap() = doc["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["kind"] == "folder" && rules::allowed(doc, i))
            .filter_map(crate::quick::Mapping::parse)
            .collect();
        self.scheduler.lock().unwrap().refresh(doc);
        let mut map = HashMap::<u32, Vec<String>>::new();
        for item in doc["items"].as_array().into_iter().flatten() {
            if item["kind"] != "macro" || !rules::allowed(doc, item) {
                continue;
            }
            if let (Some(id), Some(key)) = (item["id"].as_str(), item["hotkey"].as_str())
                && let Some(n) = (1..=12).find(|n| key == format!("F{n}"))
            {
                map.entry(n).or_default().push(id.to_owned());
            }
        }
        *self.bindings.lock().unwrap() = map;
    }
}

#[tauri::command]
pub fn record_session(keys: State<Keys>, token: String, active: bool) -> Result<(), String> {
    let mut current = keys.recording.lock().unwrap();
    if active {
        if current.is_some() {
            return Err("已有录制进行中".into());
        }
        *current = Some(token);
    } else if current.as_ref() == Some(&token) {
        *current = None;
    }
    Ok(())
}
#[tauri::command]
pub fn trigger_status(runtime: State<Runtime>, keys: State<Keys>) -> Value {
    json!({"available":runtime.emergency_ready.load(Ordering::Acquire),"paused":keys.paused.load(Ordering::Acquire),"recording":*keys.recording.lock().unwrap(),"error":*keys.error.lock().unwrap()})
}

fn emergency(app: &tauri::AppHandle) {
    app.state::<Keys>().picking.store(false, Ordering::Release);
    app.state::<Keys>().paused.store(true, Ordering::Release);
    *app.state::<Keys>().recording.lock().unwrap() = None;
    app.state::<Runtime>().cancel(None);
    let app = app.clone();
    std::thread::spawn(move || {
        let keys = app.state::<Keys>();
        let _guard = keys.persist.lock().unwrap();
        if !keys.enabled()
            && let Err(e) = app
                .state::<Data>()
                .library()
                .and_then(|db| db.set_paused(true))
        {
            *keys.error.lock().unwrap() = e;
        }
    });
}
#[tauri::command]
pub fn emergency_stop(app: tauri::AppHandle) {
    emergency(&app)
}

#[tauri::command]
pub fn pause_triggers(keys: State<Keys>, state: State<Data>) -> Result<(), String> {
    let _guard = keys.persist.lock().unwrap();
    keys.paused.store(true, Ordering::Release);
    state.library()?.set_paused(true)
}
#[tauri::command]
pub fn resume_triggers(
    keys: State<Keys>,
    state: State<Data>,
    runtime: State<Runtime>,
) -> Result<(), String> {
    let _guard = keys.persist.lock().unwrap();
    if !runtime.emergency_ready.load(Ordering::Acquire) {
        return Err("急停快捷键不可用，请排除占用后重新启动".into());
    }
    let epoch = runtime.epoch.load(Ordering::Acquire);
    state.library()?.set_paused(false)?;
    keys.paused.store(false, Ordering::Release);
    if epoch != runtime.epoch.load(Ordering::Acquire) {
        keys.paused.store(true, Ordering::Release)
    }
    Ok(())
}

pub fn listen(app: tauri::AppHandle) {
    let data = app.state::<Data>();
    let Ok(db) = data.library() else { return };
    let keys = app.state::<Keys>();
    keys.paused
        .store(db.paused().unwrap_or(true), Ordering::Release);
    if let Ok(snapshot) = db.load() {
        keys.refresh(&snapshot.document)
    }
    std::thread::spawn(move || unsafe {
        let rt = app.state::<Runtime>();
        let keys = app.state::<Keys>();
        if RegisterHotKey(
            None,
            1,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_END.0.into(),
        )
        .is_err()
        {
            keys.suspend();
            return;
        }
        rt.emergency_ready.store(true, Ordering::Release);
        rules::observe(app.clone());
        let mut registered = HashSet::new();
        let mut previous = HashSet::new();
        loop {
            let enabled = keys.enabled();
            keys.scheduler.lock().unwrap().tick(&app, enabled);
            let mut desired: HashSet<u32> = if keys.enabled() {
                keys.bindings.lock().unwrap().keys().copied().collect()
            } else {
                HashSet::new()
            };
            if enabled && !keys.mappings.lock().unwrap().is_empty() {
                let fg = rmt_window::foreground().unwrap_or_default();
                desired.extend(
                    keys.mappings
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|m| m.active() && m.focused(&fg))
                        .map(|m| m.source),
                );
            }
            if desired != previous {
                for &n in registered.difference(&desired) {
                    let _ = UnregisterHotKey(None, 100 + n as i32);
                }
                registered.retain(|n| desired.contains(n));
                let mut conflicts = vec![];
                for &n in &desired {
                    if !registered.contains(&n) {
                        if RegisterHotKey(
                            None,
                            100 + n as i32,
                            MOD_NOREPEAT,
                            u32::from(VK_F1.0) + n - 1,
                        )
                        .is_ok()
                        {
                            registered.insert(n);
                        } else {
                            conflicts.push(format!("F{n} 已被其他应用占用"))
                        }
                    }
                }
                *keys.error.lock().unwrap() = conflicts.join("，");
                previous = desired;
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool() {
                if msg.wParam.0 == 1 {
                    emergency(&app);
                    continue;
                }
                let n = (msg.wParam.0 as u32).saturating_sub(100);
                if !keys.enabled() || !registered.contains(&n) {
                    continue;
                }
                let epoch = rt.epoch.load(Ordering::Acquire);
                for mapping in keys
                    .mappings
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|m| m.active() && m.source == n)
                {
                    mapping.clone().send(app.clone(), epoch);
                }
                let ids = keys
                    .bindings
                    .lock()
                    .unwrap()
                    .get(&n)
                    .cloned()
                    .unwrap_or_default();
                for id in ids {
                    if epoch == rt.epoch.load(Ordering::Acquire) {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(e) = crate::runtime::launch(
                                handle.clone(),
                                id,
                                None,
                                false,
                                epoch,
                                Some(format!("F{n}")),
                                None,
                            )
                            .await
                                && e != "此宏正在运行"
                            {
                                handle.state::<Keys>().report(e)
                            }
                        });
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    });
}

#[test]
fn shared_hotkey_rules_are_replaced_together() {
    let keys = Keys::default();
    keys.refresh(&json!({"items":[
        {"kind":"macro","id":"a","hotkey":"F6"},
        {"kind":"macro","id":"b","hotkey":"F6"},
        {"kind":"macro","id":"c","hotkey":"Ctrl+Alt+End"}
    ]}));
    let map = keys.bindings.lock().unwrap().clone();
    assert_eq!(map.len(), 1);
    assert_eq!(map[&6], ["a", "b"]);
    keys.refresh(&json!({"items":[]}));
    assert!(keys.bindings.lock().unwrap().is_empty());
}
