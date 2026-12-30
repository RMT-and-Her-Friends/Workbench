//! Per-skill data. This is never merged with a package's activation
//! requirements. A consumer without a dependency can still see the guide.
use crate::{domain::valid_tool_id, plugins::install, tool_grants::Tool};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const INVALID: &str = "技能的版本、依赖或资源声明不符合 x-workbench 约定。";

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Spec {
    pub version: Option<String>,
    #[serde(default)]
    pub requires: Needs,
    #[serde(default)]
    pub optional: Needs,
    #[serde(default)]
    pub resources: Vec<Resource>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Needs {
    pub capabilities: Vec<String>,
    pub services: Vec<Service>,
    pub tools: Vec<Tool>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Service {
    pub name: String,
    pub publisher: String,
    pub contract_id: String,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Resource {
    pub id: String,
    pub kind: Kind,
    pub version: String,
    #[serde(skip_serializing)]
    pub path: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Reference,
    Template,
    Example,
}

fn version(s: &str) -> bool {
    s.len() <= 64 && semver::Version::parse(s).is_ok()
}

fn resource_path(path: &str) -> bool {
    let mut parts = path.split('/');
    path.len() <= 240
        && matches!(
            parts.next(),
            Some("references" | "assets" | "examples" | "templates")
        )
        && parts.clone().count() <= 8
        && parts.all(|part| !part.starts_with('.') && install::component(part))
        && matches!(
            path.rsplit_once('.'),
            Some((_, "md" | "txt" | "json" | "csv" | "yaml" | "yml"))
        )
}

impl Spec {
    pub(super) fn parse(raw: Option<&serde_yaml_ng::Value>) -> Result<Self, String> {
        let Some(raw) = raw else {
            return Ok(Self::default());
        };
        let spec: Self = serde_yaml_ng::from_value(raw.clone()).map_err(|_| INVALID)?;
        let mut ids = HashSet::new();
        let mut files = HashSet::new();
        if spec.version.as_deref().is_some_and(|s| !version(s))
            || spec.resources.len() > 32
            || spec.resources.iter().any(|r| {
                !valid_tool_id(&r.id)
                    || !ids.insert(&r.id)
                    || !version(&r.version)
                    || !resource_path(&r.path)
                    || !files.insert(r.path.to_lowercase())
            })
        {
            return Err(INVALID.into());
        }
        let mut caps = HashSet::new();
        let mut services = HashSet::new();
        let mut tools = HashSet::new();
        for needs in [&spec.requires, &spec.optional] {
            if needs
                .capabilities
                .iter()
                .any(|s| s.len() > 128 || !s.split('.').all(valid_tool_id) || !caps.insert(s))
                || needs.services.iter().any(|s| {
                    !valid_tool_id(&s.name)
                        || !rmt_service_contract::valid_reference(&s.publisher, &s.contract_id)
                        || !(1..=9_007_199_254_740_991).contains(&s.version)
                        || !services.insert(&s.name)
                })
                || needs.tools.iter().any(|t| !t.valid() || !tools.insert(t))
                || caps.len() + services.len() + tools.len() > 64
            {
                return Err(INVALID.into());
            }
        }
        Ok(spec)
    }
}
