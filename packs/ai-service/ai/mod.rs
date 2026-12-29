//! Chat IPC and lifetime management for in-flight generations.
mod completion;
mod delivery;
mod macro_edit;
mod organize;
mod repair;
mod scene;

use self::organize::Purpose::{Edit, Organize, Repair};
use crate::{
    ai_agent::{Agent, Approval, Grants},
    ai_store::{self, Store},
    ai_transport,
    domain::valid_id,
    host::{Proxy, Request, reply, send},
    mcp::Registry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    thread::{self, JoinHandle},
    time::Instant,
};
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

// Macro reviews are exclusive per purpose. Independent text requests share
// their lifecycle, but never a cancellation key with a review or a chat.
#[derive(PartialEq, Eq, Hash)]
enum Assistance {
    Review(organize::Purpose),
    Text(String),
}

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
    candidate: &mut delivery::Candidate,
    proxy: Proxy,
    request: &Request,
    policies: &mut Policies,
    stop: Option<Arc<AtomicBool>>,
) -> Result<(Generation, std::sync::mpsc::Sender<()>), String> {
    let (base, model, id) = candidate.identity();
    let key = std::mem::take(&mut candidate.key);
    let list = std::mem::take(&mut candidate.list);
    let chat_id = candidate.chat_id().to_owned();
    let entries = std::mem::take(&mut candidate.entries);
    let completion = candidate.completion.clone();
    let selection = candidate.tools();
    let grants = if selection.is_empty() {
        Arc::default()
    } else {
        policies
            .entry((chat_id.clone(), candidate.grant_key(), model.clone()))
            .or_default()
            .clone()
    };
    let cancelled = stop.unwrap_or_default();
    let agent = Agent::new(selection, grants, entries, cancelled.clone())?;
    let (start, ready) = std::sync::mpsc::channel();
    let approval = agent.approval.clone();
    let flag = cancelled.clone();
    let job = id.clone();
    let epoch = request.epoch.clone();
    let thread = thread::Builder::new()
        .name("ai-chat".into())
        .spawn(move || {
            if ready.recv().is_err() {
                return;
            }
            if flag.load(Ordering::Acquire) {
                send(
                    &proxy,
                    json!({"epoch":epoch,"event":"ai.done","data":{"id":job,"stopped":true}}),
                );
                return;
            }
            let event = |name: &str, mut data: Value| {
                data["id"] = Value::String(job.clone());
                !flag.load(Ordering::Acquire)
                    && send(&proxy, json!({"epoch":epoch,"event":name,"data":data}))
            };
            let mut output = Sha256::new();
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
                            |text| {
                                if completion.is_some() {
                                    output.update(text.as_bytes());
                                }
                                event("ai.delta", json!({"text":text}))
                            },
                        )
                    },
                    |mut update| {
                        ai_store::bound_notice(&mut update["step"]["output"]);
                        event("ai.tool", update)
                    },
                )
            });
            if result.is_ok()
                && let Some(done) = completion
            {
                let _ = done.set(output.finalize().into());
            }
            let mut done = json!({"error":result.err()});
            ai_store::bound_notice(&mut done["error"]);
            if flag.swap(true, Ordering::AcqRel) {
                send(
                    &proxy,
                    json!({"epoch":epoch,"event":"ai.done","data":{"id":job,"stopped":true}}),
                );
            } else {
                done["id"] = job.into();
                send(&proxy, json!({"epoch":epoch,"event":"ai.done","data":done}));
            }
        })
        .map_err(|_| "无法启动模型请求。")?;
    Ok((
        Generation {
            id,
            chat_id,
            approval,
            cancelled,
            thread,
        },
        start,
    ))
}

fn discover(
    store: &Store,
    proxy: Proxy,
    request: &Request,
    cancelled: Arc<AtomicBool>,
) -> Result<JoinHandle<()>, String> {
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
            let trace = rmt_runtime::token().unwrap_or_default();
            let result = tracked(&trace, "models", "获取模型列表", "model", || {
                ai_transport::models(&base, &key, &cancelled).map(|models| json!(models))
            });
            reply(&proxy, &epoch, id, result);
        })
        .map_err(|_| "无法启动模型查询。".into())
}

