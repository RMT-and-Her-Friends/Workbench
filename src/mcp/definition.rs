//! A saved action can survive presentation edits. Never use this digest for
//! permissions, connection freshness, or dispatch to a plugin.
use super::{ToolAnnotations, Value, plugins};

pub(crate) fn current_definition(spec: &Value, saved: &str) -> bool {
    !saved.is_empty() && (spec["definition"] == saved || spec["macroDefinition"] == saved)
}

// Strip annotations only at schema positions. A property named "title" or
// a nested default/enum object with a "description" key is executable data.
fn strip_labels(schema: &mut Value) {
    let Some(fields) = schema.as_object_mut() else {
        return;
    };
    for key in ["title", "description"] {
        if fields.get(key).is_some_and(Value::is_string) {
            fields.remove(key);
        }
    }
    for key in [
        "properties",
        "patternProperties",
        "$defs",
        "definitions",
        "dependentSchemas",
    ] {
        if let Some(map) = fields.get_mut(key).and_then(Value::as_object_mut) {
            map.values_mut().for_each(strip_labels);
        }
    }
    for key in [
        "items",
        "contains",
        "additionalProperties",
        "propertyNames",
        "not",
        "if",
        "then",
        "else",
        "allOf",
        "anyOf",
        "oneOf",
        "prefixItems",
    ] {
        if let Some(sub) = fields.get_mut(key) {
            if let Some(items) = sub.as_array_mut() {
                items.iter_mut().for_each(strip_labels);
            } else {
                strip_labels(sub);
            }
        }
    }
}

pub(super) fn contract(
    spec: &Value,
    hints: Option<&ToolAnnotations>,
    action: Option<&Value>,
) -> String {
    let mut binding = spec.clone();
    let fields = binding.as_object_mut().expect("host tool specification");
    fields.remove("title");
    fields.remove("description");
    for key in ["parameters", "outputSchema"] {
        if let Some(schema) = fields.get_mut(key) {
            strip_labels(schema);
        }
    }
    // In the legacy definition, a destructive action and a normal write
    // can both have readOnly=false. Pin the original risk declarations too.
    let risk = hints
        .map(|h| (h.read_only_hint, h.open_world_hint, h.destructive_hint))
        .unwrap_or_default();
    // Only pin execution hints. Editor grouping, field order and icons can change freely.
    let semantics = action.map(|a| {
        (
            &a["condition"],
            &a["trigger"]["mode"],
            &a["locator"]["space"],
            a["refreshWindows"] == true,
        )
    });
    let bytes =
        serde_json::to_vec(&(binding, risk, semantics)).expect("serializable tool definition");
    format!("v2:{}", plugins::digest(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool() -> Value {
        json!({"name":"demo","plugin":"example","server":"example/io","rawName":"read",
            "title":"读取","description":"旧说明","localOnly":true,"readOnly":true,
            "parameters":{"type":"object","properties":{
                "title":{"type":"string","description":"标题","default":"x"},
                "items":{"type":"array","items":{"type":"object","properties":{
                    "description":{"type":"string","title":"名称"}}}},
                "other":{"default":{"title":"value"},"enum":[{"description":"value"}]}
            },"required":["title"]},"outputSchema":{"properties":{"value":{"type":"string","title":"结果"}}},
            "flow":{"branches":{"body":"循环体"},"loop":true}})
    }

    #[test]
    fn cosmetic_changes_keep_macro_contract_but_change_the_complete_definition() {
        let original = tool();
        let mut update = original.clone();
        update["title"] = json!("新标题");
        update["description"] = json!("更新说明");
        update["parameters"]["properties"]["title"]["description"] = json!("参数说明");
        update["parameters"]["properties"]["items"]["items"]["properties"]["description"]["title"] =
            json!("项目名");
        update["outputSchema"]["properties"]["value"]["title"] = json!("输出");
        assert_eq!(
            contract(&original, None, None),
            contract(&update, None, None)
        );
        assert_ne!(
            plugins::digest(&serde_json::to_vec(&original).unwrap()),
            plugins::digest(&serde_json::to_vec(&update).unwrap())
        );
    }

    #[test]
    fn identity_data_shape_literals_flow_and_risk_remain_pinned() {
        let original = tool();
        let old = contract(&original, None, None);
        for path in [
            "/name",
            "/plugin",
            "/server",
            "/rawName",
            "/localOnly",
            "/readOnly",
            "/parameters/required",
            "/parameters/properties/title/type",
            "/parameters/properties/items/items/properties/description/type",
            "/parameters/properties/other/enum/0/description",
            "/parameters/properties/other/default/title",
            "/outputSchema/properties/value/type",
            "/flow/branches",
            "/flow/loop",
        ] {
            let mut update = original.clone();
            *update.pointer_mut(path).unwrap() = json!("changed");
            assert_ne!(old, contract(&update, None, None), "{path}");
        }
        let benign = ToolAnnotations::new().read_only(false).destructive(false);
        let destructive = ToolAnnotations::new().read_only(false).destructive(true);
        assert_ne!(
            contract(&original, Some(&benign), None),
            contract(&original, Some(&destructive), None)
        );
        let with_hint = |hint: Value| contract(&original, None, Some(&hint));
        let action = with_hint(json!({"category":"old"}));
        assert_eq!(action, with_hint(json!({"category":"new","icon":"test"})));
        for behavior in [
            json!({"condition":{"field":"ok","equals":true}}),
            json!({"trigger":{"mode":"event"}}),
            json!({"locator":{"space":"client"}}),
            json!({"refreshWindows":true}),
        ] {
            assert_ne!(action, with_hint(behavior));
        }
        let spec = json!({"definition":"old","macroDefinition":old});
        assert!(current_definition(&spec, "old"));
        assert!(current_definition(&spec, &old));
        assert!(!current_definition(&spec, "unknown"));
        assert!(!current_definition(&json!({}), ""));
    }
}
