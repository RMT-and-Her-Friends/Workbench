//! Service contracts are independent of provider identity and packaging.
mod access;
mod approval;
mod channels;
pub(crate) use channels::{Declaration, Grant as ChannelGrant};
pub(crate) mod delegation;
mod links;
pub(crate) mod selection;
use super::*;
use crate::domain::valid_tool_id;
pub(crate) use access::Access;
pub(crate) use approval::{Approval, text as review_text};

pub(super) fn package(settings: &Value) -> Result<(), String> {
    delegation::package(settings)?;
    links::package(settings)?;
    selection::package(settings)?;
    let runtime = &settings["runtimeService"];
    let requires = |cap: &str| {
        settings["requires"]["capabilities"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == cap))
    };
    let frontend = &settings["frontend"]["permissions"];
    skill::policy::frontend(frontend)?;
    if (skill::policy::requests(frontend)
        || Declaration::all(runtime).any(|d| skill::policy::requests(&d.policy["permissions"])))
        && !requires(skill::policy::CAPABILITY)
    {
        return Err("消费技能的服务和工作区须声明 skills.access.v1。".into());
    }
    let takes_over = settings["frontend"]["permissions"]
        .as_array()
        .is_some_and(|p| p.iter().any(|v| v == "tasks.handover"));
    if (takes_over
        || Declaration::all(runtime)
            .any(|entry| rmt_service_contract::supports_handover(entry.contract())))
        && !requires("tasks.handover.v1")
    {
        return Err("接管交互的服务和工作区须声明 tasks.handover.v1。".into());
    }
    for entry in Declaration::all(runtime) {
        approval::validate_pairs(entry.contract(), requires("services.prepared.v1"))?;
        let permissions = entry.policy["permissions"].as_array();
        for (permission, capability) in [
            ("data.private", "services.storage.v1"),
            ("service.inputs", "services.inputs.v1"),
        ] {
            if permissions.is_some_and(|items| items.iter().any(|v| v == permission))
                && !requires(capability)
            {
                return Err(format!("{permission} 须同时声明 {capability}。"));
            }
        }
        if entry.contract()["drain"] == true && !requires("services.drain.v1") {
            return Err("停用等待须声明 services.drain.v1。".into());
        }
        if entry.contract()["operations"]
            .as_object()
            .is_some_and(|ops| ops.values().any(|rule| rule.get("task").is_some()))
            && (!entry.policy["taskSource"].is_string()
                || !requires("tasks.admission.v1")
                || !requires("tasks.continuation.v1"))
        {
            return Err(
                "任务关联须声明 taskSource、tasks.admission.v1 和 tasks.continuation.v1。".into(),
            );
        }
    }
    Ok(())
}

/// One service endpoint within an installed package. Kept stable until a
/// retiring process is reaped. A slot alone never authorizes a request.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Slot {
    pub package: String,
    pub service: String,
    pub major: u64,
    pub legacy: bool,
}

impl Slot {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.package == other.package
            || (self.legacy && other.legacy && self.service == other.service)
    }
}

#[derive(Clone)]
pub struct Provider {
    pub id: String,
    pub(crate) activation: Activation,
    pub version: u64,
    pub(crate) multiplexed: bool,
    pub path: PathBuf,
    pub(crate) executable: Option<String>,
    pub(crate) permissions: HashSet<String>,
    pub(crate) inputs: Vec<String>,
    pub(crate) task_source: Option<String>,
    pub background: bool,
    pub(crate) startup: crate::tool_grants::Startup,
    pub contract: Value,
    pub node: Option<PathBuf>,
}
/// Slot names are never environment variable names. Only an external binding
/// for the exact installation can give a slot a value at process launch.
pub(crate) fn inputs(spec: &Value) -> Result<Vec<String>, String> {
    const INVALID: &str = "服务输入槽声明无效或未声明 service.inputs 权限。";
    let mut permissions = HashSet::new();
    if let Some(list) = spec.get("permissions") {
        for permission in list.as_array().ok_or(POLICY)? {
            if !valid_permission(permission) || !permissions.insert(permission.as_str().unwrap()) {
                return Err("服务声明了未知或重复的权限，请更新插件。".into());
            }
        }
    }
    if spec.get("environment").is_some() {
        return Err("服务仍使用已停用的环境变量声明，请更新插件。".into());
    }
    if permissions.contains("data.exchange") && !permissions.contains("data.private") {
        return Err("文件交换目录需要同时声明服务私有存储。".into());
    }
    if !permissions.contains("service.inputs") {
        return if spec.get("inputs").is_none() {
            Ok(vec![])
        } else {
            Err(INVALID.into())
        };
    }
    let names = spec["inputs"]
        .as_array()
        .filter(|a| (1..=16).contains(&a.len()))
        .ok_or(INVALID)?;
    let mut slots = vec![];
    let mut seen = HashSet::new();
    for name in names {
        let slot = name.as_str().ok_or(INVALID)?;
        if !(1..=48).contains(&slot.len())
            || !slot.as_bytes()[0].is_ascii_uppercase()
            || !slot
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            || !seen.insert(slot)
        {
            return Err(INVALID.into());
        }
        slots.push(slot.to_owned());
    }
    Ok(slots)
}

