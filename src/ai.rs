//! Chat IPC and lifetime management for in-flight generations.
mod macro_edit;
mod organize;
mod repair;
mod scene;

use self::organize::Purpose::{Edit, Organize, Repair};
use crate::{
    ai_agent::{Agent, Approval, Grants},
    ai_store::{Store, valid_id},
    ai_transport,
    host::{self, Event},
    mcp::Registry,
};
use rmt_workbench::session::Session;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use tao::event_loop::EventLoopProxy;

type Proxy = EventLoopProxy<Event>;

#[derive(Deserialize)]
struct Request {
    epoch: String,
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

fn send(proxy: &Proxy, value: Value) -> bool {
    proxy.send_event(Event::Reply(value.to_string())).is_ok()
}

fn reply(proxy: &Proxy, epoch: &str, id: u64, result: Result<Value, String>) {
    let message = match result {
        Ok(value) => json!({"value":value, "epoch":epoch, "id":id}),
        Err(detail) => json!({"error":{"code":"ai","detail":detail}, "epoch":epoch, "id":id}),
    };
    send(proxy, message);
}

struct Generation {
    id: String,
    chat_id: String,
    approval: Arc<Approval>,
    cancelled: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Drop for Generation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn finish_generation(proxy: &Proxy, epoch: &str, id: &str, flag: &AtomicBool, mut data: Value) {
    // Saving settings can race a normal completion. Only the winner notifies the UI.
    if !flag.swap(true, Ordering::AcqRel) {
        data["id"] = Value::from(id);
        send(proxy, json!({"epoch":epoch,"event":"ai.done","data":data}));
    }
}

type Policies = HashMap<(String, String, String), Arc<Grants>>;

// Only fixed operation labels and lifecycle data reach the journal. The task
// result can contain arbitrary text, model output or local plugin errors.
fn tracked<T>(
    id: &str,
    operation: &'static str,
    label: &'static str,
    provider: &'static str,
    run: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let started = Instant::now();
    crate::journal::record(
        "ai",
        "info",
        id,
        &format!("{label}开始"),
        json!({"operation":operation,"provider":provider,"status":"started"}),
    );
    let result = crate::trace::with(id, run);
    let (level, status, suffix) = match &result {
        Ok(_) => ("info", "completed", "完成"),
        Err(e) if e == crate::tool_executor::CANCELLED => ("warn", "cancelled", "已取消"),
        Err(_) => ("error", "failed", "失败"),
    };
    let mut detail = json!({"operation":operation, "provider":provider, "status":status,
        "elapsedMs":started.elapsed().as_millis()});
    if provider == "model"
        && let Err(error) = &result
        && let Some(kind) = ai_transport::error_kind(error)
    {
        detail["reason"] = Value::from(kind);
    }
    crate::journal::record("ai", level, id, &format!("{label}{suffix}"), detail);
    result
}

fn confirmed_connection(store: &Store, params: &Value) -> Result<(String, String, String), String> {
    let (base, model, key) = store.connection()?;
    if model.is_empty() {
        return Err("请先选择模型。".into());
    }
    if params["model"].as_str() != Some(&model) || params["base"].as_str() != Some(&base) {
        return Err("模型设置已更改，请重新确认服务地址和模型。".into());
    }
    Ok((base, model, key))
}

fn generate(
    store: &Store,
    registry: &Arc<Registry>,
    proxy: Proxy,
    request: &mut Request,
    policies: &mut Policies,
) -> Result<Generation, String> {
    let (base, model, key) = confirmed_connection(store, &request.params)?;
    let id = request.params["id"]
        .as_str()
        .filter(|s| valid_id(s))
        .ok_or("请求编号无效。")?
        .to_owned();
    let chat_id = request.params["chatId"]
        .as_str()
        .filter(|s| valid_id(s))
        .ok_or("无效的对话编号。")?
        .to_owned();
    let selection: Vec<String> =
        serde_json::from_value(request.params["tools"].take()).map_err(|_| "工具选择无效。")?;
    let mut list: Vec<Value> =
        serde_json::from_value(request.params["messages"].take()).map_err(|_| "无效的会话。")?;
    if list.last().and_then(|m| m["role"].as_str()) != Some("user")
        || list.iter().any(|m| {
            !matches!(m["role"].as_str(), Some("user" | "assistant"))
                || m["content"].as_str().is_none_or(|s| s.trim().is_empty())
                || m.as_object().is_none_or(|fields| fields.len() != 2)
        })
    {
        return Err("请检查对话内容。".into());
    }
    registry.expand_skill(&mut list)?;
    let grants = if selection.is_empty() {
        Arc::default()
    } else {
        policies
            .entry((chat_id.clone(), base.clone(), model.clone()))
            .or_default()
            .clone()
    };
    let agent = Agent::new(&selection, grants, registry.entries())?;
    let approval = agent.approval.clone();
    let cancelled = agent.cancelled.clone();
    let flag = cancelled.clone();
    let job = id.clone();
    let epoch = request.epoch.clone();
    let thread = thread::Builder::new()
        .name("ai-chat".into())
        .spawn(move || {
            let event = |name: &str, mut data: Value| {
                data["id"] = Value::String(job.clone());
                !flag.load(Ordering::Acquire)
                    && send(&proxy, json!({"epoch":epoch,"event":name,"data":data}))
            };
            let result = tracked(&job, "chat", "对话生成", "model", || {
                agent.run(
                    list,
                    |messages, tools| {
                        ai_transport::chat_cancellable(
                            &base,
                            &key,
                            &model,
                            messages,
                            tools,
                            flag.clone(),
                            |text| event("ai.delta", json!({"text":text})),
                        )
                    },
                    |update| event("ai.tool", update),
                )
            });
            finish_generation(&proxy, &epoch, &job, &flag, json!({"error":result.err()}));
        })
        .map_err(|_| "无法启动模型请求。")?;
    Ok(Generation {
        id,
        chat_id,
        approval,
        cancelled,
        thread,
    })
}

fn discover(store: &Store, proxy: Proxy, request: &Request) -> Result<JoinHandle<()>, String> {
    let base = ai_transport::validate_base(request.params["base"].as_str().unwrap_or_default())?;
    let key = match request.params.get("key") {
        Some(key) => key.as_str().ok_or("密钥格式无效。")?.to_owned(),
        None => {
            let (saved, _, key) = store.connection()?;
            if saved == base { key } else { String::new() }
        }
    };
    let epoch = request.epoch.clone();
    let id = request.id;
    thread::Builder::new()
        .name("ai-models".into())
        .spawn(move || {
            let trace = rmt_workbench::token().unwrap_or_default();
            let result = tracked(&trace, "models", "获取模型列表", "model", || {
                ai_transport::models(&base, &key).map(|models| json!(models))
            });
            reply(&proxy, &epoch, id, result);
        })
        .map_err(|_| "无法启动模型查询。".into())
}

// Read only the bytes explicitly selected in the WebView. The converter has
// no access to the active library, plugin registry or filesystem paths.
fn decode_legacy(params: &Value) -> Result<Value, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    const LIMIT: usize = 32 * 1024 * 1024;
    let text = params["data"]
        .as_str()
        .filter(|s| s.len() <= LIMIT.div_ceil(3) * 4)
        .ok_or("请选择不超过 32 MiB 的旧配置。")?;
    let bytes = STANDARD.decode(text).map_err(|_| "旧配置数据不完整。")?;
    rmt_legacy_import::decode(&bytes)
}

// The UI supplies an action bundle, never a destination or an executable.
fn export_action(root: &std::path::Path, data: &Value) -> Result<Value, String> {
    use rmt_workbench::storage;
    let invalid = "请检查自定义动作及其依赖。";
    let items = data["items"].as_array().ok_or(invalid)?;
    if data["format"] != "rmt-workbench-action"
        || data["version"] != 1
        || items.iter().any(|item| {
            item["kind"] != "macro"
                || item
                    .get("triggers")
                    .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
        })
    {
        return Err(invalid.into());
    }
    let name = items
        .iter()
        .find(|m| m["id"] == data["root"])
        .and_then(|m| m["name"].as_str())
        .ok_or(invalid)?;
    let slug: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        .take(40)
        .collect();
    let dir = root.join("exports");
    let denied = "无法保存动作包，请检查导出目录和磁盘空间。";
    std::fs::create_dir_all(&dir).map_err(|_| denied)?;
    if dunce::canonicalize(&dir).as_deref().ok() != Some(dir.as_path()) {
        return Err(denied.into());
    }
    let path = dir.join(format!("rmt-{slug}-{}.action.json", storage::unique()));
    let bytes = serde_json::to_vec_pretty(data).map_err(|_| invalid)?;
    storage::write(&path, &bytes).map_err(|_| denied)?;
    Ok(json!({"path":path.to_string_lossy()}))
}

pub fn serve(
    session: Session,
    rx: Receiver<String>,
    proxy: Proxy,
    ui: Arc<Mutex<crate::updates::Interface>>,
) {
    let _journal = crate::journal::start(&session.root);
    crate::journal::record(
        "app",
        "info",
        "",
        "工作台启动",
        json!({"version":env!("CARGO_PKG_VERSION"),"platform":std::env::consts::OS}),
    );
    let store = Store::new(&session.root);
    let epoch = Arc::new(Mutex::new(String::new()));
    let events = epoch.clone();
    let event_proxy = proxy.clone();
    let registry = Registry::open(&session.root, move |data| {
        let current = events.lock().unwrap().clone();
        send(
            &event_proxy,
            json!({"epoch":current,"event":"ai.tools","data":data}),
        );
    });
    let (log_tx, log_rx) = std::sync::mpsc::sync_channel::<Request>(8);
    // Keep archive validation, staging and rollback off the live macro/approval loop.
    let (update_tx, update_rx) = std::sync::mpsc::sync_channel::<Request>(4);
    // An idle or hidden WebView may not drive another window event. Wake the
    // event loop explicitly when an independent interface misses its deadline.
    let mut startup = (!ui.lock().unwrap().confirmed)
        .then(|| Instant::now() + std::time::Duration::from_secs(30));
    let mut service = crate::updates::Service::new(session.root.clone(), ui, registry.clone());
    let update_proxy = proxy.clone();
    let updater = thread::Builder::new()
        .name("package-updates".into())
        .spawn(move || {
            loop {
                if startup.is_some_and(|deadline| Instant::now() >= deadline) {
                    startup = None;
                    let _ = update_proxy.send_event(Event::CheckInterface);
                }
                let wait = startup.map_or(crate::updates::IDLE, |deadline| {
                    deadline.saturating_duration_since(Instant::now())
                });
                let req = match update_rx.recv_timeout(wait) {
                    Ok(req) => req,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        service.expire();
                        continue;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let result = service.handle(&req.epoch, &req.method, &req.params);
                if req.method == "updates.ready" && result.is_ok() {
                    startup = None;
                }
                if matches!(
                    req.method.as_str(),
                    "updates.install"
                        | "updates.rollbackPlugin"
                        | "updates.rollbackUI"
                        | "updates.resetUI"
                ) {
                    crate::journal::record(
                        "app",
                        if result.is_ok() { "info" } else { "error" },
                        "",
                        if result.is_ok() {
                            "更新操作已完成"
                        } else {
                            "更新操作失败"
                        },
                        json!({"operation":req.method}),
                    );
                }
                reply(&update_proxy, &req.epoch, req.id, result);
            }
        });
    // Keep history scans and exports off the host loop handling live approvals.
    let log_proxy = proxy.clone();
    let reader = thread::Builder::new()
        .name("log-queries".into())
        .spawn(move || {
            for req in log_rx {
                let result = crate::journal::handle(&req.method, &req.params);
                reply(&log_proxy, &req.epoch, req.id, result);
            }
        });
    let mut policies = Policies::new();
    let mut jobs: Vec<Generation> = Vec::new();
    let mut reviews = HashMap::<organize::Purpose, organize::Job>::new();
    let mut views = crate::mcp::views::Calls::default();
    let mut macros = crate::macros::Manager::default();
    let mut discovery: Option<JoinHandle<()>> = None;
    let mut importer: Option<JoinHandle<()>> = None;
    while let Some(raw) = macros.receive(&rx, &registry, |name, data| {
        let current = epoch.lock().unwrap().clone();
        send(&proxy, json!({"epoch":current,"event":name,"data":data}));
    }) {
        #[cfg(windows)]
        if raw == "record:hide" {
            macros.interrupt_recording(false);
            continue;
        }
        let Ok(mut request) = serde_json::from_str::<Request>(&raw) else {
            let _ = proxy.send_event(Event::Reply(host::failure(&raw, "invalid")));
            continue;
        };
        jobs.retain(|job| !job.cancelled.load(Ordering::Acquire) && !job.thread.is_finished());
        reviews.retain(|_, job| !job.finished());
        // Macro initialization may precede loading chat settings. Only a new
        // WebView instance owns a new scheduler, not a chat reload in this one.
        if matches!(request.method.as_str(), "macro.open" | "ai.open") {
            let mut current = epoch.lock().unwrap();
            if *current != request.epoch {
                macros.reload();
                reviews.clear();
                views.reset(&request.epoch);
                *current = request.epoch.clone();
            }
        }
        let params = &request.params;
        let request_trace = matches!(
            request.method.as_str(),
            "ai.generate"
                | "ai.editMacro"
                | "ai.organize"
                | "ai.repair"
                | "ai.repairScene"
                | "ai.models"
        )
        .then(|| {
            params["id"]
                .as_str()
                .filter(|v| valid_id(v))
                .unwrap_or_default()
                .to_owned()
        });
        let result = match request.method.as_str() {
            method if method.starts_with("views.") => {
                let target = proxy.clone();
                let origin = request.epoch.clone();
                let id = request.id;
                match views.handle(
                    &registry,
                    &request.epoch,
                    method,
                    request.params,
                    move |result| reply(&target, &origin, id, result),
                ) {
                    Ok(None) => continue,
                    Ok(Some(value)) => Ok(value),
                    Err(error) => Err(error),
                }
            }
            method if method.starts_with("updates.") => {
                if let Err(error) = update_tx.try_send(request) {
                    let req = match error {
                        std::sync::mpsc::TrySendError::Full(req)
                        | std::sync::mpsc::TrySendError::Disconnected(req) => req,
                    };
                    reply(
                        &proxy,
                        &req.epoch,
                        req.id,
                        Err("更新服务繁忙或不可用，请稍后再试。".into()),
                    );
                }
                continue;
            }
            "journal.status" => {
                let (revision, errors) = crate::journal::revision();
                Ok(json!({"revision":revision,"errors":errors}))
            }
            method if method.starts_with("journal.") => {
                if let Err(error) = log_tx.try_send(request) {
                    let req = match error {
                        std::sync::mpsc::TrySendError::Full(req)
                        | std::sync::mpsc::TrySendError::Disconnected(req) => req,
                    };
                    reply(
                        &proxy,
                        &req.epoch,
                        req.id,
                        Err("日志服务繁忙或不可用，请稍后再试。".into()),
                    );
                }
                continue;
            }
            #[cfg(windows)]
            "macro.image" | "macro.file" => {
                let _ = proxy.send_event(Event::FilePicker(
                    request.epoch,
                    request.id,
                    request.method == "macro.image",
                ));
                continue;
            }
            "macro.decodeLegacy" | "macro.exportPackage" | "macro.prepareImages" => {
                if importer.as_ref().is_some_and(|job| !job.is_finished()) {
                    Err("正在处理宏包或旧配置，请稍后重试。".into())
                } else {
                    let target = proxy.clone();
                    let data = request.params.take();
                    let origin = request.epoch.clone();
                    let id = request.id;
                    let root = session.root.clone();
                    let packages = macros.packages.clone();
                    let method = request.method.clone();
                    match thread::Builder::new()
                        .name("macro-transfer".into())
                        .spawn(move || {
                            let result = if method == "macro.decodeLegacy" {
                                decode_legacy(&data)
                            } else {
                                packages.process(&root, data, method == "macro.exportPackage")
                            };
                            reply(&target, &origin, id, result);
                        }) {
                        Ok(job) => {
                            importer = Some(job);
                            continue;
                        }
                        Err(_) => Err("无法启动宏包或旧配置处理。".into()),
                    }
                }
            }
            "macro.exportAction" => export_action(&session.root, params),
            method if method.starts_with("macro.") => {
                let target = proxy.clone();
                let origin = request.epoch.clone();
                let response = macros.handle(
                    &session.root,
                    &registry,
                    method,
                    params,
                    move |name, data| {
                        send(&target, json!({"epoch":origin,"event":name,"data":data}))
                    },
                );
                if response.is_err()
                    && matches!(
                        method,
                        "macro.run"
                            | "macro.open"
                            | "macro.put"
                            | "macro.importPackage"
                            | "macro.restore"
                    )
                {
                    let text = match method {
                        "macro.run" => "宏未能启动",
                        "macro.put" | "macro.importPackage" => "宏库保存失败",
                        "macro.restore" => "宏库恢复失败",
                        _ => "宏库读取失败",
                    };
                    crate::journal::record(
                        "macro",
                        "error",
                        params["id"]
                            .as_str()
                            .filter(|v| valid_id(v))
                            .unwrap_or_default(),
                        text,
                        json!({"macroId":params["macroId"].as_str().filter(|v|v.len()<=128&&v.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_')))}),
                    );
                }
                response
            }
            "ai.open" => {
                jobs.clear();
                policies.clear();
                let result = store.load();
                let mut catalog = registry.snapshot();
                if result.is_err() {
                    // Macros and plugin views still need their catalog when chat storage is offline.
                    send(
                        &proxy,
                        json!({"epoch":request.epoch,"event":"ai.tools","data":catalog}),
                    );
                }
                result.map(|mut data| {
                    for key in [
                        "host",
                        "tools",
                        "flows",
                        "servers",
                        "plugins",
                        "pluginWarnings",
                        "pluginDir",
                    ] {
                        data[key] = catalog[key].take();
                    }
                    data
                })
            }
            "ai.policy" => serde_json::from_value(request.params)
                .map_err(|_| "授权设置无效。".to_owned())
                .and_then(|change| registry.set_policy(change)),
            "ai.sessionPreview" => {
                let target = proxy.clone();
                let origin = request.epoch.clone();
                let id = request.id;
                match registry
                    .session_preview(params["id"].as_str().unwrap_or_default(), move |result| {
                        reply(&target, &origin, id, result)
                    }) {
                    Ok(()) => continue,
                    Err(error) => Err(error),
                }
            }
            "ai.refresh" | "ai.plugin" => {
                let registry = registry.clone();
                let proxy = proxy.clone();
                std::thread::spawn(move || {
                    let change = if request.method == "ai.plugin" {
                        serde_json::from_value(request.params)
                            .map(Some)
                            .map_err(|_| "插件操作无效。".to_owned())
                    } else {
                        Ok(None)
                    };
                    let result = change.and_then(|c| registry.reload(c));
                    reply(&proxy, &request.epoch, request.id, result);
                });
                continue;
            }
            "ai.put" => store.put(params).map(|_| Value::Null),
            "ai.delete" | "ai.revoke" => {
                let chat = params["id"].as_str().unwrap_or_default();
                policies.retain(|(id, _, _), _| id != chat);
                jobs.retain(|job| job.chat_id != chat);
                if request.method == "ai.delete" {
                    store.delete(chat).map(|_| Value::Null)
                } else {
                    Ok(Value::Null)
                }
            }
            "ai.decide" => jobs
                .iter()
                .find(|job| params["id"] == job.id)
                .ok_or_else(|| "该任务已结束。".to_owned())
                .and_then(|job| {
                    job.approval.decide(
                        params["ticket"].as_str().unwrap_or_default(),
                        params["decision"].as_str().unwrap_or_default(),
                    )
                })
                .map(|_| Value::Null),
            "ai.configure" => store.configure(params).inspect(|_| {
                // Workers hold their own Arc<Grants>, even when only the key changes.
                // Older frontends only check "error" before reusing a reply as context.
                for job in jobs.drain(..) {
                    finish_generation(
                        &proxy,
                        &request.epoch,
                        &job.id,
                        &job.cancelled,
                        json!({"stopped":true,"error":"连接设置已更改，已停止生成。"}),
                    );
                }
                policies.clear();
                reviews.retain(|_, job| !job.uses_model);
            }),
            "ai.macroEditor" => Ok(Edit.options(&store, &[])),
            "ai.organizers" => Ok(Organize.options(&store, &registry.macro_entries())),
            "ai.repairers" => Ok(Repair.options(&store, &registry.macro_entries())),
            "ai.editMacro" | "ai.organize" | "ai.repair" | "ai.repairScene" => {
                let _scope = params["runId"]
                    .as_str()
                    .filter(|_| matches!(request.method.as_str(), "ai.repair" | "ai.repairScene"))
                    .and_then(|id| macros.repair_owner(id))
                    .map(crate::trace::enter_macro);
                let purpose = match request.method.as_str() {
                    "ai.editMacro" => Edit,
                    "ai.organize" => Organize,
                    _ => Repair,
                };
                if let std::collections::hash_map::Entry::Vacant(slot) = reviews.entry(purpose) {
                    let job = if request.method == "ai.repairScene" {
                        let registry = registry.clone();
                        let params = request.params.clone();
                        organize::Job::spawn(
                            proxy.clone(),
                            &request,
                            false,
                            "repair-scene",
                            move |stop| scene::capture(&registry, &params, stop).map(Value::String),
                        )
                    } else {
                        purpose.start(&store, &registry, proxy.clone(), &mut request)
                    };
                    match job {
                        Ok(job) => {
                            slot.insert(job);
                            continue;
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    Err(match purpose {
                        Edit => "正在分析宏，请稍后重试。",
                        Organize => "正在整理录制，请稍后重试。",
                        Repair => "正在处理定位修复，请稍后重试。",
                    }
                    .into())
                }
            }
            "ai.cancelEditMacro" | "ai.cancelOrganize" | "ai.cancelRepair" => {
                let purpose = match request.method.as_str() {
                    "ai.cancelEditMacro" => Edit,
                    "ai.cancelOrganize" => Organize,
                    _ => Repair,
                };
                if reviews
                    .get(&purpose)
                    .is_some_and(|job| params["id"] == job.id)
                {
                    reviews.remove(&purpose);
                }
                Ok(Value::Null)
            }
            "ai.models" => {
                if discovery.as_ref().is_some_and(|job| !job.is_finished()) {
                    Err("正在获取模型，请稍后重试。".into())
                } else {
                    match discover(&store, proxy.clone(), &request) {
                        Ok(handle) => {
                            discovery = Some(handle);
                            continue;
                        }
                        Err(error) => Err(error),
                    }
                }
            }
            "ai.generate" => {
                if jobs.len() >= 4
                    || jobs
                        .iter()
                        .any(|job| params["id"] == job.id || params["chatId"] == job.chat_id)
                {
                    Err("当前请求较多，请稍后重试。".into())
                } else {
                    generate(
                        &store,
                        &registry,
                        proxy.clone(),
                        &mut request,
                        &mut policies,
                    )
                    .map(|job| {
                        jobs.push(job);
                        Value::Null
                    })
                }
            }
            "ai.stop" => {
                jobs.retain(|job| params["id"] != job.id);
                Ok(Value::Null)
            }
            _ => Err("无法识别此操作。".into()),
        };
        match request.method.as_str() {
            "ai.open" | "ai.put" | "ai.delete" | "ai.configure" if result.is_err() => {
                crate::journal::record(
                    "app",
                    "error",
                    "",
                    "读取或保存用户数据失败",
                    json!({"operation":request.method}),
                )
            }
            "ai.configure" if result.is_ok() => {
                crate::journal::record("app", "info", "", "已更新模型设置", Value::Null)
            }
            "ai.generate" | "ai.editMacro" | "ai.organize" | "ai.repair" | "ai.repairScene"
            | "ai.models"
                if result.is_err() =>
            {
                crate::journal::record(
                    "ai",
                    "error",
                    request_trace.as_deref().unwrap_or_default(),
                    "请求未能启动，请检查模型设置或输入",
                    json!({"operation":request.method}),
                )
            }
            _ => {}
        }
        reply(&proxy, &request.epoch, request.id, result);
    }
    drop(views);
    drop(macros);
    drop(jobs);
    drop(reviews);
    drop(update_tx);
    if let Ok(updater) = updater {
        let _ = updater.join();
    }
    registry.shutdown();
    drop(log_tx);
    if let Ok(reader) = reader {
        let _ = reader.join();
    }
    crate::journal::record("app", "info", "", "工作台退出", Value::Null);
}
