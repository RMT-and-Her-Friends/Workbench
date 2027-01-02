use crate::{
    Data,
    engine::{Control, Host, Plan, perform, resolved},
    variables::Values,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Manager, State};

struct Instance {
    run: String,
    stop: Arc<Control>,
}

#[derive(Default)]
pub struct Runtime {
    active: Mutex<HashMap<String, Instance>>,
    pub epoch: AtomicU64,
    closing: AtomicBool,
    pub emergency_ready: AtomicBool,
}

impl Runtime {
    // 新工作台只开放固定等待。不可把未经限制的流程交给可发送输入的执行器。
    pub fn run_wait(
        &self,
        library: &crate::Library,
        id: &str,
        revision: i64,
        epoch: u64,
        progress: impl Fn(Value),
    ) -> Result<Value, String> {
        let snapshot = library.launch_snapshot(id)?;
        if snapshot.revision != revision {
            return Err("当前修订尚未保存，请重新试运行".into());
        }
        let item = resolved(&snapshot.document, id)?;
        let mut waits = Vec::new();
        for (index, step) in item["steps"]
            .as_array()
            .ok_or("没有可执行步骤")?
            .iter()
            .enumerate()
        {
            if step["disabled"] == true {
                continue;
            }
            let n = index + 1;
            if step["kind"] != "wait"
                || ["children", "alternates"]
                    .iter()
                    .any(|key| step[*key].as_array().is_some_and(|v| !v.is_empty()))
            {
                return Err(format!("第 {n} 步仅支持固定等待"));
            }
            let ms = step["value"]
                .as_str()
                .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| *v <= 3600000)
                .ok_or_else(|| format!("第 {n} 步等待时间无效"))?;
            waits.push((n, ms));
        }
        if waits.is_empty() {
            return Err("没有可执行步骤".into());
        }
        let run = uuid::Uuid::new_v4().to_string();
        let control = self.claim(id, &run, epoch)?;
        let result = (|| {
            library.begin_with_details(
                &run,
                &item,
                json!({"run":run,"source":"手动","revision":revision,"steps":[]}),
            )?;
            let start = Instant::now();
            let mut steps = Vec::new();
            let mut status = "success";
            for (n, ms) in waits {
                steps.push(format!("第 {n} 步 · {ms} ms"));
                progress(json!({"run":run,"step":n,"ms":ms}));
                if control.wait(ms).is_err() {
                    status = "stopped";
                    break;
                }
            }
            let record = json!({"run":run,"source":"手动","revision":revision,"steps":steps,
                "elapsed":start.elapsed().as_millis(),"result":if status=="success"{"真实运行已完成"}else if self.epoch.load(Ordering::Acquire)!=epoch {"真实运行已停止 · 急停"}else{"真实运行已停止 · 手动停止"}});
            library.finish(&run, status, record.clone())?;
            Ok(record)
        })();
        self.remove(id);
        result
    }

    pub fn restore(&self, apply: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let active = self.active.lock().map_err(|e| e.to_string())?;
        if !active.is_empty() {
            return Err("请先停止所有运行实例".into());
        }
        apply()?;
        self.epoch.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
    pub fn stop_id(&self, id: &str) -> bool {
        if let Some(instance) = self.active.lock().unwrap().get(id) {
            instance.stop.cancel_restart.store(true, Ordering::Release);
            instance.stop.stop.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }
    fn acquire(
        &self,
        id: &str,
        run: &str,
        epoch: u64,
        restart: bool,
    ) -> Result<Arc<Control>, String> {
        if restart {
            let old = {
                let active = self.active.lock().map_err(|e| e.to_string())?;
                if epoch != self.epoch.load(Ordering::Acquire) {
                    return Err("启动请求已取消".into());
                }
                active.get(id).map(|i| i.stop.clone())
            };
            if let Some(old) = old {
                old.stop.store(true, Ordering::Release);
                let until = Instant::now() + Duration::from_secs(3);
                while self
                    .active
                    .lock()
                    .map_err(|e| e.to_string())?
                    .get(id)
                    .is_some_and(|i| Arc::ptr_eq(&i.stop, &old))
                {
                    if Instant::now() >= until {
                        return Err("旧实例尚未退出，已取消重启".into());
                    }
                    std::thread::sleep(Duration::from_millis(8))
                }
                if old.cancel_restart.load(Ordering::Acquire) {
                    return Err("已停止，取消重新运行".into());
                }
            }
        }
        self.claim(id, run, epoch)
    }
    fn claim(&self, id: &str, run: &str, epoch: u64) -> Result<Arc<Control>, String> {
        let mut active = self.active.lock().map_err(|e| e.to_string())?;
        if self.closing.load(Ordering::Acquire) || epoch != self.epoch.load(Ordering::Acquire) {
            return Err("启动请求已取消".into());
        }
        if active.contains_key(id) {
            return Err("此宏正在运行".into());
        }
        let stop = Arc::new(Control::default());
        active.insert(
            id.into(),
            Instance {
                run: run.into(),
                stop: stop.clone(),
            },
        );
        Ok(stop)
    }
    fn remove(&self, id: &str) {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }
    pub fn cancel(&self, run: Option<&str>) {
        if run.is_none() {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        for instance in self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            if run.is_none_or(|r| r == instance.run) {
                instance.stop.cancel_restart.store(true, Ordering::Release);
                instance.stop.stop.store(true, Ordering::Release);
            }
        }
    }
    pub fn drain(&self) {
        self.closing.store(true, Ordering::Release);
        self.cancel(None);
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until
            && !self
                .active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[tauri::command]
pub fn windows_list() -> Result<Value, String> {
    Ok(rmt_window::list_windows("{}", &AtomicBool::new(false))?["windows"].take())
}

pub(crate) fn bind(selector: &Value, windows: &[Value]) -> Result<String, String> {
    let mut matches = windows.iter().filter(|w| {
        ["process", "class", "title"]
            .iter()
            .all(|k| selector[k].is_string() && selector[k] == w[k])
    });
    let window = matches.next().ok_or("找不到绑定窗口，请重新选择")?;
    if matches.next().is_some() {
        return Err("有多个同名匹配窗口，请先区分目标".into());
    }
    window["window_id"]
        .as_str()
        .map(str::to_owned)
        .ok_or("窗口标识无效".into())
}

#[tauri::command]
pub fn debug_control(runtime: State<Runtime>, run: String, single: bool) -> Result<(), String> {
    let active = runtime.active.lock().unwrap();
    let instance = active.values().find(|i| i.run == run).ok_or("实例已结束")?;
    let mut state = instance.stop.debug.lock().unwrap();
    if !state.paused {
        return Err("未在断点暂停".into());
    }
    state.single = single;
    state.paused = false;
    Ok(())
}

#[tauri::command]
pub async fn start_macro(
    app: tauri::AppHandle,
    id: String,
    revision: i64,
    debug: Option<bool>,
) -> Result<Value, String> {
    let epoch = app.state::<Runtime>().epoch.load(Ordering::Acquire);
    launch(
        app,
        id,
        Some(revision),
        debug.unwrap_or(false),
        epoch,
        None,
        None,
    )
    .await
}
pub async fn launch(
    app: tauri::AppHandle,
    id: String,
    revision: Option<i64>,
    debug: bool,
    epoch: u64,
    hotkey: Option<String>,
    quick: Option<&'static str>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let data = app.state::<Data>();
        let library = data.library()?;
        let snapshot = library.launch_snapshot(&id)?;
        if revision.is_some_and(|rev| snapshot.revision != rev) {
            return Err("内容已变化，请核对后重试".into());
        }
        if quick.is_some() && !app.state::<crate::shortcuts::Keys>().enabled() {
            return Err("已暂停触发".into());
        }
        let item = snapshot.document["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|it| it["kind"] == "macro" && it["id"] == id)
            })
            .ok_or("宏不存在")?;
        if let Some(key) = &hotkey
            && (item["hotkey"] != *key
                || !crate::shortcuts::rules::allowed(&snapshot.document, item)
                || !app.state::<crate::shortcuts::Keys>().enabled())
        {
            return Err("触发规则已变化或暂停".into());
        }
        let plan = Arc::new(Plan::build(&snapshot.document, &id)?);
        let source = hotkey.unwrap_or_else(|| {
            if debug {
                "调试".into()
            } else {
                quick.unwrap_or("手动").into()
            }
        });
        let job = Job::claim(app.clone(), plan, &id, epoch)?;
        job.run(source, debug, Values::new())
    })
    .await
    .map_err(|e| e.to_string())?
}

