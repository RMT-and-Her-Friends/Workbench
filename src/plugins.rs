//! Local Agent Plugins 1.1.0. Discovery never executes a plugin.
mod activation;
#[cfg(test)]
mod compat;
mod directory;
pub(crate) mod disclosure;
pub(crate) mod erasure;
pub(crate) mod execution;
pub(crate) mod frontend;
pub(crate) mod install;
mod private_files;
pub(crate) mod service;
pub(crate) mod service_storage;
pub(crate) use activation::{Activation, AdmissionWindow, Pause};
pub(crate) use directory::{Directory, Publication, Publisher};
pub(crate) mod skill;
use skill::Skill;
pub(crate) mod stdio;
mod tool_metadata;
pub(crate) mod workspace_data;

pub(crate) use rmt_workbench::platform::host_info;
use rmt_workbench::platform::{Assessment, Environment, Node};
use rmt_workbench::storage;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Instance {
    #[default]
    Shared,
    Isolated,
    Exclusive,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ServicePolicy {
    #[serde(default)]
    pub instance: Instance,
    pub concurrency: Option<std::num::NonZeroUsize>,
    #[serde(default, rename = "sessionPreview")]
    pub session_preview: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Launch {
    pub(crate) command: PathBuf,
    #[serde(default)]
    pub(crate) args: Vec<String>,
    #[serde(default)]
    pub(crate) env: BTreeMap<String, String>,
    #[serde(skip)]
    pub(crate) cwd: Option<PathBuf>,
    #[serde(skip)]
    pub(crate) policy: ServicePolicy,
}

fn service_policies(
    settings: &Value,
    launches: &mut Vec<(String, Launch)>,
    warnings: &mut Vec<String>,
) {
    let Some(services) = settings.get("services") else {
        return;
    };
    let Some(map) = services.as_object() else {
        warnings.push("services 应按 MCP 服务名声明实例策略，已停用此插件的服务。".into());
        launches.clear();
        return;
    };
    for key in map.keys() {
        if !launches.iter().any(|(name, _)| name == key) {
            warnings.push(format!("实例策略引用了不可用的服务「{key}」。"));
        }
    }
    launches.retain_mut(|(name, launch)| {
        let Some(value) = map.get(name) else {
            return true;
        };
        // Never silently share a service whose isolation declaration is invalid.
        if value.is_object()
            && !value.get("concurrency").is_some_and(Value::is_null)
            && let Ok(policy) = serde_json::from_value::<ServicePolicy>(value.clone())
            && (!policy.session_preview || policy.instance == Instance::Isolated)
            && policy
                .concurrency
                .is_none_or(|n| n.get() <= tokio::sync::Semaphore::MAX_PERMITS)
        {
            launch.policy = policy;
            return true;
        }
        warnings.push(format!(
            "服务「{name}」实例策略无效，已停用。请检查 instance、concurrency 和 sessionPreview（仅限 isolated）。"
        ));
        false
    });
}

const SCHEMA: &str = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json";
pub(crate) use rmt_tool_contract::policy::*;

// Validate cross-contribution constraints in both preview and discovery.
// An incompatible installed revision remains inspectable and removable.
fn declarations(settings: &Value) -> Result<Map<String, Value>, String> {
    service::package(settings)?;
    tool_metadata::read(settings)
}

fn valid_scopes(v: &Value) -> bool {
    v.as_array().is_some_and(|a| {
        !a.is_empty()
            && a.len() <= 64
            && a.iter().all(|s| {
                s.as_str().is_some_and(|v| {
                    v.len() <= 128 && v.split('.').all(crate::domain::valid_tool_id)
                })
            })
    })
}

const INVALID: &str = "plugin.json 不符合 Agent Plugins 1.1.0。";
const STALE: &str = "插件已变化，请刷新后重新确认。";
const UNSAFE: &str = "路径无效、不可访问或指向包外。";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    name: String,
    stamp: String,
    enabled: bool,
    #[serde(rename = "allowFrontend")]
    allow_frontend: Option<bool>,
    #[serde(rename = "allowServices")]
    allow_services: Option<Vec<String>>,
    #[serde(rename = "waitId")]
    wait_id: Option<String>,
}

impl Change {
    #[cfg(plugin_trial)]
    pub(crate) fn trial(plugin: Plugin) -> Self {
        Self {
            enabled: true,
            ..Self::disable(plugin.name, plugin.stamp)
        }
    }

    pub(crate) fn disable(name: String, stamp: String) -> Self {
        Self {
            name,
            stamp,
            enabled: false,
            allow_frontend: None,
            allow_services: None,
            wait_id: None,
        }
    }

    fn grant(&self, plugin: &Plugin) -> Result<Option<service::ChannelGrant>, String> {
        if self.wait_id.is_some() && self.enabled {
            return Err("停用等待编号不能用于启用插件。".into());
        }
        if self.name != plugin.name || self.stamp != plugin.stamp {
            return Err(STALE.into());
        }
        if !self.enabled {
            return if self.allow_frontend.is_some() || self.allow_services.is_some() {
                Err("停用插件时不能指定服务授权。".into())
            } else {
                Ok(None)
            };
        }
        if let Some(error) = &plugin.assessment.problem {
            return Err(error.clone());
        }
        if plugin.enabled
            && (plugin.shared_services()
                || plugin.mixed()
                || self.allow_frontend.is_some()
                || self.allow_services.is_some())
        {
            return Err("修改服务授权前请先停用插件。".into());
        }
        service::ChannelGrant::scope(plugin, self.allow_frontend, self.allow_services.as_deref())
    }

    pub(crate) fn enabling(&self) -> Option<&str> {
        self.enabled.then_some(&self.name)
    }
}

#[derive(Clone)]
pub struct Catalog {
    pub plugins: Vec<Plugin>,
    pub dir: PathBuf,
    pub warnings: Vec<String>,
}
#[derive(Clone)]
pub struct Plugin {
    pub name: String,
    owner: install::data::Owner,
    pending_review: Option<execution::Review>,
    execution_context: String,
    pub enabled: bool,
    pub bundled: bool,
    managed: bool,
    pub(crate) launches: Vec<(String, Launch)>,
    pub skills: Vec<Arc<Skill>>,
    pub(crate) error_hints: Arc<BTreeMap<String, String>>,
    contributions: Map<String, Value>,
    editors: Value,
    views: Value,
    pub(crate) root: PathBuf,
    display_name: String,
    description: String,
    version: String,
    requires: Option<Map<String, Value>>,
    assessment: Assessment,
    pub stamp: String,
    pub(crate) frontend: Option<Value>,
    pub(crate) runtime: Option<Value>,
    // Management metadata only. Never use these unprojected declarations for routing.
    installed_scope: Value,
    selections: service::selection::Bindings,
    warnings: Vec<String>,
}

fn valid_extensions(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|m| m.values().all(Value::is_object))
}

