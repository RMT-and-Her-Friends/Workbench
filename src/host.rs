pub use rmt_protocol::{Request, failure};
use serde_json::{Value, json};
use tao::event_loop::EventLoopProxy;
pub(crate) mod commands;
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
    Reviewed(u64, crate::review::Choice),
    #[cfg(windows)]
    Surface(String),
    #[cfg(windows)]
    TaskWindows(Vec<Value>),
    #[cfg(windows)]
    SurfaceMessage(String, String),
    TasksChanged,
    #[cfg(windows)]
    Tray(crate::tray::Action),
    #[cfg(windows)]
    FilePicker(String, u64, bool),
    Reply(String),
    Activate(oneshot::Sender<()>),
    Closing(bool),
    CheckInterface,
    ReloadInterface,
    Exit,
}

pub(crate) type Proxy = EventLoopProxy<Event>;

#[derive(Clone, Default)]
pub(crate) struct Runtime {
    gateway: std::sync::Arc<std::sync::OnceLock<crate::services::Gateway>>,
    recovery_reviews: crate::services::RecoveryReviews,
    prepared_reviews: crate::services::PreparedReviews,
    tasks: tasks::Registry,
}

impl Runtime {
    pub fn open(root: &std::path::Path, proxy: Proxy) -> Self {
        Self {
            gateway: Default::default(),
            recovery_reviews: Default::default(),
            prepared_reviews: Default::default(),
            tasks: tasks::Registry::open(root, move || {
                let _ = proxy.send_event(Event::TasksChanged);
            }),
        }
    }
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