struct Job {
    app: tauri::AppHandle,
    plan: Arc<Plan>,
    id: String,
    run: String,
    epoch: u64,
    stop: Arc<Control>,
    windows: HashMap<String, String>,
    overrides: HashMap<String, String>,
    pad: Option<crate::pad::Output>,
    held: HashMap<(String, String), rmt_input::HeldInput>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.pad.take();
        self.held.clear();
        self.app.state::<Runtime>().remove(&self.id)
    }
}
impl Job {
    fn claim(app: tauri::AppHandle, plan: Arc<Plan>, id: &str, epoch: u64) -> Result<Self, String> {
        let run = uuid::Uuid::new_v4().to_string();
        let stop =
            app.state::<Runtime>()
                .acquire(id, &run, epoch, plan.items[id]["restart"] == true)?;
        Ok(Self {
            app,
            plan,
            id: id.into(),
            run,
            epoch,
            stop,
            windows: HashMap::new(),
            overrides: HashMap::new(),
            pad: None,
            held: HashMap::new(),
        })
    }
    fn bind_target(&mut self, id: &str) -> Result<(), String> {
        let focus = self.plan.items[id]["focus"].as_str().unwrap_or("continue");
        let watch = focus != "continue";
        if (self.plan.programs[id].needs_window || watch) && !self.windows.contains_key(id) {
            let token = bind(
                &self.plan.items[id]["target"],
                windows_list()?.as_array().ok_or("无法获取窗口")?,
            )?;
            self.windows.insert(id.into(), token);
        }
        Ok(())
    }
    fn window_for(&mut self, id: &str, target: &Value) -> Result<String, String> {
        if !target.is_object() {
            self.bind_target(id)?;
            return self.windows.get(id).cloned().ok_or("需要绑定窗口".into());
        }
        let key = target.to_string();
        if let Some(old) = self.overrides.get(&key) {
            return Ok(old.clone());
        }
        let token = bind(target, windows_list()?.as_array().ok_or("无法获取窗口")?)?;
        self.overrides.insert(key, token.clone());
        Ok(token)
    }
    fn run(mut self, source: String, debug: bool, args: Values) -> Result<Value, String> {
        let app = self.app.clone();
        let data = app.state::<Data>();
        let library = data.library()?;
        let plan = self.plan.clone();
        let id = self.id.clone();
        let mut snapshot = plan.items[&id].clone();
        snapshot["called"] = json!(
            plan.items
                .iter()
                .filter(|(key, _)| *key != &id)
                .collect::<HashMap<_, _>>()
        );
        library.begin(&self.run, &snapshot)?;
        let start = Instant::now();
        let mut trace = crate::engine::Trace::default();
        let control = self.stop.clone();
        let result = perform(&plan, &id, &control, debug, &mut trace, args, &mut self);
        self.pad.take();
        let mut unconfirmed = Vec::new();
        for ((_, key), mut held) in self.held.drain() {
            if let Err(e) = held.finish() {
                unconfirmed.push(format!("{key} · {e}"))
            }
        }
        let result = if unconfirmed.is_empty() {
            result
        } else {
            Err(format!(
                "输入释放未确认，请检查目标窗口 · {}",
                unconfirmed.join("、")
            ))
        };
        let status = if trace.unknown || !unconfirmed.is_empty() {
            "unknown"
        } else if control.stop.load(Ordering::Acquire) {
            "stopped"
        } else if result.is_ok() && trace.ignored {
            "ignored"
        } else if result.is_ok() {
            "success"
        } else {
            "failed"
        };
        let mut details =
            json!({"elapsed":start.elapsed().as_millis(),"source":source,"omitted":trace.omitted});
        let hook = if matches!(status, "success" | "ignored") {
            "onEnd"
        } else {
            "onStop"
        };
        if status != "unknown"
            && let Some(other) = snapshot[hook].as_str().filter(|s| !s.is_empty())
            && self.epoch == app.state::<Runtime>().epoch.load(Ordering::Acquire)
            && let Err(error) = self.spawn(&id, other, Values::new())
        {
            details["hookError"] = json!(error);
        }
        match result {
            Ok(outputs) => details["returns"] = json!(outputs),
            Err(e) => details["error"] = json!(e),
        }
        let summary = json!({"status":status,"details":details});
        details["trace"] = Value::Array(trace.entries.into());
        library.finish(&self.run, status, details)?;
        Ok(summary)
    }
}
impl Host for Job {
    fn focus_target(&mut self, id: &str) -> Result<Option<crate::engine::FocusCheck>, String> {
        self.bind_target(id)?;
        let focus = &self.plan.items[id]["focus"];
        if focus != "stop" && focus != "pause" {
            return Ok(None);
        }
        let window =
            rmt_window::with_target(&self.windows[id], &self.stop.stop, |t| Ok(t.clone()))?;
        let pause = focus == "pause";
        Ok(Some(Box::new(move || {
            let active = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                == window.hwnd();
            if !active && pause {
                window.verify()?;
            }
            Ok(active)
        })))
    }
    fn finish_child(&mut self, caller: &str, hook: &str) -> Result<(), String> {
        if self.epoch != self.app.state::<Runtime>().epoch.load(Ordering::Acquire) {
            return Ok(());
        }
        self.spawn(caller, hook, Values::new())
    }
    fn system(
        &mut self,
        id: &str,
        kind: &str,
        value: &Value,
        target: &Value,
    ) -> Result<Value, String> {
        if kind == "notify" {
            use tauri::Emitter;
            self.app
                .emit("macro-message", value)
                .map_err(|e| e.to_string())?;
            return Ok(Value::Null);
        }
        if kind == "windowExists" {
            return rmt_window::window_exists(
                if target.is_object() {
                    target
                } else {
                    &self.plan.items[id]["target"]
                },
                &self.stop.stop,
            )
            .map(Value::Bool);
        }
        let token = &self.window_for(id, target)?;
        if kind == "waitScreen" {
            let frame = rmt_vision_source::load(Some(token), None, false, None, &self.stop.stop)?;
            return Ok(json!(crate::vision::digest(&frame.rgba)));
        }
        let mut args = json!({"window_id":token});
        let name = match kind {
            "moveWindow" => {
                args["x"] = value["x"].clone();
                args["y"] = value["y"].clone();
                "move_window"
            }
            "resizeWindow" => {
                args["width"] = value["x"].clone();
                args["height"] = value["y"].clone();
                "resize_window"
            }
            "windowInfo" => "get_window_info",
            "focusWindow" => "focus_window",
            _ => return Err("无效窗口操作".into()),
        };
        let old = if kind == "resizeWindow" {
            Some(rmt_window::with_target(token, &self.stop.stop, |t| {
                Ok(t.clone())
            })?)
        } else {
            None
        };
        let result = desktop_device::execute(name, &args.to_string(), &self.stop.stop)?;
        if let Some(old) = old {
            if target.is_object() {
                self.overrides.remove(&target.to_string());
            } else {
                self.windows.remove(id);
            }
            rmt_window::with_target(&self.window_for(id, target)?, &self.stop.stop, |t| {
                old.verify()?;
                if old.hwnd() != t.hwnd() {
                    return Err("窗口发生替换".into());
                }
                Ok(())
            })?;
        }
        if kind == "windowInfo" {
            Ok(
                json!({"x":result["x"],"y":result["y"],"width":result["width"],"height":result["height"]}),
            )
        } else {
            Ok(Value::Null)
        }
    }
    fn vision(&mut self, id: &str, action: &Value) -> Result<Value, String> {
        let window = if action["source"].is_null() {
            Some(self.window_for(id, &action["target"])?)
        } else {
            None
        };
        crate::vision::process(
            self.library().ok_or("资源库不可用")?,
            window.as_deref(),
            action,
            &self.stop.stop,
        )
    }
    fn library(&self) -> Option<&crate::storage::Library> {
        self.app.try_state::<Data>()?.inner().library().ok()
    }
    fn press(&mut self, id: &str, key: &str) -> Result<(), String> {
        self.bind_target(id)?;
        rmt_input::window_key(&self.windows[id], key, &self.stop.stop)
    }
    fn input(&mut self, id: &str, action: &Value, spread: i64) -> Result<(), String> {
        let token = self.window_for(id, &action["target"])?;
        if action["operation"] == "pad" {
            if self.pad.is_none() {
                self.pad = Some(crate::pad::Output::connect()?)
            }
            return self.pad.as_mut().unwrap().press(
                &token,
                action["args"]["mask"].as_u64().ok_or("缺少按键")? as u16,
                action["args"]["duration"].as_u64().ok_or("缺少时长")?,
                &self.stop.stop,
            );
        }
        if action["operation"] == "press_key"
            && matches!(action["keyMode"].as_str(), Some("down" | "up"))
        {
            let key = action["args"]["key"].as_str().ok_or("缺少按键")?;
            let pair = (token.clone(), key.to_string());
            if action["keyMode"] == "up" {
                let mut hold = self.held.remove(&pair).ok_or("本实例未按住该键")?;
                return hold.finish();
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = self.held.entry(pair) {
                slot.insert(rmt_input::hold_key(&token, key, &self.stop.stop)?);
            }
            return Ok(());
        }
        let _playback = (action["foreground"] == true).then(crate::recorder::Playback::begin);
        rmt_input::window_action(
            &token,
            action["operation"].as_str().ok_or("缺少操作")?,
            crate::tools::coordinates(&token, action, &self.stop.stop, spread)?,
            action["foreground"] == true,
            &self.stop.stop,
        )
    }
    fn trigger(&mut self, caller: &str, id: &str, args: Values) -> Result<(), String> {
        if self.stop.stop.load(Ordering::Acquire) {
            return Err("调用已停止".into());
        }
        self.spawn(caller, id, args)
    }
    fn stop(&self, id: &str) -> Result<(), String> {
        let runtime = self.app.state::<Runtime>();
        let active = runtime.active.lock().map_err(|e| e.to_string())?;
        if let Some(target) = active.get(id) {
            target.stop.cancel_restart.store(true, Ordering::Release);
            target.stop.stop.store(true, Ordering::Release);
        }
        Ok(())
    }
}

impl Job {
    fn spawn(&self, caller: &str, id: &str, args: Values) -> Result<(), String> {
        let doc = self
            .app
            .state::<Data>()
            .library()?
            .launch_snapshot(id)?
            .document;
        if !crate::shortcuts::rules::allowed(&doc, crate::engine::macro_item(&doc, id)?) {
            return Err("目标宏或上级文件夹已停用".into());
        }
        if resolved(&doc, id)? != self.plan.items[id] {
            return Err("目标宏已更改，请重新运行".into());
        }
        let child = Self::claim(self.app.clone(), self.plan.clone(), id, self.epoch)?;
        let source = format!(
            "由「{}」触发",
            self.plan.items[caller]["name"].as_str().unwrap_or(caller)
        );
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(e) = child.run(source, false, args) {
                eprintln!("独立触发失败 {e}")
            }
        });
        Ok(())
    }
}
#[tauri::command]
pub fn pause_macro(runtime: State<Runtime>, run: String, paused: bool) -> Result<(), String> {
    let active = runtime.active.lock().map_err(|e| e.to_string())?;
    let instance = active.values().find(|i| i.run == run).ok_or("实例已结束")?;
    instance.stop.manual.store(paused, Ordering::Release);
    Ok(())
}
#[tauri::command]
pub fn runs(runtime: State<Runtime>) -> HashMap<String, Value> {
    run_summary(&runtime)
}
pub fn run_summary(runtime: &Runtime) -> HashMap<String, Value> {
    runtime
        .active
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(k, v)| {
            let debug = v.stop.debug.lock().unwrap();
            (
                k.clone(),
                json!({"run":v.run,"paused":debug.paused,"manual":v.stop.manual.load(Ordering::Acquire),"heldPause":v.stop.held_pauses.load(Ordering::Acquire)>0,"unfocused":v.stop.unfocused.load(Ordering::Acquire),"current":debug.current,"debug":debug.enabled,"last":debug.last}),
            )
        })
        .collect()
}
#[tauri::command]
pub fn stop_macro(runtime: State<Runtime>, run: String) {
    runtime.cancel(Some(&run))
}
#[tauri::command]
pub fn history(
    state: State<Data>,
    id: String,
    status: Option<String>,
    offset: Option<u32>,
) -> Result<Vec<Value>, String> {
    state
        .library()?
        .history(&id, status.as_deref(), offset.unwrap_or(0))
}
#[tauri::command]
pub fn run_details(state: State<Data>, id: String, run: String) -> Result<Value, String> {
    state.library()?.run_details(&id, &run)
}

