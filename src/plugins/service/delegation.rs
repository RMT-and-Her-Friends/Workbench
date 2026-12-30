//! Matching a service scope alone never grants a delegated tool call. Both
//! packages have to agree on the method, the exact tool and every output.
//! Tool publication and the user's one-time review narrow this further.
use crate::{
    domain::valid_tool_id,
    tool_grants::{Tool, ToolGrant},
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

const INVALID: &str = "工具委托声明无效。请核对依赖、方法、工具和可交付字段。";
const DENIED: &str = "调用方与服务没有匹配的工具委托。";

pub(crate) fn enabled(contract: &Value) -> bool {
    contract["operations"]
        .as_object()
        .is_some_and(|ops| ops.values().any(|r| r.get("delegation").is_some()))
}

pub(crate) fn outputs(fields: &Value) -> Result<BTreeSet<String>, String> {
    let items = fields
        .as_array()
        .filter(|a| (1..=8).contains(&a.len()))
        .ok_or(INVALID)?;
    let mut fields = BTreeSet::new();
    for item in items {
        let field = item.as_str().filter(|s| valid_tool_id(s)).ok_or(INVALID)?;
        if !fields.insert(field.to_string()) {
            return Err(INVALID.into());
        }
    }
    Ok(fields)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    tool: Tool,
    deliver: Value,
}

fn scope(data: &Value) -> Result<(Tool, BTreeSet<String>), String> {
    let spec: Scope = serde_json::from_value(data.clone()).map_err(|_| INVALID)?;
    if !spec.tool.valid() {
        return Err(INVALID.into());
    }
    Ok((spec.tool, outputs(&spec.deliver)?))
}

pub(crate) fn package(settings: &Value) -> Result<(), String> {
    let frontend = &settings["frontend"];
    let declared = frontend.get("toolDelegations");
    let runtime = &settings["runtimeService"];
    let provider = enabled(&runtime["contract"])
        || super::Declaration::all(runtime).any(|entry| enabled(entry.contract()));
    if (declared.is_some() || provider)
        && !settings["requires"]["capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|cap| cap == "tools.delegation.v1"))
    {
        return Err("使用工具委托的双方都必须声明 tools.delegation.v1。".into());
    }
    if let Some(declared) = declared {
        for (service, methods) in declared.as_object().ok_or(INVALID)? {
            if !(frontend["requiresServices"][service].is_u64()
                || frontend["uses"][service].is_u64())
                || !frontend["servicePermissions"][service].is_array()
            {
                return Err(INVALID.into());
            }
            for (method, fields) in methods
                .as_object()
                .filter(|ops| !ops.is_empty())
                .ok_or(INVALID)?
            {
                if !valid_tool_id(method) {
                    return Err(INVALID.into());
                }
                scope(fields)?;
            }
        }
    }
    Ok(())
}

// Keeping this first profile to flat, named fields lets the trusted review
// show the entire target without hiding nested arguments or raw documents.
fn fields(shape: &Value) -> Result<BTreeSet<String>, String> {
    let required = outputs(&shape["required"])?;
    let props = shape["properties"].as_object().ok_or(INVALID)?;
    if shape["type"] != "object"
        || props.len() != required.len()
        || props.iter().any(|(k, s)| {
            !required.contains(k)
                || !matches!(
                    s["type"].as_str(),
                    Some("string" | "boolean" | "integer" | "number")
                )
        })
    {
        return Err(INVALID.into());
    }
    Ok(required)
}

fn select<'a>(
    grants: &'a HashMap<String, ToolGrant>,
    rule: &Value,
) -> Result<&'a ToolGrant, String> {
    let spec = rule["delegation"]
        .as_object()
        .filter(|obj| obj.len() == 1)
        .ok_or(INVALID)?;
    let key = spec.get("toolSet").and_then(Value::as_str).ok_or(INVALID)?;
    grants
        .get(key)
        .filter(|g| g.single_interactive().is_some())
        .ok_or_else(|| INVALID.into())
}

pub(crate) fn provider(spec: &Value) -> Result<(), String> {
    let contract = &spec["contract"];
    if !enabled(contract) {
        return Ok(());
    }
    // Never mix an ambient channel (including unsolicited broadcasts and
    // persistent consent) with a request-scoped execution channel.
    if !contract["contractId"].is_string()
        || spec["background"] == true
        || spec.get("taskSource").is_some()
        || contract.get("startup").is_some()
        || contract["shortcuts"] == true
        || contract["events"]
            .as_object()
            .is_some_and(|e| !e.is_empty())
        || spec["permissions"]
            .as_array()
            .is_some_and(|list| list.iter().any(|s| s != "service.inputs"))
    {
        return Err(INVALID.into());
    }
    let grants = ToolGrant::parse(&contract["toolSets"])?;
    let mut used = BTreeSet::new();
    for rule in contract["operations"].as_object().ok_or(INVALID)?.values() {
        if rule["write"] != true
            || ["approval", "runAuthority", "picker", "receipt"]
                .iter()
                .any(|k| rule.get(*k).is_some())
        {
            return Err(INVALID.into());
        }
        select(&grants, rule)?;
        used.insert(rule["delegation"]["toolSet"].as_str().ok_or(INVALID)?);
        fields(&rule["params"])?;
        fields(&rule["result"])?;
    }
    if used.len() != grants.len() {
        return Err(INVALID.into());
    }
    Ok(())
}

