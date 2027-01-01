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

// Preview is read-only. Never forward module bytes, launch arguments or saved bindings.
pub(crate) fn install_scope(ui: &Value, runtime: &Value, mcp: bool) -> Value {
    let mut needs = Vec::new();
    let mut collect = |m: &Value, channel: Option<&str>| {
        for (field, required) in [("requiresServices", true), ("uses", false)] {
            for (name, version) in m[field].as_object().into_iter().flatten() {
                let contract = &m["serviceContracts"][name];
                needs.push(json!({"service":name,"version":version,"required":required,"channel":channel,
                    "publisher":contract["publisher"],"contractId":contract["contractId"],
                    "native":required || contract.is_object() || m["servicePermissions"].get(name).is_some()}));
            }
        }
    };
    collect(ui, None);
    let mut offers = Vec::new();
    for entry in Declaration::all(runtime) {
        if let Some(client) = links::consumer(entry.policy) {
            collect(&client, Some(entry.id));
        }
        let c = entry.contract();
        offers.push(json!({"service":entry.id,"version":entry.version,"publisher":c["publisher"],"contractId":c["contractId"]}));
    }
    json!({"needs":needs,"offers":offers,"mixed":ui.is_object()&&runtime.is_object()&&!mcp,"shared":runtime.get("channels").is_some()})
}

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

type Choices = BTreeMap<String, Installation>;
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct Bindings {
    pub(crate) page: Choices,
    services: BTreeMap<String, Choices>,
}
impl Bindings {
    fn get(&self, channel: Option<&str>) -> Option<&Choices> {
        match channel {
            None => Some(&self.page),
            Some(id) => self.services.get(id),
        }
    }
}
// Page keys remain byte-for-byte compatible. Service keys are namespaced
// by both the full installation stamp and the approved channel.
fn owner(stamp: &str, channel: Option<&str>) -> String {
    channel.map_or_else(
        || stamp.to_owned(),
        |id| digest(format!("service-client/v1/{stamp}/{id}").as_bytes()),
    )
}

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
                .page
                .get(service)
                .is_some_and(|candidate| candidate.plugin == name && candidate.stamp == stamp)
    }

    pub(crate) fn bound_to(&self, p: &Provider) -> bool {
        self.routes_to(&p.id, &p.activation.name, &p.activation.stamp, &p.contract)
    }

    fn client(&self, channel: Option<&str>) -> Option<std::borrow::Cow<'_, Value>> {
        match channel {
            None => Some(std::borrow::Cow::Borrowed(
                &self.frontend.as_ref()?["manifest"],
            )),
            Some(id) => {
                let entry = Declaration::get(self.runtime.as_ref()?, id)?;
                Some(std::borrow::Cow::Owned(links::consumer(entry.policy)?))
            }
        }
    }
    fn clients(&self) -> impl Iterator<Item = &str> {
        self.runtime
            .iter()
            .flat_map(Declaration::all)
            .filter(|entry| entry.policy.get("links").is_some())
            .map(|entry| entry.id)
    }
    pub(in crate::plugins) fn linked_installation(
        &self,
        channel: &str,
        id: &str,
    ) -> Option<&Installation> {
        self.selections.services.get(channel)?.get(id)
    }

    pub(in crate::plugins) fn link_access(
        &self,
        channel: &str,
        target: &Provider,
        registration: Option<&rmt_service_contract::Registration>,
    ) -> Option<Vec<String>> {
        let choice = self.linked_installation(channel, &target.id)?;
        if choice.plugin != target.activation.name || choice.stamp != target.activation.stamp {
            return None;
        }
        let manifest = self.client(Some(channel))?;
        let access = Access::new(&manifest, target, registration);
        if !access.listed() || access.required().is_err() {
            return None;
        }
        let methods = manifest["requiredOperations"][&target.id].as_array()?;
        methods
            .iter()
            .map(|m| {
                m.as_str()
                    .filter(|name| links::callable(&target.contract, name))
                    .map(str::to_owned)
            })
            .collect()
    }
    pub(crate) fn service_requirements(&self, catalog: &Catalog) -> Value {
        if self.assessment.problem.is_some() {
            return Value::Null;
        }
        let mut requirements = vec![];
        for channel in std::iter::once(None).chain(self.clients().map(Some)) {
            let Some(m) = self.client(channel) else {
                continue;
            };
            let Some(contracts) = m["serviceContracts"].as_object() else {
                continue;
            };
            for (name, contract) in contracts {
                let Some(version) = major(&m, name) else {
                    continue;
                };
                let choices: Vec<_> = catalog
                    .plugins
                    .iter()
                    .filter(|p| compatible(&m, name, version, p, channel).is_ok())
                    .map(|p| json!({"plugin":p.name,"stamp":p.stamp,"version":p.version}))
                    .collect();
                let mut row = json!({"service":name,"version":version,"publisher":contract["publisher"],"contractId":contract["contractId"],
                    "required":m["requiresServices"].get(name).is_some(),
                    "selected":self.selections.get(channel).and_then(|s|s.get(name)), "choices":choices});
                if let Some(id) = channel {
                    row["channel"] = json!(id);
                    row["operations"] = m["requiredOperations"][name].clone();
                    row["permissions"] = m["servicePermissions"][name].clone();
                }
                requirements.push(row);
            }
        }
        if requirements.is_empty() {
            Value::Null
        } else {
            Value::Array(requirements)
        }
    }
}

