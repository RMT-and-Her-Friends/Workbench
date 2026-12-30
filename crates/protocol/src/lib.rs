//! Transport-neutral request and tool types shared by the host and service SDK.
use serde::Deserialize;
use serde_json::{Value, json};
pub mod domain;
pub mod tasks;
pub mod trace;

pub const HOST_QUEUE: usize = 32;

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
#[derive(Clone, Deserialize, serde::Serialize)]
pub struct Request {
    pub epoch: String,
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}
