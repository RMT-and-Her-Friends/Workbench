pub use rmt_protocol::{Request, failure};
use serde_json::{Value, json};
use tao::event_loop::EventLoopProxy;
#[cfg(test)]
mod headless;
pub(crate) mod inbox;
mod tasks;
mod workbench;
use tokio::sync::oneshot;
pub(crate) use workbench::serve;

#[derive(Debug)]
pub enum Event {
    Window(crate::chrome::Action),
    CloseWindow,
    Review(u64, String, crate::review::Plan),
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

pub(crate) type Proxy = EventLoopProxy<Event>;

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
