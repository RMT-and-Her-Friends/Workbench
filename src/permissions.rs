//! Approval preferences apply to calls, never to installing or selecting tools.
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

#[derive(Clone, Copy, Default, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Auto,
    Prompt,
    Writes,
    Approve,
    Deny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub plugin: String,
    pub stamp: String,
    pub tool: Option<String>,
    pub definition: Option<String>,
    pub mode: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    definition: String,
    mode: Mode,
}
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Rules {
    stamp: String,
    default: Mode,
    tools: BTreeMap<String, Override>,
}

pub struct Book {
    path: PathBuf,
    rules: BTreeMap<String, Rules>,
    // Changing a rule invalidates earlier chat grants even if later reverted.
    revision: u64,
    changed: BTreeMap<(String, String), u64>,
    invalid: bool,
}

#[derive(Clone, Copy)]
pub struct Access {
    pub revision: u64,
    pub blocked: bool,
    pub ask: bool,
    mode: Option<Mode>,
}
impl Access {
    pub fn decorate(&self, spec: &mut Value) {
        spec["policy"] = self.mode.map_or(json!("inherit"), |m| json!(m));
        spec["blocked"] = json!(self.blocked);
        spec["approval"] = json!(self.ask);
    }
}

impl Book {
    pub fn open(root: &Path) -> Self {
        let path = root.join("plugins.permissions.json");
        // Only a genuinely absent file gets first-run defaults. In particular,
        // try_exists follows a dangling link and reports it as missing.
        let parsed = match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(BTreeMap::new()),
            Ok(m) if m.is_file() && rmt_local_path::ordinary(&m) => {
                storage::read(&path, 1024 * 1024)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
            }
            _ => None,
        };
        Self {
            path,
            invalid: parsed.is_none(),
            rules: parsed.unwrap_or_default(),
            revision: 0,
            changed: BTreeMap::new(),
        }
    }

    pub fn warning(&self) -> Option<&'static str> {
        self.invalid.then_some(INVALID)
    }

    pub fn view(&self, p: &Plugin) -> Value {
        let mut view = p.view();
        view["policy"] = json!(self.default_mode(&p.name, &p.stamp));
        view
    }

    fn default_mode(&self, plugin: &str, stamp: &str) -> Mode {
        if self.invalid {
            return Mode::Deny;
        }
        match self.rules.get(plugin) {
            None => Mode::Auto,
            Some(r) if r.stamp == stamp || r.default == Mode::Deny => r.default,
            Some(_) => Mode::Prompt,
        }
    }

    pub fn access(&self, plugin: &str, stamp: &str, spec: &Value) -> Access {
        let key = spec["policyKey"].as_str().unwrap();
        let default = self.default_mode(plugin, stamp);
        let mode = self.rules.get(plugin).and_then(|r| {
            r.tools.get(key).map(|item| {
                if item.mode == Mode::Deny
                    || (r.stamp == stamp && spec["definition"] == item.definition)
                {
                    item.mode
                } else {
                    // A changed tool must not inherit an old unattended approval.
                    Mode::Prompt
                }
            })
        });
        let effective = mode.unwrap_or(default);
        let blocked = default == Mode::Deny || effective == Mode::Deny;
        let ask = !blocked
            && spec["confirm"] != "question"
            && match effective {
                Mode::Auto if spec["group"] == "external" => {
                    !(spec["readOnly"] == true && spec["localOnly"] == true)
                }
                Mode::Auto => spec["confirm"] != "none",
                Mode::Writes => spec["readOnly"] != true,
                Mode::Prompt => true,
                Mode::Approve | Mode::Deny => false,
            };
        let revision = ["", key]
            .into_iter()
            .filter_map(|k| self.changed.get(&(plugin.into(), k.into())))
            .copied()
            .max()
            .unwrap_or_default();
        Access {
            revision,
            ask,
            blocked,
            mode,
        }
    }

    pub fn set(&mut self, change: Change) -> Result<(), String> {
        if self.invalid {
            return Err(INVALID.into());
        }
        let mode = if change.mode == "inherit" && change.tool.is_some() {
            None
        } else {
            Some(serde_json::from_value::<Mode>(json!(change.mode)).map_err(|_| "授权策略无效。")?)
        };
        let mut next = self.rules.clone();
        let rules = next.entry(change.plugin.clone()).or_default();
        if rules.stamp != change.stamp {
            rules.default = self.default_mode(&change.plugin, &change.stamp);
            for item in rules.tools.values_mut() {
                if item.mode != Mode::Deny {
                    item.mode = Mode::Prompt;
                }
            }
            rules.stamp = change.stamp;
        }
        match (&change.tool, mode) {
            (Some(key), Some(mode)) => {
                rules.tools.insert(
                    key.clone(),
                    Override {
                        mode,
                        definition: change.definition.ok_or("工具已变化。")?,
                    },
                );
            }
            (Some(key), None) => {
                rules.tools.remove(key);
            }
            (None, Some(mode)) => rules.default = mode,
            (None, None) => return Err("插件不能继承工具策略。".into()),
        }
        let bytes = serde_json::to_vec_pretty(&next).map_err(|_| SAVE_ERROR)?;
        if bytes.len() > 1024 * 1024 {
            return Err(SAVE_ERROR.into());
        }
        storage::write(&self.path, &bytes).map_err(|_| SAVE_ERROR)?;
        self.rules = next;
        self.revision += 1;
        self.changed.insert(
            (change.plugin, change.tool.unwrap_or_default()),
            self.revision,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn change(mode: &str, tool: bool) -> Change {
        Change {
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
        assert!(book.access("demo", "v1", &tool).ask);
        tool["readOnly"] = json!(true);
        assert!(book.access("demo", "v1", &tool).ask);
        tool["localOnly"] = json!(true);
        assert!(!book.access("demo", "v1", &tool).ask);
        tool["group"] = json!("files");
        tool["confirm"] = json!("chat");
        assert!(book.access("demo", "v1", &tool).ask);
        book.set(change("writes", false)).unwrap();
        assert!(!book.access("demo", "v1", &tool).ask);
        tool["readOnly"] = json!(false);
        assert!(book.access("demo", "v1", &tool).ask);
        book.set(change("prompt", false)).unwrap();
        tool["confirm"] = json!("none");
        assert!(book.access("demo", "v1", &tool).ask);
        tool["confirm"] = json!("question");
        assert!(!book.access("demo", "v1", &tool).ask);
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn deny_wins_and_definition_changes_invalidate_unattended_grants() {
        let temp = workspace();
        let mut book = Book::open(&temp);
        let mut tool = spec();
        book.set(change("approve", true)).unwrap();
        let granted = book.access("demo", "v1", &tool);
        assert!(!granted.ask && !granted.blocked);
        assert!(book.access("demo", "v2", &tool).ask);
        assert!(book.access("other", "v1", &tool).ask);
        tool["definition"] = json!("changed");
        assert!(book.access("demo", "v1", &tool).ask);
        tool["definition"] = json!("first");
        book.set(change("deny", false)).unwrap();
        assert!(book.access("demo", "v1", &tool).blocked);
        book.set(change("prompt", false)).unwrap();
        let reactivated = book.access("demo", "v1", &tool);
        assert!(reactivated.revision > granted.revision && !reactivated.ask);
        book.set(change("inherit", true)).unwrap();
        assert!(book.access("demo", "v1", &tool).ask);
        book.set(change("approve", false)).unwrap();
        book.set(change("deny", true)).unwrap();
        assert!(Book::open(&temp).access("demo", "v1", &tool).blocked);
        assert!(book.set(change("inherit", false)).is_err());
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
            assert!(book.access("demo", "v1", &spec()).blocked);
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
        assert!(book.access("demo", "v1", &spec()).blocked);
        assert!(book.set(change("approve", false)).is_err());
        assert_eq!(fs::read(file).unwrap(), b"broken");
        fs::remove_dir_all(temp).unwrap();
    }
}
