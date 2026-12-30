//! Opaque tool contributions and explicitly restricted audiences. No
//! contribution can populate a host field or create a new grant.
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

const INVALID: &str = "工具元数据或调用范围无效。";
const USES: [&str; 5] = ["interactive", "automation", "recording", "monitor", "view"];

#[derive(Deserialize)]
struct Import {
    namespace: String,
    restrictions: Vec<Restriction>,
}
#[derive(Deserialize)]
struct Restriction {
    at: Option<String>,
    #[serde(default)]
    equals: Value,
    exclude: Vec<String>,
}
// A frozen one-way import. The maps are never read from a plugin and can
// only remove audiences. Mixing formats must never bypass a restriction.
static OLD: LazyLock<BTreeMap<String, Import>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../migrations/tool-metadata.json"))
        .expect("invalid legacy tool metadata")
});

fn record<'a>(out: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut Value, String> {
    if !key
        .split_once('/')
        .is_some_and(|(server, raw)| !server.is_empty() && !raw.is_empty())
    {
        return Err(INVALID.into());
    }
    Ok(out
        .entry(key)
        .or_insert_with(|| json!({"metadata":{},"audiences":USES})))
}

pub(super) fn read(doc: &Value) -> Result<Map<String, Value>, String> {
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
            if values.len() > USES.len()
                || !values
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| USES.contains(&s)))
            {
                return Err(INVALID.into());
            }
            record(&mut out, key)?["audiences"] = list.clone();
        }
    }
    for (field, import) in OLD.iter() {
        let Some(items) = doc.get(field).and_then(Value::as_object) else {
            continue;
        };
        for (key, value) in items {
            let item = record(&mut out, key)?;
            if item["metadata"].get(&import.namespace).is_some() {
                return Err(INVALID.into());
            }
            item["metadata"][&import.namespace] = value.clone();
            for rule in &import.restrictions {
                if rule
                    .at
                    .as_ref()
                    .is_none_or(|at| value.pointer(at) == Some(&rule.equals))
                {
                    item["audiences"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|v| !rule.exclude.iter().any(|s| s == v));
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_is_inert_and_both_formats_can_only_restrict() {
        let settings = json!({"toolMetadata":{"org.example.weather.v2":{"weather/get":{"approval":false,"unit":"K"}}},
            "toolAudiences":{"weather/get":["interactive","view","automation"]},
            "tools":{"weather/get":{"macroOnly":true}}});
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
        let old = read(&json!({"flows":{"s/x":{}}})).unwrap();
        assert_eq!(old["s/x"]["audiences"], json!(["automation", "recording"]));
    }
}
