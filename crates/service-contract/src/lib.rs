//! Shared by manifest validation, protocol negotiation and native services.
//! Registration describes a dispatch table. Only the host grants access.
mod shape;
mod task;
use rmt_protocol::domain::valid_tool_id;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use shape::check;
use std::collections::BTreeSet;
pub use task::{TaskRole, supports_handover, task_role};

const INVALID: &str = "服务契约标识、注册方法或数据结构无效。";
const MAX_METHODS: usize = 512;
/// A publisher identifies the namespace of a contract. It authenticates
/// neither an installed package nor its right to execute a method.
pub fn valid_reference(publisher: &str, id: &str) -> bool {
    (1..=128).contains(&publisher.len())
        && publisher.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        && valid_id(id)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-./".contains(&c))
}

pub fn validate(contract: &Value) -> Result<(), String> {
    if let Some(publisher) = contract.get("publisher")
        && !publisher
            .as_str()
            .zip(contract["contractId"].as_str())
            .is_some_and(|(p, id)| valid_reference(p, id))
    {
        return Err(INVALID.into());
    }
    if let Some(drain) = contract.get("drain")
        && (!drain.is_boolean() || !contract["contractId"].is_string())
    {
        return Err("停用等待须绑定可协商的服务契约。".into());
    }
    task::validate(contract)?;
    // Legacy manifests have no negotiated schema vocabulary.
    let Some(id) = contract.get("contractId") else {
        return Ok(());
    };
    if !id.as_str().is_some_and(valid_id) {
        return Err(INVALID.into());
    }
    let operations = contract["operations"]
        .as_object()
        .filter(|m| !m.is_empty() && m.len() <= MAX_METHODS)
        .ok_or(INVALID)?;
    for (name, rule) in operations {
        // The old owner probe identifies its target by a bare service name.
        // A published contract must never consult a legacy singleton this way.
        if contract.get("publisher").is_some() && rule.get("runAuthority").is_some() {
            return Err(format!("方法 {name} 不能按旧服务名查询运行归属。"));
        }
        if !valid_tool_id(name)
            || !rule.is_object()
            || rule.get("optional").is_some_and(|v| !v.is_boolean())
        {
            return Err(INVALID.into());
        }
        for key in ["params", "result"] {
            if rule.get(key).is_some_and(|s| !shape::valid(s, 0)) {
                return Err(format!("方法 {name} 的 {key} 结构无效。"));
            }
        }
    }
    if let Some(events) = contract.get("events") {
        let map = events.as_object().ok_or(INVALID)?;
        if map.len() > MAX_METHODS
            || !map
                .iter()
                .all(|(name, s)| valid_tool_id(name) && shape::valid(s, 0))
        {
            return Err("服务事件结构无效。".into());
        }
    }
    Ok(())
}

// Only wire-relevant fields participate, never presentation labels,
// executable paths, build versions or the local startup policy. Every array
// in this subset is an unordered set of ASCII names or shape alternatives.
fn normalize(value: &mut Value) {
    match value {
        Value::Object(map) => map.values_mut().for_each(normalize),
        Value::Array(items) => {
            items.iter_mut().for_each(normalize);
            items.sort_by_cached_key(Value::to_string);
        }
        _ => (),
    }
}

