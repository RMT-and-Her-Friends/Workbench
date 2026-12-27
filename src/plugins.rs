//! Local Agent Plugins 1.1.0. Discovery never executes a plugin.
mod skill;
pub(crate) mod stdio;

use crate::mcp::Launch;
use rmt_workbench::storage;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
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
            && policy
                .concurrency
                .is_none_or(|n| n.get() <= tokio::sync::Semaphore::MAX_PERMITS)
        {
            launch.policy = policy;
            return true;
        }
        warnings.push(format!(
            "服务「{name}」实例策略无效，已停用。请检查 instance 和 concurrency。"
        ));
        false
    });
}

const SCHEMA: &str = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json";
// Reserve every bundled name on all platforms, in host discovery order.
// Only the packaging script filters by platform and applies stageOrder.
const BUNDLED_MANIFEST: &str = include_str!("../packs/bundled.json");
// Only compiled-in exceptions can change default confirmation or resource
// limits. User plugin manifests cannot supply this policy.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct BundledTool {
    pub auto: bool,
    pub send_preview: Option<String>,
    pub receipt: bool,
    pub summary_only: bool,
    pub timeout_seconds: Option<u64>,
    pub saved_macro: Option<SavedMacro>,
    #[serde(rename = "argumentKiB")]
    pub argument_kib: Option<usize>,
}

// Audited definitions for saved steps, never an approval.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedMacro {
    pub current: String,
    pub previous: String,
    #[serde(default, rename = "additionalPrevious")]
    pub additional_previous: Vec<String>,
    pub destructive: bool,
    #[serde(default, rename = "previousFields")]
    pub previous_fields: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct BundledPlugin {
    name: String,
    #[serde(default, rename = "managesChildren")]
    manages_children: bool,
    #[serde(default)]
    tools: BTreeMap<String, BundledTool>,
}

static BUNDLED: LazyLock<Vec<BundledPlugin>> = LazyLock::new(|| {
    serde_json::from_str(BUNDLED_MANIFEST).expect("invalid embedded bundled plugin manifest")
});

// Only trust the embedded policy for the package's own server. Third-party
// manifests and additional services cannot opt out of tree cleanup.
pub(crate) fn manages_children(external: bool, plugin: &str, server: &str) -> bool {
    !external
        && plugin.strip_prefix("rmt-") == Some(server)
        && BUNDLED
            .iter()
            .any(|p| p.name == plugin && p.manages_children)
}

pub(crate) fn bundled_tool(server: &str, name: &str) -> Option<&'static BundledTool> {
    BUNDLED
        .iter()
        .find(|p| p.name.strip_prefix("rmt-") == Some(server))?
        .tools
        .get(name)
}

// Streaming calls carry the globally unique model name, before dispatch.
pub(crate) fn argument_limit(name: &str) -> usize {
    BUNDLED
        .iter()
        .find_map(|p| p.tools.get(name)?.argument_kib)
        .unwrap_or(16)
        * 1024
}
const INVALID: &str = "plugin.json 不符合 Agent Plugins 1.1.0。";
const STALE: &str = "插件已变化，请刷新后重新确认。";
const UNSAFE: &str = "路径无效、不可访问或指向包外。";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    name: String,
    stamp: String,
    enabled: bool,
}

pub struct Catalog {
    pub plugins: Vec<Plugin>,
    pub dir: PathBuf,
    pub warnings: Vec<String>,
}
pub struct Plugin {
    pub name: String,
    pub enabled: bool,
    pub bundled: bool,
    pub launches: Vec<(String, Launch)>,
    pub skills: Vec<Arc<Skill>>,
    macro_tools: Map<String, Value>,
    flows: Map<String, Value>,
    root: PathBuf,
    display_name: String,
    description: String,
    version: String,
    pub stamp: String,
    warnings: Vec<String>,
}
pub struct Skill {
    command: String,
    info: skill::Skill,
    path: PathBuf,
    digest: String,
}

pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(s, "{b:02x}").unwrap();
    }
    s
}

