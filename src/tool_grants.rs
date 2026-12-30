//! The host owns the authorization boundaries. A service can give a source
//! a local name or select fewer tools. Only the host can create a view grant.
use crate::domain::valid_tool_id;
use rmt_tool_contract::catalog::Audience;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// Domains classify risk and connection behavior. A domain alone is never a
// principal. Each service source is bound to one enabled package revision.
#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Domain {
    Interactive,
    Automation,
    Recording,
    View,
}
pub(super) const DOMAINS: [Domain; 4] = [
    Domain::Interactive,
    Domain::Automation,
    Domain::Recording,
    Domain::View,
];

/// Scoped to one host-admitted request. This is deliberately not a Source:
/// neither the policy file nor a service can mint or remember one.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Delegator {
    pub caller: String,
    pub stamp: String,
    pub caller_activation: String,
    pub service_activation: String,
    pub epoch: String,
    pub id: u64,
    pub service: String,
    pub method: String,
}

impl Domain {
    pub fn audience(self) -> Audience {
        match self {
            Self::Interactive => Audience::Interactive,
            Self::Automation => Audience::Automation,
            Self::Recording => Audience::Recording,
            Self::View => Audience::View,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Automation => "automation",
            Self::Recording => "recording",
            Self::View => "view",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Interactive => "交互工具",
            Self::Automation => "自动化",
            Self::Recording => "采集",
            Self::View => "插件视图",
        }
    }
}

