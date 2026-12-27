use std::collections::{BTreeMap, HashSet};

use crate::{
    DUPLICATE, INVALID, MAX_MACROS, MAX_RESULT, Object, Result, TOO_BIG, TOO_MANY, Warnings, string,
};
use serde_json::{Value, json};

pub const CATEGORIES: [(&str, &str); 10] = [
    ("Normal", "宏"),
    ("String", "字串宏"),
    ("Gesture", "手势宏"),
    ("Menu", "轮盘宏"),
    ("UI", "浮窗宏"),
    ("Voice", "语音宏"),
    ("Timing", "定时宏"),
    ("Network", "网络宏"),
    ("SubMacro", "子宏"),
    ("Replace", "按键替换"),
];

pub const MODULE_FIELDS: [&str; 10] = [
    "Kind",
    "GroupID",
    "Remark",
    "FrontInfo",
    "ForbidState",
    "TK",
    "TKType",
    "HoldTime",
    "UnorderedTrigger",
    "ForbidHotkey",
];

fn id(key: &str, depth: usize) -> Result<()> {
    if key.split('.').count() != depth
        || key.split('.').any(|s| {
            s.is_empty()
                || s.len() > 128
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        })
    {
        return Err("旧宏表路径格式错误".into());
    }
    Ok(())
}

fn order(section: &Object, field: &str) -> Result<Vec<String>> {
    let Some(value) = section.get(field) else {
        return Ok(Vec::new());
    };
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for item in value.as_array().ok_or(INVALID)? {
        let key = item.as_str().ok_or(INVALID)?.trim();
        if key.is_empty() || key.len() > 386 || ids.len() >= 10_000 {
            return Err(INVALID.into());
        }
        if !seen.insert(key) {
            return Err(DUPLICATE.into());
        }
        ids.push(key.to_owned());
    }
    Ok(ids)
}

fn group_names(section: &Object, field: &str) -> Result<BTreeMap<String, String>> {
    let Some(value) = section.get(field) else {
        return Ok(BTreeMap::new());
    };
    let raw = value.as_str().ok_or(INVALID)?;
    if raw.is_empty() {
        return Ok(BTreeMap::new());
    }
    if raw.len() > 512 * 1024 {
        return Err(TOO_BIG.into());
    }
    serde_json::from_str(raw).map_err(|_| "旧版分组名称格式错误".into())
}

fn tables(root: &mut Object) -> Result<Vec<(String, String, String)>> {
    let mut tables = Vec::new();
    if let Some(defs) = root.remove("table") {
        let mut seen = HashSet::new();
        for table in defs.as_array().ok_or(INVALID)? {
            let table = table.as_object().ok_or(INVALID)?;
            let mut key = string(table, "id");
            if key.is_empty() {
                key = string(table, "symbol")
            }
            id(key, 1)?;
            if !seen.insert(key) {
                return Err(DUPLICATE.into());
            }
            let name = string(table, "name");
            let symbol = string(table, "symbol");
            let symbol = if symbol.is_empty() { key } else { symbol };
            id(symbol, 1)?;
            tables.push((
                key.into(),
                if name.is_empty() { key } else { name }.into(),
                symbol.into(),
            ));
        }
    }
    if tables.is_empty() {
        for (key, name) in CATEGORIES {
            if root.contains_key(key) {
                tables.push((key.into(), name.into(), key.into()))
            }
        }
        for (key, value) in root.iter() {
            if value.get("ModuleOrder").is_some() && !CATEGORIES.iter().any(|(id, _)| id == key) {
                id(key, 1)?;
                tables.push((key.clone(), key.clone(), key.clone()));
            }
        }
    }
    Ok(tables)
}

// Most writers use ["Normal.Module1"]. Accept standard TOML [Normal.Module1]
// as well, while rejecting two definitions of the same logical section.
fn flatten(root: &mut Object) -> Result<()> {
    for depth in 1..=2 {
        let mut sections = Vec::new();
        for (key, section) in root.iter_mut() {
            if key.split('.').count() != depth {
                continue;
            }
            let Some(fields) = section.as_object_mut() else {
                continue;
            };
            for child in fields.keys().cloned().collect::<Vec<_>>() {
                if fields[&child].is_object() {
                    id(key, depth)?;
                    id(&child, 1)?;
                    sections.push((format!("{key}.{child}"), fields[&child].take()));
                    fields.remove(&child);
                }
            }
        }
        for (key, value) in sections {
            if root.insert(key, value).is_some() {
                return Err(DUPLICATE.into());
            }
        }
    }
    Ok(())
}

