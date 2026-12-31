//! 任务结果属于本服务。仅通过当前调用的模型句柄推理，不打开对话库。
use rmt_runtime::storage;
use rmt_service_sdk::{
    self as native, host,
    services::{Service, Services},
    tasks::{Client, Control, Description, Outcome, Progress},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
native::service_methods! {
    enum Operation("agent"){
        Targets=>"targets",Run=>"run",Status=>"status",Result=>"result",
    }
}
const INVALID: &str = "任务编号、计划或预算无效。";
const IO: &str = "无法核对独立任务记录，请保留原任务编号。";
const MISSING: &str = "无法核对所选模型，请重新选择。";
const UNKNOWN: &str = "模型调用结果待核对，不会自动重发。";
fn choices(peer: Option<Services>, stop: &AtomicBool) -> Result<(Service, Vec<Value>), String> {
    let api = peer
        .ok_or(MISSING)?
        .discover("model", 1, stop)
        .map_err(|_| MISSING)?
        .ok_or(MISSING)?;
    let r = api.reference();
    let response = api.call("targets", json!({}), stop).map_err(|_| MISSING)?;
    let choices=response["targets"].as_array().ok_or(MISSING)?.iter().map(|row|json!({
        "provider":r.plugin,"stamp":r.stamp,"activation":r.activation,"instance":r.instance,"target":row["target"]
    })).collect();
    Ok((api, choices))
}
fn save(path: &Path, record: &Value) -> Result<(), String> {
    storage::write(path, &serde_json::to_vec(record).map_err(|_| IO)?).map_err(|_| IO.into())
}
fn status(row: &Value) -> Value {
    json!({"state":row["state"],"rounds":row["rounds"],"inputBytes":row["inputBytes"],"outputBytes":row["outputBytes"]})
}
struct Call {
    client: Client,
    root: PathBuf,
    peer: Option<Services>,
    scope: String,
    stop: Arc<AtomicBool>,
}
impl Call {
    fn handle(&self, req: &host::Request) -> Result<Value, String> {
        let op = Operation::parse(&req.method).ok_or(INVALID)?;
        if matches!(op, Operation::Targets) {
            return Ok(json!({"targets":choices(self.peer,&self.stop)?.1}));
        }
        let p = &req.params;
        let id = p["operationId"]
            .as_str()
            .filter(|s| native::domain::valid_id(s))
            .ok_or(INVALID)?;
        let path = self.root.join(format!("agent-{id}.json"));
        if !matches!(op, Operation::Run) {
            let row: Value =
                serde_json::from_slice(&storage::read(&path, 2 * 1024 * 1024).map_err(|_| IO)?)
                    .map_err(|_| IO)?;
            if row["scope"] != self.scope || row["id"] != id {
                return Err(IO.into());
            }
            return match op {
                Operation::Status => Ok(status(&row)),
                Operation::Result if row["state"] == "completed" => Ok(json!({"text":row["text"]})),
                _ => Err("任务没有已确认的最终结果。".into()),
            };
        }
        if path.try_exists().map_err(|_| IO)? {
            return Err("任务已登记，请查询原任务。".into());
        }
        let budget = &p["budget"];
        let rounds = budget["rounds"]
            .as_u64()
            .filter(|v| (1..=8).contains(v))
            .ok_or(INVALID)?;
        let limit = |key: &str| {
            budget[key]
                .as_u64()
                .filter(|v| (1..=262144).contains(v))
                .ok_or(INVALID)
        };
        let (input, output) = (limit("inputBytes")?, limit("outputBytes")?);
        let steps = p["steps"]
            .as_array()
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= rounds as usize
                    && v.iter()
                        .all(|s| s.as_str().is_some_and(|s| !s.trim().is_empty()))
            })
            .ok_or(INVALID)?;
        let (api, available) = choices(self.peer, &self.stop)?;
        let choice = available
            .iter()
            .find(|c| **c == p["choice"])
            .ok_or(MISSING)?;
        let cancel = self.stop.clone();
        let task = self.client.admit(
            id,
            Description::new("独立分析", "多轮文本分析"),
            &self.stop,
            Duration::from_secs(2),
            move |event| {
                if event == Control::Stop {
                    cancel.store(true, Ordering::Release);
                }
            },
        )?;
        let mut row = json!({"scope":self.scope,"id":id,"state":"started","rounds":0,"inputBytes":0,"outputBytes":0});
        let result = (|| -> Result<(), String> {
            // 先独占登记，进程意外退出也不能把未确认的模型调用再发一次。
            std::fs::File::create_new(&path).map_err(|_| IO)?;
            let mut messages = Vec::new();
            let mut used = 0;
            let mut received = 0;
            for (index, step) in steps.iter().enumerate() {
                if self.stop.load(Ordering::Acquire) {
                    row["state"] = json!("stopped");
                    break;
                }
                messages.push(json!({"role":"user","text":step}));
                let size: u64 = messages
                    .iter()
                    .map(|m| m["text"].as_str().unwrap().len() as u64)
                    .sum();
                if used + size > input || received >= output {
                    row["state"] = json!("limited");
                    break;
                }
                used += size;
                let attempt = uuid::Uuid::new_v4().to_string();
                row["rounds"] = json!(index + 1);
                row["inputBytes"] = json!(used);
                row["attempt"] = json!(attempt);
                row["state"] = json!("unknown");
                save(&path, &row)?;
                task.update(Progress {
                    stage: Some("模型分析"),
                    step: Some(index as u64 + 1),
                    ..Default::default()
                });
                let turn=api.call("generate",json!({"target":choice["target"],"messages":messages,"operationId":attempt}),&self.stop).map_err(|_|UNKNOWN)?;
                let answer = turn["text"].as_str().ok_or(UNKNOWN)?;
                received += answer.len() as u64;
                row["outputBytes"] = json!(received);
                if !turn["calls"].as_array().is_some_and(Vec::is_empty) {
                    row["state"] = json!("unsupported");
                    break;
                }
                if received > output {
                    row["state"] = json!("limited");
                    break;
                }
                if self.stop.load(Ordering::Acquire) {
                    row["state"] = json!("stopped");
                    break;
                }
                messages.push(json!({"role":"assistant","text":answer}));
                row["text"] = json!(answer);
                row["state"] = json!(if index + 1 == steps.len() {
                    "completed"
                } else {
                    "partial"
                });
                save(&path, &row)?;
            }
            if row["state"] != "completed" {
                save(&path, &row)?;
            }
            Ok(())
        })();
        let outcome = if result.is_ok() && row["state"] == "completed" {
            Outcome::Success
        } else if self.stop.load(Ordering::Acquire) {
            Outcome::Stopped
        } else {
            Outcome::Error
        };
        task.finish(
            outcome,
            if result.is_err() {
                "请核对原任务结果"
            } else {
                ""
            },
        );
        result.map(|_| status(&row))
    }
}
fn main() -> Result<(), String> {
    let ctx = native::connect_registered(
        "agent",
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
            client,
            root: root.clone(),
            peer,
            scope,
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
            host::reply(&host::Proxy, &epoch, id, Err("任务服务繁忙。".into()));
        }
    });
    let _ = rx.recv();
    Ok(())
}