// Opaque outside the host. Including the stamp in the ID also prevents a
// stale settings page from applying a decision to a replacement provider.
// A view can call only its own package; the target stamp already binds it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Source {
    pub domain: Domain,
    caller: String,
    stamp: String,
    channel: Option<String>,
}
impl Source {
    pub fn service(domain: Domain, caller: &str, stamp: &str) -> Self {
        Self::scoped(domain, caller, stamp, None)
    }
    pub(crate) fn scoped(domain: Domain, caller: &str, stamp: &str, channel: Option<&str>) -> Self {
        Self {
            domain,
            caller: caller.into(),
            stamp: stamp.into(),
            channel: channel.map(str::to_owned),
        }
    }
    pub(crate) fn channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }
    pub fn view() -> Self {
        Self::service(Domain::View, "", "")
    }
    pub fn id(&self) -> String {
        if self.domain == Domain::View {
            "view".into()
        } else {
            let mut id = format!("{}/{}/{}", self.domain.name(), self.caller, self.stamp);
            if let Some(channel) = &self.channel {
                id.push('/');
                id.push_str(channel);
            }
            id
        }
    }
    pub fn review(&self) -> String {
        if self.domain == Domain::View {
            "仅此插件自身的视图".into()
        } else {
            format!(
                "{} · {}{}（修订 {}）",
                self.domain.label(),
                self.caller,
                self.channel
                    .as_ref()
                    .map(|name| format!(" / {name}"))
                    .unwrap_or_default(),
                self.stamp
            )
        }
    }
    pub fn same_caller(&self, other: &Self) -> bool {
        self.domain == other.domain && self.caller == other.caller && self.channel == other.channel
    }
    pub fn matches(&self, caller: &str, stamp: &str) -> bool {
        self.caller == caller && self.stamp == stamp
    }
}
impl From<Source> for String {
    fn from(source: Source) -> Self {
        source.id()
    }
}
impl TryFrom<String> for Source {
    type Error = &'static str;
    fn try_from(id: String) -> Result<Self, Self::Error> {
        const BAD: &str = "无效的工具调用来源。";
        if id == "view" {
            return Ok(Self::view());
        }
        let (domain, rest) = id.split_once('/').ok_or(BAD)?;
        let domain = DOMAINS
            .into_iter()
            .find(|d| *d != Domain::View && d.name() == domain)
            .ok_or(BAD)?;
        let (caller, tail) = rest.split_once('/').ok_or(BAD)?;
        let (stamp, channel) = match tail.split_once('/') {
            Some((stamp, id)) if valid_tool_id(id) => (stamp, Some(id.to_owned())),
            Some(_) => return Err(BAD),
            None => (tail, None),
        };
        if !(1..=64).contains(&caller.len())
            || !caller
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
            || stamp.len() != 64
            || !stamp.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(BAD);
        }
        Ok(Self {
            channel,
            ..Self::service(domain, caller, stamp)
        })
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Endpoint {
    pub service: String,
    pub version: u64,
    pub publisher: Option<String>,
    pub contract_id: Option<String>,
}
#[derive(Default)]
pub(crate) struct Sources(BTreeMap<Source, (Endpoint, Vec<ToolGrant>)>);
impl Sources {
    pub fn new() -> Self {
        let mut sources = Self::default();
        sources.0.insert(Source::view(), Default::default());
        sources
    }
    pub fn add(&mut self, source: Source, endpoint: Endpoint, grant: ToolGrant) {
        debug_assert_eq!(grant.set.domain(), source.domain);
        debug_assert!(source.channel().is_none_or(|id| id == endpoint.service));
        self.0
            .entry(source)
            .or_insert_with(|| (endpoint, vec![]))
            .1
            .push(grant);
    }
    pub fn iter(&self) -> impl Iterator<Item = &Source> {
        self.0.keys()
    }
    pub(crate) fn for_service(
        &self,
        caller: &str,
        stamp: &str,
        service: &str,
        version: u64,
    ) -> Value {
        Value::Object(
            self.0
                .iter()
                .filter(|(source, (endpoint, _))| {
                    source.matches(caller, stamp)
                        && endpoint.service == service
                        && endpoint.version == version
                })
                .map(|(source, _)| (source.domain.name().to_owned(), json!(source)))
                .collect(),
        )
    }
    pub fn permits(&self, source: &Source, tool: Option<&Value>) -> bool {
        let Some((_, grants)) = self.0.get(source) else {
            return false;
        };
        let Some(tool) = tool else { return true };
        if source.domain == Domain::View {
            return Audience::View.visible(tool);
        }
        grants.iter().any(|g| {
            let audience = if g.set == ToolSet::Monitor {
                Audience::Monitor
            } else {
                source.domain.audience()
            };
            audience.visible(tool) && g.permits(tool)
        })
    }
    pub fn catalog(&self) -> Vec<Value> {
        self.0
            .iter()
            .map(|(source, (endpoint, _))| {
                let mut row = json!({"id":source, "label":source.domain.label()});
                if source.domain != Domain::View {
                    row["set"] = json!(source.domain);
                    row["caller"] = json!(source.caller);
                    row["callerStamp"] = json!(source.stamp);
                    // An old name-only consumer may see only its original
                    // singleton. Never alias another installation to it.
                    if endpoint.publisher.is_none() {
                        row["service"] = json!(endpoint.service);
                    }
                    if let Some(channel) = &source.channel {
                        row["channel"] = json!(channel);
                    }
                    row["endpoint"] = json!(endpoint);
                }
                row
            })
            .collect()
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

#[derive(Clone, PartialEq, Eq, Hash, Deserialize, serde::Serialize, Debug)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Tool {
    pub plugin: String,
    pub server: String,
    pub raw_name: String,
}
impl Tool {
    pub fn valid(&self) -> bool {
        valid_tool_id(&self.plugin) && valid_tool_id(&self.server) && valid_tool_id(&self.raw_name)
    }
    pub(crate) fn matches(&self, spec: &Value) -> bool {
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

#[derive(Clone, Debug)]
pub(crate) struct ToolGrant {
    pub set: ToolSet,
    only: Option<Vec<Tool>>,
}
impl ToolGrant {
    pub(crate) fn single_interactive(&self) -> Option<&Tool> {
        match (self.set, self.only.as_deref()) {
            (ToolSet::Interactive, Some([only])) => Some(only),
            _ => None,
        }
    }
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
    fn only_scoped_service_ids_and_the_self_view_can_roundtrip() {
        for domain in DOMAINS {
            let source = if domain == Domain::View {
                Source::view()
            } else {
                Source::service(domain, "sample.consumer", &"a".repeat(64))
            };
            assert_eq!(json!(source), source.id());
            assert_eq!(
                serde_json::from_value::<Source>(json!(source)).unwrap(),
                source
            );
        }
        for raw in [
            "chat",
            "macro",
            "interactive",
            "automation",
            "view/a/b",
            "interactive/a/v1",
        ] {
            assert!(serde_json::from_value::<Source>(json!(raw)).is_err());
        }
        assert_eq!(ToolSet::Monitor.domain(), Domain::Automation);
        assert!(ToolGrant::parse(&json!({"local":"view"})).is_err());
        assert!(ToolGrant::parse(&json!({"local":"chat"})).is_err());
    }
    #[test]
    fn channel_sources_require_one_exact_component_and_never_alias_the_single_service() {
        let stamp = "b".repeat(64);
        let single = Source::service(Domain::Automation, "pair", &stamp);
        let shared = Source::scoped(Domain::Automation, "pair", &stamp, Some("measure"));
        let sibling = Source::scoped(Domain::Automation, "pair", &stamp, Some("export"));
        assert_eq!(Source::try_from(shared.id()).unwrap(), shared);
        assert!(!single.same_caller(&shared));
        assert!(!sibling.same_caller(&shared));
        for suffix in ["", "/", "measure/", "measure/export", "bad id", "."] {
            assert!(Source::try_from(format!("{}/{suffix}", single.id())).is_err());
        }
        assert!(Source::try_from(format!("view/pair/{stamp}/measure")).is_err());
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
