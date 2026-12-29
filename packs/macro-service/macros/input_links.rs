//! Each snapshot's action definitions resolve the argument names in that
//! snapshot. Only the pair (macro ID, input ID) crosses a revision boundary.
use super::{references::calls, shared_links::input_paths};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

type Index<'a> = HashMap<&'a str, &'a Value>;

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn macros(library: &Value) -> Index<'_> {
    array(&library["items"])
        .iter()
        .filter(|m| m["kind"] == "macro")
        .filter_map(|m| Some((m["id"].as_str()?, m)))
        .collect()
}

fn inputs(item: &Value) -> Result<Index<'_>, String> {
    let mut result = Index::new();
    for input in array(&item["action"]["inputs"]) {
        if !input["name"].is_string() {
            continue;
        }
        let Some(id) = input["id"].as_str().filter(|s| !s.trim().is_empty()) else {
            return Err("动作参数缺少标识，请重新打开宏库后再保存。".into());
        };
        if result.insert(id, input).is_some() {
            return Err(format!(
                "「{}」的动作参数标识重复，请检查参数定义。",
                item["name"].as_str().unwrap_or_default()
            ));
        }
    }
    Ok(result)
}

fn conflict(name: &str) -> String {
    format!("无法确认动作参数「{name}」的绑定，请先核对参数、调用和预设，或取消本次操作。")
}

#[derive(Default)]
struct Changes<'a> {
    renamed: HashMap<&'a str, &'a str>,
    // A previous extra argument or a deleted input would be captured.
    occupied: HashSet<&'a str>,
    replaced: HashSet<&'a str>,
    incompatible: Option<&'a str>,
}

impl<'a> Changes<'a> {
    fn between(old: &'a Value, new: &'a Value) -> Result<Self, String> {
        let mut changes = Self::default();
        let current = inputs(new)?;
        if old["action"]["inputs"] == new["action"]["inputs"] {
            return Ok(changes);
        }
        let previous = inputs(old)?;
        let mut taken = HashSet::new();
        let mut ambiguous = None;
        for (&id, input) in &previous {
            let name = input["name"].as_str().unwrap_or_default();
            if !taken.insert(name) {
                ambiguous = Some(name)
            }
            let Some(next) = current.get(id) else {
                changes.incompatible = Some(name);
                changes.replaced.insert(name);
                continue;
            };
            let to = next["name"].as_str().unwrap_or_default();
            if name != to {
                changes.renamed.insert(name, to);
            }
            if input["type"] != next["type"]
                || input.get("default") != next.get("default")
                || (input["required"] == true) != (next["required"] == true)
                || (input["type"] == "choice" && input["options"] != next["options"])
            {
                changes.incompatible = Some(name);
            }
        }
        let surviving = previous
            .iter()
            .filter(|(id, _)| current.contains_key(*id))
            .filter_map(|(_, p)| p["name"].as_str())
            .collect::<HashSet<_>>();
        taken.clear();
        for (&id, input) in &current {
            let name = input["name"].as_str().unwrap_or_default();
            if !taken.insert(name) {
                ambiguous = Some(name)
            }
            if !previous.contains_key(id)
                && (input["required"] == true || input.get("default").is_some())
            {
                changes.incompatible = Some(name);
            }
        }
        changes.replaced.retain(|name| taken.contains(name));
        changes.occupied = taken.difference(&surviving).copied().collect();
        if let Some(name) = ambiguous
            && !changes.renamed.is_empty()
        {
            return Err(conflict(name));
        }
        Ok(changes)
    }

    fn key<'b>(&'b self, name: &'b str, unchanged: bool) -> Result<&'b str, String> {
        if self.occupied.contains(name) && unchanged {
            return Err(conflict(name));
        }
        Ok(self.renamed.get(name).copied().unwrap_or(name))
    }