// Capability grants belong to the approved package revision. An executable
// and a script have the same wire format and the same set of possible grants.
impl Provider {
    pub(crate) fn tool_source(
        &self,
        domain: crate::tool_grants::Domain,
    ) -> crate::tool_grants::Source {
        crate::tool_grants::Source::scoped(
            domain,
            &self.activation.name,
            &self.activation.stamp,
            self.multiplexed.then_some(self.id.as_str()),
        )
    }
    pub(crate) fn tool_endpoint(&self) -> crate::tool_grants::Endpoint {
        crate::tool_grants::Endpoint {
            service: self.id.clone(),
            version: self.version,
            publisher: self.contract["publisher"].as_str().map(str::to_owned),
            contract_id: self.contract["contractId"].as_str().map(str::to_owned),
        }
    }
    pub(crate) fn slot(&self) -> Slot {
        Slot {
            package: self.activation.name.clone(),
            service: self.id.clone(),
            major: self.version,
            legacy: self.contract.get("publisher").is_none(),
        }
    }

    pub(crate) fn same_endpoint(&self, other: &Self) -> bool {
        self.activation == other.activation && self.id == other.id && self.version == other.version
    }

    #[cfg(test)]
    pub(crate) fn from_spec(
        activation: Activation,
        path: &Path,
        node: Option<PathBuf>,
        spec: &Value,
    ) -> Option<Self> {
        let mut items = Declaration::all(spec);
        let entry = items.next()?;
        if items.next().is_some() {
            return None;
        }
        Self::from_declaration(activation, path, node, entry)
    }

    pub(crate) fn from_declaration(
        activation: Activation,
        path: &Path,
        node: Option<PathBuf>,
        entry: Declaration<'_>,
    ) -> Option<Self> {
        let spec = entry.policy;
        let permissions = spec["permissions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        Some(Self {
            id: entry.id.to_owned(),
            activation,
            version: entry.version,
            multiplexed: entry.runtime.get("channels").is_some(),
            path: path.to_owned(),
            executable: entry.runtime["executable"].as_str().map(str::to_owned),
            permissions,
            inputs: inputs(spec).ok()?,
            task_source: spec["taskSource"].as_str().map(str::to_owned),
            background: spec["background"] == true,
            startup: crate::tool_grants::Startup::parse(&spec["contract"]).ok()?,
            contract: spec["contract"].clone(),
            node,
        })
    }
}

const BAD: &str = "服务标识、版本或入口无效。";
const POLICY: &str = "服务调用策略无效。";

fn identifier(value: &Value) -> bool {
    value.as_str().is_some_and(valid_tool_id)
}

fn valid_permission(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some(
            "data.private"
                | "data.exchange"
                | "window.session"
                | "journal.write"
                | "tools.catalog"
                | "tools.remember"
                | "skills.read"
                | "skills.manual"
                | "skills.automatic"
                | "service.inputs"
        )
    )
}

fn valid_operation(rule: &Value) -> bool {
    if !rule.is_object()
        || rule.get("requires").is_some_and(|v| !valid_scopes(v))
        || rule.get("write").is_some_and(|v| !v.is_boolean())
        || rule
            .get("receipt")
            .is_some_and(|v| v != "status" || rule["write"] == true || rule.get("picker").is_some())
        || rule
            .get("timeout")
            .is_some_and(|v| !matches!(v.as_u64(), Some(100..=1_800_000)))
        || rule.get("runAuthority").is_some_and(|v| !identifier(v))
        || rule.get("picker").is_some_and(|v| {
            !matches!(v.as_str(), Some("file" | "image"))
                || rule.get("approval").is_some()
                || rule.get("runAuthority").is_some()
        })
    {
        return false;
    }
    rule.get("approval")
        .is_none_or(|a| Approval::parse(a).is_some())
}

