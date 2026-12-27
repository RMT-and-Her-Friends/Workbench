use serde::Deserialize;
use serde_json::json;
use tokio::sync::oneshot;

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