    // In recovery we produce a new map in one pass. For ordinary saves,
    // compare only carried-over slots, allowing explicitly edited drafts.
    fn arguments(&self, node: &mut Value, actual: Option<&Value>) -> Result<(), String> {
        if actual.is_none()
            && let Some(name) = self.incompatible
        {
            return Err(conflict(name));
        }
        for path in ["/args", "/drafts/action"] {
            let Some(map) = node.pointer_mut(path).and_then(Value::as_object_mut) else {
                continue;
            };
            let candidate = actual.map(|v| v.pointer(path).unwrap_or(&Value::Null));
            let old = std::mem::take(map);
            for (key, value) in &old {
                let next = self.key(key, candidate.is_none_or(|v| v.get(key) == Some(value)))?;
                if map.insert(next.to_owned(), value.clone()).is_some() {
                    return Err(conflict(next));
                }
            }
            if let Some(candidate) = candidate {
                for (key, value) in &old {
                    if candidate.get(key) == Some(value) && map.get(key) != Some(value) {
                        return Err(conflict(key));
                    }
                }
            }
        }
        if let Some(rows) = node
            .pointer_mut("/drafts/call")
            .and_then(Value::as_array_mut)
        {
            for (i, row) in rows.iter_mut().enumerate() {
                let Some(name) = row["name"].as_str() else {
                    continue;
                };
                let candidate = actual.map(|v| &v["drafts"]["call"][i]["name"]);
                let next = self.key(name, candidate.is_none_or(|v| v == name))?;
                if next != name {
                    if candidate.is_some_and(|v| v == name) {
                        return Err(conflict(name));
                    }
                    row["name"] = Value::from(next);
                }
            }
        }
        Ok(())
    }

    fn paths(&self, item: &mut Value, candidate: Option<&Value>) -> Result<(), String> {
        if self.renamed.is_empty()
            && self.replaced.is_empty()
            && (candidate.is_some() || self.occupied.is_empty())
        {
            return Ok(());
        }
        for (pointer, ambiguous) in input_paths(item) {
            let value = item.pointer_mut(&pointer).expect("indexed input reference");
            if candidate.is_some_and(|v| v.pointer(&pointer) != Some(value)) {
                continue;
            }
            let path = value.as_str().unwrap();
            if path == "参数" && candidate.is_none() {
                return Err("历史步骤读取整个「参数」对象，字段已变化，请核对后再恢复。".into());
            }
            let Some(tail) = path.strip_prefix("参数.") else {
                continue;
            };
            let name = tail.split('.').next().unwrap_or_default();
            if let Some(new) = self.renamed.get(name) {
                if ambiguous || candidate.is_some() {
                    return Err(conflict(name));
                }
                *value = Value::from(format!("参数.{new}{}", &tail[name.len()..]));
            } else if self.replaced.contains(name)
                || (candidate.is_none() && self.occupied.contains(name))
            {
                return Err(conflict(name));
            }
        }
        Ok(())
    }

