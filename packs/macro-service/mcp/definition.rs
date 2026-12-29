//! Saved actions can survive presentation edits. Permissions, manual views
//! and session grants only accept the complete current definition.
use rmt_tool_contract::policy;
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct SavedMacro {
    pub(crate) current: String,
    pub(crate) previous: String,
    #[serde(default)]
    pub(crate) additional_previous: Vec<String>,
    destructive: bool,
    pub(crate) previous_fields: Option<Vec<String>>,
}

pub(crate) static SAVED: LazyLock<BTreeMap<String, SavedMacro>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../saved-definitions.json"))
        .expect("invalid saved tool definitions")
});
use rmcp::model::ToolAnnotations;
use serde_json::{Value, json};

fn approval(spec: &Value, hints: Option<&ToolAnnotations>) -> String {
    // Include the raw declarations, including omitted vs explicit hints.
    // The old digest collapsed ordinary and destructive writes. Old allows
    // must require confirmation again, even when the binary did not change.
    let bytes = serde_json::to_vec(&(spec, hints)).expect("serializable tool definition");
    policy::digest(&bytes)
}

pub fn current_definition(spec: &Value, saved: &str) -> bool {
    if saved.is_empty() {
        return false;
    }
    if spec["macroDefinition"] == saved {
        return true;
    }
    // Neither the MCP approval nor the v1 hash covers manifest behavior.
    // A read-only probe can still change when the owner's macro runs.
    if spec["group"] == "external" && execution_hints(&spec["macro"]).is_some() {
        return false;
    }
    spec["definition"] == saved
        || spec["compatibleMacroDefinitions"]
            .as_array()
            .is_some_and(|list| list.iter().any(|old| old == saved))
        || spec["equivalentMacroDefinition"] == saved
        || (spec["legacyDefinition"] == saved && legacy_compatible(spec))
}

type Hints<'a> = (&'a Value, &'a Value, &'a Value, bool);
const EMPTY_HINTS: Hints<'static> = (&Value::Null, &Value::Null, &Value::Null, false);

fn execution_hints(action: &Value) -> Option<Hints<'_>> {
    let hints = (
        &action["condition"],
        &action["trigger"]["mode"],
        &action["locator"]["space"],
        action["refreshWindows"] == true,
    );
    (hints != EMPTY_HINTS).then_some(hints)
}

// The v1 digest only proves positive read-only and local declarations.
// A bundled write also needs a audited history with pinned risk hints.
fn legacy_compatible(spec: &Value) -> bool {
    spec["localOnly"] == true
        && (spec["readOnly"] == true
            || (spec["group"] != "external" && spec["previousDefinition"].is_string()))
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

fn contract(
    spec: &Value,
    hints: Option<&ToolAnnotations>,
    action: Option<&Value>,
) -> (String, Option<String>) {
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
    let semantics = action.and_then(execution_hints);
    let fingerprint = |semantics| {
        let bytes =
            serde_json::to_vec(&(&binding, risk, semantics)).expect("serializable tool definition");
        format!("v2:{}", policy::digest(&bytes))
    };
    // Older v2 catalogs encoded absent hints as null for a hidden tool and
    // [null,null,null,false] for a visible one. Alias only that empty case.
    (
        fingerprint(Some(semantics.unwrap_or(EMPTY_HINTS))),
        semantics.is_none().then(|| fingerprint(None)),
    )
}

// Compatibility only affects saved macro steps. Pin the entire new definition,
// including outputs, before exposing a specific predecessor. The historical
// fingerprint folds destructiveHint into readOnly, so verify it separately.
fn saved_macro_definition(
    external: bool,
    spec: &Value,
    hints: Option<&ToolAnnotations>,
) -> Option<&'static SavedMacro> {
    if external {
        return None;
    }
    let id = format!("{}/{}", spec["server"].as_str()?, spec["rawName"].as_str()?);
    let policy = SAVED.get(&id)?;
    let hints = hints?;
    (spec["legacyDefinition"] == policy.current
        && hints.read_only_hint == spec["readOnly"].as_bool()
        && hints.open_world_hint == Some(false)
        && hints.destructive_hint == Some(policy.destructive))
    .then_some(policy)
}

