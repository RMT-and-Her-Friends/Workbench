use serde::Deserialize;
use serde_json::{Value, json};
use tao::event_loop::EventLoopProxy;
#[cfg(test)]
#[path = "../packs/macro-service/inbox.rs"]
pub(crate) mod executor_inbox;
pub(crate) mod inbox;
#[cfg(test)]
#[path = "../packs/macro-service/receipts.rs"]
mod receipts;
mod tasks;
mod workbench;
use tokio::sync::oneshot;
pub(crate) use workbench::serve;

#[derive(Debug)]
pub enum Event {
    Window(crate::chrome::Action),
    CloseWindow,
    Review(String, crate::review::Plan),
    Reviewed(u64, bool),
    #[cfg(windows)]
    Surface(String),
    #[cfg(windows)]
    TaskWindows(Vec<Value>),
    #[cfg(windows)]
    SurfaceMessage(String, String),
    ServiceTask(crate::services::Report),
    PluginTask(crate::mcp::tasks::Report),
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

#[derive(Deserialize, serde::Serialize)]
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
            let code = "requestFailed";
            json!({"error":{"code":code,"detail":detail}, "epoch":epoch, "id":id})
        }
    }
}
