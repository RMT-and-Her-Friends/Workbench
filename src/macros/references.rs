//! The editor and interpreter see one name-based projection. Only the host
//! builds the binding table. On disk each use records its target identity.
//! Loading v2 verifies the projection before it can become a run snapshot.
use super::{DAMAGED, input_links, key, shared_links};
use crate::plugins::digest;
use rmt_workbench::storage;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

const INVALID: &str = "宏引用与定义不一致，请检查宏库或恢复历史版本。原文件已保留。";

fn identity(revision: Option<&str>, owner: &str, slot: &str) -> String {
    // A byte-identical legacy backup must resolve like the pre-migration
    // file. Different v1 histories carry no evidence of common ancestry.
    match revision {
        Some(hash) => digest(format!("{hash}:{owner}:{slot}").as_bytes()),
        None => storage::unique(),
    }
}

type Inputs<'a> = HashMap<&'a str, HashMap<&'a str, &'a str>>;

// Interactive prompts may outlive a pending save. A new revision alone
// does not prove that arguments collected before it still address the
// same inputs. Live triggers read their own arguments from the snapshot.
pub(super) fn manual_args(
    params: &Value,
    owner: &str,
    lib: &Value,
) -> Result<Option<Value>, String> {
    let changed = "动作参数已变化，请重新打开运行窗口核对。";
    let action = &lib["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["id"] == owner)
        .ok_or("宏已移除，请重新选择。")?["action"];
    let mut expected = Map::new();
    for input in action["inputs"].as_array().into_iter().flatten() {
        let name = input["name"].as_str().ok_or(changed)?;
        if !input["id"].is_string() || expected.insert(name.into(), input["id"].clone()).is_some() {
            return Err(changed.into());
        }
    }
    if (!expected.is_empty() || params.get("inputIds").is_some())
        && params["inputIds"].as_object() != Some(&expected)
    {
        return Err(changed.into());
    }
    if let Some(preset) = params.get("presetId") {
        let id = key(preset)?;
        let args = action["presets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"] == id)
            .and_then(|p| p.get("args"))
            .ok_or("预设已移除，请重新绑定快捷启动项。")?;
        if params.get("args") != Some(args) {
            return Err("预设内容已变化，请核对后再启动。".into());
        }
        return Ok(Some(args.clone()));
    }
    Ok(params.get("args").cloned())
}

fn arguments(sites: &mut Vec<Value>, inputs: &Inputs, target: &str, site: Value, node: &Value) {
    let Some(definition) = inputs.get(target) else {
        return;
    };
    let mut ids = Map::new();
    for args in [&node["args"], &node["drafts"]["action"]] {
        for name in args.as_object().into_iter().flat_map(|a| a.keys()) {
            if let Some(id) = definition.get(name.as_str()) {
                ids.insert(name.clone(), json!(id));
            }
        }
    }
    for row in node["drafts"]["call"].as_array().into_iter().flatten() {
        if let Some(name) = row["name"].as_str()
            && let Some(id) = definition.get(name)
        {
            ids.insert(name.into(), json!(id));
        }
    }
    if !ids.is_empty() {
        sites.push(json!({"site":site,"target":target,"inputs":ids}));
    }
}

// Walk only executable containers, never JSON supplied to a tool. Disabled
// calls still have stored bindings. An inline source is not a call.
pub(super) fn calls<'a>(steps: &'a Value, disabled: bool, visit: &mut impl FnMut(&'a Value, bool)) {
    for n in steps.as_array().into_iter().flatten() {
        let off = disabled || n["disabled"] == true;
        let branches: &[&str] = match n["kind"].as_str() {
            Some("call") => {
                visit(n, off);
                continue;
            }
            Some("group" | "inline" | "while") => &["body"],
            Some("if") => &["then", "else"],
            Some("try") => &["body", "catch", "finally"],
            Some("flow") => {
                for branch in n["branches"]
                    .as_object()
                    .into_iter()
                    .flat_map(|b| b.values())
                {
                    calls(branch, off, visit);
                }
                continue;
            }
            _ => continue,
        };
        for branch in branches {
            calls(&n[*branch], off, visit);
        }
    }
}

