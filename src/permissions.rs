//! The registry chooses the caller. A policy change only names the setting to edit.
use crate::tool_grants::{DOMAINS, Domain, Source, Sources};
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const INVALID: &str = "插件授权文件不可读，已禁止工具调用。请检查 plugins.permissions.json。";
const SAVE_ERROR: &str = "无法保存授权设置，未改变权限。";
const BAD_CHANGE: &str = "授权策略无效。";
const CHANGED: &str = "旧授权已变化，请刷新后重新确认。";
const LIMIT: usize = 1024 * 1024;

#[derive(Clone, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Global,
    Legacy,
    #[serde(untagged)]
    Domain(Source),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub plugin: String,
    pub stamp: String,
    pub tool: Option<String>,
    pub definition: Option<String>,
    pub mode: String,
    pub source: Target,
    pub keep: Option<Vec<Source>>,
}

impl Change {
    pub fn eligible(&self, sources: &Sources, tool: Option<&Value>) -> bool {
        match &self.source {
            Target::Global => self.keep.is_none(),
            Target::Legacy => self
                .keep
                .as_ref()
                .is_some_and(|keep| keep.iter().all(|source| sources.permits(source, tool))),
            Target::Domain(source) => self.keep.is_none() && sources.permits(source, tool),
        }
    }
    // A removed plugin or obsolete definition may only lose its old grant.
    pub fn discarding(&self) -> bool {
        self.source == Target::Legacy && self.keep.as_deref() == Some(&[])
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Auto,
    Prompt,
    Writes,
    Approve,
    Deny, // Only the unversioned format encoded a global prohibition as a mode.
}

impl Mode {
    fn asks(self, spec: &Value) -> bool {
        spec["confirm"] != "question"
            && match self {
                Mode::Auto if spec["group"] == "external" => {
                    !(spec["readOnly"] == true && spec["localOnly"] == true)
                }
                Mode::Auto => spec["confirm"] != "none",
                Mode::Writes => spec["readOnly"] != true,
                Mode::Prompt => true,
                Mode::Approve | Mode::Deny => false,
            }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Policy {
    deny: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<Mode>,
    // Old files have no caller evidence. An unanswered old exception, or
    // an old source-specific decision, always falls back to a strict prompt.
    restricted: BTreeSet<Domain>,
    unresolved: BTreeSet<Domain>,
    modes: BTreeMap<Source, Option<Mode>>,
}

impl Policy {
    fn legacy(mode: Mode, default: Option<Mode>) -> Self {
        let mut policy = Self::default();
        match mode {
            Mode::Deny => policy.deny = true,
            Mode::Auto if default.is_none() => (),
            Mode::Prompt => policy.restricted.extend(DOMAINS),
            Mode::Auto | Mode::Approve | Mode::Writes => {
                policy.pending = Some(mode);
                policy.unresolved.extend(DOMAINS);
            }
        }
        policy
    }

    fn valid(&self, tool: bool) -> bool {
        (matches!(self.pending, None | Some(Mode::Approve | Mode::Writes))
            || (tool && self.pending == Some(Mode::Auto)))
            && self.pending.is_some() != self.unresolved.is_empty()
            && self.restricted.is_disjoint(&self.unresolved)
            && self
                .modes
                .values()
                .all(|m| *m != Some(Mode::Deny) && (tool || m.is_some()))
    }

    fn setting(&self, source: &Source, current: bool) -> Option<Mode> {
        if let Some(mode) = self.modes.get(source) {
            return mode.map(|m| if current { m } else { Mode::Prompt });
        }
        (self.restricted.contains(&source.domain)
            || self.unresolved.contains(&source.domain)
            || self
                .modes
                .iter()
                .any(|(other, m)| m.is_some() && other.same_caller(source)))
        .then_some(Mode::Prompt)
    }

    fn invalidate(&mut self) {
        self.restricted.append(&mut self.unresolved);
        for mode in self.modes.values_mut().flatten() {
            *mode = Mode::Prompt;
        }
        self.pending = None;
    }

    fn set(&mut self, source: &Source, mode: Option<Mode>) {
        self.modes.retain(|other, _| !other.same_caller(source));
        self.modes.insert(source.clone(), mode);
    }

    fn edit(&mut self, change: &Change) -> Result<(), String> {
        if change.source != Target::Legacy && change.keep.is_some() {
            return Err(BAD_CHANGE.into());
        }
        match &change.source {
            Target::Global => {
                self.deny = match change.mode.as_str() {
                    "deny" => true,
                    "inherit" => false,
                    _ => return Err(BAD_CHANGE.into()),
                };
            }
            Target::Legacy => {
                let mode = self.pending.take().ok_or(CHANGED)?;
                if json!(mode) != change.mode {
                    return Err(CHANGED.into());
                }
                for source in change.keep.as_ref().ok_or(BAD_CHANGE)? {
                    // Never override a decision made after import, including
                    // explicit inheritance and strict prompts in a v2 file.
                    if self.unresolved.contains(&source.domain) && !self.modes.contains_key(source)
                    {
                        self.set(source, Some(mode));
                    }
                }
                self.restricted.append(&mut self.unresolved);
            }
            Target::Domain(source) => {
                let mode = match change.mode.as_str() {
                    "inherit" if change.tool.is_some() => None,
                    "auto" => Some(Mode::Auto),
                    "prompt" => Some(Mode::Prompt),
                    "writes" => Some(Mode::Writes),
                    "approve" => Some(Mode::Approve),
                    _ => return Err(BAD_CHANGE.into()),
                };
                self.set(source, mode);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    definition: String,
    policy: Policy,
}
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Rules {
    stamp: String,
    default: Policy,
    tools: BTreeMap<String, Override>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    plugins: BTreeMap<String, Rules>,
}

impl File {
    fn parse(bytes: &[u8]) -> Option<(Self, bool)> {
        if let Ok(file) = serde_json::from_slice::<Self>(bytes)
            && file.version == 3
        {
            return (file.plugins.values().all(|r| {
                r.default.valid(false) && r.tools.values().all(|t| t.policy.valid(true))
            }))
            .then_some((file, false));
        }
        if let Ok(old) = serde_json::from_slice::<v2::File>(bytes) {
            return old.import().map(|file| (file, true));
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyTool {
            definition: String,
            mode: Mode,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyRules {
            stamp: String,
            default: Mode,
            tools: BTreeMap<String, LegacyTool>,
        }
        let old = serde_json::from_slice::<BTreeMap<String, LegacyRules>>(bytes).ok()?;
        let plugins = old
            .into_iter()
            .map(|(name, r)| {
                let tools = r
                    .tools
                    .into_iter()
                    .map(|(key, t)| {
                        (
                            key,
                            Override {
                                definition: t.definition,
                                policy: Policy::legacy(t.mode, Some(r.default)),
                            },
                        )
                    })
                    .collect();
                (
                    name,
                    Rules {
                        stamp: r.stamp,
                        default: Policy::legacy(r.default, None),
                        tools,
                    },
                )
            })
            .collect();
        Some((
            Self {
                version: 3,
                plugins,
            },
            true,
        ))
    }
}

// Read-only importer for the last unbound authorization format. No v2
// source identifier is valid in a live policy change or a v3 file.
mod v2 {
    use super::{BTreeMap, DOMAINS, Deserialize, Domain, Mode, Override, Rules};
    #[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
    #[serde(rename_all = "lowercase")]
    enum Key {
        Chat,
        Macro,
        Recording,
        View,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Policy {
        deny: bool,
        pending: Option<Mode>,
        modes: BTreeMap<Key, Option<Mode>>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Entry {
        definition: String,
        policy: Policy,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Plugin {
        stamp: String,
        default: Policy,
        tools: BTreeMap<String, Entry>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct File {
        version: u32,
        plugins: BTreeMap<String, Plugin>,
    }
    impl Policy {
        fn import(self, tool: bool) -> Option<super::Policy> {
            if !matches!(self.pending, None | Some(Mode::Approve | Mode::Writes))
                && !(tool && self.pending == Some(Mode::Auto))
            {
                return None;
            }
            let mut result = super::Policy {
                deny: self.deny,
                ..Default::default()
            };
            if self.pending.is_some() {
                result.unresolved.extend(DOMAINS);
            }
            for (key, mode) in self.modes {
                let domain = match key {
                    Key::Chat => Domain::Interactive,
                    Key::Macro => Domain::Automation,
                    Key::Recording => Domain::Recording,
                    Key::View => Domain::View,
                };
                result.unresolved.remove(&domain);
                match mode {
                    None if tool => (),
                    None | Some(Mode::Deny) => return None,
                    Some(_) => {
                        result.restricted.insert(domain);
                    }
                }
            }
            if !result.unresolved.is_empty() {
                result.pending = self.pending;
            }
            Some(result)
        }
    }
    impl File {
        pub(super) fn import(self) -> Option<super::File> {
            if self.version != 2 {
                return None;
            }
            let mut plugins = BTreeMap::new();
            for (name, r) in self.plugins {
                let mut tools = BTreeMap::new();
                for (key, item) in r.tools {
                    tools.insert(
                        key,
                        Override {
                            definition: item.definition,
                            policy: item.policy.import(true)?,
                        },
                    );
                }
                plugins.insert(
                    name,
                    Rules {
                        stamp: r.stamp,
                        default: r.default.import(false)?,
                        tools,
                    },
                );
            }
            Some(super::File {
                version: 3,
                plugins,
            })
        }
    }
}

pub struct Book {
    path: PathBuf,
    saved: Option<Vec<u8>>,
    legacy: bool,
    file: File,
    revision: u64,
    changed: BTreeMap<(Option<Source>, String, String), u64>,
    invalid: bool,
}

#[derive(Clone, Copy)]
pub struct Access {
    pub revision: u64,
    pub blocked: bool,
    pub ask: bool,
    pub strict: bool,
    mode: Option<Mode>,
    legacy: bool,
}
impl Access {
    pub fn decorate(&self, spec: &mut Value) {
        spec["policy"] = self.mode.map_or(json!("inherit"), |m| json!(m));
        spec["blocked"] = json!(self.blocked);
        spec["approval"] = json!(self.ask);
        spec["strict"] = json!(self.strict);
        spec["legacyApproval"] = json!(self.legacy);
    }
}

impl Book {
    fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => storage::read(path, LIMIT)
                .map(Some)
                .map_err(|_| INVALID.into()),
            _ => Err(INVALID.into()),
        }
    }

    pub fn open(root: &Path) -> Self {
        let path = root.join("plugins.permissions.json");
        // Only a genuinely absent file gets first-run defaults.
        let empty = || File {
            version: 3,
            plugins: BTreeMap::new(),
        };
        let saved = Self::read(&path);
        let parsed = match &saved {
            Ok(None) => Some((empty(), false)),
            Ok(Some(bytes)) => File::parse(bytes),
            Err(_) => None,
        };
        let invalid = parsed.is_none();
        let (file, legacy) = parsed.unwrap_or_else(|| (empty(), false));
        Self {
            path,
            saved: saved.ok().flatten(),
            legacy,
            invalid,
            file,
            revision: 0,
            changed: BTreeMap::new(),
        }
    }

    pub fn warning(&self) -> Option<&'static str> {
        self.invalid.then_some(INVALID)
    }

    pub fn migration(&self) -> Vec<Value> {
        let mut rows = vec![];
        for (plugin, r) in &self.file.plugins {
            if let Some(mode) = r.default.pending {
                rows.push(json!({"plugin":plugin,"stamp":r.stamp,"mode":mode}));
            }
            for (key, t) in &r.tools {
                if let Some(mode) = t.policy.pending {
                    rows.push(json!({"plugin":plugin,"stamp":r.stamp,"mode":mode,
                        "tool":key,"definition":t.definition}));
                }
            }
        }
        rows
    }

    pub fn plugin_policy(&self, sources: &Sources, name: &str, stamp: &str) -> Value {
        let rules = self.file.plugins.get(name);
        let blocked = self.invalid || rules.is_some_and(|r| r.default.deny);
        let mut view = json!({"globalDeny":blocked});
        for source in sources.iter() {
            let mode = rules
                .and_then(|r| r.default.setting(source, r.stamp == stamp))
                .unwrap_or(Mode::Auto);
            view["policies"][source.id()] = json!({"policy":mode,"blocked":blocked});
        }
        view
    }

    pub fn decorate(&self, sources: &Sources, plugin: &str, stamp: &str, spec: &mut Value) {
        let tool = self
            .file
            .plugins
            .get(plugin)
            .and_then(|r| r.tools.get(spec["policyKey"].as_str()?));
        spec["globalDeny"] = json!(tool.is_some_and(|t| t.policy.deny));
        let mut scopes = vec![];
        for source in sources.iter() {
            if !sources.permits(source, Some(spec)) {
                continue;
            }
            let access = self.access(source, plugin, stamp, spec);
            access.decorate(&mut spec["policies"][source.id()]);
            scopes.push(source);
        }
        spec["policyScopes"] = json!(scopes);
    }

    pub fn access(&self, source: &Source, plugin: &str, stamp: &str, spec: &Value) -> Access {
        let key = spec["policyKey"].as_str().unwrap();
        let rules = self.file.plugins.get(plugin);
        let current = rules.is_some_and(|r| r.stamp == stamp);
        let tool = rules.and_then(|r| r.tools.get(key));
        let exact = current && tool.is_some_and(|t| spec["definition"] == t.definition);
        let blocked = self.invalid
            || rules.is_some_and(|r| r.default.deny)
            || tool.is_some_and(|t| t.policy.deny);
        let mode = tool.and_then(|t| t.policy.setting(source, exact));
        let default = rules
            .and_then(|r| r.default.setting(source, current))
            .unwrap_or(Mode::Auto);
        let ask = !blocked && mode.unwrap_or(default).asks(spec);
        let legacy = ask
            && current
            && if mode.is_some() {
                exact
                    && tool.is_some_and(|t| {
                        !t.policy.modes.contains_key(source)
                            && t.policy.unresolved.contains(&source.domain)
                            && t.policy.pending.is_some_and(|m| !m.asks(spec))
                    })
            } else {
                rules.is_some_and(|r| {
                    !r.default.modes.contains_key(source)
                        && r.default.unresolved.contains(&source.domain)
                        && r.default.pending.is_some_and(|m| !m.asks(spec))
                })
            };
        let revision = [None, Some(source.clone())]
            .into_iter()
            .flat_map(|scope| {
                ["", key]
                    .into_iter()
                    .map(move |k| (scope.clone(), plugin.to_owned(), k.to_owned()))
            })
            .filter_map(|k| self.changed.get(&k))
            .copied()
            .max()
            .unwrap_or_default();
        Access {
            revision,
            ask,
            strict: ask && matches!(mode.unwrap_or(default), Mode::Prompt | Mode::Writes),
            blocked,
            mode,
            legacy,
        }
    }

    // 仅列出账本中的显式免询问规则。离线时不推断工具是否仍可执行。
    pub(crate) fn approvals(&self) -> Result<Vec<Value>, String> {
        if self.invalid {
            return Err(INVALID.into());
        }
        let mut rows = Vec::new();
        for (plugin, rules) in &self.file.plugins {
            let mut collect = |policy: &Policy, tool: Option<&str>, definition: Option<&str>| {
                for (source, mode) in &policy.modes {
                    if matches!(mode, Some(Mode::Approve | Mode::Writes | Mode::Auto)) {
                        rows.push(json!({"plugin":plugin,"stamp":rules.stamp,"tool":tool,
                            "definition":definition,"source":source,"mode":mode}));
                    }
                }
            };
            collect(&rules.default, None, None);
            for (tool, item) in &rules.tools {
                collect(&item.policy, Some(tool), Some(&item.definition));
            }
        }
        Ok(rows)
    }

    pub(crate) fn revoke(&mut self, selected: Value) -> Result<Value, String> {
        if !self.approvals()?.contains(&selected) {
            return Err(CHANGED.into());
        }
        let mut change: Change =
            serde_json::from_value(selected.clone()).map_err(|_| BAD_CHANGE)?;
        let Target::Domain(source) = &change.source else {
            return Err(BAD_CHANGE.into());
        };
        let mut next = self.file.clone();
        let rules = next.plugins.get_mut(&change.plugin).ok_or(CHANGED)?;
        let policy = match &change.tool {
            Some(tool) => &mut rules.tools.get_mut(tool).ok_or(CHANGED)?.policy,
            None => &mut rules.default,
        };
        // 不删除条目，避免撤销后重新继承更宽的默认规则。其他修订和调用方保持原状。
        *policy.modes.get_mut(source).ok_or(CHANGED)? = Some(Mode::Prompt);
        change.mode = "prompt".into();
        self.commit(next, change)?;
        let mut reply = selected;
        reply["mode"] = "prompt".into();
        Ok(reply)
    }

    pub fn set(&mut self, change: Change) -> Result<(), String> {
        if self.invalid {
            return Err(INVALID.into());
        }
        if change.tool.is_some() != change.definition.is_some() {
            return Err(BAD_CHANGE.into());
        }
        let mut next = self.file.clone();
        let rules = next
            .plugins
            .entry(change.plugin.clone())
            .or_insert_with(|| Rules {
                stamp: change.stamp.clone(),
                ..Default::default()
            });
        if rules.stamp != change.stamp {
            if change.source == Target::Legacy {
                return Err(CHANGED.into());
            }
            rules.default.invalidate();
            for item in rules.tools.values_mut() {
                item.policy.invalidate();
            }
            rules.stamp.clone_from(&change.stamp);
        }
        if let (Some(key), Some(definition)) = (&change.tool, &change.definition) {
            let item = rules.tools.entry(key.clone()).or_insert_with(|| Override {
                definition: definition.clone(),
                policy: Policy::default(),
            });
            if item.definition != *definition {
                if change.source == Target::Legacy {
                    return Err(CHANGED.into());
                }
                item.policy.invalidate();
                item.definition.clone_from(definition);
            }
            item.policy.edit(&change)?
        } else {
            rules.default.edit(&change)?
        };
        self.commit(next, change)
    }

    fn commit(&mut self, next: File, change: Change) -> Result<(), String> {
        let bytes = serde_json::to_vec(&next).map_err(|_| SAVE_ERROR)?;
        if bytes.len() > LIMIT {
            return Err(SAVE_ERROR.into());
        }
        if Self::read(&self.path)? != self.saved {
            return Err("磁盘上的授权已更改，请重启工作台后重新核对。".into());
        }
        if self.legacy
            && let Some(original) = &self.saved
        {
            crate::upgrade::preserve(
                &self.path.with_file_name("plugins.permissions.pre-v3.json"),
                original,
                "工具授权",
            )?;
            if Self::read(&self.path)? != self.saved {
                return Err(CHANGED.into());
            }
        }
        storage::write(&self.path, &bytes).map_err(|_| SAVE_ERROR)?;
        self.saved = Some(bytes);
        self.legacy = false;
        self.file = next;
        self.revision += 1;
        let scope = match change.source {
            Target::Domain(source) => Some(source),
            Target::Global | Target::Legacy => None,
        };
        self.changed.insert(
            (scope, change.plugin, change.tool.unwrap_or_default()),
            self.revision,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn source(domain: Domain) -> Source {
        if domain == Domain::View {
            Source::view()
        } else {
            Source::service(domain, "consumer", &"a".repeat(64))
        }
    }
    fn change(mode: &str, tool: bool) -> Change {
        Change {
            source: if mode == "deny" {
                Target::Global
            } else {
                Target::Domain(source(Domain::Interactive))
            },
            keep: None,
            plugin: "demo".into(),
            stamp: "v1".into(),
            mode: mode.into(),
            tool: tool.then(|| "key".into()),
            definition: tool.then(|| "first".into()),
        }
    }
    fn spec() -> Value {
        json!({"group":"external","confirm":"once","policyKey":"key","definition":"first"})
    }
    fn workspace() -> PathBuf {
        let temp = std::env::temp_dir().join(format!("rmt-rules-{}", storage::unique()));
        fs::create_dir(&temp).unwrap();
        temp
    }

    #[test]
    fn only_trusted_local_reads_are_automatic_by_default() {
        let temp = workspace();
        let mut book = Book::open(&temp);
        let mut tool = spec();
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        tool["readOnly"] = json!(true);
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        tool["localOnly"] = json!(true);
        assert!(
            !book
                .access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        tool["group"] = json!("files");
        tool["confirm"] = json!("session");
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        book.set(change("writes", false)).unwrap();
        assert!(
            !book
                .access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        tool["readOnly"] = json!(false);
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        book.set(change("prompt", false)).unwrap();
        tool["confirm"] = json!("none");
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        tool["confirm"] = json!("question");
        assert!(
            !book
                .access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn deny_wins_and_definition_changes_invalidate_unattended_grants() {
        let temp = workspace();
        let mut book = Book::open(&temp);
        let mut tool = spec();
        book.set(change("approve", true)).unwrap();
        let granted = book.access(&source(Domain::Interactive), "demo", "v1", &tool);
        assert!(!granted.ask && !granted.blocked);
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v2", &tool)
                .ask
        );
        assert!(
            book.access(&source(Domain::Interactive), "other", "v1", &tool)
                .ask
        );
        tool["definition"] = json!("changed");
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        tool["definition"] = json!("first");
        book.set(change("deny", false)).unwrap();
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .blocked
        );
        book.set(Change {
            source: Target::Global,
            ..change("inherit", false)
        })
        .unwrap();
        book.set(change("prompt", false)).unwrap();
        let reactivated = book.access(&source(Domain::Interactive), "demo", "v1", &tool);
        assert!(reactivated.revision > granted.revision && !reactivated.ask);
        book.set(change("inherit", true)).unwrap();
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        book.set(change("approve", false)).unwrap();
        book.set(change("deny", true)).unwrap();
        assert!(
            Book::open(&temp)
                .access(&source(Domain::Interactive), "demo", "v1", &tool)
                .blocked
        );
        assert!(book.set(change("inherit", false)).is_err());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn policy_upgrade_rechecks_input_and_resumes_only_from_the_same_backup() {
        let temp = workspace();
        let path = temp.join("plugins.permissions.json");
        let backup = temp.join("plugins.permissions.pre-v3.json");
        let original = br#"{ "demo":{"stamp":"v1","default":"approve","tools":{}} }"#;
        fs::write(&path, original).unwrap();
        let mut book = Book::open(&temp);
        let pending = book.migration();
        fs::write(&backup, b"do not replace").unwrap();
        assert!(book.set(change("prompt", false)).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(book.migration(), pending);
        assert_eq!(fs::read(&backup).unwrap(), b"do not replace");
        fs::write(&backup, original).unwrap();
        let mut book = Book::open(&temp);
        book.set(change("prompt", false)).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original);
        let replaced = br#"{"demo":{"stamp":"v1","default":"deny","tools":{}}}"#;
        fs::write(&path, replaced).unwrap();
        assert!(book.set(change("approve", false)).is_err());
        assert_eq!(fs::read(&path).unwrap(), replaced);
        assert!(
            Book::open(&temp)
                .access(&source(Domain::Automation), "demo", "v1", &spec())
                .blocked
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn legacy_grants_wait_for_a_scoped_choice_and_never_overwrite_newer_settings() {
        let temp = workspace();
        let path = temp.join("plugins.permissions.json");
        let original = json!({"demo":{"stamp":"v1","default":"writes","tools":{
            "key":{"definition":"first","mode":"approve"},
            "explicit":{"definition":"first","mode":"prompt"},
            "off":{"definition":"first","mode":"deny"}
        }}})
        .to_string();
        fs::write(&path, &original).unwrap();
        let mut book = Book::open(&temp);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        let access = |book: &Book, domain, key: &str, read: bool| {
            let mut tool = spec();
            tool["policyKey"] = json!(key);
            tool["readOnly"] = json!(read);
            book.access(&source(domain), "demo", "v1", &tool)
        };
        for domain in DOMAINS {
            assert!(access(&book, domain, "key", false).legacy);
            assert!(access(&book, domain, "other", true).legacy);
            assert!(!access(&book, domain, "other", false).legacy);
            assert!(access(&book, domain, "off", true).blocked);
            let explicit = access(&book, domain, "explicit", true);
            assert!(explicit.ask && !explicit.legacy);
        }
        let rows = book.migration();
        assert_eq!(rows.len(), 2);
        let choose = |row: &Value, keep: Value| {
            let mut params = row.clone();
            params["source"] = json!("legacy");
            params["keep"] = keep;
            serde_json::from_value::<Change>(params).unwrap()
        };
        let mut stale = choose(&rows[1], json!([source(Domain::Automation)]));
        stale.definition = Some("changed".into());
        assert!(book.set(stale).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        book.set(change("prompt", true)).unwrap();
        book.set(choose(&rows[0], json!([source(Domain::Recording)])))
            .unwrap();
        let mut book = Book::open(&temp);
        assert_eq!(book.migration(), rows[1..]);
        assert!(!access(&book, Domain::Recording, "other", true).ask);
        assert!(access(&book, Domain::Recording, "other", false).ask);
        assert!(access(&book, Domain::Automation, "other", true).ask);
        book.set(choose(
            &rows[1],
            json!([source(Domain::Interactive), source(Domain::Automation)]),
        ))
        .unwrap();
        assert!(book.set(choose(&rows[1], json!(["view"]))).is_err());
        let book = Book::open(&temp);
        assert!(book.migration().is_empty());
        for domain in DOMAINS {
            assert_eq!(
                access(&book, domain, "key", false).ask,
                domain != Domain::Automation
            );
            assert!(access(&book, domain, "off", true).blocked);
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn discarding_an_old_exception_preserves_prompts_and_other_global_blocks() {
        let temp = workspace();
        let path = temp.join("plugins.permissions.json");
        fs::write(
            &path,
            json!({
                "demo":{"stamp":"v1","default":"prompt","tools":{
                    "key":{"definition":"first","mode":"auto"}
                }},
                "disabled":{"stamp":"old","default":"deny","tools":{}}
            })
            .to_string(),
        )
        .unwrap();
        let mut tool = spec();
        tool["readOnly"] = json!(true);
        tool["localOnly"] = json!(true);
        let mut book = Book::open(&temp);
        assert!(
            book.access(&source(Domain::Automation), "demo", "v1", &tool)
                .legacy
        );
        assert_eq!(book.migration().len(), 1);
        let mut choice = book.migration().pop().unwrap();
        choice["source"] = json!("legacy");
        choice["keep"] = json!([]);
        let choice = serde_json::from_value::<Change>(choice).unwrap();
        assert!(choice.discarding());
        book.set(choice).unwrap();
        let book = Book::open(&temp);
        assert!(book.migration().is_empty());
        for domain in DOMAINS {
            let access = book.access(&source(domain), "demo", "v1", &tool);
            assert!(access.ask && !access.legacy);
            assert!(
                book.access(&source(domain), "disabled", "new", &tool)
                    .blocked
            );
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn a_changed_definition_cannot_reactivate_another_domains_exception() {
        let temp = workspace();
        let mut book = Book::open(&temp);
        book.set(change("approve", true)).unwrap();
        book.set(Change {
            source: Target::Domain(source(Domain::Automation)),
            ..change("approve", true)
        })
        .unwrap();
        let mut tool = spec();
        tool["definition"] = json!("new");
        book.set(Change {
            definition: Some("new".into()),
            ..change("approve", true)
        })
        .unwrap();
        let mut book = Book::open(&temp);
        assert!(
            !book
                .access(&source(Domain::Interactive), "demo", "v1", &tool)
                .ask
        );
        assert!(
            book.access(&source(Domain::Automation), "demo", "v1", &tool)
                .ask
        );
        book.set(change("deny", false)).unwrap();
        for domain in DOMAINS {
            let access = book.access(&source(domain), "demo", "v1", &tool);
            assert!(access.blocked);
            if domain == Domain::Interactive {
                assert_eq!(access.mode, Some(Mode::Approve))
            }
            if domain == Domain::Automation {
                assert_eq!(access.mode, Some(Mode::Prompt))
            }
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn unscoped_writes_unknown_domains_and_invalid_v2_data_are_rejected() {
        let temp = workspace();
        let path = temp.join("plugins.permissions.json");
        for source in [
            None,
            Some("chat"),
            Some("macro"),
            Some("recording"),
            Some("automation"),
            Some("interactive"),
            Some("monitor"),
            Some("unknown"),
        ] {
            let mut data = json!({"plugin":"demo","stamp":"v1","mode":"approve"});
            if let Some(value) = source {
                data["source"] = json!(value);
            }
            assert!(serde_json::from_value::<Change>(data.clone()).is_err());
            data["source"] = json!("legacy");
            data["keep"] = json!([source]);
            assert!(serde_json::from_value::<Change>(data).is_err());
        }
        for data in [
            json!({"version":2,"plugins":{"demo":{"stamp":"v1","default":{
                "deny":false,"modes":{"chat":"deny"}},"tools":{}}}}),
            json!({"version":3,"plugins":{"demo":{"stamp":"v1","default":{
                "deny":false,"modes":{"automation":"approve"},"restricted":[],"unresolved":[]},"tools":{}}}}),
            json!({"version":4,"plugins":{}}),
        ] {
            let raw = data.to_string();
            fs::write(&path, &raw).unwrap();
            let mut book = Book::open(&temp);
            assert!(book.warning().is_some());
            assert!(book.set(change("approve", false)).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn v2_import_never_authorizes_new_callers_or_weakens_existing_restrictions() {
        let temp = workspace();
        let path = temp.join("plugins.permissions.json");
        let original=json!({"version":2,"plugins":{"demo":{
            "stamp":"v1","default":{"deny":false,"modes":{"chat":"approve","macro":"prompt","view":"writes"}},
            "tools":{"key":{"definition":"first","policy":{"deny":false,"modes":{"recording":"approve"}}},
                     "off":{"definition":"first","policy":{"deny":true,"modes":{}}},
                     "unanswered":{"definition":"first","policy":{"deny":false,"pending":"approve","modes":{"chat":"prompt"}}}}
        }}}).to_string();
        fs::write(&path, &original).unwrap();
        let mut book = Book::open(&temp);
        assert!(book.warning().is_none());
        let mut item = spec();
        item["localOnly"] = json!(true);
        item["readOnly"] = json!(true);
        for domain in DOMAINS {
            let access = book.access(&source(domain), "demo", "v1", &item);
            assert!(access.ask && access.strict);
            let mut denied = item.clone();
            denied["policyKey"] = json!("off");
            assert!(book.access(&source(domain), "demo", "v1", &denied).blocked);
        }
        let mut choice = book.migration().pop().unwrap();
        choice["source"] = json!("legacy");
        choice["keep"] = json!([source(Domain::Interactive), source(Domain::Automation)]);
        book.set(serde_json::from_value(choice).unwrap()).unwrap();
        assert_eq!(
            fs::read_to_string(temp.join("plugins.permissions.pre-v3.json")).unwrap(),
            original
        );
        let current: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(current["version"], 3);
        let mut book = Book::open(&temp);
        item["policyKey"] = json!("unanswered");
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &item)
                .strict
        );
        assert!(
            !book
                .access(&source(Domain::Automation), "demo", "v1", &item)
                .ask
        );
        item["policyKey"] = json!("key");
        book.set(change("approve", true)).unwrap();
        let another = Source::service(Domain::Interactive, "other", &"b".repeat(64));
        let updated = Source::service(Domain::Interactive, "consumer", &"b".repeat(64));
        let book = Book::open(&temp);
        assert!(
            !book
                .access(&source(Domain::Interactive), "demo", "v1", &item)
                .ask
        );
        for source in [another, updated] {
            assert!(book.access(&source, "demo", "v1", &item).strict);
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn permissions_links_never_get_first_run_defaults() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink as symlink_file;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_file;
        let temp = workspace();
        let file = temp.join("plugins.permissions.json");
        let target = temp.join("other.json");
        assert!(Book::open(&temp).warning().is_none());
        let junction = match symlink_file(&target, &file) {
            // Windows without developer mode can still exercise the dangling
            // reparse point path with a directory junction.
            #[cfg(windows)]
            Err(error) if error.raw_os_error() == Some(1314) => {
                fs::create_dir(&target).unwrap();
                let result = std::process::Command::new("cmd.exe")
                    .current_dir(dunce::canonicalize(&temp).unwrap())
                    .args([
                        "/d",
                        "/c",
                        "mklink",
                        "/J",
                        "plugins.permissions.json",
                        "other.json",
                    ])
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{result:?}");
                fs::remove_dir(&target).unwrap();
                true
            }
            Ok(()) => false,
            Err(error) => panic!("{error}"),
        };
        for dangling in [true, false] {
            if !dangling {
                if junction {
                    fs::create_dir(&target).unwrap();
                } else {
                    fs::write(&target, b"{}").unwrap();
                }
            }
            assert_eq!(file.exists(), !dangling);
            let mut book = Book::open(&temp);
            assert!(book.warning().is_some());
            assert!(
                book.access(&source(Domain::Interactive), "demo", "v1", &spec())
                    .blocked
            );
            assert!(book.set(change("approve", false)).is_err());
            assert!(fs::read_link(&file).is_ok());
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn corrupt_permissions_fail_closed_and_are_not_overwritten() {
        let temp = workspace();
        let file = temp.join("plugins.permissions.json");
        fs::write(&file, b"broken").unwrap();
        let mut book = Book::open(&temp);
        assert!(book.warning().is_some());
        assert!(
            book.access(&source(Domain::Interactive), "demo", "v1", &spec())
                .blocked
        );
        assert!(book.set(change("approve", false)).is_err());
        assert_eq!(fs::read(file).unwrap(), b"broken");
        fs::remove_dir_all(temp).unwrap();
    }
}
