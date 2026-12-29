//! Service contracts are independent of provider identity and packaging.
mod access;
use super::*;
use crate::domain::valid_tool_id;
pub(crate) use access::Access;

// The complete set previously allowed by model.environment. New services may
// narrow this grant, never inherit arbitrary names from the user's environment.
const ENVIRONMENT: &[&str] = &["RMT_AI_BASE_URL", "RMT_AI_MODEL", "RMT_AI_API_KEY"];

#[derive(Clone)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub version: u64,
    pub path: PathBuf,
    pub stamp: String,
    pub(crate) executable: Option<String>,
    pub(crate) permissions: HashSet<String>,
    pub(crate) environment: Vec<&'static str>,
    pub(crate) task_source: Option<String>,
    pub background: bool,
    pub(crate) startup: crate::tool_grants::Startup,
    pub contract: Value,
    pub node: Option<PathBuf>,
}
/// Resolve only audited service inputs. Neither an entry path nor a service
/// identifier can grant access to any variable.
pub(crate) fn environment(spec: &Value) -> Result<Vec<&'static str>, String> {
    const INVALID: &str = "服务环境变量未获授权或声明无效。";
    let has = |name: &str| {
        spec["permissions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| p == name))
    };
    if !has("service.environment") {
        if spec.get("environment").is_some() {
            return Err(INVALID.into());
        }
        return Ok(if has("model.environment") {
            ENVIRONMENT.to_vec()
        } else {
            vec![]
        });
    }
    if has("model.environment") {
        return Err(INVALID.into());
    }
    let names = spec["environment"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or(INVALID)?;
    let mut allowed = vec![];
    for name in names {
        let key = ENVIRONMENT
            .iter()
            .copied()
            .find(|k| name == *k)
            .ok_or(INVALID)?;
        if allowed.contains(&key) {
            return Err(INVALID.into());
        }
        allowed.push(key);
    }
    Ok(allowed)
}

// Capability grants belong to the approved package revision. An executable
// and a script have the same wire format and the same set of possible grants.
impl Provider {
    pub(crate) fn from_spec(
        name: &str,
        stamp: &str,
        path: &Path,
        node: Option<PathBuf>,
        spec: &Value,
    ) -> Option<Self> {
        let (id, version) = spec["provides"].as_object()?.iter().next()?;
        let permissions = spec["permissions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        Some(Self {
            id: id.clone(),
            name: name.into(),
            version: version.as_u64()?,
            path: path.to_owned(),
            stamp: stamp.into(),
            executable: spec["executable"].as_str().map(str::to_owned),
            permissions,
            environment: environment(spec).ok()?,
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
            "data.root"
                | "window.session"
                | "journal.write"
                | "tools.catalog"
                | "tools.remember"
                | "service.environment"
                | "model.environment"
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
    let Some(approval) = rule.get("approval") else {
        return true;
    };
    let has_label = rule["itemLabel"].as_str().is_some_and(|s| {
        !s.trim().is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control)
    });
    match approval.as_str() {
        Some("decision") => true,
        Some("permission") => has_label && identifier(&rule["target"]),
        Some("import") => has_label && identifier(&rule["itemKind"]),
        _ => false,
    }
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
    let provides = spec["provides"].as_object().ok_or(BAD)?;
    if spec["api"] != rmt_workbench::platform::RUNTIME_API
        || provides.len() != 1
        // runtime.* carries lifecycle probes on every provider connection.
        || provides.contains_key("runtime")
        || !provides.iter().all(|(id,v)| valid_tool_id(id) && v.as_u64().is_some_and(|n| n > 0))
        || spec.get("background").is_some_and(|v| !v.is_boolean())
        || spec.get("taskSource").is_some_and(|v| !identifier(v))
    {
        return Err(BAD.into());
    }
    if let Some(permissions) = spec.get("permissions") {
        let mut seen = HashSet::new();
        for permission in permissions.as_array().ok_or(POLICY)? {
            if !valid_permission(permission) || !seen.insert(permission.as_str()) {
                return Err("服务声明了未知或重复的权限。".into());
            }
        }
    }
    environment(spec)?;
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
    match (spec.get("script"), spec.get("executable")) {
        (Some(v), None) if v == "server.mjs" => Ok("server.mjs"),
        (None, Some(v)) => v
            .as_str()
            .filter(|path| executable(path))
            .ok_or_else(|| BAD.into()),
        _ => Err(BAD.into()),
    }
}

fn claims(spec: &Value) -> impl Iterator<Item = (&'static str, &str)> {
    let providers = spec["provides"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys().map(|id| ("服务", id.as_str())));
    providers.chain(
        spec["taskSource"]
            .as_str()
            .map(|source| ("任务来源", source)),
    )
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
        if other == name || !settings.get(other).is_some_and(|s| hash(s)) {
            continue;
        }
        let Some(service) = doc
            .get("extensions")
            .and_then(|m| m.get("local.rmt.workbench"))
            .and_then(|m| m.get("runtimeService"))
        else {
            continue;
        };
        if claims(service).any(|key| claims(spec).any(|k| k == key))
            && let Ok(plugin) = Plugin::discover(root, false, home)
            && plugin.assessment.problem.is_none()
            && plugin.trusted(settings.get(other))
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
        for (kind, id) in claims(spec) {
            owners
                .entry((kind, id.to_owned()))
                .or_insert_with(Vec::new)
                .push(index);
        }
    }
    // Older versions allowed multiple enabled providers. Selecting one of
    // those already approved copies is the only way to resolve that tie.
    if let Some(c) = change.filter(|c| c.enabled && prefs.get(&c.name) == Some(&c.stamp)) {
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
mod environment_tests {
    use super::*;
    #[test]
    fn declared_environment_can_only_narrow_the_legacy_grant() {
        let mut spec =
            json!({"permissions":["service.environment"],"environment":["RMT_AI_MODEL"]});
        assert_eq!(environment(&spec).unwrap(), ["RMT_AI_MODEL"]);
        for invalid in [
            json!(null),
            json!([]),
            json!(["PATH"]),
            json!(["RMT_AI_MODEL", "RMT_AI_MODEL"]),
        ] {
            spec["environment"] = invalid;
            assert!(environment(&spec).is_err());
        }
        assert!(environment(&json!({"environment":["RMT_AI_MODEL"]})).is_err());
        assert_eq!(
            environment(&json!({"permissions":["model.environment"]})).unwrap(),
            ENVIRONMENT
        );
    }
}
