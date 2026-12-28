use serde::Deserialize;
use serde_json::{Value, json};
use tao::event_loop::EventLoopProxy;
pub(crate) mod inbox;
mod receipts;
mod workbench;
use tokio::sync::oneshot;
pub(crate) use workbench::serve;

#[derive(Debug)]
pub enum Event {
    Window(crate::chrome::Action),
    CloseWindow,
    #[cfg(windows)]
    Tray(crate::tray::Action),
    #[cfg(windows)]
    FilePicker(String, u64, bool),
    Reply(String),
    Activate(oneshot::Sender<()>),
    Closing(bool),
    CheckInterface,
    Exit,
}

pub fn failure(message: &str, code: &'static str) -> String {
    // A rejected IPC request can contain chat history or credentials. Only
    // deserialize the two fields needed to route the failure to its caller.
    #[derive(Default, Deserialize)]
    struct Envelope {
        epoch: String,
        id: u64,
    }

    let Envelope { epoch, id } = serde_json::from_str(message).unwrap_or_default();
    json!({"epoch":epoch,"id":id,"error":{"code":code}}).to_string()
}
pub(crate) type Proxy = EventLoopProxy<Event>;

#[derive(Deserialize)]
pub(crate) struct Request {
    pub epoch: String,
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

pub(crate) fn send(proxy: &Proxy, value: Value) -> bool {
    proxy.send_event(Event::Reply(value.to_string())).is_ok()
}

pub(crate) fn reply(proxy: &Proxy, epoch: &str, id: u64, result: Result<Value, String>) {
    send(proxy, response(epoch, id, result));
}

fn response(epoch: &str, id: u64, result: Result<Value, String>) -> Value {
    match result {
        Ok(value) => json!({"value":value, "epoch":epoch, "id":id}),
        Err(detail) => {
            let code = if detail == crate::macros::CONFLICT {
                "macroConflict"
            } else {
                "ai"
            };
            json!({"error":{"code":code,"detail":detail}, "epoch":epoch, "id":id})
        }
    }
}