fn validate_contract(c: &Value) -> Result<(), String> {
    if !valid_scopes(&c["requires"]) || c.get("shortcuts").is_some_and(|v| !v.is_boolean()) {
        return Err(POLICY.into());
    }
    if let Some(sets) = c.get("toolSets") {
        crate::tool_grants::ToolGrant::parse(sets)?;
    }
    crate::tool_grants::Startup::parse(c)?;
    rmt_service_contract::validate(c)?;
    if let Some(ops) = c.get("operations") {
        for (op, rule) in ops.as_object().ok_or(POLICY)? {
            if !valid_tool_id(op) || !valid_operation(rule) {
                return Err(POLICY.into());
            }
        }
    }
    Ok(())
}

// Match one file immediately under bin/. An executable is never a command
// line, an absolute path, or a path selected by the caller of the service.
fn executable(path: &str) -> bool {
    let Some(file) = path.strip_prefix("bin/") else {
        return false;
    };
    let Some(stem) = file.strip_suffix(std::env::consts::EXE_SUFFIX) else {
        return false;
    };
    install::component(file) && install::component(stem) && file.len() <= 255
}

pub(super) fn validate(spec: &Value) -> Result<&str, String> {
    let program = entry(spec)?;
    policy(spec)?;
    Ok(program)
}

// Discovery must still identify an installed package whose former grants
// are unsupported. It may be inspected, uninstalled or upgraded, never run.
pub(super) fn entry(spec: &Value) -> Result<&str, String> {
    channels::validate_table(spec)?;
    if spec["api"] != rmt_workbench::platform::RUNTIME_API
        || spec.get("background").is_some_and(|v| !v.is_boolean())
        || spec.get("taskSource").is_some_and(|v| !identifier(v))
    {
        return Err(BAD.into());
    }
    match (spec.get("script"), spec.get("executable")) {
        (Some(v), None) if v == "server.mjs" => Ok("server.mjs"),
        (None, Some(v)) => v
            .as_str()
            .filter(|path| executable(path))
            .ok_or_else(|| BAD.into()),
        _ => Err(BAD.into()),
    }
}

pub(super) fn policy(spec: &Value) -> Result<(), String> {
    if spec.get("channels").is_some() {
        channels::validate_policy(spec)
    } else {
        capability_policy(spec)
    }
}

fn capability_policy(spec: &Value) -> Result<(), String> {
    inputs(spec)?;
    links::validate(spec)?;
    delegation::provider(spec)?;
    skill::policy::provider(spec)?;
    if let Some(contract) = spec.get("contract") {
        validate_contract(contract)?;
        for field in ["resume", "quiesce"] {
            if let Some(flag) = contract.get(field)
                && (!flag.is_boolean() || spec["background"] != true)
            {
                return Err(POLICY.into());
            }
        }
        if let Some(value) = contract.get("initializer") {
            let op = value.as_str().ok_or(POLICY)?;
            let rule = &contract["operations"][op];
            if spec["background"] != true
                || !rule.is_object()
                || rule["optional"] == true
                || rule.get("picker").is_some()
            {
                return Err(POLICY.into());
            }
        }
    }
    Ok(())
}

// Only old, unqualified declarations own a global name. Published
// contracts are reachable solely through a reviewed installation pair.
fn legacy_claims(spec: &Value) -> impl Iterator<Item = (&'static str, &str)> {
    let providers = spec["provides"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys().map(|id| ("服务", id.as_str())));
    providers
        .chain(
            spec["taskSource"]
                .as_str()
                .map(|source| ("任务来源", source)),
        )
        .filter(move |_| {
            spec.get("channels").is_none() && spec["contract"].get("publisher").is_none()
        })
}