mod search;
use search::Search;

pub(crate) struct Command {
    pub cancelled: Arc<AtomicBool>,
    pub idle: Option<std::sync::mpsc::Sender<bool>>,
    pub request: Request,
    pub stop: Option<Arc<AtomicBool>>,
    pub repair_owner: Option<String>,
}

impl Command {
    pub(crate) fn skip_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
            && !matches!(
                self.request.method.as_str(),
                "ai.stop"
                    | "ai.cancelComplete"
                    | "ai.cancelRepair"
                    | "ai.cancelEditMacro"
                    | "ai.cancelOrganize"
            )
    }
}

// Chat storage, model requests and reviews have their own ordered inbox.
// Slow chat writes cannot prevent the host from servicing macro controls.
crate::native::service_methods! {
    pub(crate) enum Operation("ai") {
        Assistance => "assistance",
        CancelComplete => "cancelComplete",
        CancelEditMacro => "cancelEditMacro",
        CancelOrganize => "cancelOrganize",
        CancelRepair => "cancelRepair",
        Complete => "complete",
        Configure => "configure",
        Decide => "decide",
        Delete => "delete",
        Discard => "discard",
        EditMacro => "editMacro",
        Generate => "generate",
        History => "history",
        MacroEditor => "macroEditor",
        Models => "models",
        Open => "open",
        Organize => "organize",
        Organizers => "organizers",
        Prepare => "prepare",
        Put => "put",
        Read => "read",
        Repair => "repair",
        RepairScene => "repairScene",
        Repairers => "repairers",
        Revoke => "revoke",
        Search => "search",
        Stop => "stop",
        Streams => "streams",
        WriteStatus => "writeStatus",
    }
}

