//! The host owns the authorization boundaries. A service can give a source
//! a local name or select fewer tools. Only the host can create a view grant.
use crate::domain::valid_tool_id;
use rmt_tool_contract::catalog::Audience;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// These are persisted keys, also used by existing workspaces and grants.
#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Domain {
    #[serde(rename = "chat")]
    Interactive,
    #[serde(rename = "macro")]
    Automation,
    #[serde(rename = "recording")]
    Recording,
    #[serde(rename = "view")]
    View,
}
pub(super) const DOMAINS: [Domain; 4] = [
    Domain::Interactive,
    Domain::Automation,
    Domain::Recording,
    Domain::View,
];

impl Domain {
    pub fn audience(self) -> Audience {
        match self {
            Self::Interactive => Audience::Interactive,
            Self::Automation => Audience::Automation,
            Self::Recording => Audience::Recording,
            Self::View => Audience::View,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Interactive => "chat",
            Self::Automation => "macro",
            Self::Recording => "recording",
            Self::View => "view",
        }
    }
    pub fn catalog() -> Value {
        json!([
            {"id":Self::Interactive,"set":ToolSet::Interactive,"label":"交互工具"},
            {"id":Self::Automation,"set":ToolSet::Automation,"label":"自动化"},
            {"id":Self::Recording,"set":ToolSet::Recording,"label":"录制"},
            {"id":Self::View,"label":"插件视图"}
        ])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ToolSet {
    Interactive,
    Automation,
    Recording,
    Monitor,
}
impl ToolSet {
    pub fn domain(self) -> Domain {
        match self {
            Self::Interactive => Domain::Interactive,
            Self::Automation | Self::Monitor => Domain::Automation,
            Self::Recording => Domain::Recording,
        }
    }
}

#[derive(PartialEq, Eq, Hash, Deserialize, Debug)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Tool {
    plugin: String,
    server: String,
    raw_name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    set: ToolSet,
    tools: Vec<Tool>,
}

#[derive(Debug)]
pub(crate) struct ToolGrant {
    pub set: ToolSet,
    only: Option<Vec<Tool>>,
}
impl ToolGrant {
    pub fn parse(value: &Value) -> Result<HashMap<String, Self>, String> {
        const BAD: &str = "服务工具集无效。";
        value
            .as_object()
            .ok_or(BAD)?
            .iter()
            .map(|(alias, declaration)| {
                if !valid_tool_id(alias) {
                    return Err(BAD.into());
                }
                let grant = if declaration.is_string() {
                    let set = serde_json::from_value(declaration.clone()).map_err(|_| BAD)?;
                    Self { set, only: None }
                } else {
                    let Selection { set, tools } =
                        serde_json::from_value(declaration.clone()).map_err(|_| BAD)?;
                    let mut seen = HashSet::new();
                    if !(1..=256).contains(&tools.len())
                        || !tools.iter().all(|t| {
                            valid_tool_id(&t.plugin)
                                && valid_tool_id(&t.server)
                                && valid_tool_id(&t.raw_name)
                                && seen.insert(t)
                        })
                    {
                        return Err(BAD.into());
                    }
                    Self {
                        set,
                        only: Some(tools),
                    }
                };
                Ok((alias.clone(), grant))
            })
            .collect()
    }
    // Aliases can overlap or grant an entire set. Review the union of their
    // actual declarations, never a label supplied by the service or WebView.
    pub(crate) fn review(value: &Value) -> String {
        let Ok(grants) = Self::parse(value) else {
            return "调用宿主工具".into();
        };
        let mut sets = BTreeMap::<ToolSet, Option<BTreeSet<String>>>::new();
        for grant in grants.into_values() {
            let group = sets
                .entry(grant.set)
                .or_insert_with(|| Some(BTreeSet::new()));
            if let Some(tools) = grant.only {
                if let Some(names) = group {
                    names.extend(
                        tools
                            .into_iter()
                            .map(|t| format!("{}/{}/{}", t.plugin, t.server, t.raw_name)),
                    );
                }
            } else {
                *group = None;
            }
        }
        let mut descriptions = vec![];
        for (set, names) in sets {
            let label = match set {
                ToolSet::Interactive => "交互",
                ToolSet::Automation => "自动化",
                ToolSet::Recording => "录制",
                ToolSet::Monitor => "监控",
            };
            descriptions.push(match names {
                None => format!("{label}未限定工具清单"),
                Some(names) => match names.first() {
                    Some(name) if names.len() == 1 && name.len() <= 80 => {
                        format!("{label}仅 {name}")
                    }
                    _ => format!("{label}限 {} 项", names.len()),
                },
            });
        }
        if descriptions.is_empty() {
            return String::new();
        }
        format!("调用宿主工具（{}）", descriptions.join("，"))
    }
    pub fn permits(&self, spec: &Value) -> bool {
        self.only.as_ref().is_none_or(|tools| {
            tools.iter().any(|t| {
                // The manifest names the local mcpServers key. Catalog IDs
                // for external servers can also carry their owning plugin.
                spec["plugin"] == t.plugin
                    && spec["rawName"] == t.raw_name
                    && spec["server"].as_str().is_some_and(|id| {
                        id == t.server || id.split_once('/') == Some((&t.plugin, &t.server))
                    })
            })
        })
    }
    #[cfg(test)]
    pub(crate) fn all(set: ToolSet) -> Self {
        Self { set, only: None }
    }
}

// Presentation only. Never derive grants from source labels or tool metadata.
pub(crate) fn policy_scopes(spec: &Value) -> Vec<Domain> {
    [
        Domain::Interactive,
        Domain::View,
        Domain::Automation,
        Domain::Recording,
    ]
    .into_iter()
    .filter(|domain| domain.audience().visible(spec, spec.get("macro")))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sources_keep_persisted_ids_and_monitor_shares_the_automation_policy() {
        for (domain, item) in DOMAINS.iter().zip(Domain::catalog().as_array().unwrap()) {
            assert_eq!(json!(domain), domain.name());
            assert_eq!(item["id"], domain.name());
            assert_eq!(
                serde_json::from_value::<Domain>(item["id"].clone()).unwrap(),
                *domain
            );
        }
        assert_eq!(ToolSet::Monitor.domain(), Domain::Automation);
        assert!(ToolGrant::parse(&json!({"local":"view"})).is_err());
        assert!(ToolGrant::parse(&json!({"local":"chat"})).is_err());
    }
    #[test]
    fn a_service_can_only_narrow_a_host_source_by_exact_tool_identity() {
        let tool = json!({"plugin":"text-utils","server":"server","rawName":"count"});
        let sets = ToolGrant::parse(
            &json!({"public":{"set":"interactive","tools":[tool]},"other":"recording"}),
        )
        .unwrap();
        let grant = &sets["public"];
        assert_eq!(grant.set, ToolSet::Interactive);
        assert!(grant.permits(&tool));
        let mut qualified = tool.clone();
        qualified["server"] = json!("text-utils/server");
        assert!(grant.permits(&qualified));
        for other in [
            "other/server",
            "text-utils/other",
            "text-utils/other/server",
        ] {
            qualified["server"] = json!(other);
            assert!(!grant.permits(&qualified));
        }
        for field in ["plugin", "server", "rawName"] {
            let mut other = tool.clone();
            other[field] = json!("unrelated");
            assert!(!grant.permits(&other));
        }
        for invalid in [
            json!([]),
            json!([tool, tool]),
            json!([{"plugin":"text-utils"}]),
            json!([{"server":"s","plugin":"p","rawName":"*"}]),
        ] {
            assert!(ToolGrant::parse(&json!({"a":{"set":"automation","tools":invalid}})).is_err())
        }
        assert!(
            ToolGrant::parse(&json!({"a":{"set":"automation","tools":[tool],"allow":true}}))
                .is_err()
        );
    }
}
