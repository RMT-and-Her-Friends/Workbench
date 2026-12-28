//! The registry chooses the caller. A policy change only names the setting to edit.
use crate::plugins::Plugin;
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const INVALID: &str = "插件授权文件不可读，已禁止工具调用。请检查 plugins.permissions.json。";
const SAVE_ERROR: &str = "无法保存授权设置，未改变权限。";
const BAD_CHANGE: &str = "授权策略无效。";
const CHANGED: &str = "旧授权已变化，请刷新后重新确认。";
const LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Domain {
    Chat,
    Macro,
    Recording,
    View,
}
const DOMAINS: [Domain; 4] = [Domain::Chat, Domain::Macro, Domain::Recording, Domain::View];

impl Domain {
    pub fn name(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Macro => "macro",
            Self::Recording => "recording",
            Self::View => "view",
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Global,
    Legacy,
    #[serde(untagged)]
    Domain(Domain),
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
    pub keep: Option<Vec<Domain>>,
}

impl Change {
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
    // Explicit inheritance must also win over a later migration decision.
    modes: BTreeMap<Domain, Option<Mode>>,
}

impl Policy {
    fn legacy(mode: Mode, default: Option<Mode>) -> Self {
        let mut policy = Self::default();
        match mode {
            Mode::Deny => policy.deny = true,
            // An explicit "auto" exception can bypass an otherwise mandatory
            // prompt. Plain first-run defaults do not represent an old grant.
            Mode::Auto if default == Some(Mode::Prompt) => policy.pending = Some(mode),
            Mode::Approve | Mode::Writes => policy.pending = Some(mode),
            Mode::Prompt | Mode::Auto => policy.modes = DOMAINS.map(|d| (d, Some(mode))).into(),
        }
        policy
    }

    fn valid(&self, tool: bool) -> bool {
        (matches!(self.pending, None | Some(Mode::Approve | Mode::Writes))
            || (tool && self.pending == Some(Mode::Auto)))
            && self
                .modes
                .values()
                .all(|m| *m != Some(Mode::Deny) && (tool || m.is_some()))
    }

    fn setting(&self, domain: Domain, current: bool) -> Option<Mode> {
        let mode = self
            .modes
            .get(&domain)
            .copied()
            .unwrap_or_else(|| self.pending.map(|_| Mode::Prompt));
        mode.map(|m| if current { m } else { Mode::Prompt })
    }

    fn invalidate(&mut self) {
        for domain in DOMAINS {
            if self.setting(domain, false).is_some() {
                self.modes.insert(domain, Some(Mode::Prompt));
            }
        }
        self.pending = None;
    }

    fn edit(&mut self, change: &Change) -> Result<Vec<Domain>, String> {
        if change.source != Target::Legacy && change.keep.is_some() {
            return Err(BAD_CHANGE.into());
        }
        match change.source {
            Target::Global => {
                self.deny = match change.mode.as_str() {
                    "deny" => true,
                    "inherit" => false,
                    _ => return Err(BAD_CHANGE.into()),
                };
                Ok(DOMAINS.to_vec())
            }
            Target::Legacy => {
                let mode = self.pending.take().ok_or(CHANGED)?;
                if json!(mode) != change.mode {
                    return Err(CHANGED.into());
                }
                let keep = change.keep.as_ref().ok_or(BAD_CHANGE)?;
                let mut changed = vec![];
                for domain in DOMAINS {
                    self.modes.entry(domain).or_insert_with(|| {
                        changed.push(domain);
                        Some(if keep.contains(&domain) {
                            mode
                        } else {
                            Mode::Prompt
                        })
                    });
                }
                Ok(changed)
            }
            Target::Domain(domain) => {
                let mode = match change.mode.as_str() {
                    "inherit" if change.tool.is_some() => None,
                    "auto" => Some(Mode::Auto),
                    "prompt" => Some(Mode::Prompt),
                    "writes" => Some(Mode::Writes),
                    "approve" => Some(Mode::Approve),
                    _ => return Err(BAD_CHANGE.into()),
                };
                self.modes.insert(domain, mode);
                Ok(vec![domain])
            }
        }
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
        if let Ok(file) = serde_json::from_slice::<Self>(bytes) {
            return (file.version == 2
                && file.plugins.values().all(|r| {
                    r.default.valid(false) && r.tools.values().all(|t| t.policy.valid(true))
                }))
            .then_some((file, false));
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
                version: 2,
                plugins,
            },
            true,
        ))
    }
}