#[test]
fn saved_steps_only_accept_an_audited_builtin_definition_pair() {
    let mut spec = json!({
        "plugin":"rmt-files","server":"files","group":"files",
        "name":"read_file","rawName":"read_file","title":"读取文本文件",
        "description":"经用户批准，读取指定本机绝对路径的 UTF-8 文本文件，最大 16 KiB。禁止访问敏感文件和链接。",
        "policyKey":policy::digest(&serde_json::to_vec(&("files", "read_file")).unwrap()),
        "readOnly":true,"localOnly":true,"confirm":"chat","approval":true,
        "parameters":{"type":"object","additionalProperties":false,"required":["path"],
            "properties":{"path":{"type":"string","minLength":1,"maxLength":1024}}},
        "outputSchema":null
    });
    let digest = |value: &Value| policy::digest(&serde_json::to_vec(value).unwrap());
    let old = digest(&spec);
    spec["parameters"]["properties"]["path"]["title"] = json!("文件路径");
    spec["outputSchema"] = json!({"type":"object","additionalProperties":false,"required":["text"],
        "properties":{"text":{"type":"string","title":"正文"}}});
    let hints = ToolAnnotations::new()
        .read_only(true)
        .destructive(false)
        .open_world(false);
    let check = |mut spec: Value, external, hints| {
        spec["legacyDefinition"] = json!(digest(&spec));
        saved_macro_definition(external, &spec, hints).map(|policy| policy.previous.as_str())
    };
    assert_eq!(check(spec.clone(), false, Some(&hints)), Some(old.as_str()));
    assert_eq!(check(spec.clone(), true, Some(&hints)), None);
    assert_eq!(check(spec.clone(), false, None), None);
    let destructive = hints.clone().destructive(true);
    assert_eq!(check(spec.clone(), false, Some(&destructive)), None);
    for (path, value) in [
        ("/plugin", json!("other")),
        ("/parameters/properties/path/maxLength", json!(2048)),
        ("/outputSchema/properties/text/type", json!("array")),
        ("/confirm", json!("once")),
    ] {
        let mut changed = spec.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert_eq!(check(changed, false, Some(&hints)), None);
    }
}

