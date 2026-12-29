//! Read-only support for already installed v1.3.0 service binaries.
//! No new SDK client sends history to the host.
use super::{Registry, Value};

// The complete set previously allowed by model.environment. New services may
// narrow this grant, never inherit arbitrary names from the user's environment.
pub(super) const ENVIRONMENT: &[&str] = &["RMT_AI_BASE_URL", "RMT_AI_MODEL", "RMT_AI_API_KEY"];

pub(super) fn expand(registry: &Registry, mut messages: Value) -> Result<Value, String> {
    let Some(last) = messages.as_array_mut().ok_or("缺少消息")?.last_mut() else {
        return Ok(messages);
    };
    let text = last["content"].as_str().unwrap_or_default().trim_start();
    let cmd = text.split_whitespace().next().unwrap_or_default();
    if cmd.starts_with('/') && cmd.contains(':') && !cmd[1..].contains(['/', '\\']) {
        let body = registry.skill(cmd)?;
        last["content"] = Value::String(format!("用户指定技能 {cmd}\n{body}\n\n用户请求\n{text}"));
    }
    Ok(messages)
}