pub fn digest(contract: &Value) -> String {
    // An alias on a delegated method is part of an exact client binding.
    // Direct services keep the older digest when local grants change.
    let delegated = contract["operations"].as_object().is_some_and(|methods| {
        methods
            .values()
            .any(|rule| rule.get("delegation").is_some() || rule["skills"].get("toolSet").is_some())
    });
    let mut wire = contract.clone();
    if let Some(fields) = wire.as_object_mut() {
        fields.retain(|key, _| {
            (delegated && key == "toolSets")
                || matches!(
                    key.as_str(),
                    "contractId"
                        | "publisher"
                        | "requires"
                        | "initializer"
                        | "resume"
                        | "quiesce"
                        | "drain"
                        | "operations"
                        | "events"
                )
        });
    }
    if let Some(ops) = wire["operations"].as_object_mut() {
        for rule in ops.values_mut() {
            if let Some(fields) = rule.as_object_mut() {
                fields.retain(|key, _| {
                    matches!(
                        key.as_str(),
                        "optional"
                            | "params"
                            | "result"
                            | "requires"
                            | "write"
                            | "receipt"
                            | "picker"
                            | "approval"
                            | "runAuthority"
                            | "delegation"
                            | "skills"
                            | "task"
                    )
                });
            }
        }
    }
    wire.sort_all_objects();
    normalize(&mut wire);
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(wire.to_string().as_bytes()) {
        write!(hex, "{b:02x}").unwrap();
    }
    hex
}

pub fn registration(contract: &Value, methods: &[&str], hooks: &[&str]) -> Result<Value, String> {
    validate(contract)?;
    if !contract["contractId"].is_string() {
        return Err(INVALID.into());
    }
    Ok(
        json!({"api":1,"contractId":contract["contractId"],"digest":digest(contract),
         "methods":methods,"hooks":hooks}),
    )
}

#[derive(Debug)]
pub struct Registration {
    // None indicates that only the legacy manifest can be checked.
    methods: Option<BTreeSet<String>>,
}
impl Registration {
    pub fn verified(&self) -> bool {
        self.methods.is_some()
    }
    pub fn supports(&self, operation: &str, rule: &Value) -> bool {
        if rule["picker"].is_string() {
            return cfg!(windows);
        }
        self.methods
            .as_ref()
            .is_none_or(|methods| methods.contains(operation))
    }
}
fn names(value: &Value) -> Result<BTreeSet<String>, String> {
    let mut seen = BTreeSet::new();
    for item in value
        .as_array()
        .filter(|arr| arr.len() <= MAX_METHODS)
        .ok_or(INVALID)?
    {
        let name = item.as_str().filter(|s| valid_tool_id(s)).ok_or(INVALID)?;
        if !seen.insert(name.into()) {
            return Err("服务重复注册方法。".into());
        }
    }
    Ok(seen)
}

pub fn negotiate(
    service: &str,
    version: u64,
    contract: &Value,
    ready: &Value,
) -> Result<Registration, String> {
    if ready["op"] != "ready" || ready["api"] != 1 || ready["service"] != service {
        return Err("服务握手标识或传输协议不符。".into());
    }
    let required = contract.get("contractId").is_some();
    if (required || ready.get("version").is_some()) && ready["version"] != version {
        return Err(format!("服务 {service} 实现未确认所需主版本 v{version}。"));
    }
    if !required {
        return Ok(Registration { methods: None });
    }
    let reported = &ready["registration"];
    if reported["api"] != 1 || reported["contractId"] != contract["contractId"] {
        return Err("服务未按清单确认契约标识，请更新提供方及服务 SDK。".into());
    }
    if reported["digest"] != digest(contract) {
        return Err("服务实现与清单的契约摘要不一致。".into());
    }
    let methods = names(&reported["methods"])?;
    let hooks = names(&reported["hooks"])?;
    for key in ["resume", "quiesce", "drain"] {
        if contract[key] == true && !hooks.contains(key) {
            return Err(format!("服务缺少已声明的生命周期方法 runtime.{key}。"));
        }
    }
    let operations = contract["operations"].as_object().ok_or(INVALID)?;
    for (name, rule) in operations {
        if rule["picker"].is_string() {
            if methods.contains(name) {
                return Err(format!("方法 {name} 由宿主提供，不能在进程注册。"));
            }
        } else if rule["optional"] != true && !methods.contains(name) {
            return Err(format!("未注册必需方法 {service}.{name}。"));
        }
    }
    if methods.iter().any(|name| !operations.contains_key(name)) {
        return Err("服务注册了清单未声明的方法。".into());
    }
    Ok(Registration {
        methods: Some(methods),
    })
}

#[cfg(test)]
mod tests;
