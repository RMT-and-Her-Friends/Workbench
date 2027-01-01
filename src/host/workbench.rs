//! Desktop session owner. Business runtimes are connected through the service hub.
use super::{Event, Proxy, Request, inbox, reply, send};
use crate::extensions::Extensions;
use rmt_workbench::session::Session;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, mpsc::Receiver},
    thread,
    time::Instant,
};

struct Desktop {
    proxy: Proxy,
    tasks: super::tasks::Registry,
}
impl crate::services::Delivery for Desktop {
    fn packet(&self, value: Value) {
        send(&self.proxy, value);
    }
    fn task(&self, report: crate::services::Report) {
        self.tasks.native(report);
    }
    fn review(&self, provider: &crate::plugins::service::Provider, value: &Value) {
        crate::review::remember(&provider.activation, &provider.id, value);
    }
    #[cfg(windows)]
    fn pick(&self, epoch: String, id: u64, image: bool) -> Result<(), String> {
        self.proxy
            .send_event(Event::FilePicker(epoch, id, image))
            .map_err(|_| "窗口已关闭".into())
    }
}

pub(crate) fn serve(
    session: Session,
    rx: Receiver<inbox::Message>,
    proxy: Proxy,
    ui: Arc<Mutex<crate::updates::Interface>>,
    runtime: super::Runtime,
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
    let tasks = runtime.tasks.clone();
    let recovery_shell = std::env::args_os().any(|arg| arg == "--builtin-ui");
    let options = crate::extensions::Open {
        tasks: Some(Arc::new(move |report| tasks.plugin(report))),
        defaults: !recovery_shell,
    };
    let extensions = Extensions::open(&session.root, options, move |data| {
        let current = events.lock().unwrap().clone();
        send(
            &event_proxy,
            json!({"epoch":current,"event":"tools.changed","data":data}),
        );
    });
    let directory = extensions.directory.clone();
    let registry = extensions.tools.clone();
    let _ = runtime.gateway.set(crate::services::Gateway::new(
        &directory,
        &registry,
        runtime.tasks.clone(),
    ));
    let (log_tx, log_rx) = std::sync::mpsc::sync_channel::<Request>(8);
    // Serialize edits with imports, away from the task and hotkey loop.
    let (store_tx, store_rx) =
        std::sync::mpsc::sync_channel::<(Request, Option<inbox::StorageChange>)>(16);
    let store_directory = directory.clone();
    let store_extensions = extensions.clone();
    let store_proxy = proxy.clone();
    let pages = runtime.tasks.clone();
    let writer = thread::Builder::new()
        .name("workspace-storage".into())
        .spawn(move || {
            while let Ok((request, approval)) = store_rx.recv() {
                let catalog = store_directory.snapshot();
                let result = if !pages.in_epoch(&request.epoch) {
                    Err("原工作区页面已关闭。".into())
                } else if let Some(inbox::StorageChange::Import(transfer)) = approval {
                    transfer.apply(&catalog)
                } else if let Some(inbox::StorageChange::Clear(decision)) = approval {
                    store_extensions
                        .clear_private_data(&catalog, &decision, || pages.in_epoch(&request.epoch))
                } else {
                    catalog.storage_request(&request.method, &request.params)
                };
                reply(&store_proxy, &request.epoch, request.id, result);
            }
        });
    // Keep archive validation, staging and rollback off the live task and approval loop.
    let (update_tx, update_rx) = std::sync::mpsc::sync_channel::<Request>(4);
    // An idle or hidden WebView may not drive another window event. Wake the
    // event loop explicitly when an independent interface misses its deadline.
    let mut startup = (!ui.lock().unwrap().confirmed)
        .then(|| Instant::now() + std::time::Duration::from_secs(30));
    let recovery_tasks = runtime.tasks.clone();
    let mut service =
        crate::updates::Service::new(session.root.clone(), ui.clone(), extensions.clone());
    let restart = service.restart_slot();
    let update_proxy = proxy.clone();
    let pages = runtime.tasks.clone();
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
                let result = if req.method == "updates.switchUI" && !pages.can_switch(&req.epoch) {
                    Err("当前页面已变化或仍有界面任务，请等待完成或停止后再切换。".into())
                } else {
                    service.handle(&req.epoch, &req.method, &req.params)
                };
                let switching = req.method == "updates.switchUI" && result.is_ok();
                if switching {
                    startup = Some(Instant::now() + std::time::Duration::from_secs(30));
                } else if matches!(req.method.as_str(), "updates.mounted" | "updates.handshake")
                    && result
                        .as_ref()
                        .is_ok_and(|status| status["switching"] != true)
                {
                    startup = None;
                }
                if matches!(
                    req.method.as_str(),
                    "updates.install"
                        | "updates.switchUI"
                        | "updates.mounted"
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
                if switching {
                    let _ = update_proxy.send_event(Event::ReloadInterface);
                }
            }
        });
    // Keep history scans and exports off the host loop handling live approvals.
    let log_proxy = proxy.clone();
    let log_directory = directory.clone();
    let reader = thread::Builder::new()
        .name("log-queries".into())
        .spawn(move || {
            for req in log_rx {
                let mut result = crate::journal::handle(&req.method, &req.params);
                if matches!(
                    req.method.as_str(),
                    "journal.settings" | "journal.configure"
                ) && let Ok(settings) = &mut result
                {
                    crate::journal::describe_sources(
                        settings,
                        log_directory
                            .snapshot()
                            .runtimes()
                            .into_iter()
                            .map(|provider| provider.id),
                    );
                }
                reply(&log_proxy, &req.epoch, req.id, result);
            }
        });
    let mut views = crate::mcp::views::Calls::default();
    let mut hub = crate::services::Hub::new(
        session.root.clone(),
        directory.clone(),
        registry.clone(),
        Arc::new(Desktop {
            proxy: proxy.clone(),
            tasks: runtime.tasks,
        }),
        epoch.clone(),
        !recovery_shell,
    );
    hub.recovery_reviews = runtime.recovery_reviews;
    hub.prepared_reviews = runtime.prepared_reviews;
    #[cfg(windows)]
    let mut windows = Vec::new();
    #[cfg(windows)]
    let allow_windows = !recovery_shell;
    loop {
        #[cfg(windows)]
        if allow_windows && let Some(list) = directory.snapshot().task_windows(&mut windows) {
            let _ = proxy.send_event(Event::TaskWindows(list));
        }
        // Keep all successful reservations alive through the commit, including
        // the updater's final checks. Every refusal drops them together.
        let (request, _reservations) = if let Some(approved) = hub.poll() {
            approved
        } else {
            let message = match rx.recv_timeout(hub.wait()) {
                Ok(msg) => msg,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    continue;
                }
                Err(_) => break,
            };
            if message.raw == "record:hide" {
                hub.hide();
                continue;
            }
            let Ok(request) = message.request() else {
                let _ = proxy.send_event(Event::Reply(super::failure(&message.raw, "invalid")));
                continue;
            };
            if let Some(admission) = message.service {
                hub.route(&request, admission);
                continue;
            }
            if request.method == "plugins.storage" || request.method.starts_with("plugins.storage.")
            {
                // Raw requests cannot invoke a transfer or commit a clear.
                if let Err(error) = store_tx.try_send((request, message.storage)) {
                    let (req, _) = match error {
                        std::sync::mpsc::TrySendError::Full(job)
                        | std::sync::mpsc::TrySendError::Disconnected(job) => job,
                    };
                    reply(
                        &proxy,
                        &req.epoch,
                        req.id,
                        Err("工作区存储繁忙或不可用，请稍后重试。".into()),
                    );
                }
                continue;
            }
            let management = if request.method == "plugins.declinePending" {
                match crate::plugins::execution::Proposal::decline(
                    &directory.snapshot(),
                    &request.params,
                ) {
                    Ok(proposal) => Some(inbox::Management::Pending(proposal)),
                    Err(reason) => {
                        reply(&proxy, &request.epoch, request.id, Err(reason));
                        continue;
                    }
                }
            } else {
                message.management
            };
            if let Some(action) = management {
                let extensions = extensions.clone();
                let proxy = proxy.clone();
                std::thread::spawn(move || {
                    let result = match action {
                        inbox::Management::Selection(proposal) => {
                            extensions.select_provider(*proposal)
                        }
                        inbox::Management::Pending(proposal) => {
                            extensions.decide_pending(*proposal)
                        }
                        inbox::Management::Enabled(change) => extensions.reload(Some(change)),
                    };
                    if let Ok(catalog) = &result {
                        send(
                            &proxy,
                            json!({"epoch":request.epoch,"event":"tools.changed","data":catalog}),
                        );
                    }
                    reply(&proxy, &request.epoch, request.id, result);
                });
                continue;
            }
            if request.method == "plugins.approvePending"
                || (request.method == "plugins.setEnabled" && request.params["enabled"] != false)
            {
                reply(
                    &proxy,
                    &request.epoch,
                    request.id,
                    Err("需要本机授权确认。".into()),
                );
                continue;
            }
            if request.method == "updates.restart"
                || (request.method == "plugins.setEnabled" && request.params["enabled"] == false)
            {
                hub.prepare(request);
                continue;
            }
            (request, Vec::new())
        };
        if matches!(
            request.method.as_str(),
            "tools.catalog" | "updates.handshake" | "services.list"
        ) {
            let mut current = epoch.lock().unwrap();
            if *current != request.epoch {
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
            "updates.switchUI" if recovery_shell || views.busy() => {
                Err("强制恢复模式或视图任务运行中，暂时无法切换工作台。".into())
            }
            "updates.restart" => {
                if views.busy() {
                    Err("仍有任务或服务正在运行，请结束相关操作后再重启。".into())
                } else {
                    match crate::updates::restart(&restart, &request.epoch, params) {
                        Ok(()) => {
                            hub.stop_all();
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
            "plugins.frontend" => directory.snapshot().frontend(
                params["name"].as_str().unwrap_or_default(),
                params["stamp"].as_str().unwrap_or_default(),
            ),
            "tools.catalog" => Ok(registry.snapshot()),
            "tools.consents" => registry.consents(),
            "tools.revokeConsent" => registry.revoke_consent(request.params),
            "tools.approvals" | "tools.revoke" => {
                // 只有宿主自带的恢复页可查看历史安装的免问记录。普通外壳继续走当前安装的策略入口。
                let current = ui.lock().unwrap();
                if !current.in_recovery() || !recovery_tasks.in_epoch(&request.epoch) {
                    Err("请从当前恢复页管理授权。".into())
                } else if request.method == "tools.approvals" {
                    registry.approvals()
                } else {
                    registry.revoke_approval(request.params)
                }
            }
            "tools.policy" => serde_json::from_value(request.params)
                .map_err(|_| "授权设置无效。".to_owned())
                .and_then(|change| registry.set_policy(change)),
            "tools.sessionPreview" => {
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
            "plugins.refresh" | "plugins.setEnabled" => {
                let retirement =
                    if request.method == "plugins.setEnabled" && params["enabled"] == false {
                        hub.retire(&params["name"], &params["stamp"])
                    } else {
                        None
                    };
                let extensions = extensions.clone();
                let proxy = proxy.clone();
                std::thread::spawn(move || {
                    let change = match request.method.as_str() {
                        "plugins.setEnabled" if request.params["enabled"] == false => {
                            serde_json::from_value(request.params)
                                .map(Some)
                                .map_err(|_| "插件操作无效。".to_owned())
                        }
                        "plugins.refresh" => Ok(None),
                        _ => Err("需要本机授权确认。".into()),
                    };
                    let publish = || change.and_then(|c| extensions.reload(c));
                    let result = match retirement {
                        Some(retirement) => retirement.commit(publish),
                        None => publish(),
                    };
                    if let Ok(catalog) = &result {
                        send(
                            &proxy,
                            json!({"epoch":request.epoch,"event":"tools.changed","data":catalog}),
                        );
                    }
                    reply(&proxy, &request.epoch, request.id, result);
                });
                continue;
            }
            "process.projects" | "process.run" | "process.output" => hub.process(&request),
            "services.list" if params.get("verify").is_some() => {
                hub.inspect(request);
                continue;
            }
            "services.list" => hub.catalog(&request),
            "services.drain" => match hub.drain(&request) {
                Ok(Some(value)) => Ok(value),
                Ok(None) => continue,
                Err(detail) => Err(detail),
            },
            "services.recover" => {
                hub.recovery(request);
                continue;
            }
            _ => Err("无法识别此操作。".into()),
        };
        reply(&proxy, &request.epoch, request.id, result);
    }
    drop(store_tx);
    if let Ok(writer) = writer {
        let _ = writer.join();
    }
    drop(views);
    drop(hub);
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