fn package_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.contains("..")
        && !name.contains("--")
        && !name.starts_with(['.', '-'])
        && !name.ends_with(['.', '-'])
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
}

fn manifest(bytes: &[u8], warnings: &mut Vec<String>) -> Result<Map<String, Value>, String> {
    let mut obj: Map<String, Value> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let name = obj.get("name").and_then(Value::as_str).ok_or(INVALID)?;
    if obj.get("$schema").and_then(Value::as_str) != Some(SCHEMA) || !package_name(name) {
        return Err(INVALID.into());
    }
    for (k, v) in &obj {
        let ok = match k.as_str() {
            "$schema" | "name" | "displayName" | "version" | "description" | "homepage"
            | "repository" | "license" | "privacyPolicyUrl" | "termsOfServiceUrl" => v.is_string(),
            "keywords" => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
            "author" => v.as_object().is_some_and(|a| {
                a.iter()
                    .all(|(k, v)| matches!(k.as_str(), "name" | "email" | "url") && v.is_string())
            }),
            "extensions" => valid_extensions(v),
            _ => {
                warnings.push(format!("已忽略未知字段 {k}。"));
                true
            }
        };
        if !ok {
            return Err(INVALID.into());
        }
    }
    // ZIP previews and existing installs must compare the same version.
    // Keep the original manifest bytes for trust stamps and package digests.
    if let Some(Value::String(version)) = obj.get_mut("version") {
        *version = version.trim().to_owned();
    }
    Ok(obj)
}

// Work with canonical roots, and never accept a directory redirected by a junction.
fn check_path(path: &Path) -> Result<(), String> {
    let actual = dunce::canonicalize(path).map_err(|_| UNSAFE)?;
    if actual == path {
        return Ok(());
    }
    // On Windows canonicalization retains the verbatim drive prefix for
    // long local paths. Accept only that exact spelling of the same path.
    #[cfg(windows)]
    if path.is_absolute()
        && matches!(path.components().next(),
        Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
    {
        let mut extended = std::ffi::OsString::from(r"\\?\");
        extended.push(path);
        if actual.as_os_str() == extended {
            return Ok(());
        }
    }
    Err(UNSAFE.into())
}

fn ensure_dir(path: &Path) -> Result<(), String> {
    if !path.try_exists().map_err(|_| UNSAFE)? {
        fs::create_dir(path).map_err(|_| UNSAFE)?;
    }
    check_path(path)?;
    if !path.is_dir() {
        return Err(UNSAFE.into());
    }
    Ok(())
}

fn folders(root: &Path) -> Result<Vec<PathBuf>, String> {
    check_path(root)?;
    let mut dirs = vec![];
    for item in fs::read_dir(root).map_err(|_| UNSAFE)? {
        let item = item.map_err(|_| UNSAFE)?;
        let path = item.path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    check_path(path)?;
    storage::read(path, 1024 * 1024).map_err(|_| "文件不可读或大于 1 MiB。".to_owned())
}

fn hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

const PREFS_ERROR: &str =
    "无法读取插件启用记录，已保留原文件。请修复或还原 plugins.enabled.json 后刷新插件列表。";

fn prefs(home: &Path) -> Result<BTreeMap<String, String>, String> {
    let path = home.join("plugins.enabled.json");
    // Only an absent file gets first-run defaults. A dangling link or denied
    // metadata lookup must not turn a disabled bundled plugin back on.
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => {}
        _ => return Err(PREFS_ERROR.into()),
    }
    let raw = read(&path).map_err(|_| PREFS_ERROR)?;
    let settings: BTreeMap<String, String> =
        serde_json::from_slice(&raw).map_err(|_| PREFS_ERROR)?;
    // Validate historical choices as well. Reading a record never upgrades
    // an old digest into a receipt for execution.
    if BUNDLED
        .iter()
        .filter_map(|p| settings.get(&p.name))
        .any(|s| !execution::valid(s))
    {
        return Err(PREFS_ERROR.into());
    }
    Ok(settings)
}

fn save_prefs(home: &Path, settings: &BTreeMap<String, String>) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(settings).unwrap();
    if raw.len() > 1024 * 1024 {
        return Err("插件启用记录超过 1 MiB，未覆盖原文件。".into());
    }
    storage::write(&home.join("plugins.enabled.json"), &raw)
        .map_err(|_| "无法保存插件启用记录。".into())
}

// The catalog is a snapshot. A service may be started long after discovery,
// so bind a fresh process to the exact installation approved by the user.
pub(crate) struct RuntimeEntry {
    pub channels: Option<service::ChannelGrant>,
    pub storage: Option<service_storage::Grant>,
}

pub(crate) fn validate_runtime_entry(
    root: &Path,
    name: &str,
    stamp: &str,
    home: &Path,
) -> Result<RuntimeEntry, String> {
    let p = Plugin::discover_named(root.to_path_buf(), false, home, Some(name), None)?;
    let settings = prefs(home)?;
    if p.runtime.is_none()
        || p.assessment.problem.is_some()
        || p.stamp != stamp
        || !p.trusted(settings.get(name))
    {
        return Err(STALE.into());
    }
    let channels = service::ChannelGrant::restore(&p, settings.get(name));
    if channels.as_ref().is_some_and(|g| g.ui_only()) {
        return Err(STALE.into());
    }
    let channels = channels.filter(|_| p.shared_services());
    let permissions = &p.runtime.as_ref().ok_or(STALE)?["permissions"];
    let allowed = |id: &str| {
        permissions
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v == id))
    };
    let storage = allowed("data.private")
        .then(|| service_storage::Grant::new(name, home, &p.owner, allowed("data.exchange")));
    Ok(RuntimeEntry { channels, storage })
}

