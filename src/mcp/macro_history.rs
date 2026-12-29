//! Preserve verified historical names of the same executable contract.
//! These aliases never participate in policy decisions or live dispatch.
use super::{Inventory, definition::current_definition};
use rmt_workbench::storage;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const FILE: &str = "macro-tool-contracts.json";
const LIMIT: usize = 4 * 1024 * 1024;
const PER_TOOL: usize = 16;
const MAX_TOOLS: usize = 1536;

#[derive(Default)]
pub(super) struct History(BTreeMap<String, Vec<String>>);

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl History {
    pub(super) fn open(root: &Path) -> Self {
        let Some(mut data) = storage::read(&root.join(FILE), LIMIT)
            .ok()
            .and_then(|b| serde_json::from_slice::<BTreeMap<String, Vec<String>>>(&b).ok())
        else {
            return Self::default();
        };
        data.retain(|key, values| {
            key.strip_prefix("v2:").is_some_and(digest)
                && values.len() <= PER_TOOL
                && values.iter().all(|s| digest(s))
        });
        if data.len() > MAX_TOOLS {
            return Self::default();
        }
        Self(data)
    }

    fn remember(&mut self, spec: &Value) -> bool {
        // The v2 digest already binds plugin, server, raw name, schema,
        // execution semantics and risk. Do not learn from unverified aliases.
        let Some(key) = spec["macroDefinition"].as_str() else {
            return false;
        };
        if !self.0.contains_key(key) && self.0.len() >= MAX_TOOLS {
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
            let names = self.0.entry(key.to_owned()).or_default();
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

    pub(super) fn decorate(&self, spec: &mut Value) {
        let Some(values) = spec["macroDefinition"].as_str().and_then(|k| self.0.get(k)) else {
            return;
        };
        let previous: Vec<_> = values
            .iter()
            .filter(|s| spec["definition"] != **s && spec["legacyDefinition"] != **s)
            .collect();
        if !previous.is_empty() {
            spec["compatibleMacroDefinitions"] = json!(previous);
        }
    }
}

impl Inventory {
    pub(super) fn remember_macro_tools(&mut self, root: &Path) {
        let mut changed = false;
        let mut history = std::mem::take(&mut self.history);
        for (server, state) in self.tools(None) {
            for mut spec in state.tools {
                if let Some(hint) = spec["rawName"]
                    .as_str()
                    .and_then(|raw| server.macro_tools.get(raw))
                {
                    spec["macro"] = hint.clone();
                }
                changed |= history.remember(&spec);
            }
        }
        self.history = history;
        if !changed {
            return;
        }
        let bytes = serde_json::to_vec(&self.history.0).expect("tool contract history");
        if bytes.len() > LIMIT || storage::write(&root.join(FILE), &bytes).is_err() {
            crate::journal::record(
                "macro",
                "warn",
                "",
                "未能保存工具兼容记录，宏库未改动。",
                Value::Null,
            );
        }
    }
}
