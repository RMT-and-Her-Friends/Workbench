//! 从本次服务调用的绑定取得可供确认的模型选择，不缓存凭据或连接。
use rmt_service_sdk::services::{Service, Services};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
pub const MISSING: &str = "无法核对所选模型，请重新选择。";

pub fn choices(peer: Option<Services>, stop: &AtomicBool) -> Result<(Service, Vec<Value>), String> {
    let api = peer
        .ok_or(MISSING)?
        .discover("model", 1, stop)
        .map_err(|_| MISSING)?
        .ok_or(MISSING)?;
    let r = api.reference();
    let response = api.call("targets", json!({}), stop).map_err(|_| MISSING)?;
    let choices=response["targets"].as_array().ok_or(MISSING)?.iter().map(|row|json!({
        "provider":r.plugin,"stamp":r.stamp,"activation":r.activation,"instance":r.instance,"target":row["target"]
    })).collect();
    Ok((api, choices))
}