pub(super) fn has_other_provider(
    home: &Path,
    name: &str,
    spec: &Value,
    settings: &BTreeMap<String, String>,
) -> Result<bool, String> {
    let dir = home.join("plugins");
    if !dir.try_exists().map_err(|_| UNSAFE)? {
        return Ok(false);
    }
    for root in folders(&dir)? {
        // Skip unrelated packages without hashing their executable trees.
        let Ok(raw) = read(&root.join("plugin.json")) else {
            continue;
        };
        let Ok(doc) = manifest(&raw, &mut vec![]) else {
            continue;
        };
        let Some(other) = doc["name"].as_str() else {
            continue;
        };
        if other == name || settings.get(other).is_none_or(|s| s == "off") {
            continue;
        }
        let Some(service) = doc
            .get("extensions")
            .and_then(|m| m.get("local.rmt.workbench"))
            .and_then(|m| m.get("runtimeService"))
        else {
            continue;
        };
        // A selected but currently incompatible installation still belongs
        // to the user. A default must not silently take over its service.
        if legacy_claims(service).any(|key| legacy_claims(spec).any(|k| k == key))
            && let Ok(plugin) = Plugin::discover(root, false, home)
            // A provider the user selected still occupies its place while
            // awaiting review. This check must never start that provider.
            && settings.get(other).is_some_and(|choice| plugin.requested_before(choice))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// Enabling a new provider must never displace an existing one, regardless
// of directory order. Ambiguous saved selections stay paused until resolved.
pub(super) fn resolve(
    plugins: &mut [Plugin],
    change: Option<&Change>,
    prefs: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let mut owners = BTreeMap::new();
    for (index, p) in plugins.iter().enumerate().filter(|(_, p)| p.enabled) {
        let Some(spec) = &p.runtime else { continue };
        for (kind, id) in legacy_claims(spec) {
            owners
                .entry((kind, id.to_owned()))
                .or_insert_with(Vec::new)
                .push(index);
        }
    }
    // Older versions allowed multiple enabled providers. Selecting one of
    // those already approved copies is the only way to resolve that tie.
    if let Some(c) = change.filter(|c| {
        c.enabled
            && plugins
                .iter()
                .any(|p| p.name == c.name && p.trusted(prefs.get(&p.name)))
    }) {
        for indices in owners.values() {
            if indices.iter().any(|&i| plugins[i].name == c.name) {
                for &i in indices {
                    if plugins[i].name != c.name {
                        plugins[i].enabled = false;
                        prefs.insert(plugins[i].name.clone(), "off".into());
                    }
                }
            }
        }
        for indices in owners.values_mut() {
            indices.retain(|&i| plugins[i].enabled);
        }
    }
    for ((kind, id), indices) in owners.into_iter().filter(|(_, entries)| entries.len() > 1) {
        let names = indices
            .iter()
            .map(|&i| plugins[i].name.as_str())
            .collect::<Vec<_>>()
            .join("、");
        if change.is_some_and(|c| c.enabled && indices.iter().any(|&i| plugins[i].name == c.name)) {
            return Err(format!(
                "{kind}「{id}」冲突，请先停用其他提供方（{names}）。"
            ));
        }
        let reason = format!("{kind}「{id}」已有多个提供方（{names}），已暂停。请选一个重新启用。");
        for index in indices {
            plugins[index].enabled = false;
            plugins[index].warnings.push(reason.clone());
        }
    }
    Ok(())
}

#[cfg(test)]
mod input_tests {
    use super::*;
    #[test]
    fn slots_require_explicit_permission_and_bounded_unambiguous_names() {
        let mut spec = json!({"permissions":["service.inputs"],"inputs":["REGION","PORT_2"]});
        assert_eq!(inputs(&spec).unwrap(), ["REGION", "PORT_2"]);
        for invalid in [
            json!(null),
            json!([]),
            json!(["REGION", "REGION"]),
            json!(["lower"]),
            json!(["1A"]),
            json!(["A=B"]),
            json!(["B\u{0000}"]),
            json!(["X".repeat(49)]),
            json!((0..17).map(|n| format!("TEST{n}")).collect::<Vec<_>>()),
        ] {
            spec["inputs"] = invalid;
            assert!(inputs(&spec).is_err());
        }
        assert!(inputs(&json!({"inputs":["REGION"]})).is_err());
        assert!(inputs(&json!({"permissions":["service.inputs"]})).is_err());
        assert!(inputs(&json!({"environment":["PATH"]})).is_err());
        assert!(inputs(&json!({"permissions":["service.environment"]})).is_err());
    }
}
