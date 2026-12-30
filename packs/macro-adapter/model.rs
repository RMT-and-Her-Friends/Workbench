//! One invocation, one selected model connection. No fallback to an address,
//! a default or an earlier selection if registration or availability changes.
use super::*;
use base64::prelude::*;
use rmt_macro_assistance::{Destination, Offer, require};
use rmt_service_sdk::services::{Reference, Service};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const BAD: &str = "无法核对模型服务提供的连接。";
pub(super) const STALE: &str = "模型、接收方或提供方已变化，请重新准备并确认。";
const MISSING: &str = "未选择可用的模型服务。";
const FAILED: &str = "生成未完成，请核对模型连接。";
const UNKNOWN: &str = "模型请求可能已发送，未收到完整建议。请核对后再决定是否重新发送。";
const COMMITTED: &str = "模型已生成，但本次建议未送达。再次发送可能产生新的费用。";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    connection: String,
    recipient: String,
    revision: String,
    base: String,
    model: String,
    images: bool,
    tools: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    label: String,
    target: Target,
    primary: bool,
}
pub(super) fn describe(
    purpose: Purpose,
    r: &Reference,
    entry: Value,
) -> Result<(Offer, Target), String> {
    let Entry {
        label,
        target,
        primary,
    } = serde_json::from_value(entry).map_err(|_| BAD)?;
    let identity = serde_json::to_vec(&(
        purpose,
        &r.plugin,
        &r.stamp,
        &r.activation,
        &r.instance,
        &target,
    ))
    .map_err(|_| BAD)?;
    let offer = Offer {
        id: BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&identity)),
        destination: Destination {
            provider: r.plugin.clone(),
            connection: target.connection.clone(),
            recipient: target.recipient.clone(),
            revision: target.revision.clone(),
            base: target.base.clone(),
            model: target.model.clone(),
            images: purpose != Purpose::Edit && target.images,
        },
        title: label,
        primary,
    };
    require(offer.valid(), BAD)?;
    Ok((offer, target))
}
struct Models {
    api: Service,
    options: Vec<(Offer, Target)>,
}
fn read(peer: Services, purpose: Purpose, stop: &AtomicBool) -> Result<Models, String> {
    let api = peer
        .discover("model", 1, stop)
        .map_err(|_| MISSING)?
        .ok_or(MISSING)?;
    let mut response = api.call("targets", json!({}), stop).map_err(|_| MISSING)?;
    let entries: Vec<Value> =
        serde_json::from_value(response["targets"].take()).map_err(|_| BAD)?;
    require(entries.len() <= 2048, BAD)?;
    let options = entries
        .into_iter()
        .map(|v| describe(purpose, api.reference(), v))
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = HashSet::new();
    require(options.iter().all(|(o, _)| seen.insert(&o.id)), BAD)?;
    Ok(Models { api, options })
}
pub(super) fn offers(peer: Services, purpose: Purpose, stop: &AtomicBool) -> Result<Value, String> {
    let offers: Vec<_> = read(peer, purpose, stop)?
        .options
        .into_iter()
        .map(|(o, _)| o)
        .collect();
    Ok(json!({"offers":offers}))
}

pub(super) fn suggest(
    peer: Services,
    selection: &str,
    id: &str,
    review: &Review,
    stop: &AtomicBool,
) -> Result<Value, String> {
    let Models { api, options } = read(peer, review.purpose(), stop)?;
    let (offer, target) = options
        .into_iter()
        .find(|(o, _)| o.id == selection)
        .ok_or(STALE)?;
    require(
        review.images().is_empty() || offer.destination.images,
        STALE,
    )?;
    let messages = prompt::messages(review)?;
    let params = json!({"operationId":id,"target":target,"messages":messages});
    let turn = match api.call("generate", params, stop) {
        Ok(value) => value,
        Err(error) if error.code == "notDispatched" => return Err(FAILED.into()),
        Err(error) if error.code == "connectionChanged" => return Err(STALE.into()),
        Err(_) => {
            let status = api.call("generationStatus", json!({"operationId":id}), stop);
            return Err(
                match status.as_ref().ok().and_then(|s| s["state"].as_str()) {
                    Some("committed") => COMMITTED,
                    Some("failed") => FAILED,
                    _ => UNKNOWN,
                }
                .into(),
            );
        }
    };
    let answer = prompt::answer(review, turn)?;
    // Even a well-formed answer is obsolete after a reconnect or key change.
    let after = read(peer, review.purpose(), stop)?;
    require(after.options.iter().any(|(o, _)| o.id == offer.id), STALE)?;
    Ok(answer)
}