pub fn collect(mut root: Object, warnings: &mut Warnings) -> Result<Vec<Value>> {
    flatten(&mut root)?;
    let groups = root.remove("MacroGroups").unwrap_or_else(|| json!({}));
    let groups = groups.as_object().ok_or(INVALID)?;
    let global = group_names(groups, "Names")?;
    let ranks: BTreeMap<_, _> = order(groups, "Order")?
        .into_iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();
    let mut rows = Vec::new();
    let mut budget = MAX_RESULT;
    let mut used = HashSet::new();
    let mut count = 0;
    for (table, title, symbol) in tables(&mut root)? {
        let Some(section) = root.get(&table) else {
            continue;
        }; // Static help/settings tabs.
        let section = section.as_object().ok_or(INVALID)?;
        let local = group_names(section, "Groups")?;
        let names = if global.is_empty() { &local } else { &global };
        let mut modules = Vec::new();
        for item in order(section, "ModuleOrder")? {
            let key = if item.contains('.') {
                item
            } else {
                format!("{table}.{item}")
            };
            id(&key, 2)?;
            if !used.insert(key.clone()) {
                return Err(DUPLICATE.into());
            }
            let section = root
                .get(&key)
                .and_then(Value::as_object)
                .ok_or("旧宏表引用了缺失的模块")?;
            let group = string(section, "GroupID");
            modules.push((ranks.get(group).copied().unwrap_or(usize::MAX), key));
        }
        modules.sort_by_key(|(rank, _)| *rank);
        for (_, module_key) in modules {
            let section = root.remove(&module_key).ok_or(INVALID)?;
            let section = section.as_object().ok_or(INVALID)?;
            let mut folders = vec![title.as_str()];
            // Follow membership, not the physical macro path. A moved module
            // can keep its old key, and unrelated folders may share a title.
            let mut folder_keys = vec![format!("table:{table}")];
            let group = string(section, "GroupID");
            if let Some(name) = names.get(group) {
                folders.push(name);
            } else if !group.is_empty() {
                folders.push(group);
                warnings.insert("部分分组缺少名称，已保留原分组编号");
            }
            if folders.len() == 2 {
                folder_keys.push(format!("group:{group}"));
            }
            folder_keys.push(format!("module:{module_key}"));
            let remark = string(section, "Remark");
            folders.push(if remark.is_empty() {
                &module_key
            } else {
                remark
            });
            if folders.iter().any(|s| s.len() > 4096) {
                return Err(TOO_BIG.into());
            }
            let mut module = Object::new();
            for field in MODULE_FIELDS {
                if let Some(value) = section.get(field) {
                    if value.is_array()
                        || value.is_object()
                        || value.as_str().is_some_and(|s| s.len() > 4096)
                    {
                        return Err(TOO_BIG.into());
                    }
                    module.insert(field.into(), value.clone());
                }
            }
            if !matches!(string(section, "Kind"), "" | "Trigger" | "SubMacro")
                || matches!(symbol.as_str(), "Menu" | "UI" | "Replace")
            {
                warnings.insert("轮盘、浮窗、按键替换等特殊模块只读取宏内容，需手动检查触发行为");
            }
            for item in order(section, "MacroOrder")? {
                count += 1;
                if count > MAX_MACROS {
                    return Err(TOO_MANY.into());
                }
                let key = if item.contains('.') {
                    item
                } else {
                    format!("{module_key}.{item}")
                };
                id(&key, 3)?;
                if symbol != "Normal" && key.split('.').next() != Some(&table) {
                    return Err("旧宏表引用了其他表的宏".into());
                }
                if !used.insert(key.clone()) {
                    return Err(DUPLICATE.into());
                }
                let meta = root.remove(&key).ok_or("旧宏表引用了缺失的宏")?;
                let fields = meta.as_object().ok_or(INVALID)?;
                if fields.len() > 128 || fields.values().any(|v| v.is_array() || v.is_object()) {
                    return Err(INVALID.into());
                }
                let source = match fields.get("Macro") {
                    Some(value) => value.as_str().ok_or(INVALID)?,
                    None => "",
                };
                if ["Macro", "PreMacro", "PostMacro", "StopMacro"]
                    .iter()
                    .any(|k| {
                        fields
                            .get(*k)
                            .and_then(Value::as_str)
                            .is_some_and(|s| s.len() > 128 * 1024)
                    })
                {
                    return Err("单个旧宏正文不能超过 128 KiB".into());
                }
                if source.trim().is_empty()
                    && ["PreMacro", "PostMacro", "StopMacro"]
                        .iter()
                        .all(|key| string(fields, key).is_empty())
                {
                    warnings.insert("已跳过缺少正文的空宏，相关子宏引用需手动核对");
                    continue;
                }
                let name = string(fields, "Remark");
                if name.len() > 4096 {
                    return Err(TOO_BIG.into());
                }
                let mut row = json!({"key":key,"symbol":symbol,"folders":folders,"folderKeys":folder_keys,
                    "name":if name.is_empty(){&key}else{name},
                    "source":source,"module":module});
                row["meta"] = meta;
                // Module information can be repeated by many rows, so limit the
                // expanded size during construction as well as at the IPC boundary.
                budget = budget
                    .checked_sub(serde_json::to_vec(&row).map_err(|_| INVALID)?.len())
                    .ok_or(TOO_BIG)?;
                rows.push(row);
            }
        }
    }
    if root
        .values()
        .any(|v| v.get("Macro").is_some() || v.get("MacroOrder").is_some())
    {
        warnings.insert("已跳过未列入模块或宏顺序的旧记录，避免恢复已删除的宏");
    }
    Ok(rows)
}