// Only text from the trusted manifest can be shown as a plugin's diagnosis.
// An error response can select a key, never provide text or substitutions.
fn error_hints(settings: &Value, warnings: &mut Vec<String>) -> BTreeMap<String, String> {
    let Some(value) = settings.get("errorHints") else {
        return BTreeMap::new();
    };
    if let Some(map) = value.as_object()
        && map.len() <= 64
        && let Some(labels) = map
            .iter()
            .map(|(key, value)| {
                let text = value.as_str()?;
                let invalid = |c: char| {
                    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                };
                (crate::domain::valid_tool_id(key)
                    && !text.trim().is_empty()
                    && text.chars().count() <= 160
                    && !text.chars().any(invalid))
                .then(|| (key.clone(), text.to_owned()))
            })
            .collect::<Option<BTreeMap<_, _>>>()
    {
        return labels;
    }
    warnings.push("errorHints 格式无效，已忽略插件的错误提示。".into());
    BTreeMap::new()
}

impl Plugin {
    pub(crate) fn source_id(&self) -> &str {
        self.owner.key()
    }
    pub(crate) fn runtime_node(&self) -> Option<PathBuf> {
        self.assessment
            .node
            .as_ref()
            .filter(|n| n.ready())?
            .path
            .clone()
    }
    fn mixed(&self) -> bool {
        self.frontend.is_some() && self.runtime.is_some() && self.launches.is_empty()
    }
    fn shared_services(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|r| r.get("channels").is_some())
    }
    fn apply_channel_grant(&mut self, grant: &service::ChannelGrant) {
        if grant.ui_only() {
            self.runtime = None;
            self.warnings.push("仅启用界面，本机服务保持停用。".into());
            return;
        }
        if !grant.frontend {
            self.frontend = None;
            self.views = Value::Null;
            self.editors = Value::Null;
            self.warnings.push("仅启用所选服务，界面保持停用。".into());
        }
        if let Some(spec) = self.runtime.as_mut() {
            let denied = grant.project(spec);
            if !denied.is_empty() {
                self.warnings.push(format!(
                    "本次未授权的能力有 {}。请先停用插件再修改授权。",
                    denied.join("、")
                ));
            }
        }
    }
    fn discover(root: PathBuf, bundled: bool, home: &Path) -> Result<Self, String> {
        Self::discover_named(root, bundled, home, None, None)
    }

    fn discover_named(
        root: PathBuf,
        bundled: bool,
        home: &Path,
        expected: Option<&str>,
        mut disclosures: Option<&mut Vec<String>>,
    ) -> Result<Self, String> {
        check_path(&root)?;
        let raw = read(&root.join("plugin.json"))?;
        let mut warnings = vec![];
        let doc = manifest(&raw, &mut warnings)?;
        let field = |key: &str| {
            doc.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let name = field("name");
        // Install lookup must also find manually renamed directories. Match the
        // parsed manifest before reading unrelated plugins' entire file trees.
        if expected.is_some_and(|wanted| wanted != name) {
            return Err("插件名称不匹配。".into());
        }
        if bundled != install::bundled_name(&name)
            || (bundled && root.file_name() != Some(name.as_ref()))
        {
            return Err("预装插件名称保留或目录名称不匹配。".into());
        }
        let mut stamp = Sha256::new();
        stamp.update(root.to_str().ok_or(UNSAFE)?.as_bytes());
        stamp.update(Sha256::digest(&raw));
        let receipt = install::revision(&root, &name, bundled, &mut stamp)?;
        let managed = receipt.is_some();
        // Include the installed bytes when resolving data ownership, even
        // when an executable lives in the application's tools directory.
        let (tree, integrity) = match install::contents(&root) {
            Ok(tree) => {
                stamp.update(tree.as_bytes());
                (tree, None)
            }
            Err(e) => (
                String::new(),
                Some(format!("无法核对插件目录内容，已停用。{e}")),
            ),
        };
        let owner = install::data::Owner::resolve(
            &name,
            &root,
            receipt.as_ref(),
            &tree,
            &hex(&stamp.clone().finalize()),
            home,
        );
        let data = owner.tools();
        let config = root.join("mcp.json");
        let settings = doc
            .get("extensions")
            .and_then(|v| v.get("local.rmt.workbench"))
            .unwrap_or(&Value::Null);
        let runtime = settings.get("runtimeService").cloned();
        if let Some(spec) = &runtime {
            if bundled {
                return Err("运行时服务必须作为独立插件安装。".into());
            }
            let program = root.join(service::entry(spec)?);
            check_path(&program)?;
            if !program.is_file() {
                return Err("服务入口缺失".into());
            }
        }
        let requires = settings.get("requires");
        let mut assessment = Environment::default().assess(requires.unwrap_or(&json!({})));
        assessment.problem = integrity.or(assessment.problem).or_else(|| {
            runtime
                .as_ref()
                .and_then(|spec| service::policy(spec).err())
        });
        let mut frontend =
            frontend::read_module(&root, settings, bundled, &mut stamp, expected.is_some())?;
        if let Some(module) = &mut frontend {
            module["platform"] = json!(assessment.platform);
        }
        let mut launches = vec![];
        if config.exists() {
            match read(&config) {
                Ok(raw) => {
                    stamp.update(Sha256::digest(&raw));
                    launches =
                        stdio::parse(&raw, &root, &data, assessment.node.as_ref(), &mut warnings);
                }
                Err(e) => warnings.push(format!("mcp.json 读取失败。{e}")),
            }
        }
        // The host's special approval and window policies belong only to
        // the exact bundled executable, never a server claiming its name.
        if bundled {
            let bin = root
                .join("bin")
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            launches.retain(|(id, launch)| {
                name == format!("rmt-{id}")
                    && launch.command == bin
                    && launch.args.is_empty()
                    && launch.env.len() == 2
                    && launch.cwd.as_ref() == Some(&root)
            });
            if launches.is_empty() {
                warnings.push("预装工具包的服务或程序路径不匹配。".into());
            }
        }
        service_policies(settings, &mut launches, &mut warnings);
        if let Err(issue) = erasure::last_clear(owner.location()) {
            assessment.problem.get_or_insert(issue);
        }
        let contributions = declarations(settings).unwrap_or_else(|issue| {
            assessment.problem.get_or_insert(issue);
            Map::new()
        });
        // Compare the installed declaration before any partial grant is applied.
        // Use the same manifest read as the stamp, without retaining it in the catalog.
        if let Some(lines) = disclosures.as_deref_mut() {
            *lines = disclosure::preview(settings, config.exists());
        }
        let mut skills = vec![];
        let dir = root.join("skills");
        if dir.exists() {
            match folders(&dir) {
                Ok(children) => {
                    for child in children {
                        if !child.join("SKILL.md").exists() {
                            continue;
                        }
                        if let Some(lines) = disclosures.as_deref_mut() {
                            let relative = child.strip_prefix(&root).map_err(|_| UNSAFE)?;
                            lines.push(format!(
                                "技能　{}",
                                relative
                                    .join("SKILL.md")
                                    .to_string_lossy()
                                    .replace('\\', "/")
                            ));
                        }
                        match Skill::discover(&child, &name, &mut stamp) {
                            Ok(s) => skills.push(Arc::new(s)),
                            Err(e) => warnings.push(format!(
                                "技能 {} 加载失败。{e}",
                                child.file_name().unwrap_or_default().to_string_lossy()
                            )),
                        }
                    }
                }
                Err(e) => warnings.push(format!("无法读取 skills 目录。{e}")),
            }
        }
        if root.join("hooks.json").exists() {
            warnings.push("当前不执行插件钩子。".into());
        }
        let display_name = match field("displayName") {
            s if s.trim().is_empty() => name.clone(),
            s => s,
        };
        let source = match receipt
            .as_ref()
            .filter(|r| r.current == tree)
            .map(|r| r.source.as_str())
        {
            Some("community") => "社区目录",
            Some("optional") => "官方签名包",
            Some("default") => "随包安装",
            Some("rollback") => "本机回退",
            _ if bundled => "预装目录",
            _ => "本地目录（未核实发布者）",
        };
        let mut context = vec![format!(
            "来源　{source} · 版本 {}",
            disclosure::label(doc.get("version").unwrap_or(&Value::Null))
        )];
        context.extend(disclosure::execution(settings, config.exists()));
        let ui = &settings["frontend"];
        let mut installed_scope = service::selection::install_scope(
            ui,
            &settings["runtimeService"],
            !launches.is_empty(),
        );
        installed_scope["uiProvides"] = ui["provides"].clone();
        Ok(Self {
            execution_context: context.join("\n"),
            name,
            root,
            display_name,
            version: field("version"),
            requires: requires.and_then(Value::as_object).cloned(),
            assessment,
            description: field("description"),
            enabled: false,
            pending_review: None,
            bundled,
            managed,
            owner,
            stamp: hex(&stamp.finalize()),
            frontend,
            runtime,
            installed_scope,
            selections: Default::default(),
            error_hints: Arc::new(error_hints(settings, &mut warnings)),
            warnings,
            launches,
            skills,
            contributions,
            editors: settings
                .get("editors")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or(Value::Null),
            views: settings
                .get("views")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or(Value::Null),
        })
    }
    fn for_server(metadata: &Map<String, Value>, server: &str) -> Map<String, Value> {
        metadata
            .iter()
            .filter_map(|(key, hint)| {
                let (name, raw) = key.split_once('/')?;
                (name == server).then(|| (raw.into(), hint.clone()))
            })
            .collect()
    }
    pub fn contributions_for(&self, server: &str) -> Map<String, Value> {
        Self::for_server(&self.contributions, server)
    }
    pub(crate) fn server_id(&self, server: &str) -> String {
        if self.bundled || server == self.name {
            server.to_owned()
        } else {
            format!("{}/{server}", self.name)
        }
    }

    pub(crate) fn services_ready(&self) -> bool {
        self.enabled && self.assessment.ready().is_ok()
    }

    // Only a declared tool block can name a service. Never infer a service
    // from a qualified name, executable or tool alias supplied by the UI.
    pub(crate) fn view_tool(&self, id: &str, index: usize) -> Option<(String, &str)> {
        if !self.services_ready()
            || self.bundled
            || self.assessment.problem.is_some()
            || !crate::domain::valid_tool_id(id)
            || !id.as_bytes()[0].is_ascii_alphabetic()
            || matches!(id, "constructor" | "prototype")
            || index >= 32
        {
            return None;
        }
        let view = self.views.get(id)?;
        let title = view["title"].as_str()?;
        if !matches!(
            view["target"].as_str()?,
            "workbench.page" | "workbench.sidebar" | "workbench.panel"
        ) || title.trim().is_empty()
            || title.encode_utf16().count() > 60
        {
            return None;
        }
        let block = view["blocks"].get(index)?;
        let tool = block["tool"].as_str()?;
        let (server, raw) = tool.split_once('/')?;
        if block["type"] != "tool"
            || tool.encode_utf16().count() > 256
            || [server, raw].iter().any(|v| v.is_empty() || v.trim() != *v)
            || !self.launches.iter().any(|(id, _)| id == server)
            || self
                .contributions
                .get(tool)
                .is_some_and(|item| !rmt_tool_contract::catalog::Audience::View.permitted(item))
        {
            return None;
        }
        Some((self.server_id(server), raw))
    }

    pub(crate) fn package_view(&self) -> Value {
        json!({"name":self.name,"displayName":self.display_name,"version":self.version,"frontend":self.frontend.is_some(),"runtimeService":self.runtime,
            "installScope":service::selection::install_scope(self.frontend.as_ref().map_or(&Value::Null,|m|&m["manifest"]),self.runtime.as_ref().unwrap_or(&Value::Null),!self.launches.is_empty()),
            "installedScope":self.installed_scope,
            "uiUses":self.frontend.as_ref().map(|m|frontend::ui_uses(&m["manifest"])),
            "uiProvides":self.frontend.as_ref().map(|m|&m["manifest"]["provides"]),
            "workspaceStorage":self.workspace_storage(),
            "description":self.description,"requires":self.requires,
              "platform":self.assessment.view(),"runtime":self.assessment.node.as_ref().map(Node::view),"warnings":self.warnings,
            "compatible":self.assessment.problem.is_none(),"compatibilityError":self.assessment.problem,
            "path":self.root,"enabled":self.enabled,"pendingReview":self.pending_review,"bundled":self.bundled,"stamp":self.stamp})
    }
    pub fn view(&self) -> Value {
        let mut warnings = self.warnings.clone();
        if self.enabled
            && let Some(node) = self.assessment.node.as_ref().filter(|n| !n.ready())
        {
            warnings.push(node.warning());
        }
        json!({"name":self.name,"displayName":self.display_name,"version":self.version,"frontend":self.frontend.is_some(),"runtimeService":self.runtime,
            "activation":self.frontend.as_ref().filter(|_| self.enabled).map(frontend::activation),
            "serviceBindings":self.enabled.then_some(&self.selections.page),
            "editors":self.enabled.then_some(&self.editors),"views":self.enabled.then_some(&self.views),
            "compatible":self.assessment.problem.is_none(),"requires":self.requires,
            "platform":self.assessment.view(),"runtime":self.assessment.node.as_ref().map(Node::view),
            "compatibilityError":self.assessment.problem,
            "description":self.description,"path":self.root,"enabled":self.enabled,"bundled":self.bundled,
            "stamp":self.stamp,"warnings":warnings,"pendingReview":self.pending_review,
            "servers":self.launches.iter().map(|(id,_)|id).collect::<Vec<_>>(),
            "skillCount":self.skills.len()})
    }
}

