//! Callers supply metadata only. Discard the whole string on credential
//! markers rather than guessing where a potentially quoted secret ends.
use serde_json::{Map, Value};

const HIDDEN: &str = "[已隐藏]";

fn secret(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase().replace(['-', '_', ' '], "");
    // Keep recognizing short ASCII labels adjacent to a localized prefix,
    // e.g. “用户PIN”, without matching ordinary words such as “monkey”.
    matches!(
        normalized.rsplit(|c: char| !c.is_ascii()).next(),
        Some("key" | "auth" | "credential" | "credentials" | "pwd" | "pin")
    ) || [
        "apikey",
        "accesskey",
        "privatekey",
        "password",
        "passwd",
        "authorization",
        "cookie",
        "secret",
        "token",
        "密码",
        "密钥",
        "口令",
        "验证码",
        "令牌",
    ]
    .iter()
    .any(|word| normalized.ends_with(word))
}

pub(super) fn text(value: &str, limit: usize) -> String {
    let truncated = value.len() > limit;
    let value = &value[..value.floor_char_boundary(limit.min(value.len()))];
    let lower = value.to_ascii_lowercase();
    if lower.contains("bearer")
        || lower
            .match_indices("sk-")
            .any(|(i, _)| i == 0 || !lower.as_bytes()[i - 1].is_ascii_alphanumeric())
        || lower.contains("basic ")
        || lower
            .split("://")
            .skip(1)
            .any(|url| truncated || url.contains(['@', '?', '#']))
        || lower.match_indices(['=', ':', '：', '＝']).any(|(i, _)| {
            let key = lower[..i]
                .trim_end_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | '”' | '’' | '」')
                })
                .rsplit(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                .next()
                .unwrap_or("");
            secret(key)
        })
    {
        return HIDDEN.into();
    }
    value.to_string()
}

pub(super) fn detail(value: &Value) -> Value {
    fn copy(value: &Value, depth: usize, remaining: &mut usize) -> Value {
        if *remaining == 0 {
            return Value::Null;
        }
        *remaining -= 1;
        if depth == 0 {
            return Value::Null;
        }
        match value {
            Value::String(s) => Value::String(text(s, 512)),
            Value::Array(values) => {
                let mut list = Vec::new();
                for item in values {
                    if *remaining == 0 {
                        break;
                    }
                    list.push(copy(item, depth - 1, remaining));
                }
                Value::Array(list)
            }
            Value::Object(values) => {
                let mut map = Map::new();
                let hide_value = values
                    .get("variable")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.split('.').any(secret));
                for (key, item) in values {
                    if *remaining == 0 {
                        break;
                    }
                    if key.len() > 96 || secret(key) || (hide_value && key == "value") {
                        *remaining -= 1;
                        map.insert(text(key, 96), Value::String(HIDDEN.into()));
                    } else {
                        map.insert(text(key, 96), copy(item, depth - 1, remaining));
                    }
                }
                Value::Object(map)
            }
            other => other.clone(),
        }
    }
    let result = copy(value, 5, &mut 48);
    if result.to_string().len() > 4096 {
        Value::String("[元数据过长，已省略]".into())
    } else {
        result
    }
}
