use rmt_runtime::upgrade;
use rmt_service_sdk as native;
use rmt_tool_contract::{policy as plugins, tools};
use rmt_tool_executor as tool_executor;
mod streams;
mod tasks;
use host::{Proxy, reply};
use native::{domain, host, journal, trace};
mod inbox;
mod mcp;

use std::sync::Arc;
mod ai;
mod ai_agent;
mod ai_store;
mod ai_transport;
use std::sync::mpsc;
fn service_error_code(_: &str) -> &'static str {
    "ai"
}
fn main() -> Result<(), String> {
    host::set_hooks(
        |event, data| {
            tasks::observe(event, data);
            event != "ai.lifecycle"
        },
        service_error_code,
    );
    let root = native::connect("ai")?;
    let (tx, rx) = mpsc::sync_channel(rmt_protocol::HOST_QUEUE);
    let mut inbox = inbox::Inbox::default();
    native::listen_cancellable(move |mut v, cancelled| {
        if v.get("control").is_some() {
            v = tasks::command(&v);
        }

        let repair_owner = v["owner"].as_str().map(str::to_owned);
        let Ok(request) = serde_json::from_value::<host::Request>(v) else {
            return;
        };
        let id = request.id;
        if let Some(result) = inbox.dispatch(&tx, request, repair_owner, cancelled) {
            reply(&Proxy, "runtime", id, result)
        }
    });
    ai::serve(root, Arc::new(mcp::Registry), Proxy, rx);
    Ok(())
}