use crate::{
    shortcuts::{
        Keys,
        rules::{Lease, Request, allowed},
    },
    strategy::Kind,
};

impl Runtime {
    fn control_strategy(
        &self,
        id: &str,
        kind: Kind,
        lease: &Lease,
    ) -> Result<&'static str, String> {
        if kind == Kind::Stop {
            return Ok(if self.stop_id(id) {
                "已请求停止"
            } else {
                "未运行"
            });
        }
        let active = self.active.lock().map_err(|e| e.to_string())?;
        let Some(instance) = active.get(id) else {
            return Ok("未运行");
        };
        let control = &instance.stop;
        let paused = match kind {
            Kind::Pause => true,
            Kind::Resume => false,
            Kind::TogglePause => !control.manual.load(Ordering::Acquire),
            Kind::HoldPause | Kind::HoldResume => {
                lease.attach(control.clone(), kind);
                return Ok(if kind == Kind::HoldPause {
                    "已按住暂停"
                } else {
                    "已按住恢复"
                });
            }
            _ => return Err("无效控制策略".into()),
        };
        control.manual.store(paused, Ordering::Release);
        Ok(if paused {
            "已请求暂停"
        } else {
            "已解除手动暂停"
        })
    }
}

pub fn execute_strategy(app: &tauri::AppHandle, req: &Request) -> Result<(), String> {
    use crate::engine::macro_item;
    let rt = app.state::<Runtime>();
    let keys = app.state::<Keys>();
    let ready = || keys.enabled() && rt.epoch.load(Ordering::Acquire) == req.epoch;
    if !ready() {
        return Err("触发已取消".into());
    }
    let data = app.state::<Data>();
    let db = data.library()?;
    let snapshot = db.launch_snapshot(&req.owner)?;
    let doc = &snapshot.document;
    let owner = macro_item(doc, &req.owner)?;
    if !allowed(doc, owner)
        || !owner["rules"]
            .as_array()
            .is_some_and(|list| list.contains(&req.rule))
    {
        return Err("触发规则已变化或暂停".into());
    }
    let rule = &req.rule;
    if rule["kind"] == "event" {
        crate::conditions::check_event(rule)?
    }
    if rule["kind"] == "edge" && rule.get("guard").is_none() {
        return Err("请添加触发条件".into());
    }
    if rule["front"] == true {
        crate::conditions::require(db, doc, owner, Some(&json!({"kind":"front"})))?;
    }
    crate::conditions::require(db, doc, owner, rule.get("guard"))?;
    // Validate all targets for this edge before applying any action.
    let mut prepared = vec![];
    for (cmd, lease) in &req.actions {
        let id = &cmd.target;
        let item = macro_item(doc, id)?;
        let name = item["name"].as_str().unwrap_or(id);
        if !allowed(doc, item) {
            return Err(format!("{name} · 目标宏或上级已停用"));
        }
        let plan = if cmd.kind.starts() {
            if id != &req.owner && db.launch_snapshot(id)?.revision != snapshot.revision {
                return Err("目标宏已更新".into());
            }
            let mut plan = Plan::build(doc, id)?;
            if cmd.kind == Kind::Restart {
                plan.items.get_mut(id).unwrap()["restart"] = json!(true)
            }
            if matches!(cmd.kind, Kind::Count | Kind::Continuous) {
                let times = if cmd.kind == Kind::Count {
                    cmd.count
                } else {
                    None
                };
                plan.programs.get_mut(id).unwrap().repeat_for_trigger(times);
                plan.items.get_mut(id).unwrap()["triggerTimes"] = json!(times);
            }
            Some(Arc::new(plan))
        } else {
            None
        };
        prepared.push((cmd, lease, name, plan))
    }
    for (cmd, lease, name, plan) in prepared {
        if !ready() || lease.cancelled() {
            lease.finished.store(true, Ordering::Release);
            req.report(app, &format!("{name} · 触发已取消"));
            continue;
        }
        let Some(plan) = plan else {
            let result = rt.control_strategy(&cmd.target, cmd.kind, lease)?;
            req.report(app, &format!("{name} · {result}"));
            continue;
        };
        let job = match Job::claim(app.clone(), plan, &cmd.target, req.epoch) {
            Ok(job) => job,
            Err(e) => {
                lease.finished.store(true, Ordering::Release);
                req.report(app, &format!("{name} · 跳过 · {e}"));
                if e != "此宏正在运行" {
                    keys.report(e)
                }
                continue;
            }
        };
        if !ready() || lease.cancelled() {
            lease.finished.store(true, Ordering::Release);
            continue;
        }
        lease.attach(job.stop.clone(), cmd.kind);
        let lease = lease.clone();
        let handle = app.clone();
        let owner = req.owner.clone();
        let rule_id = rule["id"].clone();
        let source = req.label.clone();
        let name = name.to_owned();
        req.report(app, &format!("{name} · 已启动"));
        tauri::async_runtime::spawn_blocking(move || {
            use tauri::Emitter;
            let result = job.run(source, false, Values::new());
            lease.finished.store(true, Ordering::Release);
            let message = match result {
                Err(e) => {
                    handle.state::<Keys>().report(e.clone());
                    e
                }
                Ok(v) => match v["status"].as_str() {
                    Some("success") => "运行完成".to_owned(),
                    Some("stopped") => "已停止".into(),
                    Some("unknown") => "结果未知，请检查目标窗口".into(),
                    Some("ignored") => "有步骤已忽略超时".into(),
                    _ => format!(
                        "失败 · {}",
                        v["details"]["error"].as_str().unwrap_or("运行异常")
                    ),
                },
            };
            let _ = handle.emit(
                "rule-result",
                json!({"id":owner,"rule":rule_id,"message":format!("{name} · {message}")}),
            );
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compile(item: &Value) -> Result<crate::engine::Program, String> {
        crate::engine::prepare(item, &Value::Null)
    }
    #[test]
    fn reject_ambiguous_target_and_invalid_tail_before_input() {
        let selector = json!({"class":"test","title":"Demo","process":"demo"});
        let mut row = selector.clone();
        row["window_id"] = json!("w");
        assert!(bind(&selector, &[row.clone(), row]).is_err());
        assert!(
            compile(&json!({"steps":[{"id":"s","kind":"press","value":"F"},{"kind":"wait","value":"-1"}]}))
                .is_err()
        );
    }
    #[test]
    fn restart_waits_for_cleanup_and_rejects_stale_requests() {
        let rt = Runtime::default();
        let old = rt.claim("a", "1", 0).unwrap();
        assert!(rt.acquire("a", "2", 1, true).is_err());
        assert!(!old.stop.load(Ordering::Acquire));
        std::thread::scope(|scope| {
            let pending = scope.spawn(|| rt.acquire("a", "3", 0, true));
            let until = Instant::now() + Duration::from_secs(1);
            while !old.stop.load(Ordering::Acquire) {
                assert!(Instant::now() < until);
                std::thread::yield_now()
            }
            assert!(!pending.is_finished());
            rt.remove("a");
            assert!(pending.join().unwrap().is_ok());
        })
    }
    #[test]
    fn stop_during_restart_cancels_the_successor() {
        let rt = Runtime::default();
        let old = rt.claim("a", "1", 0).unwrap();
        std::thread::scope(|scope| {
            let pending = scope.spawn(|| rt.acquire("a", "2", 0, true));
            let until = Instant::now() + Duration::from_secs(2);
            while !old.stop.load(Ordering::Acquire) {
                assert!(Instant::now() < until);
                std::thread::yield_now()
            }
            assert!(rt.stop_id("a"));
            rt.remove("a");
            assert!(pending.join().unwrap().is_err());
        });
    }
    #[test]
    fn pause_actions_only_change_manual_pause() {
        let rt = Runtime::default();
        let c = rt.claim("a", "1", 0).unwrap();
        c.unfocused.store(true, Ordering::Release);
        for (kind, expected) in [
            (Kind::Pause, true),
            (Kind::TogglePause, false),
            (Kind::TogglePause, true),
            (Kind::Resume, false),
        ] {
            rt.control_strategy("a", kind, &Lease::default()).unwrap();
            assert_eq!(c.manual.load(Ordering::Acquire), expected);
            assert!(c.unfocused.load(Ordering::Acquire));
        }
        assert_eq!(
            rt.control_strategy("missing", Kind::Resume, &Lease::default())
                .unwrap(),
            "未运行"
        );
    }
    #[test]
    fn only_matching_run_stops() {
        let rt = Runtime::default();
        let a = rt.claim("a", "1", 0).unwrap();
        assert!(rt.claim("a", "2", 0).is_err());
        let b = rt.claim("b", "3", 0).unwrap();
        rt.cancel(Some("1"));
        assert!(a.stop.load(Ordering::Acquire));
        assert!(!b.stop.load(Ordering::Acquire));
        rt.remove("a");
        let replacement = rt.claim("a", "4", 0).unwrap();
        rt.cancel(Some("1"));
        assert!(!replacement.stop.load(Ordering::Acquire));
        rt.cancel(None);
        assert!(b.stop.load(Ordering::Acquire) && replacement.stop.load(Ordering::Acquire));
        assert!(rt.claim("c", "5", 0).is_err());
        assert!(rt.claim("c", "6", 1).is_ok());
    }
}