impl Catalog {
    #[cfg(test)]
    pub(crate) fn fixture_tool_data(&self, name: &str) -> PathBuf {
        let plugin = self
            .plugins
            .iter()
            .find(|p| p.name == name)
            .expect("fixture package");
        PathBuf::from(&plugin.launches[0].1.env["PLUGIN_DATA"])
    }

    /// Compare published catalogs only. A failed save must not look like a
    /// successful trust change. Warnings can contain paths and manifest text.
    pub(crate) fn log_changes(&self, previous: &Self, trace: &str) {
        use crate::journal::record;
        let mut before: BTreeMap<_, _> = previous
            .plugins
            .iter()
            .map(|p| (p.name.as_str(), p))
            .collect();
        for plugin in &self.plugins {
            let event = match before.remove(plugin.name.as_str()) {
                None if plugin.enabled => Some("已加载插件"),
                None => Some("发现未启用的插件"),
                Some(old) if old.enabled != plugin.enabled => Some(if plugin.enabled {
                    "已启用插件"
                } else {
                    "已停用插件"
                }),
                Some(old) if old.stamp != plugin.stamp => Some("插件清单已更新"),
                _ => None,
            };
            if let Some(message) = event {
                record(
                    "plugin",
                    "info",
                    trace,
                    message,
                    json!({"plugin":plugin.name,
                    "bundled":plugin.bundled,"enabled":plugin.enabled,
                    "services":plugin.launches.len(),"skills":plugin.skills.len()}),
                );
            }
            let warnings = plugin.warnings.len() + usize::from(plugin.assessment.problem.is_some());
            if warnings > 0 {
                record(
                    "plugin",
                    "warn",
                    trace,
                    "插件配置有警告，请查看插件详情",
                    json!({"plugin":plugin.name,"warnings":warnings}),
                );
            }
        }
        for plugin in before.values() {
            record(
                "plugin",
                "info",
                trace,
                "插件已从列表移除",
                json!({"plugin":plugin.name}),
            );
        }
        record(
            "plugin",
            if self.warnings.is_empty() {
                "debug"
            } else {
                "warn"
            },
            trace,
            "插件扫描完成",
            json!({"count":self.plugins.len(),
                "enabled":self.plugins.iter().filter(|p| p.enabled).count(),
                "warnings":self.warnings.len()}),
        );
    }

