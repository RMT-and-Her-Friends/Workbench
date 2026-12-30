//! Independent native implementation of the same relay contract as the
//! Node.js conformance fixture. No data root, window or ambient tool access.
use rmt_service_sdk::{connect_registered, emit, listen_cancellable, mcp::Delegation};
use serde_json::{Value, json};
use std::sync::{atomic::Ordering, mpsc};

fn main() -> Result<(), String> {
    let settings: Value = serde_json::from_str(include_str!(
        "../../../conformance/fixtures/delegation.json"
    ))
    .map_err(|e| e.to_string())?;
    let manifest = json!({"extensions":{"local.rmt.workbench":settings["relay"]}});
    let context = connect_registered("relay", 1, &manifest.to_string(), &["save"], &[])?;
    if context.storage.is_some() || context.window.is_some() || !context.permissions.is_empty() {
        return Err("委托样本无需额外权限。".into());
    }
    let (tx, rx) = mpsc::sync_channel(8);
    listen_cancellable(move |frame, cancel| {
        let id = frame["id"].clone();
        if tx.try_send((frame, cancel)).is_err() {
            emit(json!({"id":id,"error":{"code":"busy","detail":"服务繁忙。"}}));
        }
    });
    // The SDK reader remains free to receive replies and cancellation.
    for (mut frame, cancel) in rx {
        let id = frame["id"].clone();
        if cancel.load(Ordering::Acquire) {
            continue;
        }
        let reply = match frame["method"].as_str() {
            Some("runtime.idle") => json!({"id":id,"value":true}),
            Some("relay.save") => {
                let permit = Delegation::take(&mut frame)?.ok_or("缺少本次委托。")?;
                if permit.execute().is_ok() {
                    json!({"id":id,"value":null})
                } else {
                    json!({"id":id,"error":{"code":"unresolved","detail":"请核对原操作。"}})
                }
            }
            _ => json!({"id":id,"error":{"code":"unsupported","detail":"未知方法。"}}),
        };
        if !cancel.load(Ordering::Acquire) && !emit(reply) {
            break;
        }
    }
    Ok(())
}
