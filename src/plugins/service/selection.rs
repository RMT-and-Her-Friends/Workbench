//! Selection is kept by the platform, separately from package enablement.
//! A contract name may narrow discovery, but cannot choose an installation.
use super::*;
use serde::Serialize;

const CAPABILITY: &str = "services.bindings.v1";
const INVALID: &str =
    "提供方绑定须声明 services.bindings.v1、有效发布者、契约标识和明确的服务主版本。";
const DAMAGED: &str =
    "提供方选择记录无法读取或版本不兼容。原 service-bindings.json 已保留，请核对后刷新。";
const FILE: &str = "service-bindings.json";

fn major(m: &Value, service: &str) -> Option<u64> {
    let value = match (m["requiresServices"].get(service), m["uses"].get(service)) {
        (Some(v), None) | (None, Some(v)) => v.as_u64()?,
        _ => return None,
    };
    (1..=9_007_199_254_740_991)
        .contains(&value)
        .then_some(value)
}

pub(crate) fn package(settings: &Value) -> Result<(), String> {
    let spec = &settings["runtimeService"];
    let shared = spec.get("channels").is_some();
    if shared
        && !settings["requires"]["capabilities"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == channels::CAPABILITY))
    {
        return Err("共享服务须声明 services.channels.v1。".into());
    }
    let published = shared || spec["contract"].get("publisher").is_some();
    let consumer = &settings["frontend"];
    let needs = consumer.get("serviceContracts");
    if !published && needs.is_none() {
        return Ok(());
    }
    if !settings["requires"]["capabilities"]
        .as_array()
        .is_some_and(|list| list.iter().any(|v| v == CAPABILITY))
    {
        return Err(INVALID.into());
    }
    if published {
        if shared {
            channels::validate_table(spec)?;
        }
        for entry in Declaration::all(spec) {
            rmt_service_contract::validate(entry.contract())?;
        }
        if !spec["provides"].as_object().is_some_and(|m| {
            m.values()
                .all(|v| matches!(v.as_u64(), Some(1..=9_007_199_254_740_991)))
        }) {
            return Err(INVALID.into());
        }
    }
    if let Some(needs) = needs {
        for (id, reference) in needs
            .as_object()
            .filter(|m| !m.is_empty() && m.len() <= 64)
            .ok_or(INVALID)?
        {
            if !valid_tool_id(id)
                || major(consumer, id).is_none()
                || !reference.as_object().is_some_and(|m| m.len() == 2)
                || !reference["publisher"]
                    .as_str()
                    .zip(reference["contractId"].as_str())
                    .is_some_and(|(p, c)| rmt_service_contract::valid_reference(p, c))
            {
                return Err(INVALID.into());
            }
        }
    }
    Ok(())
}

pub(super) fn accepts(consumer: &Value, id: &str, contract: &Value) -> bool {
    match (
        consumer["serviceContracts"].get(id),
        contract.get("publisher"),
    ) {
        (None, None) => true,
        (Some(wanted), Some(publisher)) => {
            wanted["publisher"] == *publisher && wanted["contractId"] == contract["contractId"]
        }
        _ => false,
    }
}

#[derive(Clone, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Installation {
    pub plugin: String,
    pub stamp: String,
}

pub(crate) type Choices = BTreeMap<String, Installation>;

impl Plugin {
    pub(crate) fn routes_to(
        &self,
        service: &str,
        name: &str,
        stamp: &str,
        contract: &Value,
    ) -> bool {
        let Some(module) = self.frontend.as_ref() else {
            return false;
        };
        let manifest = &module["manifest"];
        if !accepts(manifest, service, contract) {
            return false;
        }
        contract.get("publisher").is_none()
            || self
                .selections
                .get(service)
                .is_some_and(|candidate| candidate.plugin == name && candidate.stamp == stamp)
    }

    pub(crate) fn bound_to(&self, p: &Provider) -> bool {
        self.routes_to(&p.id, &p.activation.name, &p.activation.stamp, &p.contract)
    }