    pub fn load(home: &Path, bundled: &Path, change: Option<Change>) -> Result<Self, String> {
        let home = dunce::canonicalize(home).map_err(|_| UNSAFE)?;
        let dir = home.join("plugins");
        let mut warnings = vec![];
        let (mut prefs, readable) = match prefs(&home) {
            Ok(settings) => (settings, true),
            Err(reason) if change.is_some() => return Err(reason),
            Err(reason) => {
                warnings.push(format!("已暂停所有插件。{reason}"));
                (BTreeMap::new(), false)
            }
        };
        let mut plugins = vec![];
        let mut seen = HashSet::new();
        let mut approved = None;
        for (base, preinstalled) in [(bundled, true), (dir.as_path(), false)] {
            let dirs = if preinstalled {
                if cfg!(minimal_host) && matches!(base.try_exists(), Ok(false)) {
                    continue;
                }
                folders(base)
            } else {
                ensure_dir(base).and_then(|_| folders(base))
            };
            let mut dirs = match dirs {
                Ok(dirs) => dirs,
                Err(e) => {
                    warnings.push(format!("{} {e}", base.display()));
                    continue;
                }
            };
            if preinstalled {
                dirs.retain(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(install::bundled_name)
                });
                dirs.sort_by_key(|p| BUNDLED.iter().position(|s| p.ends_with(&s.name)));
            }
            for root in dirs {
                let folder = root
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let mut plugin = match Plugin::discover(root, preinstalled, &home) {
                    Ok(p) => p,
                    Err(e) => {
                        warnings.push(format!("{folder} 插件加载失败。{e}"));
                        continue;
                    }
                };
                // 精简发行没有预装业务目录。独立安装回执仍由原安装器校验。
                if cfg!(minimal_host) && preinstalled && !plugin.managed {
                    continue;
                }
                if !seen.insert(plugin.name.clone()) {
                    warnings.push(format!("{folder} 插件名称重复。"));
                    continue;
                }
                let setting = prefs.get(&plugin.name);
                plugin.enabled = readable && plugin.trusted(setting);
                let mut grant = service::ChannelGrant::restore(&plugin, setting);
                if let Some(c) = change.as_ref().filter(|c| c.name == plugin.name) {
                    grant = c.grant(&plugin)?;
                    approved = Some(
                        grant
                            .as_ref()
                            .map_or_else(|| plugin.execution_receipt(), |g| g.encode(&c.stamp)),
                    );
                    plugin.enabled = c.enabled;
                } else if readable {
                    plugin.pending_review = plugin.needs_review(setting);
                    if plugin.pending_review.is_some() {
                        plugin
                            .warnings
                            .push("尚未批准此安装修订的执行范围，请核对后启用。".into());
                    }
                }
                if let Some(scope) = grant {
                    plugin.apply_channel_grant(&scope);
                }
                // Keep the trust record intact across host upgrades and downgrades.
                // Both service launch and skill lookup use this effective state.
                plugin.enabled &= plugin.assessment.problem.is_none();
                #[cfg(unix)]
                if plugin.enabled
                    && let Some(node) = &mut plugin.assessment.node
                {
                    node.probe_enabled(&home, bundled);
                }
                if plugin.services_ready()
                    && !plugin.launches.is_empty()
                    && let Err(e) = plugin.owner.prepare_tools()
                {
                    plugin.warnings.push(format!("无法打开插件数据目录。{e}"));
                    plugin.launches.clear();
                }
                plugins.push(plugin);
            }
        }
        service::selection::attach(&home, &mut plugins, &mut warnings);
        service::resolve(&mut plugins, change.as_ref(), &mut prefs)?;
        if let Some(c) = change {
            if !seen.contains(&c.name) {
                return Err(STALE.into());
            }
            prefs.insert(
                c.name,
                if c.enabled {
                    approved.ok_or(STALE)?
                } else {
                    "off".into()
                },
            );
            save_prefs(&home, &prefs)?;
        }
        Ok(Self {
            plugins,
            dir,
            warnings,
        })
    }

    #[cfg(test)]
    pub fn skills(&self) -> impl Iterator<Item = &Arc<Skill>> {
        self.plugins
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| p.skills.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_hints_accept_only_local_bounded_labels_with_valid_keys() {
        let mut warnings = vec![];
        let labels = error_hints(
            &json!({"errorHints":{"page_failed":"页面加载失败。"}}),
            &mut warnings,
        );
        assert_eq!(labels["page_failed"], "页面加载失败。");
        assert!(warnings.is_empty());
        for invalid in [
            json!({"bad key":"提示"}),
            json!({"":"提示"}),
            json!({"good":"bad\nline"}),
            json!({"good":"\u{202e}"}),
            json!({"good":" "}),
            json!({"good":"a".repeat(161)}),
            json!({"good":false}),
            json!(["bad"]),
        ] {
            let mut warnings = vec![];
            assert!(error_hints(&json!({"errorHints":invalid}), &mut warnings).is_empty());
            assert_eq!(warnings.len(), 1);
        }
    }

    #[test]
    fn service_settings_are_local_to_each_mcp_key_and_fail_closed() {
        let mut launches = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"]
            .into_iter()
            .map(|name| {
                (
                    name.to_owned(),
                    serde_json::from_value::<Launch>(json!({"command":"test"})).unwrap(),
                )
            })
            .collect();
        let mut warnings = vec![];
        service_policies(
            &json!({"services":{
                "a":{"instance":"isolated","concurrency":3,"sessionPreview":true},
                "b":{"instance":"exclusive"},
                "c":{"concurrency":1},
                "e":{"instance":"private"},
                "f":{"concurrency":0},
                "g":{"concurrency":null},
                "h":{"concurency":3},
                "i":{"sessionPreview":true},
                "j":{"instance":"exclusive","sessionPreview":true},
                "k":{"instance":"isolated","sessionPreview":"true"},
                "missing":{"instance":"shared"}
            }}),
            &mut launches,
            &mut warnings,
        );
        assert_eq!(warnings.len(), 8);
        assert_eq!(launches.len(), 4);
        assert_eq!(launches[0].1.policy.instance, Instance::Isolated);
        assert!(launches[0].1.policy.session_preview);
        assert_eq!(launches[0].1.policy.concurrency.unwrap().get(), 3);
        assert_eq!(launches[1].1.policy.instance, Instance::Exclusive);
        assert_eq!(launches[2].1.policy.instance, Instance::Shared);
        assert_eq!(launches[2].1.policy.concurrency.unwrap().get(), 1);
        assert_eq!(launches[3].1.policy, ServicePolicy::default());
        service_policies(&json!({"services":[]}), &mut launches, &mut warnings);
        assert!(launches.is_empty());
    }

    #[test]
    fn only_trusted_primary_services_can_manage_their_children() {
        for server in ["input", "terminal"] {
            let name = format!("rmt-{server}");
            assert!(manages_children(false, &name, server));
            assert!(!manages_children(true, &name, server));
            assert!(!manages_children(false, &name, "other"));
        }
        assert!(!manages_children(false, "rmt-files", "files"));
    }

    #[test]
    fn trusted_tool_policies_have_unique_names_and_valid_limits() {
        let entries: Vec<Value> = serde_json::from_str(BUNDLED_MANIFEST).unwrap();
        assert!(!entries.is_empty());
        assert_eq!(entries.len(), BUNDLED.len());
        let mut names = HashSet::new();
        let mut tools = HashSet::new();
        for (entry, plugin) in entries.iter().zip(BUNDLED.iter()) {
            let name = plugin.name.as_str();
            for (raw, policy) in &plugin.tools {
                assert!(tools.insert(raw));
                assert!(
                    policy
                        .timeout_seconds
                        .is_none_or(|s| (1..=600).contains(&s))
                );
                assert!((1..=crate::tools::MAX_WIRE_ARGUMENTS).contains(&argument_limit(raw)));
            }
            assert_eq!(entry["name"], name);
            assert!(names.insert(name));
            assert!(name.starts_with("rmt-"));
            let doc = json!({"$schema":SCHEMA, "name":name, "displayName":name});
            manifest(doc.to_string().as_bytes(), &mut vec![]).unwrap();
        }
    }

    #[test]
    fn standard_manifest_only() {
        let mut doc = json!({"$schema":SCHEMA, "name":"a.1", "version":"preview",
            "author":{"email":"local"}, "extensions":{"com.example":{}}, "experimental":true});
        let mut notes = vec![];
        manifest(doc.to_string().as_bytes(), &mut notes).unwrap();
        assert_eq!(notes.len(), 1);
        for name in [
            "",
            "Test",
            "a--b",
            ".ab",
            "ab.",
            "a..b",
            "foo_bar",
            "tool/name",
        ] {
            doc["name"] = json!(name);
            assert!(manifest(doc.to_string().as_bytes(), &mut notes).is_err());
        }
        doc["name"] = json!("abc");
        doc["author"]["id"] = json!(1);
        assert!(manifest(doc.to_string().as_bytes(), &mut notes).is_err());
        assert!(manifest(br#"{"name":"abc"}"#, &mut notes).is_err());
    }

    #[test]
    fn view_tools_require_a_valid_manual_block_in_an_enabled_external_plugin() {
        let dir = dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rmt-view-{}", storage::unique()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("plugin.json"),
            json!({"$schema":SCHEMA,"name":"probe"}).to_string(),
        )
        .unwrap();
        let mut plugin = Plugin::discover(dir.clone(), false, &dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        plugin.launches.push((
            "probe".into(),
            serde_json::from_value(json!({"command":"unused"})).unwrap(),
        ));
        let block = json!({"type":"tool","tool":"probe/read"});
        let declaration =
            json!({"target":"workbench.panel","title":"测试","blocks":vec![block;33]});
        plugin.views = json!({"Start_1":declaration});
        assert!(plugin.view_tool("Start_1", 0).is_none());
        plugin.enabled = true;
        for target in ["workbench.page", "workbench.sidebar", "workbench.panel"] {
            plugin.views["Start_1"]["target"] = json!(target);
            assert_eq!(
                plugin.view_tool("Start_1", 31),
                Some(("probe".to_owned(), "read"))
            );
            assert!(plugin.view_tool("Start_1", 32).is_none());
        }
        for id in [
            "",
            "_bad",
            "1bad",
            "a/b",
            "constructor",
            "prototype",
            &"a".repeat(65),
        ] {
            plugin.views[id] = declaration.clone();
            assert!(plugin.view_tool(id, 0).is_none());
        }
        plugin.views["Start_1"]["target"] = json!("macro.form");
        assert!(plugin.view_tool("Start_1", 0).is_none());
        plugin.views["Start_1"] = declaration.clone();
        plugin.views["Start_1"]["title"] = json!("🐰".repeat(31));
        assert!(plugin.view_tool("Start_1", 0).is_none());
        plugin.views["Start_1"] = declaration;
        plugin.bundled = true;
        assert!(plugin.view_tool("Start_1", 0).is_none());
        plugin.bundled = false;
        plugin.assessment.problem = Some("unsupported".into());
        assert!(plugin.view_tool("Start_1", 0).is_none());
        plugin.assessment.problem = None;
        plugin
            .contributions
            .insert("probe/read".into(), json!({"audiences":["automation"]}));
        assert!(plugin.view_tool("Start_1", 0).is_none());
    }

    #[test]
    fn discovery_trust_and_refresh_use_only_this_plugins_files() {
        let base = std::env::temp_dir().join(format!("rmt-discover-{}", storage::unique()));
        let home = base.join("home");
        let builtins = base.join("app/plugins");
        let package = home.join("plugins/package");
        let dir = package.join("skills/test");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&builtins).unwrap();
        let builtins = dunce::canonicalize(builtins).unwrap();
        let put = |path: &Path, name: &str| {
            fs::create_dir_all(path).unwrap();
            fs::write(
                path.join("plugin.json"),
                json!({"$schema":SCHEMA,"name":name}).to_string(),
            )
            .unwrap();
        };
        put(&package, "demo");
        put(&home.join("plugins/impostor"), "rmt-input");
        // An unrelated legacy file, broken MCP component and nested skill
        // cannot prevent the immediate, valid skill from being used.
        fs::write(home.join("mcp.json"), "bad").unwrap();
        fs::write(package.join("mcp.json"), "{}").unwrap();
        fs::create_dir(dir.join("nested")).unwrap();
        fs::write(
            dir.join("nested/SKILL.md"),
            "---\nname: nested\ndescription: hello\n---\ntext",
        )
        .unwrap();
        let file = dir.join("SKILL.md");
        let text = "---\nname: test\ndescription: hello\n---\nprivate body";
        fs::write(&file, text).unwrap();
        let load = |change| Catalog::load(&home, &builtins, change);
        let catalog = load(None).unwrap();
        assert_eq!(catalog.plugins.len(), 1);
        assert_eq!(catalog.warnings.len(), 1);
        let p = &catalog.plugins[0];
        assert!(p.execution_context.contains("版本 —"));
        assert!(!p.enabled && p.launches.is_empty());
        assert_eq!(p.warnings.len(), 1);
        assert_eq!(p.skills.len(), 1);
        assert_eq!(catalog.skills().count(), 0);
        let change = || {
            Some(Change {
                allow_frontend: None,
                allow_services: None,
                wait_id: None,
                name: p.name.clone(),
                stamp: p.stamp.clone(),
                enabled: true,
            })
        };
        let active = load(change()).unwrap();
        let skill = active.skills().next().unwrap();
        assert!(!skill.view().to_string().contains("private body"));
        assert_eq!(skill.instructions().unwrap(), "private body");
        assert_eq!(load(None).unwrap().skills().count(), 1);
        fs::write(file, format!("{text} changed")).unwrap();
        assert!(skill.instructions().is_err());
        assert!(load(change()).is_err());
        assert_eq!(load(None).unwrap().skills().count(), 0);
        fs::remove_dir_all(&base).unwrap();
    }
}