pub(super) fn resolve(
    contract: &Value,
    consumer: &Value,
    service: &str,
    method: &str,
) -> Result<ToolGrant, String> {
    let (tool, deliver) =
        scope(&consumer["toolDelegations"][service][method]).map_err(|_| DENIED)?;
    let grants = ToolGrant::parse(&contract["toolSets"])?;
    let rule = &contract["operations"][method];
    let grant = select(&grants, rule)?;
    if grant.single_interactive() != Some(&tool) || deliver != fields(&rule["result"])? {
        return Err(DENIED.into());
    }
    Ok(grant.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn examples() -> Value {
        serde_json::from_str(include_str!(
            "../../../conformance/fixtures/delegation.json"
        ))
        .unwrap()
    }

    #[test]
    fn negotiation_and_declarations_must_explicitly_cover_the_same_tool_and_all_deliverables() {
        let docs = examples();
        let runtime = &docs["relay"]["runtimeService"];
        let contract = &runtime["contract"];
        assert_eq!(
            rmt_service_contract::digest(contract),
            "894cd949b4572965a2c553a3478cd601690ae12647435365a245f50f623e73a3"
        );
        let client = &docs["client-a"]["frontend"];
        let mut redirected = contract.clone();
        redirected["toolSets"]["send"]["tools"][0]["rawName"] = json!("another");
        assert_ne!(
            rmt_service_contract::digest(contract),
            rmt_service_contract::digest(&redirected)
        );
        super::provider(runtime).unwrap();
        for side in ["relay", "client-a"] {
            let mut settings = docs[side].clone();
            package(&settings).unwrap();
            settings["requires"]["capabilities"] = json!([]);
            assert!(package(&settings).is_err(), "{side}");
        }
        resolve(contract, client, "relay", "save").unwrap();
        for key in ["plugin", "server", "rawName"] {
            let mut bad = client.clone();
            bad["toolDelegations"]["relay"]["save"]["tool"][key] = json!("another");
            assert!(resolve(contract, &bad, "relay", "save").is_err(), "{key}")
        }
        for fields in [
            json!([]),
            json!(["artifact", "preview"]),
            json!(["artifact", "artifact"]),
            json!(["ticket"]),
        ] {
            let mut bad = client.clone();
            bad["toolDelegations"]["relay"]["save"]["deliver"] = fields;
            assert!(resolve(contract, &bad, "relay", "save").is_err());
        }
        let mut old = contract.clone();
        old["operations"]["save"]
            .as_object_mut()
            .unwrap()
            .remove("delegation");
        assert_ne!(
            rmt_service_contract::digest(contract),
            rmt_service_contract::digest(&old)
        );
        let access = super::super::Access::declared(client, "relay", 1, &old);
        assert!(access.authorize("save").is_err());
    }

    #[test]
    fn delegated_profiles_never_mix_open_ended_grants_ambient_operations_or_broadcasts() {
        let runtime = &examples()["relay"]["runtimeService"];
        for (field, value) in [
            ("permissions", json!(["tools.remember"])),
            ("permissions", json!(["tools.catalog"])),
            ("permissions", json!(["journal.write"])),
            ("permissions", json!(["data.root"])),
            ("taskSource", json!("tasks")),
            ("background", json!(true)),
        ] {
            let mut bad = runtime.clone();
            bad[field] = value;
            assert!(provider(&bad).is_err(), "{field}")
        }
        for (path, value) in [
            ("/toolSets/send", json!("interactive")),
            ("/toolSets/send/set", json!("automation")),
            (
                "/operations/save/result/properties/artifact/type",
                json!("object"),
            ),
            (
                "/operations/save/params/properties/text/type",
                json!("array"),
            ),
            ("/operations/save/write", json!(false)),
            ("/operations/save/delegation", json!({"toolSet":"missing"})),
        ] {
            let mut bad = runtime.clone();
            *bad["contract"].pointer_mut(path).unwrap() = value;
            assert!(provider(&bad).is_err(), "{path}")
        }
        for (field, value) in [
            ("events", json!({"preview":{"type":"string"}})),
            ("shortcuts", json!(true)),
            ("startup", json!({"afterDiscovery":true})),
            (
                "operations",
                json!({"ambient":{"write":true},"save":runtime["contract"]["operations"]["save"]}),
            ),
            (
                "toolSets",
                json!({"extra":"interactive","send":runtime["contract"]["toolSets"]["send"]}),
            ),
        ] {
            let mut bad = runtime.clone();
            bad["contract"][field] = value;
            assert!(provider(&bad).is_err(), "{field}")
        }
    }
}
