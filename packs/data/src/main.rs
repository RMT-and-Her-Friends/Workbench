//! Pure data transformations. Calls never read a file or keep a macro's variables.
mod array;
mod text;

use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_BYTES: usize = 64 * 1024;
const MAX_ITEMS: usize = 4096;
// Leave room for the result, JSON-RPC and worker envelopes.
const MAX_DEPTH: usize = 64;
const BAD_ARGS: &str = "请检查数据处理参数。";

fn main() {
    rmt_mcp_server::serve("rmt-data", env!("CARGO_PKG_VERSION"), catalog(), execute)
}

fn tool(
    name: &str,
    title: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    output_properties: Value,
) -> Value {
    let outputs: Vec<_> = output_properties.as_object().unwrap().keys().collect();
    json!({
        "name":name,"risk":"localRead","title":title,"description":description,
        "parameters":{"type":"object","additionalProperties":false,
            "properties":properties,"required":required},
        "outputSchema":{"type":"object","additionalProperties":false,
            "properties":output_properties,"required":outputs}
    })
}

fn catalog() -> Vec<Value> {
    let mut tools = text::catalog();
    tools.extend(array::catalog());
    tools.push(tool(
        "json_parse",
        "解析 JSON",
        "将 JSON 文本还原为数组、对象或单个值。可用 结果.value.字段 读取属性。",
        json!({"text":{"type":"string","title":"JSON 文本","minLength":1}}),
        &["text"],
        json!({"value":{"title":"解析结果"}}),
    ));
    tools.push(tool(
        "json_stringify", "生成 JSON", "把数组、对象或单个值转成 JSON 文本，可选择缩进排版。",
        json!({"value":{"title":"待转换的值","description":"可绑定变量，直接填写时使用 JSON 格式。"},
            "pretty":{"type":"boolean","title":"缩进排版","default":false}}),
        &["value"], json!({"text":{"title":"JSON 文本","type":"string"}}),
    ));
    tools
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parse {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stringify {
    value: Value,
    #[serde(default)]
    pretty: bool,
}

// JSON data may reach the WebView. Don't silently round a long numeric ID.
fn check_json(value: &Value) -> Result<(), String> {
    check_depth(value, 0)
}

fn check_depth(value: &Value, depth: usize) -> Result<(), String> {
    match value {
        Value::Array(_) | Value::Object(_) if depth >= MAX_DEPTH => {
            Err(format!("JSON 嵌套最多 {MAX_DEPTH} 层。"))
        }
        Value::Number(n) if n.as_f64().is_none_or(|n| n.abs() > 9_007_199_254_740_991.0) => {
            Err("数字超出安全范围，长编号请加双引号保存为文本。".into())
        }
        Value::Array(items) if items.len() > MAX_ITEMS => {
            Err(format!("每个数组最多 {MAX_ITEMS} 项。"))
        }
        Value::Array(items) => items.iter().try_for_each(|v| check_depth(v, depth + 1)),
        Value::Object(map) => map.values().try_for_each(|v| check_depth(v, depth + 1)),
        _ => Ok(()),
    }
}

fn execute(name: &str, args: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if args.len() > MAX_BYTES {
        return Err("数据处理参数超过 64 KiB。".into());
    }
    let result = match name {
        "json_parse" => {
            let Parse { text } = serde_json::from_str(args).map_err(|_| BAD_ARGS)?;
            let value = serde_json::from_str(&text).map_err(|e| {
                format!(
                    "JSON 格式无效，请检查第 {} 行第 {} 列。",
                    e.line(),
                    e.column()
                )
            })?;
            check_json(&value)?;
            let mut result = json!({});
            result["value"] = value;
            result
        }
        "json_stringify" => {
            let Stringify { value, pretty } = serde_json::from_str(args).map_err(|_| BAD_ARGS)?;
            check_json(&value)?;
            let text = if pretty {
                serde_json::to_string_pretty(&value)
            } else {
                serde_json::to_string(&value)
            }
            .map_err(|_| BAD_ARGS)?;
            json!({"text":text})
        }
        "for_each" => array::execute(name, args)?,
        _ if name.starts_with("array_") => array::execute(name, args)?,
        _ if name.starts_with("text_") => text::execute(name, args)?,
        _ => return Err("未知数据处理动作。".into()),
    };
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if serde_json::to_vec(&result).map_err(|_| BAD_ARGS)?.len() > MAX_BYTES {
        return Err("数据处理结果超过 64 KiB，请分批处理。".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(tool: &str, params: Value) -> Result<Value, String> {
        execute(tool, &params.to_string(), &AtomicBool::new(false))
    }

    #[test]
    fn parsed_data_leaves_room_for_transport_envelopes() {
        for depth in [MAX_DEPTH, MAX_DEPTH + 1, 127] {
            let text = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
            let result = run("json_parse", json!({"text":text}));
            if depth == MAX_DEPTH {
                let value = result.unwrap()["value"].take();
                // An element at the exact limit cannot be wrapped in another array.
                assert!(
                    run(
                        "array_edit",
                        json!({"operation":"追加","items":[],"value":value})
                    )
                    .is_err()
                );
            } else {
                assert!(result.unwrap_err().contains("嵌套"));
            }
        }
    }

    #[test]
    fn nested_json_round_trip_preserves_types_and_literal_bindings() {
        for value in [
            json!([1,true,"文字",[null,{"$var":"共享.序号"}]]),
            json!(null),
            json!({"a":"9007199254740993","b":0.25}),
        ] {
            let pretty = run("json_stringify", json!({"value":value,"pretty":true})).unwrap();
            assert_eq!(run("json_parse", pretty).unwrap()["value"], value);
        }
    }

    #[test]
    fn invalid_or_oversize_values_never_produce_partial_results() {
        for text in ["[1,", "9007199254740993", "[1] true"] {
            assert!(run("json_parse", json!({"text":text})).is_err());
        }
        assert!(run("json_stringify", json!({})).is_err());
        assert!(run("json_parse", json!({"text":"x".repeat(MAX_BYTES)})).is_err());
        assert!(run("json_stringify", json!({"value":vec![0;MAX_ITEMS+1]})).is_err());
        assert!(run("json_stringify", json!({"value":"\n".repeat(23000)})).is_err());
        assert!(execute("json_parse", r#"{"text":"1"}"#, &AtomicBool::new(true)).is_err());
    }
}