    fn local(&self, item: &mut Value, candidate: Option<&Value>) -> Result<(), String> {
        self.paths(item, candidate)?;
        for path in ["/triggers", "/action/presets"] {
            if let Some(list) = item.pointer_mut(path).and_then(Value::as_array_mut) {
                for node in list {
                    let key = if node["id"].is_string() { "id" } else { "name" };
                    let next = candidate
                        .and_then(|m| m.pointer(path))
                        .and_then(|v| array(v).iter().find(|t| t[key] == node[key]));
                    if candidate.is_none() || next.is_some() {
                        self.arguments(node, next)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn call_index(owner: &Value) -> Index<'_> {
    let mut index = Index::new();
    calls(&owner["steps"], false, &mut |step, _| {
        if let Some(id) = step["id"].as_str() {
            index.insert(id, step);
        }
    });
    index
}

/// An ordinary edit may add or remove calls and leave incomplete drafts.
/// Existing sites must not silently retain arguments under a different ID.
pub(super) fn check(before: &Value, after: &Value) -> Result<(), String> {
    let previous = macros(before);
    let current = macros(after);
    let mut changes = HashMap::new();
    for (&id, &item) in &current {
        let Some(&old) = previous.get(id) else {
            inputs(item)?;
            continue;
        };
        let change = Changes::between(old, item)?;
        if !change.renamed.is_empty()
            || (!change.occupied.is_empty() && old.get("action").is_some())
        {
            change.local(&mut old.clone(), Some(item))?;
            changes.insert(id, change);
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    for (id, owner) in previous {
        let Some(next) = current.get(id) else {
            continue;
        };
        let updated = call_index(next);
        for (step, call) in call_index(owner) {
            if let Some(actual) = updated.get(step)
                && call["macroId"] == actual["macroId"]
                && let Some(change) = call["macroId"].as_str().and_then(|id| changes.get(id))
            {
                change.arguments(&mut call.clone(), Some(actual))?;
            }
        }
    }
    Ok(())
}

// Descend into an inline copy only to find real calls in its body, never
// treating the source macro ID, probe metadata or tool arguments as calls.
fn recover_calls(steps: &mut Value, changes: &HashMap<&str, Changes>) -> Result<(), String> {
    for node in steps.as_array_mut().into_iter().flatten() {
        let keys: &[&str] = match node["kind"].as_str() {
            Some("call") => {
                if let Some(change) = node["macroId"].as_str().and_then(|id| changes.get(id)) {
                    change.arguments(node, None)?;
                }
                continue;
            }
            Some("group" | "while" | "inline") => &["body"],
            Some("if") => &["then", "else"],
            Some("try") => &["body", "catch", "finally"],
            Some("flow") => {
                if let Some(branches) = node.get_mut("branches").and_then(Value::as_object_mut) {
                    for branch in branches.values_mut() {
                        recover_calls(branch, changes)?
                    }
                }
                continue;
            }
            _ => continue,
        };
        for key in keys {
            if let Some(branch) = node.get_mut(*key) {
                recover_calls(branch, changes)?
            }
        }
    }
    Ok(())
}

/// The caller owns the detached historical item. Keep current public input
/// names on restoration and resolve all outgoing calls against today's IDs.
pub(super) fn recover(current: &Value, historical: &Value, item: &mut Value) -> Result<(), String> {
    let now = macros(current);
    let old = macros(historical);
    let id = item["id"].as_str().unwrap_or_default().to_owned();
    let mut changes = HashMap::new();
    if let (Some(&previous), Some(&present)) = (old.get(id.as_str()), now.get(id.as_str())) {
        let own = Changes::between(previous, present)?;
        if own.incompatible.is_some() {
            for (&other, owner) in &now {
                if other == id {
                    continue;
                }
                let mut caller = false;
                calls(&owner["steps"], false, &mut |n, _| {
                    caller |= n["macroId"] == id
                });
                if caller {
                    return Err(format!(
                        "「{}」仍在调用此宏，历史动作参数与当前定义不兼容，请先核对调用。",
                        owner["name"].as_str().unwrap_or(other)
                    ));
                }
            }
        } else if !own.renamed.is_empty() || !own.occupied.is_empty() {
            own.local(item, None)?;
            if item["action"].is_null() {
                item["action"] = serde_json::json!({"enabled":present["action"]["enabled"]});
            } else if !item["action"].is_object() {
                return Err("历史动作定义无效，请核对参数后再恢复。".into());
            }
            item["action"]["inputs"] = present["action"]["inputs"].clone();
            changes.insert(id.as_str(), own);
        }
    }
    // Missing dependencies are restored separately from the same historical
    // snapshot. They still use their historical names, including self-calls.
    for call in call_index(item).values() {
        let Some(target) = call["macroId"].as_str() else {
            continue;
        };
        if target == id || changes.contains_key(target) {
            continue;
        }
        if let Some((&target, &present)) = now.get_key_value(target) {
            let previous = old.get(target).copied().unwrap_or(&Value::Null);
            changes.insert(target, Changes::between(previous, present)?);
        }
    }
    recover_calls(&mut item["steps"], &changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn library(source: &str, destination: &str) -> Value {
        json!({"version":1,"items":[
            {"kind":"macro","id":"action","name":"动作","action":{
                "enabled":true,"inputs":[{"id":"p1","name":source,"type":"text"},{"id":"p2","name":destination,"type":"text"}],
                "output":format!("参数.{source}.field"),"presets":[{"name":"一","args":{(source):"甲"}}]
            },"triggers":[{"id":"timer","args":{(destination):"乙"}}],
            "steps":[{"id":"r","kind":"return","value":{"$var":format!("参数.{source}")}}]},
            {"kind":"macro","id":"caller","name":"调用者","steps":[
                {"id":"s","kind":"call","macroId":"action","args":{(source):"甲",(destination):"乙","额外":null}}
            ]}
        ]})
    }

    #[test]
    fn swaps_migrate_all_sites_and_keep_current_public_names() {
        let old = library("源", "目标");
        let now = library("目标", "源");
        check(&old, &now).unwrap();
        for i in [0, 1] {
            let mut item = old["items"][i].clone();
            recover(&now, &old, &mut item).unwrap();
            assert_eq!(item, now["items"][i]);
        }
        for pointer in [
            "/items/0/action/presets",
            "/items/0/triggers",
            "/items/0/action/output",
            "/items/0/steps",
            "/items/1/steps",
        ] {
            let mut stale = now.clone();
            *stale.pointer_mut(pointer).unwrap() = old.pointer(pointer).unwrap().clone();
            assert!(check(&old, &stale).is_err(), "{pointer}");
        }
    }

    #[test]
    fn disabled_nested_calls_move_drafts_and_leave_inline_and_literals_alone() {
        let mut old = library("源", "目标");
        let mut now = library("目标", "源");
        let call = json!({"kind":"call","id":"c","macroId":"action",
            "args":{"源":{"$var":"参数.源"},"目标":null},
            "drafts":{"action":{"目标":"{"},"call":[{"name":"源","value":7},{"name":"源","value":8},{"name":""}]}
        });
        old["items"][1]["steps"] = json!([{"id":"i","kind":"inline","macroId":"action","disabled":true,
            "args":{"源":"独立"},"body":[{"kind":"flow","branches":{"a":[{"kind":"try","catch":[call]}]}},
            {"kind":"tool","args":{"fake":call}}]}]);
        let mut item = old["items"][1].clone();
        now["items"][1] = item.clone();
        assert!(check(&old, &now).is_err());
        recover(&now, &old, &mut item).unwrap();
        let inline = &item["steps"][0];
        assert_eq!(inline["args"], json!({"源":"独立"}));
        assert_eq!(inline["body"][1]["args"]["fake"], call);
        let migrated = &inline["body"][0]["branches"]["a"][0]["catch"][0];
        assert_eq!(
            migrated["args"],
            json!({"目标":{"$var":"参数.源"},"源":null})
        );
        assert_eq!(
            migrated["drafts"],
            json!({"action":{"源":"{"},"call":[{"name":"目标","value":7},{"name":"目标","value":8},{"name":""}]})
        );
        now["items"][1] = item;
        check(&old, &now).unwrap();
    }

    #[test]
    fn collisions_replaced_ids_and_incompatible_definitions_require_review() {
        let old = library("源", "目标");
        for now in [library("额外", "目标"), {
            let mut next = old.clone();
            next["items"][0]["action"]["inputs"][0]["id"] = json!("new");
            next
        }] {
            assert!(check(&old, &now).is_err());
            assert!(recover(&now, &old, &mut old["items"][1].clone()).is_err());
        }
        let mut now = old.clone();
        now["items"][0]["action"]["inputs"][1]["id"] = json!("p1");
        assert!(check(&old, &now).is_err());
        for (key, value) in [
            ("required", json!(true)),
            ("default", Value::Null),
            ("type", json!("number")),
            ("id", json!("new")),
        ] {
            let mut now = old.clone();
            now["items"][1]["steps"][0]["disabled"] = json!(true);
            now["items"][0]["action"]["inputs"][0][key] = value;
            assert!(recover(&now, &old, &mut old["items"][0].clone()).is_err());
            assert!(recover(&now, &old, &mut old["items"][1].clone()).is_err());
        }
    }

    #[test]
    fn missing_targets_and_unbound_drafts_remain_editable() {
        let mut old = library("源", "目标");
        old["items"][1]["steps"][0]["macroId"] = json!("missing");
        old["items"][1]["steps"][0]["drafts"] = json!({"call":[{"name":"","value":1}]});
        let mut now = old.clone();
        now["items"][1]["action"] = json!({"enabled":true,"inputs":[{"id":"p1","type":"text","name":"源"}],"output":"参数.源"});
        check(&old, &now).unwrap();
        let mut caller = old["items"][1].clone();
        recover(&now, &old, &mut caller).unwrap();
        assert_eq!(caller["steps"], old["items"][1]["steps"]);
        assert_eq!(
            caller["action"]["inputs"],
            now["items"][1]["action"]["inputs"]
        );
        assert_eq!(caller["action"]["enabled"], true);
        assert!(caller["action"].get("output").is_none());
    }

    #[test]
    fn a_deleted_input_cannot_recapture_an_unchanged_extra_even_when_null() {
        let mut before = library("源", "目标");
        before["items"][1]["steps"][0]["args"] = json!({"源":null});
        let mut removed = before.clone();
        removed["items"][0]["action"] = json!({"enabled":true,"inputs":[]});
        removed["items"][0]["steps"] = json!([]);
        removed["items"][0]["triggers"] = json!([]);
        check(&before, &removed).unwrap();
        let mut next = removed.clone();
        next["items"][0]["action"]["inputs"] = json!([{"id":"new","name":"源","type":"json"}]);
        assert!(check(&removed, &next).is_err());
        next["items"][1]["steps"][0]["args"] = json!({});
        check(&removed, &next).unwrap();
    }

    #[test]
    fn recovering_a_deleted_macro_restores_the_original_interface() {
        let before = library("源", "目标");
        let now = json!({"version":1,"items":[before["items"][1]]});
        for original in array(&before["items"]) {
            let mut restored = original.clone();
            recover(&now, &before, &mut restored).unwrap();
            assert_eq!(&restored, original);
        }
    }

    #[test]
    fn a_new_optional_input_is_preserved_unless_it_would_capture_an_extra() {
        let mut old = library("源", "目标");
        let mut now = old.clone();
        now["items"][0]["action"]["inputs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"optional","name":"说明","type":"text"}));
        let mut item = old["items"][0].clone();
        recover(&now, &old, &mut item).unwrap();
        assert_eq!(item, now["items"][0]);
        old["items"][0]["action"]["output"] = json!("参数.说明");
        assert!(recover(&now, &old, &mut old["items"][0].clone()).is_err());
    }

    #[test]
    fn whole_input_and_ambiguous_paths_are_not_silently_rewritten() {
        let mut old = library("源", "目标");
        let now = library("目标", "源");
        old["items"][0]["action"]["output"] = json!("参数");
        assert!(recover(&now, &old, &mut old["items"][0].clone()).is_err());
        old["items"][0]["action"]["output"] = json!("参数.源");
        old["items"][0]["steps"] =
            json!([{"kind":"if","then":[{"kind":"tool","saveAs":"参数"}],"else":[]}]);
        assert!(recover(&now, &old, &mut old["items"][0].clone()).is_err());
        old["items"][0]["steps"] = json!([{"kind":"tool","saveAs":"参数"}]);
        let mut item = old["items"][0].clone();
        recover(&now, &old, &mut item).unwrap();
        assert_eq!(item["action"]["output"], "参数.源");
    }
}
