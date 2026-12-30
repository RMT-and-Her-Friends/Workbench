use rmt_runtime::upgrade;
use rmt_service_sdk as native;
use rmt_tool_contract::policy as plugins;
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
use rmt_model_transport as ai_transport;
use std::sync::mpsc;
fn service_error_code(detail: &str) -> &'static str {
    match detail {
        ai_store::CONFLICT => "chatConflict",
        native::receipts::USED => "operationUsed",
        native::receipts::RECHECK => "writeUnknown",
        native::receipts::MISMATCH => "operationMismatch",
        _ => "ai",
    }
}
fn main() -> Result<(), String> {
    host::set_hooks(
        |event, data| {
            streams::observe(event, data);
            event != "ai.lifecycle"
        },
        service_error_code,
    );
    let context = native::connect_registered(
        "ai",
        1,
        include_str!("plugin.json"),
        ai::Operation::METHODS,
        &[],
    )?;
    let client = context.task_client();
    let storage = context.storage.ok_or("未提供服务存储")?;
    let (tx, rx) = mpsc::sync_channel(rmt_protocol::HOST_QUEUE);
    let mut inbox = inbox::Inbox::default();
    native::listen_cancellable(move |mut v, cancelled| {
        if v.get("control").is_some() {
            return;
        }

        let repair_owner = v["owner"].as_str().map(str::to_owned);
        let selected = native::skills::take(&mut v);
        let Ok(request) = serde_json::from_value::<host::Request>(v) else {
            return;
        };
        let id = request.id;
        let selected = match selected {
            Ok(skills) if skills.is_empty() || request.method == "ai.generate" => skills,
            _ => return reply(&Proxy, "runtime", id, Err("本次技能使用范围无效。".into())),
        };
        if let Some(result) = inbox.dispatch(&tx, request, repair_owner, cancelled, selected) {
            reply(&Proxy, "runtime", id, result)
        }
    });
    ai::serve(
        ai_store::Store::bound(&storage.directory, &storage.id),
        Arc::new(mcp::Registry),
        Proxy,
        rx,
        client,
    );
    Ok(())
}