// While the callee is missing, a call must not silently acquire another
// interface on recovery. Retain only the contract digest, never defaults
// or executable content from the deleted macro. Input order is immaterial.
fn contract(item: &Value) -> String {
    let mut inputs: Vec<_> = item["action"]["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    inputs.sort_by_key(|p| p["id"].as_str());
    digest(&serde_json::to_vec(&inputs).expect("JSON inputs"))
}

fn index(
    lib: &Value,
    mut shared: Map<String, Value>,
    revision: Option<&str>,
    previous: &Value,
) -> Result<Value, String> {
    let items = lib["items"].as_array().ok_or(DAMAGED)?;
    let mut missing = HashSet::new();
    let mut present = HashSet::new();
    let mut inputs = Inputs::new();
    for item in items {
        if item["kind"] == "macro" {
            present.insert(key(&item["id"])?);
        }
        let mut fields = HashMap::new();
        let mut ids = HashSet::new();
        for p in item["action"]["inputs"].as_array().into_iter().flatten() {
            if let Some(name) = p["name"].as_str() {
                let id = key(&p["id"])?;
                if !ids.insert(id) {
                    return Err(INVALID.into());
                }
                // A duplicate name remains a draft (Definition::parse will
                // refuse execution); never pick the last duplicate silently.
                fields.entry(name).and_modify(|v| *v = "").or_insert(id);
            }
        }
        fields.retain(|_, id| !id.is_empty());
        if !fields.is_empty() {
            inputs.insert(key(&item["id"])?, fields);
        }
    }
    let mut used = HashSet::new();
    let mut uses = Map::new();
    for item in items.iter().filter(|m| m["kind"] == "macro") {
        let owner = key(&item["id"])?;
        let mut sites = vec![];
        if let Some(fields) = inputs.get(owner) {
            for (path, ambiguous) in shared_links::input_paths(item) {
                let raw = item.pointer(&path).and_then(Value::as_str).ok_or(INVALID)?;
                if raw == "参数" {
                    sites.push(json!({"path":path,"object":true,"ambiguous":ambiguous}));
                } else if let Some(id) = raw.split('.').nth(1).and_then(|name| fields.get(name)) {
                    sites.push(json!({"path":path,"input":id,"ambiguous":ambiguous}));
                }
            }
        }
        let links = shared_links::links(item);
        if !links.is_empty() {
            for (path, name) in shared_links::shared_paths(item) {
                let id = shared
                    .entry(name.clone())
                    .or_insert_with(|| json!(identity(revision, "", &name)));
                sites.push(json!({"path":path,"shared":id}));
            }
        }
        for link in links {
            used.insert(link.name.clone());
            let id = shared
                .entry(link.name.clone())
                .or_insert_with(|| json!(identity(revision, "", &link.name)));
            sites.push(json!({"step":link.step,"shared":id,"write":link.write,"disabled":link.disabled,"ambiguous":link.ambiguous}));
        }
        calls(&item["steps"], false, &mut |n, off| {
            if let Some(target) = n["macroId"].as_str() {
                if !target.is_empty() && !present.contains(target) {
                    missing.insert(target);
                }
                arguments(
                    &mut sites,
                    &inputs,
                    target,
                    json!(["call", n["id"], off]),
                    n,
                );
            }
        });
        for t in item["triggers"].as_array().into_iter().flatten() {
            arguments(
                &mut sites,
                &inputs,
                owner,
                json!(["trigger", t["id"], t["enabled"]]),
                t,
            );
        }
        let mut presets = HashSet::new();
        for p in item["action"]["presets"].as_array().into_iter().flatten() {
            // First-generation v2 snapshots attached sites to the preset
            // name. Verify those bytes before assigning any new identities.
            let site = if let Some(id) = p.get("id") {
                if !presets.insert(key(id)?) {
                    return Err("同一个动作的预设标识重复，请检查宏库。".into());
                }
                json!(["presetId", id])
            } else {
                json!(["preset", p["name"]])
            };
            arguments(&mut sites, &inputs, owner, site, p);
        }
        if !sites.is_empty() {
            uses.insert(owner.into(), Value::Array(sites));
        }
    }
    shared.retain(|name, _| used.contains(name));
    let mut ids = HashSet::new();
    for id in shared.values() {
        if !ids.insert(key(id)?) {
            return Err(INVALID.into());
        }
    }
    let mut result = json!({"shared":shared,"uses":uses});
    let mut retained = Map::new();
    if !missing.is_empty() {
        for m in previous["items"].as_array().into_iter().flatten() {
            if let Some(id) = m["id"].as_str()
                && m["kind"] == "macro"
                && missing.remove(id)
            {
                retained.insert(id.into(), json!(contract(m)));
            }
        }
        for id in missing {
            if let Some(sig) = previous["bindings"]["missing"].get(id) {
                if !sig
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                {
                    return Err(INVALID.into());
                }
                retained.insert(id.into(), sig.clone());
            }
        }
    }
    if !retained.is_empty() {
        result["missing"] = Value::Object(retained);
    }
    Ok(result)
}

fn supply_symbols(lib: &mut Value, revision: Option<&str>) -> Result<bool, String> {
    let mut changed = false;
    for item in lib["items"].as_array_mut().ok_or(DAMAGED)? {
        let owner = key(&item["id"])?.to_owned();
        for (field, prefix) in [("inputs", ""), ("presets", "preset-")] {
            let Some(list) = item
                .get_mut("action")
                .and_then(|a| a.get_mut(field))
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for (i, p) in list.iter_mut().enumerate() {
                if p["name"].is_string() && p.get("id").is_none() {
                    p["id"] = json!(identity(revision, &owner, &format!("{prefix}{i}")));
                    changed = true;
                }
            }
        }
    }
    Ok(changed)
}

fn symbols(lib: &Value) -> Map<String, Value> {
    lib["bindings"]["shared"]
        .as_object()
        .cloned()
        .unwrap_or_default()
}

pub(super) fn decode(mut lib: Value, revision: &str) -> Result<Value, String> {
    if lib["version"] == 1 && lib.get("bindings").is_none() {
        supply_symbols(&mut lib, Some(revision))?;
        lib["bindings"] = index(&lib, Map::new(), Some(revision), &lib)?;
    } else if lib["version"] == 2 {
        if index(&lib, symbols(&lib), None, &lib)? != lib["bindings"] {
            return Err(INVALID.into());
        }
        lib["version"] = json!(1);
        if supply_symbols(&mut lib, Some(revision))? {
            refresh(&mut lib)?;
        }
    } else {
        return Err(DAMAGED.into());
    }
    Ok(lib)
}

pub(super) fn projection(mut lib: Value) -> Value {
    lib.as_object_mut().unwrap().remove("bindings");
    lib
}

pub(super) fn refresh(lib: &mut Value) -> Result<(), String> {
    lib["bindings"] = index(lib, symbols(lib), None, lib)?;
    Ok(())
}

pub(super) fn draft(lib: &Value, shared: &Value) -> Result<Vec<u8>, String> {
    let mut copy = lib.clone();
    let hash = digest(&serde_json::to_vec(lib).map_err(|_| DAMAGED)?);
    supply_symbols(&mut copy, Some(&hash))?;
    copy["bindings"] = index(
        &copy,
        shared.as_object().cloned().unwrap_or_default(),
        Some(&hash),
        lib,
    )?;
    encode(&copy)
}

pub(super) fn has_symbols(data: &Value) -> bool {
    data["bindings"].get("missing").is_some()
        || data["bindings"]["shared"]
            .as_object()
            .is_some_and(|shared| !shared.is_empty())
        || data["items"].as_array().unwrap().iter().any(|m| {
            ["inputs", "presets"].iter().any(|field| {
                m["action"][*field]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
            })
        })
}

pub(super) fn encode(lib: &Value) -> Result<Vec<u8>, String> {
    let mut data = lib.clone();
    // Do not force an upgrade on libraries without persistent symbols.
    if !has_symbols(lib) {
        data = projection(data);
    } else {
        data["version"] = json!(2);
    }
    serde_json::to_vec(&data).map_err(|_| DAMAGED.into())
}

pub(super) fn prepare(
    current: &Value,
    lib: &mut Value,
    rename: Option<&Value>,
) -> Result<(), String> {
    let mut shared = symbols(current);
    if let Some(change) = rename {
        let from = change["from"].as_str().ok_or(DAMAGED)?;
        let to = change["to"].as_str().ok_or(DAMAGED)?;
        let names = HashMap::from([(from.to_owned(), to.to_owned())]);
        if shared.contains_key(to) {
            return Err("目标共享变量已被引用，请重新选择。".into());
        }
        if let Some(id) = shared.remove(from) {
            shared.insert(to.into(), id);
        }
        // A rename transaction may not leave a stale reader behind, nor
        // publish unrelated edits while moving a live session value.
        let mut expected = current["items"].clone();
        for item in expected.as_array_mut().ok_or(DAMAGED)? {
            if item["kind"] == "macro" {
                shared_links::remap(item, &names)?;
            }
        }
        if expected != lib["items"] {
            return Err("共享变量引用已变化，请重新核对改名范围。".into());
        }
    }
    supply_symbols(lib, None)?;
    input_links::check(current, lib)?;
    verify_returning(current, lib)?;
    lib["bindings"] = index(lib, shared, None, current)?;
    Ok(())
}

fn verify_returning(current: &Value, lib: &Value) -> Result<(), String> {
    let Some(missing) = current["bindings"]["missing"].as_object() else {
        return Ok(());
    };
    for item in lib["items"].as_array().ok_or(DAMAGED)? {
        if let Some(expected) = missing.get(key(&item["id"])?)
            && *expected != contract(item)
        {
            return Err(format!(
                "「{}」的历史参数与删除前不同。请先找回删除前的版本，或移除仍指向它的调用。",
                item["name"].as_str().unwrap_or_default()
            ));
        }
    }
    Ok(())
}

pub(super) fn restore_item(
    current: &Value,
    historical: &Value,
    item: &mut Value,
    renames: &mut HashMap<String, String>,
    selected: &Value,
    unresolved: &mut HashSet<String>,
) -> Result<(), String> {
    if item["kind"] != "macro" {
        return Ok(());
    }
    input_links::recover(current, historical, item)?;
    let now = symbols(current);
    let names: HashMap<_, _> = now.iter().map(|(k, v)| (v.as_str().unwrap(), k)).collect();
    let mut changes = HashMap::new();
    for link in shared_links::links(item) {
        let old = &link.name;
        let id = historical["bindings"]["shared"][old]
            .as_str()
            .ok_or(INVALID)?;
        match names.get(id) {
            Some(name) if *name != old => {
                changes.insert(old.clone(), (*name).clone());
            }
            Some(_) => {}
            None => match selected.get(old).and_then(Value::as_str) {
                None => {
                    unresolved.insert(old.clone());
                }
                Some("") if !now.contains_key(old) => {}
                Some(target) => {
                    let name = names
                        .get(target)
                        .ok_or("共享变量目标已变化，请重新核对。")?;
                    if link.ambiguous {
                        return Err(format!(
                            "共享变量「{old}」可能被同名结果遮蔽，无法安全重绑。"
                        ));
                    }
                    changes.insert(old.clone(), (*name).clone());
                }
            },
        }
    }
    if !changes.is_empty() {
        shared_links::remap(item, &changes)?;
        renames.extend(changes);
    }
    Ok(())
}

pub(super) fn finish_restore(
    current: &Value,
    historical: &Value,
    lib: &mut Value,
) -> Result<(), String> {
    let mut shared = symbols(current);
    let mut used: HashSet<Value> = shared.values().cloned().collect();
    for (name, id) in symbols(historical) {
        if used.insert(id.clone()) {
            shared.entry(name).or_insert(id);
        }
    }
    verify_returning(current, lib)?;
    lib["bindings"] = index(lib, shared, None, current)?;
    Ok(())
}

// A change in a writer can affect a reader and its transitive callers even
// when no call edge exists between the reader and the writer.
pub(super) fn related(original: &Value, items: &[Value], restored: &[usize]) -> Vec<String> {
    let old: HashMap<_, _> = original["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (&m["id"], m))
        .collect();
    let mut writes = HashSet::new();
    for &i in restored {
        let item = &items[i];
        for m in old.get(&item["id"]).copied().into_iter().chain([item]) {
            writes.extend(
                shared_links::links(m)
                    .into_iter()
                    .filter(|l| l.write && !l.disabled)
                    .map(|l| l.name),
            );
        }
    }
    if writes.is_empty() {
        return vec![];
    }
    let replaced: HashSet<_> = restored.iter().copied().collect();
    let mut incoming: HashMap<String, Vec<usize>> = HashMap::new();
    let mut pending = vec![];
    for (i, item) in items.iter().enumerate() {
        if replaced.contains(&i) || item["kind"] != "macro" {
            continue;
        }
        if shared_links::links(item)
            .iter()
            .any(|l| !l.disabled && !l.write && writes.contains(&l.name))
        {
            pending.push(i);
        }
        calls(&item["steps"], false, &mut |node, off| {
            if !off {
                incoming
                    .entry(node["macroId"].as_str().unwrap().into())
                    .or_default()
                    .push(i);
            }
        });
    }
    let mut seen = HashSet::new();
    let mut result = vec![];
    while let Some(i) = pending.pop() {
        if seen.insert(i) {
            let id = items[i]["id"].as_str().unwrap();
            pending.extend(incoming.get(id).into_iter().flatten().copied());
            result.push(id.to_owned());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn legacy() -> Value {
        json!({"version":1,"items":[{"kind":"macro","id":"m","name":"示例","steps":[],
            "action":{"enabled":true,"inputs":[{"name":"数量","type":"number"}],
            "presets":[{"name":"旧名","args":{"数量":5}}]}}]})
    }
    #[test]
    fn dangling_nested_calls_keep_their_contract_through_restart_and_release_it_on_removal() {
        let mut data = legacy();
        data["items"].as_array_mut().unwrap().push(
            json!({"kind":"macro","id":"caller","name":"原调用","steps":[
                {"kind":"group","disabled":true,"id":"g","title":"待启用","body":[
                    {"kind":"call","id":"invoke","macroId":"m","args":{"数量":5}}]}
            ]}),
        );
        let old = decode(data, "old").unwrap();
        let mut deleted = projection(old.clone());
        deleted["items"].as_array_mut().unwrap().remove(0);
        prepare(&old, &mut deleted, None).unwrap();
        let saved = serde_json::from_slice(&encode(&deleted).unwrap()).unwrap();
        let current = decode(saved, "different").unwrap();
        assert!(current["bindings"]["missing"]["m"].is_string());
        let mut rebuilt = old.clone();
        rebuilt["items"][0]["action"]["inputs"][0]["id"] = json!("reused");
        assert!(finish_restore(&current, &rebuilt.clone(), &mut rebuilt).is_err());
        finish_restore(&current, &old, &mut old.clone()).unwrap();
        let mut clean = projection(current.clone());
        clean["items"][0]["steps"] = json!([]);
        prepare(&current, &mut clean, None).unwrap();
        assert!(clean["bindings"].get("missing").is_none());
    }

    #[test]
    fn previous_v2_presets_gain_stable_identity_only_after_site_validation() {
        let mut raw = legacy();
        raw["version"] = json!(2);
        raw["items"][0]["action"]["inputs"][0]["id"] = json!("n");
        raw["bindings"] = json!({"shared":{},"uses":{"m":[{"site":["preset","旧名"],"target":"m","inputs":{"数量":"n"}}]}});
        let mut current = decode(raw.clone(), "revision").unwrap();
        let id = current["items"][0]["action"]["presets"][0]["id"].clone();
        assert!(id.is_string());
        assert_eq!(
            current["bindings"]["uses"]["m"][0]["site"],
            json!(["presetId", id])
        );
        assert_eq!(current, decode(raw.clone(), "revision").unwrap());
        raw["items"][0]["action"]["presets"][0]["name"] = json!("篡改");
        assert!(decode(raw, "other").is_err());
        current["items"][0]["action"]["presets"][0]["name"] = json!("新名");
        let saved: Value = serde_json::from_slice(&encode(&current).unwrap()).unwrap();
        assert_eq!(decode(saved, "next").unwrap(), current);
    }
    #[test]
    fn prompt_and_direct_preset_must_match_saved_input_identities_and_values() {
        let lib = decode(legacy(), "current").unwrap();
        let action = &lib["items"][0]["action"];
        let params = json!({"presetId":action["presets"][0]["id"],"args":{"数量":5},"inputIds":{"数量":action["inputs"][0]["id"]}});
        assert_eq!(
            manual_args(&params, "m", &lib).unwrap(),
            Some(json!({"数量":5}))
        );
        for key in ["presetId", "args", "inputIds"] {
            let mut stale = params.clone();
            stale[key] = json!("stale");
            assert!(manual_args(&stale, "m", &lib).is_err());
        }
        let mut manual = params.clone();
        manual.as_object_mut().unwrap().remove("presetId");
        manual["args"]["数量"] = json!(8);
        assert_eq!(
            manual_args(&manual, "m", &lib).unwrap(),
            Some(json!({"数量":8}))
        );
        manual["inputIds"]["数量"] = json!("replaced");
        assert!(manual_args(&manual, "m", &lib).is_err());
    }
}
