use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Clone)]
pub struct Proxy;
pub static EVENTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub fn send(_proxy: &Proxy, value: Value) -> bool {
    if let Some(event) = value["event"].as_str() {
        let _lock = EVENTS.lock().unwrap();
        crate::tasks::observe(event, &value["data"]);
        if event.ends_with(".lifecycle") {
            return true;
        }
        return super::emit(value);
    }
    super::emit(value)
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
#[derive(Deserialize, serde::Serialize)]
pub(crate) struct Request {
    pub epoch: String,
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

pub(crate) fn reply(proxy: &Proxy, epoch: &str, id: u64, result: Result<Value, String>) {
    send(proxy, response(epoch, id, result));
}

pub(crate) fn response(epoch: &str, id: u64, result: Result<Value, String>) -> Value {
    match result {
        Ok(value) => json!({"value":value, "epoch":epoch, "id":id}),
        Err(detail) => {
            let code = crate::service_error_code(&detail);
            json!({"error":{"code":code,"detail":detail}, "epoch":epoch, "id":id})
        }
    }
}
