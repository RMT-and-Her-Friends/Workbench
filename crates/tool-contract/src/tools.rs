//! Wire constraints shared by the broker and tool callers.
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use serde_json::{Map, Value};
use std::fmt;

pub const MAX_WIRE_ARGUMENTS: usize = 224 * 1024;
pub const BAD: &str = "工具参数格式不正确。";

pub fn check_argument_size(name: &str, arguments: &str) -> Result<(), String> {
    let limit = crate::policy::argument_limit(name);
    if arguments.len() > limit {
        return Err(format!(
            "单次工具参数合计最多 {} KiB（UTF-8 JSON），请缩小范围或分批处理。",
            limit / 1024
        ));
    }
    Ok(())
}

// Reject duplicate target fields before canonicalizing arguments for MCP.
struct Arguments(Map<String, Value>);
impl<'de> Deserialize<'de> for Arguments {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Arguments;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Arguments, A::Error> {
                let mut args = Map::new();
                while let Some((key, value)) = input.next_entry::<String, Value>()? {
                    if args.insert(key, value).is_some() {
                        return Err(A::Error::custom(BAD));
                    }
                }
                Ok(Arguments(args))
            }
        }
        de.deserialize_map(Object)
    }
}

pub fn check_fields(
    schema: &Value,
    args: &Map<String, Value>,
    supplied_at_runtime: Option<&str>,
) -> Result<(), String> {
    if let Some(required) = schema["required"].as_array() {
        for key in required {
            let name = key.as_str().ok_or(BAD)?;
            if Some(name) != supplied_at_runtime && !args.contains_key(name) {
                return Err(BAD.into());
            }
        }
    }
    if schema["additionalProperties"] == false
        && schema["patternProperties"].is_null()
        && args.keys().any(|k| schema["properties"].get(k).is_none())
    {
        return Err(BAD.into());
    }
    Ok(())
}

pub fn invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
}

pub fn parse(arguments: &str) -> Result<Map<String, Value>, String> {
    let Arguments(args) = serde_json::from_str(arguments).map_err(|_| BAD)?;
    Ok(args)
}

/// The view supplies a decoded object. Keep unprintable characters out
/// of the confirmation, and validate the final wire size.
pub fn check_view(spec: &Value, args: &Map<String, Value>) -> Result<(), String> {
    let wire = serde_json::to_string(args).map_err(|_| BAD)?;
    check_argument_size(spec["name"].as_str().ok_or(BAD)?, &wire)?;
    check_fields(&spec["parameters"], args, None)?;
    if spec["group"] != "external"
        || ["server", "rawName"].iter().any(|k| {
            spec[*k]
                .as_str()
                .is_none_or(|v| v.is_empty() || v.chars().any(|c| c.is_control() || invisible(c)))
        })
        || wire.chars().any(|c| invisible(c) || c.is_control())
    {
        return Err(BAD.into());
    }
    Ok(())
}