pub struct Book {
    path: PathBuf,
    saved: Option<Vec<u8>>,
    legacy: bool,
    file: File,
    revision: u64,
    changed: BTreeMap<(Domain, String, String), u64>,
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
            version: 2,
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

    pub fn view(&self, p: &Plugin) -> Value {
        let mut view = p.view();
        let rules = self.file.plugins.get(&p.name);
        let blocked = self.invalid || rules.is_some_and(|r| r.default.deny);
        view["globalDeny"] = json!(blocked);
        for domain in DOMAINS {
            let mode = rules
                .and_then(|r| r.default.setting(domain, r.stamp == p.stamp))
                .unwrap_or(Mode::Auto);
            view["policies"][domain.name()] = json!({"policy":mode,"blocked":blocked});
            if domain == Domain::Chat {
                view["policy"] = if blocked { json!("deny") } else { json!(mode) };
            }
        }
        view
    }

    pub fn decorate(&self, plugin: &str, stamp: &str, spec: &mut Value) {
        let tool = self
            .file
            .plugins
            .get(plugin)
            .and_then(|r| r.tools.get(spec["policyKey"].as_str()?));
        spec["globalDeny"] = json!(tool.is_some_and(|t| t.policy.deny));
        for domain in DOMAINS {
            let access = self.access(domain, plugin, stamp, spec);
            access.decorate(&mut spec["policies"][domain.name()]);
            if domain == Domain::Chat {
                access.decorate(spec);
            }
            if domain == Domain::Macro {
                spec["legacyApproval"] = json!(access.legacy);
            }
        }
    }

