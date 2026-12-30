//! A service method declares how it can receive selected content.
//! Listing a directory can never opt a caller into instruction use.
use crate::{
    domain::valid_tool_id,
    tool_grants::{ToolGrant, ToolSet},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub(crate) const CAPABILITY: &str = "skills.access.v1";
pub(crate) const DENIED: &str = "当前工作区、服务或方法未获此技能权限。";
const INVALID: &str = "技能访问需要已声明的模式、读取权限和有效的工具选择范围。";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Mode {
    Read,
    Manual,
    Automatic,
}

impl Mode {
    pub(crate) fn permission(self) -> &'static str {
        match self {
            Self::Read => "skills.read",
            Self::Manual => "skills.manual",
            Self::Automatic => "skills.automatic",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Rule {
    pub modes: Vec<Mode>,
    #[serde(default)]
    tool_set: Option<String>,
    pub selection: Option<String>,
}

impl Rule {
    pub(crate) fn parse(contract: &Value, operation: &str) -> Result<Self, String> {
        let method = &contract["operations"][operation];
        let value = method.get("skills").ok_or(DENIED)?;
        let policy: Self = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
        if !contract["contractId"].is_string()
            || [
                "picker",
                "approval",
                "delegation",
                "runAuthority",
                "receipt",
            ]
            .iter()
            .any(|k| method.get(k).is_some())
            || matches!(
                rmt_service_contract::task_role(method),
                Some(rmt_service_contract::TaskRole::TakesOver { .. })
            )
            || policy.modes.is_empty()
            || policy.modes.iter().collect::<HashSet<_>>().len() != policy.modes.len()
            || policy.tool_set.is_some() != policy.selection.is_some()
            || policy
                .selection
                .as_deref()
                .is_some_and(|v| !valid_tool_id(v))
        {
            return Err(INVALID.into());
        }
        policy.grant(contract)?;
        Ok(policy)
    }
    pub(crate) fn grant(&self, contract: &Value) -> Result<Option<ToolGrant>, String> {
        self.tool_set
            .as_ref()
            .map(|name| {
                ToolGrant::parse(&contract["toolSets"])?
                    .remove(name)
                    .filter(|g| g.set != ToolSet::Monitor)
                    .ok_or_else(|| INVALID.to_string())
            })
            .transpose()
    }
}

pub(crate) fn requests(permissions: &Value) -> bool {
    permissions.as_array().is_some_and(|p| {
        p.iter()
            .any(|v| v.as_str().is_some_and(|s| s.starts_with("skills.")))
    })
}
pub(crate) fn provider(spec: &Value) -> Result<(), String> {
    let contract = &spec["contract"];
    let mut actual = HashSet::new();
    for (op, method) in contract["operations"].as_object().into_iter().flatten() {
        if method.get("skills").is_none() {
            continue;
        }
        actual.insert("skills.read");
        for mode in Rule::parse(contract, op)?.modes {
            actual.insert(mode.permission());
        }
    }
    let declared: HashSet<_> = spec["permissions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|p| p.starts_with("skills."))
        .collect();
    if actual != declared {
        return Err(INVALID.into());
    }
    Ok(())
}

pub(crate) fn frontend(permissions: &Value) -> Result<(), String> {
    if !requests(permissions) {
        return Ok(());
    }
    let has = |s: &str| {
        permissions
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v == s))
    };
    if !has("skills.catalog")
        || (has("skills.manual") || has("skills.automatic")) && !has("skills.read")
        || has("skills.automatic") && !has("skills.discover")
    {
        return Err(INVALID.into());
    }
    Ok(())
}

#[test]
fn skill_support_requires_a_distinct_capability_and_operation_scope() {
    use super::super::service;
    use serde_json::json;
    let mut settings = json!({
        "requires":{"capabilities":["skills.access.v1"]},
        "runtimeService":{"provides":{"outline":1},
            "permissions":["skills.read","skills.manual"],
            "contract":{"contractId":"example.outline/v1", "requires":["outline.read"],
                "operations":{"outline":{"skills":{"modes":["manual"]}}}}}
    });
    let test = |v: &Value| service::package(v).and_then(|()| service::policy(&v["runtimeService"]));
    test(&settings).unwrap();
    for invalid in [
        json!({"modes":[]}),
        json!({"modes":["manual","automatic"]}),
        json!({"modes":["manual"],"toolSet":"chat","selection":"names"}),
        json!({"modes":["manual"],"allow":"all"}),
    ] {
        let mut bad = settings.clone();
        bad["runtimeService"]["contract"]["operations"]["outline"]["skills"] = invalid;
        assert!(test(&bad).is_err());
    }
    settings["requires"]["capabilities"] = json!([]);
    assert!(test(&settings).is_err());
    settings["requires"]["capabilities"] = json!(["skills.access.v1"]);
    settings["runtimeService"]["permissions"] = json!(["tools.catalog"]);
    assert!(test(&settings).is_err());
}
