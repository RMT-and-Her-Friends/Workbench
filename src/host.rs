use rmt_workbench::{
    Fault, Result,
    client::{self, Assets},
    session::Session,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::mpsc::Receiver;
use tao::event_loop::EventLoopProxy;

#[derive(Debug)]
pub enum Event {
    Window(crate::chrome::Action),
    Tray(crate::tray::Action),
    Reply(String),
    Restored(String),
    Closing(bool),
    Exit,
}

#[derive(Deserialize)]
struct Request {
    epoch: String,
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Reply {
    Success { id: u64, value: Value },
    Failure { id: u64, error: Fault },
}

pub fn failure(message: &str, code: &'static str) -> String {
    let parsed = serde_json::from_str::<Value>(message).unwrap_or_default();
    let id = serde_json::from_str::<Value>(message)
        .ok()
        .and_then(|v| v["id"].as_u64())
        .unwrap_or_default();
    serde_json::json!({"id":id,"epoch":parsed["epoch"],"error":Fault::from(code)}).to_string()
}

fn handle(session: &mut Session, paused: bool, request: Request) -> Result<Value> {
    match request.method.as_str() {
        "start" => {
            let mut state = session.start()?;
            state["window"] = serde_json::json!({"resizeEdges":!cfg!(target_os="macos"),"number":session.number,"packagesPaused":paused,"surfaceBase":rmt_workbench::platform::surface_base()});
            return Ok(state);
        }
        "settings" => return session.reload_settings(),
        "snapshots" => session.save_snapshots(request.params)?,
        "persist" => session.persist(request.params)?,
        "configure" => session.configure(request.params)?,
        _ => return Err("invalid".into()),
    }
    Ok(Value::Null)
}

// One ordered state writer. Window actions go directly to the UI event loop.
pub fn serve(
    mut session: Session,
    assets: Assets,
    paused: bool,
    rx: Receiver<String>,
    proxy: EventLoopProxy<Event>,
) {
    let mut worker = None;
    let mut current = String::new();
    for message in rx {
        let Ok(request) = serde_json::from_str::<Request>(&message) else {
            let _ = proxy.send_event(Event::Reply(failure(&message, "invalid")));
            continue;
        };
        let id = request.id;
        if request.method == "start" && current != request.epoch {
            current = request.epoch.clone();
            let sender = proxy.clone();
            let epoch = current.clone();
            assets.clear();
            worker = Some(client::start(
                session.root.clone(),
                paused,
                assets.clone(),
                std::sync::Arc::new(move |mut v| {
                    v["epoch"] = Value::String(epoch.clone());
                    let _ = sender.send_event(Event::Reply(v.to_string()));
                }),
            ));
        }
        let Some(worker) = worker.as_ref().filter(|_| current == request.epoch) else {
            continue;
        };
        if !matches!(
            request.method.as_str(),
            "start" | "settings" | "persist" | "snapshots" | "configure"
        ) {
            if worker
                .try_send(client::Request {
                    id,
                    method: request.method,
                    params: request.params,
                })
                .is_err()
            {
                let _ = proxy.send_event(Event::Reply(failure(&message, "stateBusy")));
            }
            continue;
        }
        let reply = match handle(&mut session, paused, request) {
            Ok(value) => Reply::Success { id, value },
            Err(error) => Reply::Failure { id, error },
        };
        let mut value = serde_json::to_value(reply).unwrap();
        value["epoch"] = Value::String(current.clone());
        if proxy.send_event(Event::Reply(value.to_string())).is_err() {
            break;
        }
    }
    let _ = proxy.send_event(Event::Exit);
}