    pub(crate) fn service_requirements(&self, catalog: &Catalog) -> Value {
        let Some(module) = &self.frontend else {
            return Value::Null;
        };
        let m = &module["manifest"];
        let Some(contracts) = m["serviceContracts"].as_object() else {
            return Value::Null;
        };
        if self.assessment.problem.is_some() {
            return Value::Null;
        }
        Value::Array(contracts.iter().filter_map(|(name,contract)|{
            let version=major(m,name)?;
            let choices:Vec<_>=catalog.plugins.iter().filter(|p|compatible(m,name,version,p).is_ok())
                .map(|p|json!({"plugin":p.name,"stamp":p.stamp,"version":p.version})).collect();
            Some(json!({"service":name,"version":version,"publisher":contract["publisher"],"contractId":contract["contractId"],
            "required":m["requiresServices"].get(name).is_some(),"selected":self.selections.get(name),"choices":choices}))
        }).collect())
    }
}

fn compatible(
    manifest: &Value,
    service: &str,
    version: u64,
    provider: &Plugin,
) -> Result<(), String> {
    const INCOMPATIBLE: &str = "提供方与所需的契约、主版本或方法权限不匹配。";
    let spec = provider.runtime.as_ref().ok_or(INCOMPATIBLE)?;
    let entry = Declaration::get(spec, service).ok_or(INCOMPATIBLE)?;
    let access = Access::declared(manifest, service, version, entry.contract());
    if !provider.services_ready()
        || entry.version != version
        || !access.listed()
        || access.operations().is_empty()
    {
        return Err(INCOMPATIBLE.into());
    }
    access.required()
}

// The consumer's stamp already includes package name, path, installation
// revision, executable bytes and the entire manifest, including the role.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    schema: u32,
    entries: BTreeMap<String, Choices>,
}

impl Store {
    fn load(home: &Path) -> Result<Self, String> {
        let path = home.join(FILE);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    schema: 1,
                    entries: BTreeMap::new(),
                });
            }
            Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => {}
            _ => return Err(DAMAGED.into()),
        }
        let raw = read(&path).map_err(|_| DAMAGED)?;
        let saved: Self = serde_json::from_slice(&raw).map_err(|_| DAMAGED)?;
        if saved.schema != 1
            || !saved.entries.iter().all(|(key, choices)| {
                hash(key)
                    && choices.iter().all(|(id, choice)| {
                        valid_tool_id(id)
                            && hash(&choice.stamp)
                            && (1..=64).contains(&choice.plugin.len())
                            && choice.plugin.bytes().all(|b| {
                                b.is_ascii_lowercase()
                                    || b.is_ascii_digit()
                                    || matches!(b, b'.' | b'-')
                            })
                    })
            })
        {
            return Err(DAMAGED.into());
        }
        Ok(saved)
    }
}

pub(crate) fn attach(home: &Path, plugins: &mut [Plugin], warnings: &mut Vec<String>) {
    match Store::load(home) {
        Ok(mut store) => {
            for p in plugins {
                p.selections = store.entries.remove(&p.stamp).unwrap_or_default();
            }
        }
        Err(issue) => warnings.push(issue),
    }
}

