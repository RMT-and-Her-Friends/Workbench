//! 对话服务独占自己的正文目录。文本发送只向当前选中的模型提交本次提问。
use rmt_conversation_store::{CONFLICT, Edit, Store, service_error_code};
use rmt_model_client::{MISSING, choices};
use rmt_service_sdk::{
    self as native, host,
    receipts::Write,
    services::Services,
    tasks::{Client, Control, Description, Outcome},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

native::service_methods! {
 enum Operation("conversation"){
 History=>"history",Read=>"read",Search=>"search",Targets=>"targets",Send=>"send",Status=>"status",Organize=>"organize",Rename=>"rename",
 ExportText=>"exportText",ExportPackage=>"exportPackage",PreviewImport=>"previewImport",ImportCopy=>"importCopy",
 PreviewPurge=>"previewPurge",Purge=>"purge",PurgeStatus=>"purgeStatus",FinishPurge=>"finishPurge",
 }
}
const INVALID: &str = "请核对会话、操作编号和问题。";
const IO: &str = "无法核对对话记录，请按原提交查询。";
const UNKNOWN: &str = "模型结果待核对，不会自动重发。";
// 只串行化回执登记与文件发布。等待模型时可查阅历史和其他会话。
static PUBLISH: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

// 接纳时先落盘保守结果。只有实际持有这次生成的进程才展示进行中。
struct Active<'a>(&'a str);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = PUBLISH.lock() {
            active.remove(self.0);
        }
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
struct Call {
    scope: String,
    client: Client,
    root: PathBuf,
    peer: Option<Services>,
    stop: Arc<AtomicBool>,
}
impl Call {
    fn handle(&self, req: &host::Request) -> Result<Value, String> {
        let store = Store::new(self.root.join("conversations"));
        let p = &req.params;
        let folder = match p.get("folder") {
            None => "active",
            Some(v) => v
                .as_str()
                .filter(|f| matches!(*f, "active" | "archive" | "trash"))
                .ok_or(INVALID)?,
        };
        match Operation::parse(&req.method).ok_or(INVALID)? {
            Operation::History => {
                let (mut chats, skipped) = store.list(true)?;
                chats.retain(|row| row["folder"].as_str().unwrap_or("active") == folder);
                Ok(json!({"chats":chats,"skipped":skipped}))
            }
            Operation::Read => {
                let id = p["id"].as_str().ok_or(INVALID)?;
                let active = PUBLISH.lock().map_err(|_| IO)?;
                let mut chat = store.read(id)?;
                if active.contains(id)
                    && let Some(last) = chat["messages"]
                        .as_array_mut()
                        .and_then(|rows| rows.last_mut())
                    && last["error"] == UNKNOWN
                {
                    last["status"] = json!("streaming");
                    last.as_object_mut().ok_or(IO)?.remove("error");
                }
                Ok(chat)
            }
            Operation::Search => {
                let ids = store.search_in(p["query"].as_str().ok_or(INVALID)?, folder, || {
                    self.stop.load(Ordering::Acquire)
                })?;
                if ids.is_null() {
                    return Err("搜索已取消。".into());
                }
                if ids.is_array() {
                    Ok(json!({"ids":ids,"skipped":0}))
                } else {
                    Ok(ids)
                }
            }
            Operation::Targets => Ok(json!({"targets":choices(self.peer,&self.stop)?.1})),
            Operation::Status => {
                let _lock = PUBLISH.lock().map_err(|_| IO)?;
                let r = store.write_status(p)?;
                if r["state"] == "committed" {
                    Ok(
                        json!({"state":"committed","method":r["method"],"id":r["object"],"revision":r["revision"]}),
                    )
                } else {
                    Ok(json!({"state":r["state"]}))
                }
            }
            op @ (Operation::Organize | Operation::Rename) => {
                let active = PUBLISH.lock().map_err(|_| IO)?;
                if active.contains(p["id"].as_str().ok_or(INVALID)?) {
                    return Err("请等待当前回答结束或明确停止后再整理。".into());
                }
                if matches!(op, Operation::Rename) {
                    if !p["operationId"]
                        .as_str()
                        .is_some_and(native::domain::valid_id)
                        || !p["title"].as_str().is_some_and(|title| {
                            !title.trim().is_empty() && title.chars().count() <= 80
                        })
                    {
                        return Err("请提供操作编号和 1 到 80 个字符的标题。".into());
                    }
                    store.rename(&req.method, p)
                } else {
                    store.organize(p)
                }
            }
            op @ (Operation::PreviewPurge
            | Operation::Purge
            | Operation::PurgeStatus
            | Operation::FinishPurge) => {
                let active = PUBLISH.lock().map_err(|_| IO)?;
                if active.contains(p["id"].as_str().ok_or(INVALID)?) {
                    return Err("请等待当前回答结束或明确停止后再操作。".into());
                }
                match op {
                    Operation::PreviewPurge => store.preview_purge(p, &self.scope),
                    Operation::Purge => store.purge(p, &self.scope, &self.stop),
                    _ => store.purge_progress(p, matches!(op, Operation::FinishPurge)),
                }
            }
            op @ (Operation::ExportText | Operation::ExportPackage) => {
                let active = PUBLISH.lock().map_err(|_| IO)?;
                if active.contains(p["id"].as_str().ok_or(INVALID)?) {
                    return Err("请等待本次生成结束。".into());
                }
                store.export(p, matches!(op, Operation::ExportText))
            }
            Operation::PreviewImport => store.preview_import(p, &self.scope),
            Operation::ImportCopy => {
                let _lock = PUBLISH.lock().map_err(|_| IO)?;
                if self.stop.load(Ordering::Acquire) {
                    return Err("导入已取消。".into());
                }
                store.import_copy(p, &self.scope, &uuid::Uuid::new_v4().to_string(), now())
            }
            Operation::Send => self.send(&store, p),
        }
    }
    fn send(&self, store: &Store, p: &Value) -> Result<Value, String> {
        let valid = |k: &str| {
            p[k].as_str()
                .filter(|v| native::domain::valid_id(v))
                .ok_or(INVALID)
        };
        let id = valid("id")?;
        let op = valid("operationId")?;
        let text = p["text"]
            .as_str()
            .filter(|v| !v.trim().is_empty() && v.len() <= 262144)
            .ok_or(INVALID)?;
        let (api, available) = choices(self.peer, &self.stop)?;
        let choice = available
            .iter()
            .find(|c| **c == p["choice"])
            .ok_or(MISSING)?;
        let cancel = self.stop.clone();
        let task = self.client.admit(
            op,
            Description::new("对话", "仅发送本次提问"),
            &self.stop,
            Duration::from_secs(2),
            move |event| {
                if event == Control::Stop {
                    cancel.store(true, Ordering::Release);
                }
            },
        )?;
        let result = (|| -> Result<Value, String> {
            let (mut chat, revision, _active) = {
                let mut active = PUBLISH.lock().map_err(|_| IO)?;
                if active.contains(id) {
                    return Err("该对话正在生成回答。".into());
                }
                if self.stop.load(Ordering::Acquire) {
                    return Err("提交已取消。".into());
                }
                let time = now();
                let expected = p["revision"].as_str();
                let mut chat = match (store.snapshot(id)?, expected) {
                    (None, None) if p.get("revision").is_none() => {
                        json!({"id":id,"title":text.chars().take(40).collect::<String>(),"created":time,"updated":time,"messages":[]})
                    }
                    (Some((chat, rev, None)), Some(base)) if rev == base => {
                        if chat["messages"]
                            .as_array()
                            .and_then(|a| a.last())
                            .is_some_and(|m| m["status"] == "streaming")
                        {
                            return Err("上一条回答尚未核实，请保留原提交。".into());
                        }
                        chat
                    }
                    _ => return Err(CONFLICT.into()),
                };
                chat["updated"] = json!(time);
                let messages = chat["messages"].as_array_mut().ok_or(IO)?;
                messages.push(json!({"role":"user","content":text}));
                messages.push(json!({"role":"assistant","model":choice["target"]["model"],"content":"","status":"error","error":UNKNOWN}));
                let write = Write::begin(store, "conversation.send", id, p)?;
                let rev = write.run(store, service_error_code, |txn| {
                    store
                        .write_record(txn, &chat, expected, None, Edit::Admission)
                        .map(Value::String)
                })?;
                active.insert(id.to_owned());
                (chat, rev, Active(id))
            };
            let answer = chat["messages"]
                .as_array_mut()
                .and_then(|a| a.last_mut())
                .ok_or(IO)?;
            answer.as_object_mut().ok_or(IO)?.remove("error");
            let state = if self.stop.load(Ordering::Acquire) {
                "stopped"
            } else {
                let params = json!({
                    "target":choice["target"],
                    "messages":[{"role":"user","text":text}],
                    "operationId":uuid::Uuid::new_v4().to_string()
                });
                let turn = api.call("generate", params, &self.stop);
                match turn {
                    Ok(v)
                        if v["calls"].as_array().is_some_and(Vec::is_empty)
                            && v["text"].is_string() =>
                    {
                        answer["content"] = v["text"].clone();
                        "done"
                    }
                    _ => {
                        answer["error"] = json!(UNKNOWN);
                        "error"
                    }
                }
            };
            answer["status"] = json!(state);
            chat["updated"] = json!(now());
            let _lock = PUBLISH.lock().map_err(|_| IO)?;
            let revision =
                store.save_reply(&mut Write::default(), &chat, revision.as_str(), None)?;
            Ok(json!({"state":state,"revision":revision}))
        })();
        let outcome = match &result {
            Ok(r) if r["state"] == "done" => Outcome::Success,
            Ok(r) if r["state"] == "stopped" => Outcome::Stopped,
            _ => Outcome::Error,
        };
        task.finish(outcome, if result.is_err() { IO } else { "" });
        result
    }
}
fn main() -> Result<(), String> {
    let ctx = native::connect_registered(
        "conversation",
        1,
        include_str!("plugin.json"),
        Operation::METHODS,
        &[],
    )?;
    let client = ctx.task_client();
    let root = ctx.storage.ok_or(IO)?.directory;
    let (tx, rx) = mpsc::channel::<()>();
    let mut workers = Vec::<std::thread::JoinHandle<()>>::new();
    native::listen_cancellable(move |frame, stop| {
        let _keep = &tx;
        if frame.get("control").is_some() {
            return;
        }
        let scope = native::caller_scope(&frame).map(str::to_owned);
        let peer = Services::from_frame(&frame);
        let Ok(req) = serde_json::from_value::<host::Request>(frame) else {
            return;
        };
        workers.retain(|w| !w.is_finished());
        let (epoch, id) = (req.epoch.clone(), req.id);
        if req.method == "runtime.idle" {
            return host::reply(&host::Proxy, &epoch, id, Ok(json!(workers.is_empty())));
        }
        let Some(scope) = scope else {
            return host::reply(&host::Proxy, &epoch, id, Err("缺少调用来源。".into()));
        };
        let call = Call {
            scope,
            client,
            root: root.clone(),
            peer,
            stop,
        };
        if workers.len() < 8
            && let Ok(worker) = std::thread::Builder::new().spawn(move || {
                let result = call.handle(&req);
                host::reply(&host::Proxy, &req.epoch, id, result)
            })
        {
            workers.push(worker)
        } else {
            host::reply(&host::Proxy, &epoch, id, Err("对话服务繁忙。".into()));
        }
    });
    let _ = rx.recv();
    Ok(())
}