    pub fn access(&self, domain: Domain, plugin: &str, stamp: &str, spec: &Value) -> Access {
        let key = spec["policyKey"].as_str().unwrap();
        let rules = self.file.plugins.get(plugin);
        let current = rules.is_some_and(|r| r.stamp == stamp);
        let tool = rules.and_then(|r| r.tools.get(key));
        let exact = current && tool.is_some_and(|t| spec["definition"] == t.definition);
        let blocked = self.invalid
            || rules.is_some_and(|r| r.default.deny)
            || tool.is_some_and(|t| t.policy.deny);
        let mode = tool.and_then(|t| t.policy.setting(domain, exact));
        let default = rules
            .and_then(|r| r.default.setting(domain, current))
            .unwrap_or(Mode::Auto);
        let ask = !blocked && mode.unwrap_or(default).asks(spec);
        let legacy = ask
            && current
            && if mode.is_some() {
                exact
                    && tool.is_some_and(|t| {
                        !t.policy.modes.contains_key(&domain)
                            && t.policy.pending.is_some_and(|m| !m.asks(spec))
                    })
            } else {
                rules.is_some_and(|r| {
                    !r.default.modes.contains_key(&domain)
                        && r.default.pending.is_some_and(|m| !m.asks(spec))
                })
            };
        let revision = ["", key]
            .into_iter()
            .filter_map(|k| self.changed.get(&(domain, plugin.into(), k.into())))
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
        let domains = if let (Some(key), Some(definition)) = (&change.tool, &change.definition) {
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
                &self.path.with_file_name("plugins.permissions.pre-v2.json"),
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
        for domain in domains {
            self.changed.insert(
                (
                    domain,
                    change.plugin.clone(),
                    change.tool.clone().unwrap_or_default(),
                ),
                self.revision,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn change(mode: &str, tool: bool) -> Change {
        Change {
            source: if mode == "deny" {
                Target::Global
            } else {
                Target::Domain(Domain::Chat)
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
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).ask);
        tool["readOnly"] = json!(true);
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).ask);
        tool["localOnly"] = json!(true);
        assert!(!book.access(Domain::Chat, "demo", "v1", &tool).ask);
        tool["group"] = json!("files");
        tool["confirm"] = json!("chat");
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).ask);
        book.set(change("writes", false)).unwrap();
        assert!(!book.access(Domain::Chat, "demo", "v1", &tool).ask);
        tool["readOnly"] = json!(false);
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).ask);
        book.set(change("prompt", false)).unwrap();
        tool["confirm"] = json!("none");
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).ask);
        tool["confirm"] = json!("question");
        assert!(!book.access(Domain::Chat, "demo", "v1", &tool).ask);
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn deny_wins_and_definition_changes_invalidate_unattended_grants() {
        let temp = workspace();
        let mut book = Book::open(&temp);
        let mut tool = spec();
        book.set(change("approve", true)).unwrap();
        let granted = book.access(Domain::Chat, "demo", "v1", &tool);
        assert!(!granted.ask && !granted.blocked);
        assert!(book.access(Domain::Chat, "demo", "v2", &tool).ask);
        assert!(book.access(Domain::Chat, "other", "v1", &tool).ask);
        tool["definition"] = json!("changed");
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).ask);
        tool["definition"] = json!("first");
        book.set(change("deny", false)).unwrap();
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).blocked);
        book.set(Change {
            source: Target::Global,
            ..change("inherit", false)
        })
        .unwrap();
        book.set(change("prompt", false)).unwrap();
        let reactivated = book.access(Domain::Chat, "demo", "v1", &tool);
        assert!(reactivated.revision > granted.revision && !reactivated.ask);
        book.set(change("inherit", true)).unwrap();
        assert!(book.access(Domain::Chat, "demo", "v1", &tool).ask);
        book.set(change("approve", false)).unwrap();
        book.set(change("deny", true)).unwrap();
        assert!(
            Book::open(&temp)
                .access(Domain::Chat, "demo", "v1", &tool)
                .blocked
        );
        assert!(book.set(change("inherit", false)).is_err());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn policy_upgrade_rechecks_input_and_resumes_only_from_the_same_backup() {
        let temp = workspace();
        let path = temp.join("plugins.permissions.json");
        let backup = temp.join("plugins.permissions.pre-v2.json");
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
                .access(Domain::Macro, "demo", "v1", &spec())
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
            book.access(domain, "demo", "v1", &tool)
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
        let mut stale = choose(&rows[1], json!(["macro"]));
        stale.definition = Some("changed".into());
        assert!(book.set(stale).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        book.set(change("prompt", true)).unwrap();
        book.set(choose(&rows[0], json!(["recording"]))).unwrap();
        let mut book = Book::open(&temp);
        assert_eq!(book.migration(), rows[1..]);
        assert!(!access(&book, Domain::Recording, "other", true).ask);
        assert!(access(&book, Domain::Recording, "other", false).ask);
        assert!(access(&book, Domain::Macro, "other", true).ask);
        book.set(choose(&rows[1], json!(["chat", "macro"])))
            .unwrap();
        assert!(book.set(choose(&rows[1], json!(["view"]))).is_err());
        let book = Book::open(&temp);
        assert!(book.migration().is_empty());
        for domain in DOMAINS {
            assert_eq!(
                access(&book, domain, "key", false).ask,
                domain != Domain::Macro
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
        assert!(book.access(Domain::Macro, "demo", "v1", &tool).legacy);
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
            let access = book.access(domain, "demo", "v1", &tool);
            assert!(access.ask && !access.legacy);
            assert!(book.access(domain, "disabled", "new", &tool).blocked);
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn a_changed_definition_cannot_reactivate_another_domains_exception() {
        let temp = workspace();
        let mut book = Book::open(&temp);
        book.set(change("approve", true)).unwrap();
        book.set(Change {
            source: Target::Domain(Domain::Macro),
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
        assert!(!book.access(Domain::Chat, "demo", "v1", &tool).ask);
        assert!(book.access(Domain::Macro, "demo", "v1", &tool).ask);
        book.set(change("deny", false)).unwrap();
        book.decorate("demo", "v1", &mut tool);
        assert_eq!(tool["policies"]["chat"]["policy"], "approve");
        assert_eq!(tool["policies"]["macro"]["policy"], "prompt");
        assert!(
            tool["policies"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v["blocked"] == true)
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn unscoped_writes_unknown_domains_and_invalid_v2_data_are_rejected() {
        let temp = workspace();
        let path = temp.join("plugins.permissions.json");
        for source in [None, Some("monitor"), Some("unknown")] {
            let mut data = json!({"plugin":"demo","stamp":"v1","mode":"approve"});
            if let Some(value) = source {
                data["source"] = json!(value);
            }
            assert!(serde_json::from_value::<Change>(data).is_err());
        }
        for data in [
            json!({"version":2,"plugins":{"demo":{"stamp":"v1","default":{
                "deny":false,"modes":{"chat":"deny"}},"tools":{}}}}),
            json!({"version":3,"plugins":{}}),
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
            assert!(book.access(Domain::Chat, "demo", "v1", &spec()).blocked);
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
        assert!(book.access(Domain::Chat, "demo", "v1", &spec()).blocked);
        assert!(book.set(change("approve", false)).is_err());
        assert_eq!(fs::read(file).unwrap(), b"broken");
        fs::remove_dir_all(temp).unwrap();
    }
}