// Only the platform can construct this value. The wire request has no
// authority to write. Keep the exact approved pair until the writer lock.
mod edit {
    use super::*;
    const STALE: &str = "服务选择或安装已变化，请重新核对。";

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        consumer: String,
        stamp: String,
        service: String,
        previous: Value,
        provider: Value,
    }

    #[derive(Debug)]
    pub(crate) struct Proposal {
        revision: u64,
        request: Request,
        selected: Option<Installation>,
        pub(crate) text: String,
    }

    impl Request {
        fn check(&self, catalog: &Catalog) -> Result<(Option<Installation>, String), String> {
            let client = catalog
                .plugins
                .iter()
                .find(|p| p.name == self.consumer && p.stamp == self.stamp)
                .ok_or(STALE)?;
            if client.enabled {
                return Err("请先停用消费方，再更改提供方选择。".into());
            }
            let manifest = &client.frontend.as_ref().ok_or(STALE)?["manifest"];
            let service = &self.service;
            let reference = manifest["serviceContracts"].get(service).ok_or(STALE)?;
            let version = major(manifest, service).ok_or(STALE)?;
            let prior = client.selections.get(service);
            if self.previous != json!(prior)
                || self.provider == self.previous
                || client.assessment.problem.is_some()
            {
                return Err(STALE.into());
            }
            let selected = if self.provider.is_null() {
                None
            } else {
                let candidate: Installation =
                    serde_json::from_value(self.provider.clone()).map_err(|_| STALE)?;
                let provider = catalog
                    .plugins
                    .iter()
                    .find(|p| {
                        p.name == candidate.plugin
                            && p.stamp == candidate.stamp
                            && p.services_ready()
                    })
                    .ok_or(STALE)?;
                compatible(manifest, service, version, provider)?;
                Some(candidate)
            };
            let show = |p: &Installation| format!("{}　{}", p.plugin, p.stamp);
            let from = prior.map(show).unwrap_or_else(|| "未选择".to_owned());
            let to = selected
                .as_ref()
                .map(show)
                .unwrap_or_else(|| "解除选择".to_owned());
            let publisher = reference["publisher"].as_str().ok_or(STALE)?;
            let contract = reference["contractId"].as_str().ok_or(STALE)?;
            let text = format!(
                "确认更改此消费方的服务提供方？\n消费方　{}　{}\n服务　{service} v{version}\n契约　{publisher} / {contract}\n原选择　{from}\n新选择　{to}\n\n消费方仍保持停用。重新启用后，调用参数将交给选中的安装。不会转移旧授权或数据。",
                client.name, client.stamp
            );
            Ok((selected, text))
        }
    }

    impl Proposal {
        pub(crate) fn prepare(catalog: &Publication, params: &Value) -> Result<Box<Self>, String> {
            let request: Request = serde_json::from_value(params.clone()).map_err(|_| STALE)?;
            let (selected, text) = request.check(catalog)?;
            Ok(Box::new(Self {
                revision: catalog.revision,
                request,
                selected,
                text,
            }))
        }

        pub(crate) fn apply(
            self,
            current: &Publication,
            fresh: &mut Catalog,
            home: &Path,
        ) -> Result<(), String> {
            if current.revision != self.revision || self.request.check(fresh)?.0 != self.selected {
                return Err(STALE.into());
            }
            let mut store = Store::load(home)?;
            let p = fresh
                .plugins
                .iter_mut()
                .find(|p| p.stamp == self.request.stamp && p.name == self.request.consumer)
                .ok_or(STALE)?;
            let choices = store.entries.entry(p.stamp.clone()).or_default();
            if *choices != p.selections {
                return Err(STALE.into());
            }
            match self.selected {
                Some(installation) => {
                    choices.insert(self.request.service, installation);
                }
                None => {
                    choices.remove(&self.request.service);
                }
            }
            p.selections = choices.clone();
            if choices.is_empty() {
                store.entries.remove(&p.stamp);
            }
            let raw = serde_json::to_vec_pretty(&store).map_err(|_| DAMAGED)?;
            if raw.len() > 1024 * 1024 {
                return Err("提供方选择超过 1 MiB，已保留原记录。".into());
            }
            storage::write(&home.join(FILE), &raw)
                .map_err(|_| "无法确认提供方选择是否已保存，请刷新后核对。".into())
        }
    }
}
pub(crate) use edit::Proposal;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_require_explicit_support_and_exact_major_versions() {
        let mut need = json!({"frontend":{
            "uses":{"sample":1},
            "serviceContracts":{"sample":{"publisher":"lab.example","contractId":"example/sample"}}}});
        assert!(package(&need).is_err());
        need["requires"] = json!({"capabilities":[CAPABILITY]});
        package(&need).unwrap();
        let mut conflicts = need.clone();
        conflicts["frontend"]["requiresServices"] = json!({"sample":1});
        assert!(package(&conflicts).is_err());
        for invalid in [
            json!(0),
            json!(9_007_199_254_740_992_u64),
            json!(1.5),
            json!("1"),
            Value::Null,
        ] {
            need["frontend"]["uses"]["sample"] = invalid.clone();
            assert!(package(&need).is_err(), "{invalid}");
        }
        let mut service = json!({"runtimeService":{"provides":{"sample":1},
            "contract":{"publisher":"lab.example","contractId":"example/sample","operations":{"read":{}}}}});
        assert!(package(&service).is_err());
        service["requires"] = json!({"capabilities":[CAPABILITY]});
        package(&service).unwrap();
        service["runtimeService"]["provides"]["sample"] = json!(9_007_199_254_740_992_u64);
        assert!(package(&service).is_err());
    }
}