fn compatible(
    manifest: &Value,
    service: &str,
    version: u64,
    provider: &Plugin,
    channel: Option<&str>,
) -> Result<(), String> {
    const INCOMPATIBLE: &str = "提供方与所需的契约、主版本或方法权限不匹配。";
    let spec = provider.runtime.as_ref().ok_or(INCOMPATIBLE)?;
    let entry = Declaration::get(spec, service).ok_or(INCOMPATIBLE)?;
    let access = Access::declared(manifest, service, version, entry.contract());
    if !provider.services_ready()
        || entry.version != version
        || (channel.is_some()
            && !manifest["requiredOperations"][service]
                .as_array()
                .is_some_and(|ops| {
                    ops.iter().all(|name| {
                        name.as_str()
                            .is_some_and(|s| links::callable(entry.contract(), s))
                    })
                }))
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

// Include selections of inactive contributions only in the uninstall review.
// The runtime bindings below remain limited to the granted channels.
fn installed_selections(p: &mut Plugin, store: Option<&Store>) {
    p.installed_scope["unavailable"] = json!(store.is_none());
    for need in p.installed_scope["needs"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        let selected = store.and_then(|s| {
            need["publisher"].as_str()?;
            let key = owner(&p.stamp, need["channel"].as_str());
            s.entries.get(&key)?.get(need["service"].as_str()?)
        });
        need["selected"] = json!(selected);
    }
}

pub(crate) fn attach(home: &Path, plugins: &mut [Plugin], warnings: &mut Vec<String>) {
    match Store::load(home) {
        Ok(mut store) => {
            for p in plugins {
                installed_selections(p, Some(&store));
                p.selections = Bindings {
                    page: store.entries.remove(&p.stamp).unwrap_or_default(),
                    services: p
                        .clients()
                        .map(|id| {
                            (
                                id.to_owned(),
                                store
                                    .entries
                                    .remove(&owner(&p.stamp, Some(id)))
                                    .unwrap_or_default(),
                            )
                        })
                        .collect(),
                };
            }
        }
        Err(issue) => {
            for p in plugins {
                installed_selections(p, None);
            }
            warnings.push(issue);
        }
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
        channel: Option<String>,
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
            let channel = self.channel.as_deref();
            let m = client.client(channel).ok_or(STALE)?;
            let manifest = m.as_ref();
            let service = &self.service;
            let reference = manifest["serviceContracts"].get(service).ok_or(STALE)?;
            let version = major(manifest, service).ok_or(STALE)?;
            let prior = client.selections.get(channel).ok_or(STALE)?.get(service);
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
                compatible(manifest, service, version, provider, channel)?;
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
            let scope = channel
                .map(|id| {
                    format!(
                        "\n服务通道　{id}\n权限　{}\n方法　{}",
                        manifest["servicePermissions"][service],
                        manifest["requiredOperations"][service]
                    )
                })
                .unwrap_or_default();
            let text = format!(
                "确认更改此消费方的服务提供方？\n消费方　{}　{}{scope}\n服务　{service} v{version}\n契约　{publisher} / {contract}\n原选择　{from}\n新选择　{to}\n\n消费方仍保持停用。重新启用后，调用参数将交给选中的安装。不会转移旧授权或数据。",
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
            let channel = self.request.channel.as_deref();
            let key = owner(&p.stamp, channel);
            let choices = store.entries.entry(key.clone()).or_default();
            if Some(&*choices) != p.selections.get(channel) {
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
            *match channel {
                Some(id) => p.selections.services.get_mut(id).ok_or(STALE)?,
                None => &mut p.selections.page,
            } = choices.clone();
            if choices.is_empty() {
                store.entries.remove(&key);
            }
            installed_selections(p, Some(&store));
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
