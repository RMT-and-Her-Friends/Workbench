//! Desktop session owner. Route commands without giving the chat service
//! ownership of macros, updates, plugin views or the journal.
use super::{Event, Proxy, Request, inbox, receipts::Receipts, reply, send};
use crate::{ai, domain::valid_id, mcp::Registry};
use rmt_workbench::session::Session;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, mpsc::Receiver},
    thread::{self, JoinHandle},
    time::Instant,
};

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

pub(crate) fn serve(
    session: Session,
    stops: crate::macros::Stops,
    rx: Receiver<inbox::Message>,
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
    let restart = service.restart_slot();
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
                if matches!(req.method.as_str(), "updates.ready" | "updates.handshake")
                    && result.is_ok()
                {
                    startup = None;
                }
                if matches!(
                    req.method.as_str(),
                    "updates.install"
                        | "updates.uninstall"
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
    let (ai_tx, ai_rx) =
        std::sync::mpsc::sync_channel::<ai::Command>(rmt_workbench::config::HOST_QUEUE);
    let ai_proxy = proxy.clone();
    let ai_root = session.root.clone();
    let tools = registry.clone();
    let ai_worker = thread::Builder::new()
        .name("ai-service".into())
        .spawn(move || ai::serve(ai_root, tools, ai_proxy, ai_rx));
    let mut receipts = Receipts::default();
    let mut views = crate::mcp::views::Calls::default();
    let mut macros = crate::macros::Manager::new(stops);
    let mut importer: Option<JoinHandle<()>> = None;
    while let Some(message) = macros.receive(&rx, &registry, |name, data| {
        let current = epoch.lock().unwrap().clone();
        send(&proxy, json!({"epoch":current,"event":name,"data":data}));
    }) {
        #[cfg(windows)]
        if message.raw == "record:hide" {
            macros.interrupt_recording(false);
            continue;
        }
        let Ok(mut request) = message.request() else {
            let _ = proxy.send_event(Event::Reply(super::failure(&message.raw, "invalid")));
            continue;
        };
        let inbox::Message { start, stop, .. } = message;
        // Macro initialization may precede loading chat settings. Only a new
        // WebView instance owns a new scheduler, not a chat reload in this one.
        if matches!(
            request.method.as_str(),
            "macro.open" | "ai.open" | "ai.history" | "tools.catalog"
        ) {
            let mut current = epoch.lock().unwrap();
            if *current != request.epoch {
                macros.reload(&request.epoch);
                receipts = Receipts::default();
                views.reset(&request.epoch);
                *current = request.epoch.clone();
            }
        }

        let params = &request.params;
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
            "updates.restart" => {
                let (tx, rx) = std::sync::mpsc::channel();
                let probe = ai::Command {
                    idle: Some(tx),
                    request: Request {
                        epoch: String::new(),
                        id: 0,
                        method: String::new(),
                        params: Value::Null,
                    },
                    stop: None,
                    repair_owner: None,
                };
                if macros.updating_blocked()
                    || views.busy()
                    || importer.as_ref().is_some_and(|j| !j.is_finished())
                    || ai_tx.try_send(probe).is_err()
                    || rx.recv_timeout(std::time::Duration::from_millis(800)) != Ok(true)
                {
                    Err("仍有任务、录制或对话进行中，请结束后再重启。".into())
                } else {
                    match crate::updates::restart(&restart, &request.epoch, params) {
                        Ok(()) => {
                            let _ = proxy.send_event(Event::Exit);
                            break;
                        }
                        Err(e) => Err(e),
                    }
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
            "macro.decodeLegacy"
            | "macro.exportPackage"
            | "macro.exportAction"
            | "macro.prepareImages" => {
                if importer.as_ref().is_some_and(|job| !job.is_finished()) {
                    Err("正在处理宏包、动作包或旧配置，请稍后重试。".into())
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
                            let result = match method.as_str() {
                                "macro.decodeLegacy" => decode_legacy(&data),
                                "macro.exportAction" => crate::macros::export_action(&root, &data),
                                _ => packages.process(&root, data, method == "macro.exportPackage"),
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
            "macro.writeStatus" => Ok(receipts.status(params)),
            method if method.starts_with("macro.") => {
                let target = proxy.clone();
                let origin = request.epoch.clone();
                let response = receipts.apply(method, params, || {
                    macros.handle(
                        &session.root,
                        &registry,
                        method,
                        params,
                        start,
                        move |name, data| {
                            send(&target, json!({"epoch":origin,"event":name,"data":data}))
                        },
                    )
                });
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
            "tools.catalog" => Ok(registry.snapshot()),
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
            method if method.starts_with("ai.") => {
                let repair_owner = params["runId"]
                    .as_str()
                    .filter(|_| matches!(method, "ai.repair" | "ai.repairScene"))
                    .and_then(|id| macros.repair_owner(id))
                    .map(str::to_owned);
                if let Err(error) = ai_tx.try_send(ai::Command {
                    idle: None,
                    request,
                    stop,
                    repair_owner,
                }) {
                    let (std::sync::mpsc::TrySendError::Full(command)
                    | std::sync::mpsc::TrySendError::Disconnected(command)) = error;
                    reply(
                        &proxy,
                        &command.request.epoch,
                        command.request.id,
                        Err("对话服务繁忙或不可用，请稍后再试。".into()),
                    );
                }
                continue;
            }
            _ => Err("无法识别此操作。".into()),
        };
        reply(&proxy, &request.epoch, request.id, result);
    }
    drop(views);
    drop(macros);
    drop(ai_tx);
    if let Ok(worker) = ai_worker {
        let _ = worker.join();
    }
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
