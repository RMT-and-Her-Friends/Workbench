//! Opaque tool contributions and explicitly restricted audiences. No
//! contribution can populate a host field or create a new grant.
use rmt_tool_contract::catalog::Audience;
use serde_json::{Map, Value, json};

const INVALID: &str = "工具元数据或调用范围无效。";

fn record<'a>(out: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut Value, String> {
    if !key
        .split_once('/')
        .is_some_and(|(server, raw)| !server.is_empty() && !raw.is_empty())
    {
        return Err(INVALID.into());
    }
    Ok(out
        .entry(key)
        .or_insert_with(|| json!({"metadata":{},"audiences":Audience::NAMES})))
}

pub(super) fn read(doc: &Value) -> Result<Map<String, Value>, String> {
    // 直接忽略旧声明可能丢失调用范围限制，须让插件显式更新清单。
    if doc.get("tools").is_some() || doc.get("flows").is_some() {
        return Err("请改用 toolMetadata 和 toolAudiences 声明工具及调用范围。".into());
    }
    let mut out = Map::new();
    if let Some(all) = doc.get("delegatedOutputs") {
        use rmt_protocol::domain::valid_tool_id;
        for (key, fields) in all.as_object().ok_or(INVALID)? {
            if !key
                .split_once('/')
                .is_some_and(|(server, raw)| valid_tool_id(server) && valid_tool_id(raw))
            {
                return Err(INVALID.into());
            }
            super::service::delegation::outputs(fields)?;
            record(&mut out, key)?["delegatedOutputs"] = fields.clone();
        }
    }
    if let Some(all) = doc.get("toolMetadata") {
        for (namespace, entries) in all.as_object().ok_or(INVALID)? {
            if namespace.len() > 128
                || !namespace.contains('.')
                || !namespace
                    .split('.')
                    .all(rmt_protocol::domain::valid_tool_id)
            {
                return Err(INVALID.into());
            }
            for (key, value) in entries.as_object().ok_or(INVALID)? {
                record(&mut out, key)?["metadata"][namespace] = value.clone();
            }
        }
    }
    if let Some(all) = doc.get("toolAudiences") {
        for (key, list) in all.as_object().ok_or(INVALID)? {
            let values = list.as_array().ok_or(INVALID)?;
            if values.len() > Audience::NAMES.len()
                || !values
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| Audience::NAMES.contains(&s)))
            {
                return Err(INVALID.into());
            }
            record(&mut out, key)?["audiences"] = list.clone();
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_is_inert_and_audiences_are_explicit() {
        let settings = json!({"toolMetadata":{"org.example.weather.v2":{"weather/get":{"approval":false,"unit":"K"}}},
            "toolAudiences":{"weather/get":["automation"]}});
        let result = read(&settings).unwrap();
        let item = &result["weather/get"];
        assert!(item.get("approval").is_none());
        assert_eq!(item["metadata"]["org.example.weather.v2"]["unit"], "K");
        assert_eq!(item["audiences"], json!(["automation"]));
        assert!(read(&json!({"toolAudiences":{"s/t":["typo"]}})).is_err());
        assert!(read(&json!({"toolMetadata":{"bad":{"s/t":{}}}})).is_err());
        for key in ["s/*", "s", "s/group/tool", "/tool", "s/"] {
            assert!(read(&json!({"delegatedOutputs":{(key):["artifact"]}})).is_err());
        }
        assert!(read(&json!({"flows":{"s/x":{}}})).is_err());
        assert!(read(&json!({"tools":{"s/x":{"macroOnly":true}}})).is_err());
    }
}
