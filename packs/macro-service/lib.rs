use rmt_runtime::upgrade;
use rmt_service_sdk as native;
use rmt_tool_contract::{policy as plugins, tools};
use rmt_tool_executor as tool_executor;
mod tasks;
use host::{Proxy, reply, send};
use native::{domain, host, journal, trace};
mod assistance;
mod mcp;

use serde_json::{Value, json};
use std::{sync::Arc, thread};
mod inbox;
mod macro_engine;
pub use macro_engine::Engine;
#[cfg(test)]
mod contract_tests;
mod macros;
mod receipts;
use domain::valid_id;
use receipts::service_error_code;
use thread::JoinHandle;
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

crate::native::service_methods! {
    pub(crate) enum Extra("macro") {
        #[cfg(windows)] RecordingDrafts => "recordingDrafts",
        #[cfg(windows)] PrepareRecordingDraft => "prepareRecordingDraft",
        #[cfg(windows)] CommitRecordingDraft => "commitRecordingDraft",
        DecodeLegacy => "decodeLegacy",
        ExportAction => "exportAction",
        ExportPackage => "exportPackage",
        Instances => "instances",
        Catalog => "catalog",
        PrepareImages => "prepareImages",
        PrepareImageVersion => "prepareImageVersion",
        ImageInventory => "imageInventory",
        WriteStatus => "writeStatus",
    }
}

