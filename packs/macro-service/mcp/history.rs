//! Preserve verified historical names of the same executable contract.
//! These aliases never participate in policy decisions or live dispatch.
use super::definition::current_definition;
use rmt_runtime::storage;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const FILE: &str = "macro-tool-contracts.json";
const LIMIT: usize = 4 * 1024 * 1024;
const PER_TOOL: usize = 16;
const MAX_TOOLS: usize = 1536;

#[derive(Default, Clone)]
pub struct History {
    values: BTreeMap<String, Vec<String>>,
    original: Option<Vec<u8>>,
    unavailable: bool,
}

fn read_state(root: &Path) -> rmt_runtime::Result<Option<Vec<u8>>> {
    let path = root.join(FILE);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => storage::read(&path, LIMIT).map(Some),
    }
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl History {
    pub fn open(root: &Path) -> Self {
        let invalid = || Self {
            unavailable: true,
            ..Self::default()
        };
        let Ok(original) = read_state(root) else {
            return invalid();
        };
        let Some(ref bytes) = original else {
            return Self::default();
        };
        let Ok(values) = serde_json::from_slice::<BTreeMap<String, Vec<String>>>(bytes) else {
            return invalid();
        };
        if values.len() > MAX_TOOLS
            || !values.iter().all(|(key, names)| {
                key.strip_prefix("v2:").is_some_and(digest)
                    && names.len() <= PER_TOOL
                    && names.iter().all(|s| digest(s))
            })
        {
            return invalid();
        }
        Self {
            values,
            original,
            unavailable: false,
        }
    }

    pub fn remember(&mut self, spec: &Value) -> bool {
        // The v2 digest already binds plugin, server, raw name, schema,
        // execution semantics and risk. Do not learn from unverified aliases.
        let Some(key) = spec["macroDefinition"].as_str() else {
            return false;
        };
        if !self.values.contains_key(key) && self.values.len() >= MAX_TOOLS {
            return false;
        }
        let mut changed = false;
        for field in ["definition", "legacyDefinition"] {
            let Some(value) = spec[field].as_str() else {
                continue;
            };
            if !current_definition(spec, value) {
                continue;
            }
            let names = self.values.entry(key.to_owned()).or_default();
            if !names.iter().any(|s| s == value) {
                if names.len() == PER_TOOL {
                    names.remove(0);
                }
                names.push(value.to_owned());
                changed = true;
            }
        }
        changed
    }

    pub fn decorate(&self, spec: &mut Value) {
        let Some(values) = spec["macroDefinition"]
            .as_str()
            .and_then(|k| self.values.get(k))
        else {
            return;
        };
        let mut previous: Vec<_> = values
            .iter()
            .filter(|s| spec["definition"] != **s && spec["legacyDefinition"] != **s)
            .cloned()
            .collect();
        if let Some(current) = spec["compatibleMacroDefinitions"].as_array() {
            previous.extend(
                current
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !values.iter().any(|v| v == s))
                    .map(str::to_owned),
            );
        }
        if !previous.is_empty() {
            spec["compatibleMacroDefinitions"] = json!(previous);
        }
    }
}

impl History {
    pub fn save(&mut self, root: &Path) -> rmt_runtime::Result<()> {
        let bytes = serde_json::to_vec(&self.values).expect("tool contract history");
        if bytes.len() > LIMIT {
            return Err("stateTooLarge".into());
        }
        if self.unavailable || read_state(root)? != self.original {
            return Err("changed".into());
        }
        storage::write(&root.join(FILE), &bytes)?;
        self.original = Some(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn saved_aliases_require_matching_execution_and_intact_history() {
        let root = std::env::temp_dir().join(format!("rmt-history-{}", storage::unique()));
        fs::create_dir(&root).unwrap();
        let path = root.join(FILE);
        let mut spec = json!({"definition":"a".repeat(64),"macroDefinition":format!("v2:{}", "b".repeat(64)), "group":"external"});
        let mut history = History::open(&root);
        assert!(history.remember(&spec));
        history.save(&root).unwrap();
        let mut fresh = History::open(&root);
        spec["definition"] = json!("c".repeat(64));
        fresh.decorate(&mut spec);
        assert!(current_definition(&spec, &"a".repeat(64)));
        spec.as_object_mut()
            .unwrap()
            .remove("compatibleMacroDefinitions");
        spec["macroDefinition"] = json!(format!("v2:{}", "e".repeat(64)));
        fresh.decorate(&mut spec);
        assert!(!current_definition(&spec, &"a".repeat(64)));
        assert!(fresh.remember(&spec));
        fresh.save(&root).unwrap();
        assert!(history.save(&root).is_err());
        let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        data["broken"] = json!([]);
        for damaged in [
            serde_json::to_vec(&data).unwrap(),
            b"{".to_vec(),
            vec![0; LIMIT + 1],
        ] {
            fs::write(&path, &damaged).unwrap();
            let mut state = History::open(&root);
            assert!(state.values.is_empty());
            state.remember(&spec);
            assert!(state.save(&root).is_err());
            assert_eq!(fs::read(&path).unwrap(), damaged);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
