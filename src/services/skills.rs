//! One consumer pair and method at a time. Catalog entries are descriptions,
//! never bearer credentials. The pipe writer resolves the reviewed selection
//! again and is the only code that can attach the selected text to a call.
use super::*;
use crate::plugins::{
    digest,
    skill::{
        Needs, Skill,
        policy::{DENIED, Mode, Rule},
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const STALE: &str = "技能、来源、依赖或使用范围已变化，请重新核对。";
const INVALID: &str = "技能选择或资源列表无效。";
const LIMIT: &str = "本次技能内容过多，请减少所选技能或资源。";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Query {
    service: String,
    version: u64,
    operation: String,
    stamp: String,
    activation_id: String,
    #[serde(default)]
    automatic: bool,
    #[serde(default)]
    tools: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Choice {
    id: String,
    revision: String,
    context: String,
    mode: Mode,
    #[serde(default)]
    resources: Vec<String>,
}

struct Candidate {
    skill: Arc<Skill>,
    meta: Value,
    activation: Activation,
    modes: Vec<Mode>,
}

struct CatalogScope<'a> {
    catalog: &'a Publication,
    consumer: &'a Activation,
    provider: &'a Provider,
    operation: &'a str,
    tool_specs: Vec<Value>,
    allowed: Vec<Mode>,
    discover: bool,
}

fn fingerprint(value: &impl Serialize) -> String {
    digest(&serde_json::to_vec(value).expect("serializable skill identity"))
}

impl<'a> CatalogScope<'a> {
    fn new(
        catalog: &'a Publication,
        registry: &Arc<Registry>,
        consumer: &'a Activation,
        provider: &'a Provider,
        operation: &'a str,
        rule: &Rule,
        tools: &[String],
    ) -> Result<Self, String> {
        if !catalog.bound(consumer, provider) || !catalog.runtime_enabled(provider) {
            return Err(STALE.into());
        }
        let (allowed, discover) = catalog
            .with_frontend(&consumer.name, &consumer.stamp, |m| {
                let access = Access::new(m, provider, None);
                access.required()?;
                access.authorize(operation)?;
                let has = |s: &str| {
                    m["permissions"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|p| p == s))
                };
                if !has("skills.catalog") {
                    return Err(DENIED.to_string());
                }
                let allowed = rule
                    .modes
                    .iter()
                    .copied()
                    .filter(|mode| {
                        has("skills.read")
                            && has(mode.permission())
                            && provider.permissions.contains("skills.read")
                            && provider.permissions.contains(mode.permission())
                            && (*mode != Mode::Automatic || has("skills.discover"))
                    })
                    .collect();
                Ok((allowed, has("skills.discover")))
            })
            .ok_or(DENIED)??;
        let mut tool_specs = vec![];
        if !tools.is_empty() {
            let selection: BTreeSet<_> = tools.iter().map(String::as_str).collect();
            if tools.len() > 512
                || tools.len() != selection.len()
                || selection.iter().any(|s| s.is_empty() || s.len() > 256)
            {
                return Err(INVALID.into());
            }
            let grant = rule.grant(&provider.contract)?.ok_or(DENIED)?;
            for entry in registry.service_entries(provider, &grant, None)? {
                if entry.spec["name"]
                    .as_str()
                    .is_some_and(|n| selection.contains(n))
                {
                    tool_specs.push(entry.spec)
                }
            }
        }
        Ok(Self {
            catalog,
            consumer,
            provider,
            operation,
            tool_specs,
            allowed,
            discover,
        })
    }

    fn dependencies(&self, needs: &Needs, bindings: &mut Vec<Value>) -> Vec<String> {
        let mut missing = vec![];
        for cap in &needs.capabilities {
            if !crate::plugins::host_info()["capabilities"]
                .as_array()
                .is_some_and(|items| items.iter().any(|c| c == cap))
            {
                missing.push(format!("宿主能力 {cap}"));
            }
        }
        for s in &needs.services {
            let found = self.catalog.serving(self.consumer, &s.name).filter(|p| {
                p.version == s.version
                    && p.contract["publisher"] == s.publisher
                    && p.contract["contractId"] == s.contract_id
                    && self.catalog.runtime_enabled(p)
                    && p.activation.admission().is_ok()
                    && self
                        .catalog
                        .with_frontend(&self.consumer.name, &self.consumer.stamp, |m| {
                            let a = Access::new(m, p, None);
                            a.required().is_ok() && !a.operations().is_empty()
                        })
                        == Some(true)
            });
            match found {
                Some(p) => bindings.push(json!([s.name, p.activation.id()])),
                None => missing.push(format!(
                    "服务 {} v{}（{} / {}）",
                    s.name, s.version, s.publisher, s.contract_id
                )),
            }
        }
        for t in &needs.tools {
            let mut matched = self.tool_specs.iter().filter(|s| t.matches(s));
            let Some(spec) = matched.next().filter(|_| matched.next().is_none()) else {
                missing.push(format!(
                    "本次工具范围 {}/{}/{}",
                    t.plugin, t.server, t.raw_name
                ));
                continue;
            };
            if let Some(a) = spec["sourceStamp"]
                .as_str()
                .and_then(|stamp| self.catalog.activation(&t.plugin, stamp))
            {
                bindings.push(json!([t, a.id(), spec["definition"], spec["grantId"]]));
            } else {
                missing.push(format!("工具来源 {}/{}/{}", t.plugin, t.server, t.raw_name));
            }
        }
        missing
    }

    fn candidates(&self, automatic: bool) -> Result<Vec<Candidate>, String> {
        if automatic && !self.discover {
            return Err(DENIED.into());
        }
        let mut results = vec![];
        for plugin in self
            .catalog
            .plugins
            .iter()
            .filter(|p| p.enabled && !p.skills.is_empty())
        {
            let Some(source) = self.catalog.activation(&plugin.name, &plugin.stamp) else {
                continue;
            };
            if source.admission().is_err() {
                continue;
            }
            for skill in &plugin.skills {
                if automatic && !skill.automatic() {
                    continue;
                }
                let id = fingerprint(&("skills.access.v1", plugin.source_id(), &skill.command));
                let mut bindings = vec![];
                let (required, optional) = skill.needs();
                let missing = self.dependencies(required, &mut bindings);
                let limited = self.dependencies(optional, &mut bindings);
                let modes = self
                    .allowed
                    .iter()
                    .filter(|m| match m {
                        Mode::Read => true,
                        Mode::Manual => missing.is_empty() && skill.manual(),
                        Mode::Automatic => missing.is_empty() && skill.automatic(),
                    })
                    .copied()
                    .collect::<Vec<_>>();
                let context = fingerprint(&(
                    &id,
                    &skill.revision,
                    self.consumer.id(),
                    self.provider.activation.id(),
                    &self.provider.id,
                    self.operation,
                    source.id(),
                    &bindings,
                    &modes,
                ));
                let mut meta = skill.view();
                meta["id"] = json!(id);
                meta["context"] = json!(context);
                meta["source"] =
                    json!({"plugin":plugin.name,"stamp":plugin.stamp,"owner":plugin.source_id()});
                meta["missing"] = json!(missing);
                meta["limited"] = json!(limited);
                meta["modes"] = json!(modes);
                results.push(Candidate {
                    skill: skill.clone(),
                    meta,
                    activation: source.clone(),
                    modes,
                });
            }
        }
        Ok(results)
    }
}

pub(super) fn list(
    catalog: &Publication,
    registry: &Arc<Registry>,
    params: &Value,
) -> Result<Value, String> {
    if params.get("verify").is_some() {
        return Err(INVALID.into());
    }
    let q: Query = serde_json::from_value(params["skillsFor"].clone()).map_err(|_| INVALID)?;
    let consumer = catalog.caller(params).ok_or(DENIED)?;
    let provider = catalog
        .serving(consumer, &q.service)
        .filter(|p| {
            p.version == q.version
                && p.activation.stamp == q.stamp
                && p.activation.id() == q.activation_id
        })
        .ok_or(STALE)?;
    let rule = Rule::parse(&provider.contract, &q.operation)?;
    let scope = CatalogScope::new(
        catalog,
        registry,
        consumer,
        &provider,
        &q.operation,
        &rule,
        &q.tools,
    )?;
    let entries = scope
        .candidates(q.automatic)?
        .into_iter()
        .map(|s| s.meta)
        .collect::<Vec<_>>();
    if !catalog.if_current(|| {}) {
        return Err(STALE.into());
    }
    Ok(Value::Array(entries))
}

#[derive(Debug)]
pub(super) struct Offer {
    request: String,
    text: String,
    lease: Arc<Lease>,
    approved: bool,
}
#[derive(Debug)]
pub(super) struct Lease {
    operation: String,
    choices: Vec<Choice>,
    tools: Vec<String>,
    sources: Vec<(Activation, crate::plugins::AdmissionWindow)>,
}

fn ordered(mut choices: Vec<Choice>) -> Result<Vec<Choice>, String> {
    if !(1..=8).contains(&choices.len())
        || choices.iter().any(|c| {
            c.resources.len() > 32
                || c.resources.iter().collect::<HashSet<_>>().len() != c.resources.len()
                || [&c.id, &c.context, &c.revision]
                    .iter()
                    .any(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Err(INVALID.into());
    }
    // A hand-picked guide wins over an automatic suggestion. Retain the
    // user's order within each group and never union requested resources.
    choices.sort_by_key(|c| c.mode == Mode::Automatic);
    let mut result: Vec<Choice> = vec![];
    for c in choices {
        if let Some(old) = result.iter().find(|o| o.id == c.id) {
            if old == &c
                || old.mode == Mode::Manual
                    && c.mode == Mode::Automatic
                    && old.context == c.context
                    && old.revision == c.revision
            {
                continue;
            }
            return Err(INVALID.into());
        }
        result.push(c)
    }
    Ok(result)
}

fn resolve(scope: &CatalogScope<'_>, choices: &[Choice]) -> Result<Vec<Candidate>, String> {
    let mut current = scope
        .candidates(false)?
        .into_iter()
        .map(|c| (c.meta["id"].as_str().unwrap().to_string(), c))
        .collect::<BTreeMap<_, _>>();
    choices
        .iter()
        .map(|c| {
            let candidate = current.remove(&c.id).ok_or(STALE)?;
            if candidate.meta["context"] != c.context || candidate.skill.revision != c.revision {
                return Err(STALE.into());
            }
            if !candidate.modes.contains(&c.mode)
                || c.resources
                    .iter()
                    .any(|id| !candidate.skill.has_resource(id))
            {
                return Err(DENIED.into());
            }
            Ok(candidate)
        })
        .collect()
}

impl Offer {
    pub(super) fn prepare(
        catalog: &Publication,
        registry: &Arc<Registry>,
        caller: &Activation,
        provider: &Provider,
        req: &Request,
    ) -> Result<Box<Self>, String> {
        let p = &req.params;
        let operation = p["operation"].as_str().ok_or(INVALID)?;
        let rule = Rule::parse(&provider.contract, operation)?;
        let choices = ordered(serde_json::from_value(p["skills"].clone()).map_err(|_| INVALID)?)?;
        let tools = match rule.selection.as_ref() {
            Some(key) => serde_json::from_value::<Vec<String>>(p["params"][key].clone())
                .map_err(|_| INVALID)?,
            None => vec![],
        };
        let scope = CatalogScope::new(
            catalog, registry, caller, provider, operation, &rule, &tools,
        )?;
        let selected = resolve(&scope, &choices)?;
        let mut lines = vec![
            "仅为本次请求交付以下技能内容？".to_owned(),
            format!("发起插件　{}（{}）", caller.name, caller.stamp),
            format!(
                "接收服务　{} · {}.{}（{}）",
                provider.activation.name, provider.id, operation, provider.activation.stamp
            ),
        ];
        let mut sources = vec![];
        for (c, s) in choices.iter().zip(selected) {
            let kind = match c.mode {
                Mode::Read => "仅阅读",
                Mode::Manual => "手选使用",
                Mode::Automatic => "允许自动选择",
            };
            lines.push(format!(
                "{kind}　{}　内容版本 {}",
                s.skill.command, c.revision
            ));
            lines.push(format!(
                "来源　{}（{}）",
                s.activation.name, s.activation.stamp
            ));
            if !c.resources.is_empty() {
                lines.push(format!("随附资料　{}", c.resources.join("、")))
            }
            sources.push((s.activation.clone(), s.activation.admission()?));
        }
        lines.push("仅本次交付正文及列明的资料。接收服务可读取这些内容，涉及联网时请核对接收方。工具执行仍须单独授权。".into());
        Ok(Box::new(Self {
            request: fingerprint(req),
            text: lines.join("\n"),
            lease: Arc::new(Lease {
                operation: operation.into(),
                choices,
                tools,
                sources,
            }),
            approved: false,
        }))
    }
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
    pub(super) fn approve(&mut self) {
        self.approved = true
    }
    pub(super) fn bind(self, req: &Request) -> Result<Arc<Lease>, String> {
        if !self.approved || self.request != fingerprint(req) {
            return Err(DENIED.into());
        }
        Ok(self.lease)
    }
}

impl Lease {
    pub(super) fn current(&self, catalog: &Publication) -> bool {
        self.sources
            .iter()
            .all(|(source, window)| catalog.active(source) && source.accept(window, || {}))
    }
    pub(super) fn load(
        &self,
        catalog: &Publication,
        registry: &Arc<Registry>,
        caller: &Activation,
        provider: &Provider,
    ) -> Result<Value, String> {
        if !self.current(catalog) {
            return Err(STALE.into());
        }
        let rule = Rule::parse(&provider.contract, &self.operation)?;
        let scope = CatalogScope::new(
            catalog,
            registry,
            caller,
            provider,
            &self.operation,
            &rule,
            &self.tools,
        )?;
        let selected = resolve(&scope, &self.choices)?;
        let mut bytes = 0;
        let mut data = vec![];
        for (c, s) in self.choices.iter().zip(selected) {
            let content = s.skill.load(&c.resources)?;
            bytes += serde_json::to_vec(&content).map_err(|_| INVALID)?.len();
            if bytes > 4 * 1024 * 1024 {
                return Err(LIMIT.into());
            }
            let mut item = s.meta;
            item["mode"] = json!(c.mode);
            item.as_object_mut()
                .unwrap()
                .extend(content.as_object().unwrap().clone());
            data.push(item);
        }
        // A dependency can be revoked while files are being read.
        let scope = CatalogScope::new(
            catalog,
            registry,
            caller,
            provider,
            &self.operation,
            &rule,
            &self.tools,
        )?;
        resolve(&scope, &self.choices)?;
        Ok(Value::Array(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_is_manual_first_and_duplicates_do_not_add_an_attachment() {
        let guide = |name: &str, mode| Choice {
            id: name.repeat(64),
            revision: "b".repeat(64),
            context: "c".repeat(64),
            mode,
            resources: vec![],
        };
        let manual = guide("a", Mode::Manual);
        let other = guide("d", Mode::Manual);
        let auto = guide("e", Mode::Automatic);
        let mut first = guide("a", Mode::Automatic);
        first.resources.push("unrequested".to_string());
        let selected = ordered(vec![
            auto.clone(),
            first,
            manual.clone(),
            other.clone(),
            manual.clone(),
        ])
        .unwrap();
        assert_eq!(selected, [manual.clone(), other.clone(), auto]);
        let mut changed = manual.clone();
        changed.revision = "f".repeat(64);
        assert!(ordered(vec![manual, changed]).is_err());
    }
}