pub fn serve() -> Result<(), String> {
    if std::env::args().nth(1).as_deref() == Some("--macro-worker") {
        return macro_engine::worker::serve();
    }
    host::set_hooks(
        |event, data| {
            tasks::observe(event, data);
            true
        },
        service_error_code,
    );
    let methods = [
        Extra::METHODS,
        macros::Operation::METHODS,
        assistance::Operation::METHODS,
    ]
    .concat();
    let context = native::connect_registered(
        "macro",
        1,
        include_str!("plugin.json"),
        &methods,
        &["resume", "quiesce", "emergencyReceipt"],
    )?;
    let client = context.task_client();
    let storage = context.storage.ok_or("未提供服务存储")?;
    let root = storage.directory;
    let exchange = storage.exchange.ok_or("未提供文件交换目录")?;
    let stamp = context
        .provider_stamp
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("无法核对服务安装指纹，请更新工作台。")?;
    let proxy = Proxy;
    let registry = Arc::new(mcp::Registry::open(&root));
    let (tx, rx) = std::sync::mpsc::sync_channel(rmt_protocol::HOST_QUEUE);
    let stops = macros::Stops::default();
    stops.begin_page("runtime");
    let inbox = inbox::Inbox::new(stops.clone());
    // 先立即通知全部运行，再由独立线程保存暂停。即使调度器正等待宿主答复，
    // 也不占用普通请求队列或阻塞标准输入。宿主仅跟踪本连接最新一轮急停。
    let emergency = stops.clone();
    let writer = stops.clone();
    let directory = root.clone();
    let (notify, wake) = std::sync::mpsc::sync_channel(1);
    let latest = Arc::new(std::sync::Mutex::new(None::<(u64, Option<String>)>));
    let notices = latest.clone();
    let pause_writer = thread::Builder::new()
        .name("macro-emergency".into())
        .spawn(move || {
            while wake.recv().is_ok() {
                let notice = notices.lock().unwrap().take();
                if let Some((version, id)) = notice {
                    let accepted = writer.persist_emergency(&directory, version);
                    if let Some(id) = id {
                        native::emit(json!({"emergencyReceipt":id,"accepted":accepted}));
                    }
                }
            }
        })
        .map_err(|_| "无法启动宏急停记录线程。")?;
    native::listen_cancellable(move |v, cancelled| {
        if v["emergency"] == true {
            let version = emergency.emergency();
            let id = v["emergencyReceipt"].as_str().map(str::to_owned);
            *latest.lock().unwrap() = Some((version, id));
            let _ = notify.try_send(());
            return;
        }
        if v.get("control").is_some() {
            return;
        }

        if let Some(response) = inbox.dispatch(&tx, &v, cancelled)
            && let Ok(r) = serde_json::from_str(&response)
        {
            native::emit(r);
        }
    });
    let mut macros = macros::Manager::new(stops.clone(), stamp, storage.id, client.into());
    macros.reload("runtime");
    let mut importer: Option<JoinHandle<()>> = None;
    #[cfg(windows)]
    let recordings = macros::recorder::archive::Archive::default();
    let mut advisors = assistance::Advisors::new(&root, registry.clone());
    while let Some(message) = macros.receive(&rx, &registry, |name, data| {
        send(&proxy, json!({"epoch":"runtime","event":name,"data":data}));
    }) {
        let Ok(mut request) = message.request() else {
            continue;
        };
        if message.cancelled(&request) {
            // A subsequent status query must distinguish a cancelled queued
            // write from a commit whose reply was lost.
            let _ = receipts::apply(&root, &request.method, &request.params, |_| {
                Err("操作在开始前已取消。".into())
            });
            continue;
        }
        if let Some(operation) = assistance::Operation::parse(&request.method) {
            match advisors.dispatch(
                operation,
                &mut request,
                message.scope,
                message.services,
                message.cancelled,
                &macros,
            ) {
                Ok(None) => {}
                Ok(Some(data)) => reply(&proxy, &request.epoch, request.id, Ok(data)),
                Err(error) => reply(&proxy, &request.epoch, request.id, Err(error)),
            }
            continue;
        }
        let start = message.start;
        let params = &request.params;
        let result = if let Some(op) = Extra::parse(&request.method) {
            match op {
                Extra::Catalog => registry.catalog(),
                Extra::Instances => {
                    tasks::instances(&request);
                    continue;
                }
                #[cfg(windows)]
                Extra::RecordingDrafts
                | Extra::PrepareRecordingDraft
                | Extra::CommitRecordingDraft => {
                    if importer.as_ref().is_some_and(|job| !job.is_finished()) {
                        Err("正在处理本机资料，请稍后重试。".into())
                    } else {
                        let target = proxy.clone();
                        let root = root.clone();
                        let store = recordings.clone();
                        let method = request.method.clone();
                        let data = request.params.take();
                        let origin = request.epoch.clone();
                        let id = request.id;
                        let source = macros
                            .recorded
                            .as_ref()
                            .map(Arc::downgrade)
                            .unwrap_or_default();
                        match thread::Builder::new()
                            .name("macro-recordings".into())
                            .spawn(move || {
                                let result = store.request(
                                    &root,
                                    &method,
                                    &data,
                                    message.scope.as_deref(),
                                    source,
                                    &message.cancelled,
                                );
                                reply(&target, &origin, id, result);
                            }) {
                            Ok(job) => {
                                importer = Some(job);
                                continue;
                            }
                            Err(_) => Err("无法启动录制草稿处理。".into()),
                        }
                    }
                }
                Extra::DecodeLegacy
                | Extra::ExportPackage
                | Extra::ExportAction
                | Extra::ImageInventory
                | Extra::PrepareImageVersion
                | Extra::PrepareImages => {
                    if importer.as_ref().is_some_and(|job| !job.is_finished()) {
                        Err("正在处理宏包、动作包或旧配置，请稍后重试。".into())
                    } else {
                        let target = proxy.clone();
                        let data = request.params.take();
                        let origin = request.epoch.clone();
                        let id = request.id;
                        let root = root.clone();
                        let exchange = exchange.clone();
                        let packages = macros.packages.clone();
                        let method = request.method.clone();
                        match thread::Builder::new().name("macro-transfer".into()).spawn(
                            move || {
                                let result = match method.as_str() {
                                    "macro.decodeLegacy" => decode_legacy(&data),
                                    "macro.exportAction" => {
                                        crate::macros::export_action(&exchange, &data)
                                    }
                                    "macro.imageInventory" => {
                                        macros::Packages::image_inventory(&root, &exchange, &data)
                                    }
                                    "macro.prepareImageVersion" => {
                                        packages.prepare_version(&root, &exchange, &data)
                                    }
                                    _ => packages.process(
                                        &root,
                                        &exchange,
                                        data,
                                        method == "macro.exportPackage",
                                    ),
                                };
                                reply(&target, &origin, id, result);
                            },
                        ) {
                            Ok(job) => {
                                importer = Some(job);
                                continue;
                            }
                            Err(_) => Err("无法启动宏包或旧配置处理。".into()),
                        }
                    }
                }
                Extra::WriteStatus => macros.write_status(&root, params),
            }
        } else {
            match request.method.as_str() {
                // A late fallback must not open a gate closed by a dirty editor,
                // even when the original ready receipt was lost in transit.
                "runtime.background" if macros.has_trigger_gate() => Ok(Value::Null),
                "runtime.background" | "runtime.resume" => {
                    let resuming = request.method == "runtime.resume";
                    if resuming {
                        macros.prepare_resume();
                    }
                    // Without an editor the saved revision is the only candidate.
                    // All normal scope, trigger and emergency gates still apply.
                    let emit = |name: &str, data: Value| {
                        send(&Proxy, json!({"epoch":"runtime","event":name,"data":data}))
                    };
                    macros
                        .handle(&root, &registry, ("macro.open", &json!({}),None), None, emit)
                        .and_then(|book| {
                            tasks::library(&book["library"]);
                            let revision = book["revision"].as_str().ok_or(macros::CONFLICT)?;
                            if resuming {
                                emit("macro.triggers", book["triggers"].clone());
                            }
                            let gate = stops.gate("runtime", Some(revision), false, None);
                            macros.handle(
                                &root,
                                &registry,
                                ("macro.ready",
                                &json!({"revision":revision,"blocked":false,"gateVersion":gate}),None),
                                None,
                                emit,
                            )
                        })
                }
                "runtime.quiesce" => Ok(json!(
                    advisors.idle()
                        && !importer.as_ref().is_some_and(|j| !j.is_finished())
                        && macros.quiesce(message.cancelled)
                )),
                "runtime.idle" => Ok(json!(
                    advisors.idle()
                        && !macros.updating_blocked()
                        && !importer.as_ref().is_some_and(|j| !j.is_finished())
                )),
                #[cfg(windows)]
                "runtime.hide" => {
                    macros.interrupt_recording(false);
                    Ok(Value::Null)
                }
                method if method.starts_with("macro.") => {
                    let target = proxy.clone();
                    let origin = request.epoch.clone();
                    let response = macros.handle(
                        &root,
                        &registry,
                        (method, params, message.scope.as_deref()),
                        start,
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
                            json!({"itemId":params["macroId"].as_str().filter(|v|v.len()<=128&&v.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_')))}),
                        );
                    }
                    response
                }

                _ => Err("未知服务方法".into()),
            }
        };
        if let Ok(data) = &result {
            if request.method == "macro.put" {
                tasks::library(&request.params["library"]);
            }
            tasks::library(&data["library"]);
        }
        reply(&proxy, &request.epoch, request.id, result);
    }
    pause_writer.join().map_err(|_| "宏急停记录线程已中断。")?;
    Ok(())
}
