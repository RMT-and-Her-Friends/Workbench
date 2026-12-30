//! Stateless, one-shot inference. Callers select a pinned target, supply
//! the entire context and interpret any proposed calls themselves.
use crate::profiles::Target;
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

use base64::prelude::*;
use rmt_protocol::domain::valid_id;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
pub(super) const INVALID: &str = "请核对消息、模型能力、图片及工具描述。";
pub(super) const CANCELLED: &str = "本次生成已取消。";
fn require(condition: bool) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(INVALID.into())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Inference {
    pub operation_id: String,
    pub target: Target,
    pub stream: Option<String>,
    messages: Vec<Message>,
    #[serde(default)]
    tools: Vec<Tool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Message {
    role: String,
    text: String,
    #[serde(default)]
    images: Vec<String>,
    #[serde(default)]
    calls: Vec<Call>,
    call_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    name: String,
    description: String,
    parameters: Value,
}

pub(super) struct Payload {
    messages: Vec<Value>,
    tools: Vec<Value>,
}
fn name(s: &str, limit: usize, extra: &str) -> bool {
    (1..=limit).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.as_bytes().contains(&b))
}

impl Inference {
    pub fn parse(value: Value) -> Result<Self, String> {
        let req: Self = serde_json::from_value(value).map_err(|_| INVALID)?;
        require(
            valid_id(&req.operation_id)
                && req
                    .stream
                    .as_deref()
                    .is_none_or(|s| valid_id(s) && s != req.operation_id)
                && (1..=512).contains(&req.messages.len())
                && req.tools.len() <= 128
                && (req.tools.is_empty() || req.target.tools),
        )?;
        let mut names = HashSet::new();
        for t in &req.tools {
            require(
                name(&t.name, 64, "-_")
                    && names.insert(&t.name)
                    && t.description.len() <= 8192
                    && t.parameters.is_object()
                    && serde_json::to_vec(&t.parameters).is_ok_and(|a| a.len() <= 256 * 1024),
            )?;
        }
        let mut pending = HashSet::new();
        let mut bytes = 0;
        let mut count = 0;
        for m in &req.messages {
            bytes += m.text.len();
            count += m.images.len();
            require(
                bytes <= 4 * 1024 * 1024
                    && count <= 16
                    && (m.images.is_empty() || req.target.images && m.role == "user")
                    && (m.calls.is_empty() || req.target.tools && m.role == "assistant")
                    && m.calls.len() <= 8
                    && (m.call_id.is_some() == (m.role == "tool")),
            )?;
            match m.role.as_str() {
                "tool" => require(pending.remove(m.call_id.as_deref().ok_or(INVALID)?))?,
                "user" | "system" | "assistant" => require(pending.is_empty())?,
                _ => return Err(INVALID.into()),
            }
            for c in &m.calls {
                require(
                    name(&c.id, 256, "-_.:")
                        && name(&c.name, 64, "-_")
                        && pending.insert(c.id.as_str())
                        && (1..=256 * 1024).contains(&c.arguments.len()),
                )?;
            }
        }
        require(pending.is_empty())?;
        Ok(req)
    }
    pub fn prepare(self, stop: &AtomicBool) -> Result<Payload, String> {
        let mut bytes = 0;
        let mut messages = Vec::with_capacity(self.messages.len());
        for m in self.messages {
            if stop.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            let mut msg = json!({"role":m.role,"content":m.text});
            if let Some(id) = m.call_id {
                msg["tool_call_id"] = json!(id)
            }
            if !m.images.is_empty() {
                let mut parts = vec![json!({"type":"text","text":m.text})];
                for image in m.images {
                    let url = clean_image(&image, stop)?;
                    bytes += url.len();
                    require(bytes <= 6 * 1024 * 1024)?;
                    parts.push(json!({"type":"image_url","image_url":{"url":url}}));
                }
                msg["content"] = Value::Array(parts);
            }
            if !m.calls.is_empty() {
                msg["tool_calls"]=Value::Array(m.calls.into_iter().map(|c|json!({
                    "type":"function","id":c.id,"function":{"name":c.name,"arguments":c.arguments}
                })).collect());
            }
            messages.push(msg);
        }
        let tools = self
            .tools
            .into_iter()
            .map(|t| json!({"type":"function","function":t}))
            .collect();
        Ok(Payload { messages, tools })
    }
}

fn clean_image(value: &str, stop: &AtomicBool) -> Result<String, String> {
    const PREFIX: &str = "data:image/png;base64,";
    let bytes = value
        .strip_prefix(PREFIX)
        .filter(|s| s.len() <= 4 * 1024 * 1024)
        .and_then(|s| BASE64_STANDARD.decode(s).ok())
        .filter(|png| png.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82"))
        .ok_or(INVALID)?;
    let rgba = rmt_image::decode_png(&bytes, stop).map_err(|_| INVALID)?;
    let clean = rgba.clean_png(stop).map_err(|_| INVALID)?;
    Ok(format!("{PREFIX}{}", BASE64_STANDARD.encode(clean)))
}

impl Payload {
    pub fn send(
        self,
        target: &Target,
        key: &str,
        stop: Arc<AtomicBool>,
        emit: impl FnMut(&str) -> bool,
    ) -> Result<Value, String> {
        let turn = rmt_model_transport::chat_cancellable(
            &target.base,
            key,
            &target.model,
            &self.messages,
            &self.tools,
            stop,
            emit,
        )?;
        let calls: Vec<_> = turn
            .calls
            .into_iter()
            .map(|c| json!({"id":c.id,"name":c.name,"arguments":c.arguments}))
            .collect();
        if calls.iter().any(|c| {
            !self
                .tools
                .iter()
                .any(|t| t["function"]["name"] == c["name"])
        }) {
            return Err("模型返回了本次未提供的工具名称。".into());
        }
        Ok(json!({"text":turn.content,"calls":calls}))
    }
}
