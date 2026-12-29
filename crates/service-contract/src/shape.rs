//! The exact JSON Schema subset understood by the wire contract. Extra
//! payload fields are allowed. Unknown schema keywords are never ignored.
use rmt_protocol::domain::valid_tool_id;
use serde_json::Value;
use std::collections::HashSet;

fn unique_names(value: &Value, accepts: impl Fn(&str) -> bool) -> bool {
    let mut names = HashSet::new();
    value.as_array().is_some_and(|items| {
        !items.is_empty()
            && items.len() <= 128
            && items.iter().all(|v| {
                v.as_str()
                    .is_some_and(|s| valid_tool_id(s) && names.insert(s) && accepts(s))
            })
    })
}

pub(super) fn valid(schema: &Value, depth: usize) -> bool {
    let Some(fields) = schema.as_object().filter(|_| depth <= 12) else {
        return false;
    };
    let Some(kind @ ("object" | "array" | "integer" | "number" | "string" | "boolean" | "null")) =
        schema["type"].as_str()
    else {
        return false;
    };
    fields.iter().all(|(k, v)| match (kind, k.as_str()) {
        (_, "type") => true,
        ("object", "properties") => v.as_object().is_some_and(|map| {
            map.len() <= 128
                && map
                    .iter()
                    .all(|(key, shape)| valid_tool_id(key) && valid(shape, depth + 1))
        }),
        ("object", "required") => unique_names(v, |key| schema["properties"].get(key).is_some()),
        ("array", "items") => valid(v, depth + 1),
        ("string", "enum") => unique_names(v, |_| true),
        _ => false,
    })
}

/// Only return names from the validated schema. Never echo user payloads.
pub fn check(schema: &Value, value: &Value) -> Result<(), String> {
    if schema.is_null() {
        return Ok(());
    }
    let mismatch = || {
        format!(
            "预期类型为 {}",
            schema["type"].as_str().unwrap_or("unknown")
        )
    };
    match schema["type"].as_str() {
        Some("object") => {
            let obj = value.as_object().ok_or_else(mismatch)?;
            for name in schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !obj.contains_key(name) {
                    return Err(format!("缺少字段 {name}"));
                }
            }
            for (name, shape) in schema["properties"].as_object().into_iter().flatten() {
                if let Some(child) = obj.get(name) {
                    check(shape, child).map_err(|reason| format!("字段 {name} {reason}"))?;
                }
            }
        }
        Some("array") => {
            let items = value.as_array().ok_or_else(mismatch)?;
            if let Some(shape) = schema.get("items") {
                for item in items {
                    check(shape, item)?;
                }
            }
        }
        Some("string") if value.is_string() => {
            if schema["enum"]
                .as_array()
                .is_some_and(|arr| !arr.contains(value))
            {
                return Err("不属于声明的取值范围".into());
            }
        }
        Some("integer") if value.is_i64() || value.is_u64() => (),
        Some("number") if value.is_number() => (),
        Some("boolean") if value.is_boolean() => (),
        Some("null") if value.is_null() => (),
        _ => return Err(mismatch()),
    }
    Ok(())
}