fn valid_extensions(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|m| m.values().all(Value::is_object))
}

fn manifest(bytes: &[u8], warnings: &mut Vec<String>) -> Result<Map<String, Value>, String> {
    let obj: Map<String, Value> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let name = obj.get("name").and_then(Value::as_str).ok_or(INVALID)?;
    if obj.get("$schema").and_then(Value::as_str) != Some(SCHEMA)
        || !(1..=64).contains(&name.len())
        || name.contains("..")
        || name.contains("--")
        || name.starts_with(['.', '-'])
        || name.ends_with(['.', '-'])
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
    {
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
    Ok(obj)
}

// Work with canonical roots, and never accept a directory redirected by a junction.
fn check_path(path: &Path) -> Result<(), String> {
    if dunce::canonicalize(path).as_deref().ok() != Some(path) {
        return Err(UNSAFE.into());
    }
    Ok(())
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

impl Skill {
    fn discover(dir: &Path, plugin: &str, stamp: &mut Sha256) -> Result<Self, String> {
        check_path(dir)?;
        let folder = dir.file_name().and_then(|s| s.to_str()).ok_or(UNSAFE)?;
        let path = dir.join("SKILL.md");
        let raw = read(&path)?;
        let digest = digest(&raw);
        stamp.update(digest.as_bytes());
        let (info, _) = skill::parse(
            folder,
            std::str::from_utf8(&raw).map_err(|_| "SKILL.md 需要 UTF-8 编码。")?,
        )?;
        let command = format!("/{plugin}:{}", info.name);
        Ok(Self {
            command,
            info,
            path,
            digest,
        })
    }
    pub fn instructions(&self) -> Result<String, String> {
        let raw = read(&self.path)?;
        if digest(&raw) != self.digest {
            return Err(STALE.into());
        }
        skill::parse(
            &self.info.name,
            std::str::from_utf8(&raw).map_err(|_| STALE)?,
        )
        .map(|(_, body)| body)
    }
    pub fn tool(&self) -> Option<Value> {
        self.info.automatic.then(|| {
            let name = format!("skill__{}", &digest(self.command.as_bytes())[..24]);
            json!({"name":name,"title":self.command,"group":"skill",
                "description":format!("加载技能 {}。{}",self.command,self.info.description),
                "parameters":{"type":"object","properties":{},"additionalProperties":false},
                "confirm":"none","approval":false})
        })
    }
    fn view(&self) -> Value {
        json!({"command":self.command,"description":self.info.description,
            "manual":self.info.manual,"automatic":self.info.automatic})
    }
}

impl Plugin {
    fn discover(root: PathBuf, bundled: bool, home: &Path) -> Result<Self, String> {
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
        if bundled != BUNDLED.iter().any(|p| p.name == name)
            || (bundled && root.file_name() != Some(name.as_ref()))
        {
            return Err("预装插件名称保留或目录名称不匹配。".into());
        }
        let mut stamp = Sha256::new();
        stamp.update(root.to_str().ok_or(UNSAFE)?.as_bytes());
        stamp.update(Sha256::digest(&raw));
        let data = home.join("plugin-data").join(format!("p-{name}"));
        let config = root.join("mcp.json");
        let mut launches = vec![];
        if config.exists() {
            match read(&config) {
                Ok(raw) => {
                    stamp.update(Sha256::digest(&raw));
                    launches = stdio::parse(&raw, &root, &data, &mut warnings);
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
        let settings = doc
            .get("extensions")
            .and_then(|v| v.get("local.rmt.workbench"))
            .unwrap_or(&Value::Null);
        service_policies(settings, &mut launches, &mut warnings);
        let macro_tools = settings
            .get("tools")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let flows = settings
            .get("flows")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if settings.get("flows").is_some_and(|v| !v.is_object()) {
            warnings.push("flows 必须按 服务名/工具名 声明。".into());
        }
        for id in flows.keys() {
            if !id.split_once('/').is_some_and(|(service, tool)| {
                !tool.is_empty() && launches.iter().any(|(name, _)| name == service)
            }) {
                warnings.push(format!("流程「{id}」未引用有效的服务和工具。"));
            }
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
        Ok(Self {
            name,
            root,
            display_name,
            version: field("version"),
            description: field("description"),
            enabled: false,
            bundled,
            stamp: hex(&stamp.finalize()),
            warnings,
            launches,
            skills,
            macro_tools,
            flows,
        })
    }
    pub fn flows_for(&self, server: &str) -> Map<String, Value> {
        self.flows
            .iter()
            .filter_map(|(key, hint)| {
                let (name, raw) = key.split_once('/')?;
                (name == server).then(|| (raw.into(), hint.clone()))
            })
            .collect()
    }
    pub fn macro_hint(&self, server: &str, raw: &str) -> Option<&Value> {
        let key = if self.bundled || server == self.name {
            server
        } else {
            server.strip_prefix(&self.name)?.strip_prefix('/')?
        };
        self.macro_tools
            .get(&format!("{key}/{raw}"))
            .filter(|v| v.get("macro").and_then(Value::as_bool) == Some(true))
    }
    pub fn view(&self) -> Value {
        json!({"name":self.name,"displayName":self.display_name,"version":self.version,
            "description":self.description,"path":self.root,"enabled":self.enabled,"bundled":self.bundled,
            "stamp":self.stamp,"warnings":self.warnings,
            "servers":self.launches.iter().map(|(id,_)|id).collect::<Vec<_>>(),
            "skills":self.skills.iter().map(|s|s.view()).collect::<Vec<_>>()})
    }
}

impl Catalog {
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
            if !plugin.warnings.is_empty() {
                record(
                    "plugin",
                    "warn",
                    trace,
                    "插件配置有警告，请查看插件详情",
                    json!({"plugin":plugin.name,"warnings":plugin.warnings.len()}),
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
        let path = home.join("plugins.enabled.json");
        let mut warnings = vec![];
        let mut prefs: BTreeMap<String, String> = if path.exists() {
            match read(&path)
                .ok()
                .and_then(|raw| serde_json::from_slice(&raw).ok())
            {
                Some(prefs) => prefs,
                None if change.is_some() => return Err("插件启用记录不可读，未覆盖原文件。".into()),
                None => {
                    warnings.push("插件启用记录不可读，社区插件已停用。".into());
                    BTreeMap::new()
                }
            }
        } else {
            BTreeMap::new()
        };
        let mut plugins = vec![];
        let mut seen = HashSet::new();
        for (base, preinstalled) in [(bundled, true), (dir.as_path(), false)] {
            let dirs = if preinstalled {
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
                        .is_some_and(|s| BUNDLED.iter().any(|p| p.name == s))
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
                if !seen.insert(plugin.name.clone()) {
                    warnings.push(format!("{folder} 插件名称重复。"));
                    continue;
                }
                let setting = prefs.get(&plugin.name);
                plugin.enabled = if preinstalled {
                    setting.is_none_or(|s| s != "off")
                } else {
                    setting == Some(&plugin.stamp)
                };
                if let Some(c) = change.as_ref().filter(|c| c.name == plugin.name) {
                    if c.stamp != plugin.stamp {
                        return Err(STALE.into());
                    }
                    plugin.enabled = c.enabled;
                    prefs.insert(
                        c.name.clone(),
                        if c.enabled {
                            c.stamp.clone()
                        } else {
                            "off".into()
                        },
                    );
                } else if !plugin.enabled && setting.is_some_and(|s| s != "off") {
                    plugin.warnings.push(STALE.into());
                }
                if plugin.enabled && !plugin.launches.is_empty() {
                    let data = home.join("plugin-data");
                    if let Err(e) = ensure_dir(&data)
                        .and_then(|_| ensure_dir(&data.join(format!("p-{}", plugin.name))))
                    {
                        plugin.warnings.push(format!("无法打开插件数据目录。{e}"));
                        plugin.launches.clear();
                    }
                }
                plugins.push(plugin);
            }
        }
        if let Some(c) = change {
            if !seen.contains(&c.name) {
                return Err(STALE.into());
            }
            storage::write(&path, &serde_json::to_vec_pretty(&prefs).unwrap())
                .map_err(|_| "无法保存插件启用记录。")?;
        }
        Ok(Self {
            plugins,
            dir,
            warnings,
        })
    }

    pub fn skills(&self) -> impl Iterator<Item = &Arc<Skill>> {
        self.plugins
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| p.skills.iter())
    }

    pub fn expand_skill(&self, messages: &mut [Value]) -> Result<(), String> {
        let Some(last) = messages.last_mut() else {
            return Ok(());
        };
        let text = last["content"].as_str().unwrap_or_default().trim_start();
        let cmd = text.split_whitespace().next().unwrap_or_default();
        if !cmd.starts_with('/') || !cmd.contains(':') || cmd[1..].contains(['/', '\\']) {
            return Ok(());
        }
        let skill = self
            .skills()
            .find(|s| s.command == cmd && s.info.manual)
            .ok_or("该技能未启用或不允许手动调用。")?;
        let body = skill.instructions()?;
        last["content"] = Value::String(format!("用户指定技能 {cmd}\n{body}\n\n用户请求\n{text}"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_settings_are_local_to_each_mcp_key_and_fail_closed() {
        let mut launches = ["a", "b", "c", "d", "e", "f", "g", "h"]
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
                "a":{"instance":"isolated","concurrency":3},
                "b":{"instance":"exclusive"},
                "c":{"concurrency":1},
                "e":{"instance":"private"},
                "f":{"concurrency":0},
                "g":{"concurrency":null},
                "h":{"concurency":3},
                "missing":{"instance":"shared"}
            }}),
            &mut launches,
            &mut warnings,
        );
        assert_eq!(warnings.len(), 5);
        assert_eq!(launches.len(), 4);
        assert_eq!(launches[0].1.policy.instance, Instance::Isolated);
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
    fn bundled_plugins_have_unique_names_and_packaging_order() {
        let entries: Vec<Value> = serde_json::from_str(BUNDLED_MANIFEST).unwrap();
        assert!(!entries.is_empty());
        assert_eq!(entries.len(), BUNDLED.len());
        let mut names = HashSet::new();
        let mut orders = HashSet::new();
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
                assert!((1..=crate::ai_tools::MAX_WIRE_ARGUMENTS).contains(&argument_limit(raw)));
            }
            assert_eq!(entry["name"], name);
            assert!(names.insert(name));
            assert!(name.starts_with("rmt-"));
            let doc = json!({"$schema":SCHEMA, "name":name, "displayName":entry["displayName"]});
            manifest(doc.to_string().as_bytes(), &mut vec![]).unwrap();
            assert!(!entry["displayName"].as_str().unwrap().trim().is_empty());
            assert!(matches!(
                entry["platform"].as_str(),
                Some("all" | "windows")
            ));
            assert!(orders.insert(entry["stageOrder"].as_u64().unwrap()));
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
        assert!(!p.enabled && p.launches.is_empty());
        assert_eq!(p.warnings.len(), 1);
        assert_eq!(p.skills.len(), 1);
        assert_eq!(catalog.skills().count(), 0);
        let change = || {
            Some(Change {
                name: p.name.clone(),
                stamp: p.stamp.clone(),
                enabled: true,
            })
        };
        let active = load(change()).unwrap();
        let skill = active.skills().next().unwrap();
        assert!(!skill.tool().unwrap().to_string().contains("private body"));
        assert_eq!(skill.instructions().unwrap(), "private body");
        assert_eq!(load(None).unwrap().skills().count(), 1);
        fs::write(file, format!("{text} changed")).unwrap();
        assert!(skill.instructions().is_err());
        assert!(load(change()).is_err());
        assert_eq!(load(None).unwrap().skills().count(), 0);
        fs::remove_dir_all(&base).unwrap();
    }
}
