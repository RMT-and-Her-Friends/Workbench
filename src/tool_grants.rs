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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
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

#[derive(Clone, PartialEq, Eq, Hash, Deserialize, Debug)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Tool {
    plugin: String,
    server: String,
    raw_name: String,
}
impl Tool {
    fn valid(&self) -> bool {
        valid_tool_id(&self.plugin) && valid_tool_id(&self.server) && valid_tool_id(&self.raw_name)
    }
    fn matches(&self, spec: &Value) -> bool {
        spec["plugin"] == self.plugin
            && spec["rawName"] == self.raw_name
            && spec["server"].as_str().is_some_and(|id| {
                id == self.server || id.split_once('/') == Some((&self.plugin, &self.server))
            })
    }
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
                        || !tools.iter().all(|t| t.valid() && seen.insert(t))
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
        self.only
            .as_ref()
            .is_none_or(|tools| tools.iter().any(|t| t.matches(spec)))
    }
    #[cfg(test)]
    pub(crate) fn all(set: ToolSet) -> Self {
        Self { set, only: None }
    }
}

/// Startup conditions are separate from grants. A named requirement must
/// already fit an explicit alias. It never widens the grant or creates one.
#[derive(Clone, Default)]
pub(crate) struct Startup {
    pub after_discovery: bool,
    pub tools: Vec<Dependency>,
}
#[derive(Clone)]
pub(crate) struct Dependency {
    pub set: ToolSet,
    tool: Tool,
}
impl Dependency {
    pub fn matches(&self, spec: &Value) -> bool {
        self.tool.matches(spec)
    }
    pub fn label(&self) -> String {
        format!(
            "{}/{}/{}",
            self.tool.plugin, self.tool.server, self.tool.raw_name
        )
    }
}
impl Startup {
    pub fn parse(contract: &Value) -> Result<Self, String> {
        const BAD: &str = "启动依赖必须引用已授权的工具集和有效工具。";
        let Some(raw) = contract.get("startup") else {
            return Ok(Self::default());
        };
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct Spec {
            after_discovery: bool,
            #[serde(default)]
            required_tools: HashMap<String, Vec<Tool>>,
        }
        let spec: Spec = serde_json::from_value(raw.clone()).map_err(|_| BAD)?;
        if !spec.after_discovery {
            return Err(BAD.into());
        }
        let mut tools = vec![];
        if !spec.required_tools.is_empty() {
            let grants = ToolGrant::parse(&contract["toolSets"])?;
            let mut unique = HashSet::new();
            for (alias, items) in spec.required_tools {
                let grant = grants
                    .get(&alias)
                    .filter(|g| g.set != ToolSet::Monitor)
                    .ok_or(BAD)?;
                if items.is_empty() || tools.len() + items.len() > 64 {
                    return Err(BAD.into());
                }
                for tool in items {
                    if !tool.valid()
                        || grant
                            .only
                            .as_ref()
                            .is_some_and(|allowed| !allowed.contains(&tool))
                        || !unique.insert((grant.set, tool.clone()))
                    {
                        return Err(BAD.into());
                    }
                    tools.push(Dependency {
                        set: grant.set,
                        tool,
                    });
                }
            }
        }
        Ok(Self {
            after_discovery: true,
            tools,
        })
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
    fn grants_do_not_schedule_startup_and_dependencies_cannot_expand_them() {
        let tool = json!({"plugin":"editor","server":"local","rawName":"save"});
        let mut c = json!({"toolSets":{"local":{"set":"interactive","tools":[tool]}}});
        assert!(!Startup::parse(&c).unwrap().after_discovery);
        c["startup"] = json!({"afterDiscovery":true,"requiredTools":{"local":[tool]}});
        assert_eq!(Startup::parse(&c).unwrap().tools.len(), 1);
        c["startup"]["requiredTools"]["local"][0]["rawName"] = json!("other");
        assert!(Startup::parse(&c).is_err());
        c["startup"] = json!({"afterDiscovery":true,"requiredTools":{"undeclared":[tool]}});
        assert!(Startup::parse(&c).is_err());
    }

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
