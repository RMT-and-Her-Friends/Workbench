//! Explicit inheritance only. args stores the last value reviewed for this
//! step so an older reader still sees its original target. Never execute a
//! changed default under that confirmation, even via a parent trigger.
use serde_json::Value;

const INVALID: &str = "无法核对继承参数，请在步骤中重新选择。";
pub(super) fn verify(lib: &Value, owner: &str, node: &Value, spec: &Value) -> Result<(), String> {
    let fields = node["inheritFields"].as_array().ok_or(INVALID)?;
    let declared = spec["macro"]["inheritable"].as_array().ok_or(INVALID)?;
    if node["kind"] != "tool"
        || fields.len() > declared.len()
        || node["definition"] != spec["macroDefinition"]
        || !node["definition"].is_string()
    {
        return Err(INVALID.into());
    }
    let key = serde_json::to_string(&[
        &node["plugin"],
        &node["server"],
        &node["rawName"],
        &node["definition"],
    ])
    .map_err(|_| INVALID)?;
    let mut scopes = vec![];
    let items = lib["items"].as_array().ok_or(INVALID)?;
    let mut id = Some(owner);
    while let Some(current) = id {
        let item = items.iter().find(|i| i["id"] == current).ok_or(INVALID)?;
        scopes.push(item);
        if scopes.len() > items.len() {
            return Err(INVALID.into());
        }
        id = item["parent"].as_str();
    }
    scopes.push(&lib["settings"]);
    for field in fields {
        let name = field.as_str().ok_or(INVALID)?;
        let rule = spec["parameters"]["properties"].get(name).ok_or(INVALID)?;
        if !declared.contains(field) || rule.get("const").is_some() {
            return Err(INVALID.into());
        }
        let expected = scopes
            .iter()
            .find_map(|s| s["actionDefaults"][&key].get(name))
            .or_else(|| rule.get("default"));
        if expected != node["args"].get(name) {
            return Err(format!(
                "步骤「{}」的 {name} 默认值或目标已改变，请在宏设置中核对差异。",
                node["id"]
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn resolve_each_field_by_nearest_scope_and_reject_unreviewed_changes() {
        let mut lib = json!({"items":[{"id":"a","parent":"folder"},{"id":"folder","parent":"top"},{"id":"top"}]});
        let key = r#"["demo","dev","move","v1"]"#;
        lib["settings"]["actionDefaults"][key] = json!({"mode":"front","backend":"device-a"});
        lib["items"][2]["actionDefaults"][key] = json!({"mode":"back","speed":2});
        lib["items"][1]["actionDefaults"][key] = json!({"speed":0});
        lib["items"][0]["actionDefaults"][key] = json!({"mode":"explicit"});
        let node = json!({"kind":"tool","plugin":"demo","server":"dev","rawName":"move","definition":"v1",
          "inheritFields":["backend","speed","mode","repeat"],"args":{"mode":"explicit","speed":0,"backend":"device-a","repeat":1,"x":9}});
        let mut spec = json!({"macroDefinition":"v1","macro":{"inheritable":["mode","backend","speed","repeat"]},
          "parameters":{"properties":{"mode":{},"speed":{},"backend":{},"repeat":{"default":1}}}});
        verify(&lib, "a", &node, &spec).unwrap();
        let snapshot = lib.clone();
        lib["settings"]["actionDefaults"][key]["backend"] = json!("device-b");
        assert!(verify(&lib, "a", &node, &spec).is_err());
        verify(&snapshot, "a", &node, &spec).unwrap();
        spec["macro"]["inheritable"] = json!(["mode", "speed", "repeat"]);
        assert!(verify(&snapshot, "a", &node, &spec).is_err());
    }
}