// Reconstruct the exact pre-decoration fields used by released editors.
// Never compare this older fingerprint when issuing or checking a grant.
pub(super) fn project(source: &Value) -> Option<Value> {
    let action = source["metadata"]
        .get("local.rmt.actions.v1")
        .filter(|v| v["macro"] == true);
    let flow = source["metadata"].get("local.rmt.flows.v1");
    let mut binding = json!({});
    for field in [
        "name",
        "rawName",
        "server",
        "group",
        "plugin",
        "policyKey",
        "readOnly",
        "localOnly",
        "title",
        "description",
        "parameters",
        "outputSchema",
        "confirm",
    ] {
        binding[field] = source.get(field)?.clone();
    }
    if binding["confirm"] == "session" {
        binding["confirm"] = json!("chat");
    }
    binding["approval"] = json!(matches!(binding["confirm"].as_str(), Some("once" | "chat")));
    if let Some(value) = flow {
        binding["flow"] = value.clone();
        if !valid_flow(&binding) {
            return None;
        }
    }
    let raw: Option<ToolAnnotations> =
        serde_json::from_value(source["annotations"].clone()).ok()?;
    let hints = raw.as_ref();
    let external = binding["group"] == "external";
    let old = approval(&binding, hints);
    let spec = &mut binding;
    let (saved, equivalent) = contract(spec, hints, action);
    // For the bundled loops this adds a host capability only. Keep the
    // previous tool signature for saved macros. External definitions still
    // include the entire flow declaration in their approval boundary.
    let builtin_loop = !external && spec["flow"]["loop"] == true;
    if builtin_loop {
        spec["flow"].as_object_mut().unwrap().remove("loop");
    }
    // Do not invalidate saved window/file searches when the only change
    // was adding the optional desktop source. Grants always use the full spec.
    let previous = if spec["readOnly"] == true
        && spec["localOnly"] == true
        && matches!(spec["group"].as_str(), Some("ocr" | "vision"))
        && spec["parameters"]["properties"]["desktop"]["type"] == "boolean"
    {
        let mut old = spec.clone();
        old["parameters"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("desktop");
        Some(policy::digest(&serde_json::to_vec(&old).unwrap()))
    } else {
        None
    };
    spec["legacyDefinition"] = json!(policy::digest(&serde_json::to_vec(spec).unwrap()));
    if let Some(previous) = previous {
        spec["previousDefinition"] = json!(previous);
    } else if let Some(policy) = saved_macro_definition(external, spec, hints) {
        spec["previousDefinition"] = json!(policy.previous);
        if !policy.additional_previous.is_empty() {
            spec["additionalPrevious"] = json!(policy.additional_previous);
        }
        if let Some(fields) = &policy.previous_fields {
            spec["previousFields"] = json!(fields);
        }
    }
    if builtin_loop {
        spec["flow"]["loop"] = json!(true);
    }
    // Also keep older editor clients from migrating unverifiable v1 bindings.
    if !legacy_compatible(spec) || (external && equivalent.is_none()) {
        spec.as_object_mut().unwrap().remove("legacyDefinition");
    }
    let mut result = json!({"definition":source.get("definition")?,"macroDefinition":saved,"group":source["group"],"localOnly":source["localOnly"],"readOnly":source["readOnly"]});
    for key in [
        "legacyDefinition",
        "previousDefinition",
        "additionalPrevious",
        "previousFields",
        "flow",
    ] {
        if let Some(value) = spec.get(key) {
            result[key] = value.clone();
        }
    }
    if let Some(equivalent) = equivalent {
        result["equivalentMacroDefinition"] = json!(equivalent);
    }
    if let Some(value) = action {
        result["macro"] = value.clone();
    }
    if result["definition"] != old && (!external || action.and_then(execution_hints).is_none()) {
        result["compatibleMacroDefinitions"] = json!([old]);
    }
    Some(result)
}

fn valid_flow(spec: &Value) -> bool {
    spec["parameters"]["properties"]["_flow"]["type"] == "object"
        && spec["flow"].get("probe").is_none_or(Value::is_boolean)
        && spec["flow"].get("loop").is_none_or(Value::is_boolean)
        && spec["flow"].get("each").is_none_or(|each| {
            each == false
                || (each == true && spec["flow"]["loop"] == true && spec["flow"]["probe"] != true)
        })
        && spec["flow"]["branches"]
            .as_object()
            .is_some_and(|branches| {
                !branches.is_empty()
                    && branches.iter().all(|(id, label)| {
                        rmt_protocol::domain::valid_tool_id(id)
                            && label.as_str().is_some_and(|s| !s.trim().is_empty())
                    })
            })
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
    fn catalog_ignores_policy_fields_and_unrelated_namespaces_but_pins_execution() {
        let mut raw = tool();
        raw.as_object_mut().unwrap().remove("flow");
        raw["group"] = json!("external");
        raw["confirm"] = json!("once");
        raw["policyKey"] = json!("key");
        raw["approval"] = json!(true);
        let previous = approval(&raw, None);
        raw["definition"] = json!("a".repeat(64));
        raw["metadata"] = json!({"org.example.test":{"macro":true,"condition":"untrusted"}});
        raw["approval"] = json!(false);
        let binding = project(&raw).unwrap();
        assert!(current_definition(&binding, &previous));
        assert!(binding.get("macro").is_none());
        assert!(binding.get("approval").is_none());
        raw["metadata"]["local.rmt.actions.v1"] =
            json!({"macro":true,"condition":{"field":"value","equals":true}});
        let revised = project(&raw).unwrap();
        assert_ne!(binding["macroDefinition"], revised["macroDefinition"]);
        assert!(!current_definition(&revised, &previous));
        assert!(!current_definition(
            &revised,
            raw["definition"].as_str().unwrap()
        ));
        raw["metadata"]["local.rmt.flows.v1"] = json!({"branches":{"body":"branch"}});
        assert!(project(&raw).is_none());
        raw["parameters"]["properties"]["_flow"] = json!({"type":"object"});
        assert_eq!(project(&raw).unwrap()["flow"]["branches"]["body"], "branch");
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
            policy::digest(&serde_json::to_vec(&original).unwrap()),
            policy::digest(&serde_json::to_vec(&update).unwrap())
        );
    }

    #[test]
    fn legacy_risk_requires_local_reads_or_audited_builtins() {
        let mut spec =
            json!({"legacyDefinition":"v1","localOnly":true,"readOnly":true,"group":"external"});
        assert!(current_definition(&spec, "v1"));
        spec["localOnly"] = json!(false);
        assert!(!current_definition(&spec, "v1"));
        spec["localOnly"] = json!(true);
        spec["readOnly"] = json!(false);
        assert!(!current_definition(&spec, "v1"));
        spec["previousDefinition"] = json!("earlier");
        assert!(!current_definition(&spec, "v1"));
        spec["group"] = json!("files");
        assert!(current_definition(&spec, "v1"));
    }

    #[test]
    fn external_probe_needs_a_saved_contract_that_covers_its_condition() {
        let mut spec = json!({"group":"external","readOnly":true,"localOnly":true,
            "legacyDefinition":"v1","definition":"approval"});
        let condition = |equals| json!({"trigger":{"mode":"poll"},"condition":{"field":"found","equals":equals}});
        let old = contract(&spec, None, Some(&condition(true))).0;
        let reversed = condition(false);
        let current = contract(&spec, None, Some(&reversed)).0;
        assert_ne!(current, old);
        spec["macro"] = reversed;
        spec["macroDefinition"] = json!(current);
        for saved in ["v1", "approval", &old] {
            assert!(!current_definition(&spec, saved));
        }
        assert!(current_definition(&spec, &current));
    }

    #[test]
    fn empty_v2_hints_match_both_historical_forms_only_without_execution_hints() {
        let spec = tool();
        let hidden = contract(&spec, None, None);
        let visible = contract(&spec, None, Some(&json!({"macro":true,"icon":"clock"})));
        assert_eq!(hidden, visible);
        let old = hidden.1.as_ref().unwrap();
        assert_ne!(old, &hidden.0);
        let catalog = json!({"macroDefinition":hidden.0,"equivalentMacroDefinition":old});
        assert!(current_definition(&catalog, old));
        assert!(current_definition(&catalog, &hidden.0));
        let changed = contract(&spec, None, Some(&json!({"refreshWindows":true})));
        assert!(changed.1.is_none());
        assert_ne!(changed.0, *old);
        assert_ne!(changed.0, hidden.0);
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
            let changed = with_hint(behavior);
            assert_ne!(action.0, changed.0);
            assert!(changed.1.is_none());
        }
        let spec = json!({"definition":"old","macroDefinition":old.0});
        assert!(current_definition(&spec, "old"));
        assert!(current_definition(&spec, &old.0));
        assert!(!current_definition(&spec, "unknown"));
        assert!(!current_definition(&json!({}), ""));
    }
}