pub(crate) fn serve(
    root: std::path::PathBuf,
    registry: Arc<Registry>,
    proxy: Proxy,
    rx: Receiver<Command>,
) {
    let store = Store::new(&root);
    let search = Search::new(Store::new(&root), proxy.clone());
    let mut last_epoch = String::new();
    let mut discovery: Option<JoinHandle<()>> = None;
    let mut jobs: Vec<Generation> = Vec::new();
    let mut policies = Policies::new();
    let mut delivery = delivery::Delivery::default();
    let mut assistance = HashMap::<Assistance, organize::Job>::new();
    loop {
        crate::streams::checkpoint(&store, false, |draft| delivery.put(&store, draft));
        let Command {
            cancelled,
            mut request,
            idle,
            stop,
            repair_owner,
        } = match rx.recv_timeout(std::time::Duration::from_secs(1)) {
            // Never discard explicit stop commands for previously accepted jobs.
            Ok(cmd) if cmd.skip_cancelled() => {
                let params = &cmd.request.params;
                if cmd.request.method == "ai.put"
                    && let Some(id) = params["id"].as_str()
                    && let Ok(write) =
                        crate::native::receipts::Write::begin(&store, "ai.put", id, params)
                {
                    let _ = write.run(&store, crate::service_error_code, |_| {
                        Err("操作在开始前已取消。".into())
                    });
                }
                continue;
            }
            Ok(cmd) => cmd,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => {
                crate::streams::checkpoint(&store, true, |draft| delivery.put(&store, draft));
                break;
            }
        };
        if let Some(idle) = idle {
            let _ = idle.send(
                jobs.iter().all(|j| j.thread.is_finished())
                    && assistance.values().all(|j| j.finished())
                    && discovery.as_ref().is_none_or(|j| j.is_finished()),
            );
            continue;
        }
        if request.epoch != last_epoch {
            jobs.clear();
            policies.clear();
            assistance.clear();
            delivery = delivery::Delivery::default();
            last_epoch.clone_from(&request.epoch);
        }
        jobs.retain(|job| !job.cancelled.load(Ordering::Acquire) && !job.thread.is_finished());
        assistance.retain(|_, job| !job.finished());
        let params = &request.params;
        let request_trace = matches!(
            request.method.as_str(),
            "ai.generate"
                | "ai.complete"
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
        let Some(operation) = Operation::parse(&request.method) else {
            reply(
                &proxy,
                &request.epoch,
                request.id,
                Err("无法识别此操作。".into()),
            );
            continue;
        };
        let result = match operation {
            Operation::Streams => {
                crate::streams::resume(&store, &request);
                continue;
            }
            Operation::Search => match search.submit(&request) {
                Ok(()) => continue,
                Err(error) => Err(error),
            },
            // Refreshing the sidebar in the current page must not interrupt
            // active turns or discard their grants. Page changes reset above.
            Operation::History => store.history(),
            Operation::Read => store.read(params["id"].as_str().unwrap_or_default()),
            // Older independently installed interfaces expect the full startup payload.
            Operation::Open => {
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
                        "catalogRevision",
                        "host",
                        "tools",
                        "policyDomains",
                        "policyMigration",
                        "pluginRevision",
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
            Operation::WriteStatus => store.write_status(params),
            Operation::Put => delivery.put(&store, request.params.take()),
            Operation::Prepare => delivery.prepare(&store, &registry, request.params.take()),
            Operation::Discard => {
                delivery.cancel(params);
                Ok(Value::Null)
            }
            Operation::Delete | Operation::Revoke => {
                let chat = params["id"].as_str().unwrap_or_default();
                crate::streams::remove(chat);
                delivery.forget(chat);
                policies.retain(|(id, _, _), _| id != chat);
                jobs.retain(|job| job.chat_id != chat);
                if request.method == "ai.delete" {
                    store.delete(chat).map(|_| Value::Null)
                } else {
                    Ok(Value::Null)
                }
            }
            Operation::Decide => jobs
                .iter()
                .find(|job| params["id"] == job.id)
                .ok_or_else(|| "该任务已结束。".to_owned())
                .and_then(|job| {
                    job.approval.decide(
                        params["ticket"].as_str().unwrap_or_default(),
                        match params["decision"].as_str().unwrap_or_default() {
                            "chat" => "session",
                            "chat-plugin" => "session-plugin",
                            other => other,
                        },
                    )
                })
                .map(|_| Value::Null),
            Operation::Configure => {
                use ai_store::SettingsUpdate::*;
                let assisting = assistance.values().filter(|job| job.uses_model).count();
                let allow = (jobs.is_empty() && assisting == 0) || params["confirmStop"] == true;
                store.update_settings(params, allow).and_then(|result| match result {
                    Unchanged(settings) => Ok(settings),
                    NeedsConfirmation if params["checkRunning"] == true => {
                        let waiting = jobs.iter().filter(|job| job.approval.waiting()).count();
                        Ok(json!({"interrupts":{
                            "generating":jobs.len()-waiting,"waiting":waiting,"assisting":assisting
                        }}))
                    }
                    NeedsConfirmation => Err("仍有 AI 任务，请先停止或等待完成再更改模型设置。".into()),
                    Applied(settings) => {
                        delivery.invalidate();
                        // Workers hold their own Arc<Grants>, even when only the key changes.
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
                        assistance.retain(|_, job| !job.uses_model);
                        crate::journal::record("app", "info", "", "已更新模型设置", Value::Null);
                        Ok(settings)
                    }
                })
            }
            Operation::Assistance => completion::target(&store),
            Operation::Complete => {
                match completion::start(&store, &mut assistance, proxy.clone(), &request, cancelled)
                {
                    Ok(()) => continue,
                    Err(error) => Err(error),
                }
            }
            Operation::CancelComplete => completion::key(params).map(|key| {
                assistance.remove(&key);
                Value::Null
            }),
            Operation::MacroEditor => Ok(Edit.options(&store, &[])),
            Operation::Organizers => Ok(Organize.options(&store, &registry.entries())),
            Operation::Repairers => Ok(Repair.options(&store, &registry.entries())),
            Operation::EditMacro
            | Operation::Organize
            | Operation::Repair
            | Operation::RepairScene => {
                let _scope = repair_owner.as_deref().map(crate::trace::enter_scope);
                let purpose = match request.method.as_str() {
                    "ai.editMacro" => Edit,
                    "ai.organize" => Organize,
                    _ => Repair,
                };
                if let std::collections::hash_map::Entry::Vacant(slot) =
                    assistance.entry(Assistance::Review(purpose))
                {
                    let job = if request.method == "ai.repairScene" {
                        let registry = registry.clone();
                        let params = request.params.clone();
                        organize::Job::spawn(
                            proxy.clone(),
                            &request,
                            false,
                            cancelled,
                            "repair-scene",
                            move |stop| scene::capture(&registry, &params, stop).map(Value::String),
                        )
                    } else {
                        purpose.start(&store, &registry, proxy.clone(), &mut request, cancelled)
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
            Operation::CancelEditMacro | Operation::CancelOrganize | Operation::CancelRepair => {
                let purpose = match request.method.as_str() {
                    "ai.cancelEditMacro" => Edit,
                    "ai.cancelOrganize" => Organize,
                    _ => Repair,
                };
                let key = Assistance::Review(purpose);
                if assistance
                    .get(&key)
                    .is_some_and(|job| params["id"] == job.id)
                {
                    assistance.remove(&key);
                }
                Ok(Value::Null)
            }
            Operation::Models => {
                if discovery.as_ref().is_some_and(|job| !job.is_finished()) {
                    Err("正在获取模型，请稍后重试。".into())
                } else {
                    match discover(&store, proxy.clone(), &request, cancelled) {
                        Ok(handle) => {
                            discovery = Some(handle);
                            continue;
                        }
                        Err(error) => Err(error),
                    }
                }
            }
            Operation::Generate => {
                if stop.as_ref().is_some_and(|s| s.load(Ordering::Acquire)) {
                    // Stopped while queued. The IPC handler already acknowledged it.
                    Ok(Value::Null)
                } else if jobs.len() >= 4
                    || jobs
                        .iter()
                        .any(|job| params["id"] == job.id || params["chatId"] == job.chat_id)
                {
                    Err("当前请求较多，请稍后重试。".into())
                } else {
                    let mut turn = json!({
                        "kind":request.params["kind"],"model":request.params["model"],
                        "base":request.params["base"],"tools":request.params["tools"]
                    });
                    let proposal = request.params.take();
                    let launched =
                        delivery
                            .accept(&store, &registry, proposal)
                            .and_then(|mut candidate| {
                                if jobs.iter().any(|j| j.chat_id == candidate.chat_id()) {
                                    return Err("对话正在生成。".into());
                                }
                                let (job, start) = generate(
                                    &mut candidate,
                                    proxy.clone(),
                                    &request,
                                    &mut policies,
                                    stop,
                                )?;
                                let receipt = candidate.commit(&store, &mut delivery)?;
                                Ok((job, start, receipt))
                            });
                    match launched {
                        Ok((job, start, receipt)) => {
                            turn["id"] = json!(job.id);
                            turn["owner"] = json!(job.chat_id);
                            turn["title"] = receipt["title"].clone();
                            turn["revision"] = receipt["revision"].clone();
                            turn["count"] = receipt["messageCount"].clone();
                            send(&proxy, json!({"event":"ai.lifecycle","data":turn}));
                            jobs.push(job);
                            reply(&proxy, &request.epoch, request.id, Ok(receipt));
                            let _ = start.send(());
                            continue;
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            Operation::Stop => {
                jobs.retain(|job| params["id"] != job.id);
                Ok(Value::Null)
            }
        };
        match request.method.as_str() {
            "ai.history" | "ai.read" | "ai.open" | "ai.put" | "ai.delete" | "ai.configure"
                if result.is_err() =>
            {
                crate::journal::record(
                    "app",
                    "error",
                    "",
                    "读取或保存用户数据失败",
                    json!({"operation":request.method}),
                )
            }
            "ai.generate" | "ai.complete" | "ai.editMacro" | "ai.organize" | "ai.repair"
            | "ai.repairScene" | "ai.models"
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
}
