//! Chat IPC and lifetime management for in-flight generations.
mod organize;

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

type Policies = HashMap<(String, String, String), Arc<Grants>>;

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
            let result = agent.run(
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
            );
            event("ai.done", json!({"error":result.err()}));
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
            let result = ai_transport::models(&base, &key).map(|models| json!(models));
            reply(&proxy, &epoch, id, result);
        })
        .map_err(|_| "无法启动模型查询。".into())
}

pub fn serve(session: Session, rx: Receiver<String>, proxy: Proxy) {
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
    let mut policies = Policies::new();
    let mut jobs: Vec<Generation> = Vec::new();
    let mut organizer: Option<organize::Job> = None;
    let mut macros = crate::macros::Manager::default();
    let mut discovery: Option<JoinHandle<()>> = None;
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
        jobs.retain(|job| !job.thread.is_finished());
        if organizer
            .as_ref()
            .is_some_and(|job| job.thread.is_finished())
        {
            organizer = None;
        }
        // Macro initialization may precede loading chat settings. Only a new
        // WebView instance owns a new scheduler, not a chat reload in this one.
        if matches!(request.method.as_str(), "macro.open" | "ai.open") {
            let mut current = epoch.lock().unwrap();
            if *current != request.epoch {
                macros.reload();
                organizer = None;
                *current = request.epoch.clone();
            }
        }
        let params = &request.params;
        let result = match request.method.as_str() {
            #[cfg(windows)]
            "macro.image" => {
                let _ = proxy.send_event(Event::ImagePicker(request.epoch, request.id));
                continue;
            }
            method if method.starts_with("macro.") => {
                let target = proxy.clone();
                let origin = request.epoch.clone();
                macros.handle(
                    &session.root,
                    &registry,
                    method,
                    params,
                    move |name, data| {
                        send(&target, json!({"epoch":origin,"event":name,"data":data}))
                    },
                )
            }
            "ai.open" => {
                jobs.clear();
                policies.clear();
                store.load().map(|mut data| {
                    let mut catalog = registry.snapshot();
                    for key in [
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
                policies.clear();
                if organizer.as_ref().is_some_and(|job| job.uses_model) {
                    organizer = None;
                }
            }),
            "ai.organizers" => Ok(organize::options(&store, &registry.macro_entries())),
            "ai.organize" => {
                if organizer.is_some() {
                    Err("正在整理录制，请稍后重试。".into())
                } else {
                    match organize::start(&store, &registry, proxy.clone(), &mut request) {
                        Ok(job) => {
                            organizer = Some(job);
                            continue;
                        }
                        Err(error) => Err(error),
                    }
                }
            }
            "ai.cancelOrganize" => {
                if organizer.as_ref().is_some_and(|job| params["id"] == job.id) {
                    organizer = None;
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
        reply(&proxy, &request.epoch, request.id, result);
    }
    drop(macros);
    drop(jobs);
    drop(organizer);
    registry.shutdown();
}
