use super::*;
fn strings(row: &Value, fields: &[&str]) -> Result<(), String> {
    for key in fields {
        if row.get(*key).is_some_and(|v| !v.is_string()) {
            return Err(format!("字段 {key} 需要文本"));
        }
    }
    Ok(())
}
fn rows<'a>(row: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match row.get(key) {
        None => Ok(&[]),
        Some(Value::Array(entries)) => Ok(entries),
        _ => Err(format!("无效列表 {key}")),
    }
}
fn variables(row: &Value, key: &str) -> Result<(), String> {
    for var in rows(row, key)? {
        if !var["name"].is_string() || !var["value"].is_string() {
            return Err("变量定义不完整".into());
        }
        strings(var, &["type", "id"])?;
    }
    Ok(())
}
// Preserve unknown plug-in IDs for editing on machines without the plug-in.
fn guard(n: &Value, depth: usize) -> Result<(), String> {
    if depth > 12 || !n["kind"].is_string() || n.get("not").is_some_and(|v| !v.is_boolean()) {
        return Err("条件结构无效".into());
    }
    strings(n, &["value", "region"])?;
    if matches!(n["kind"].as_str(), Some("all" | "any")) {
        for c in n["children"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("条件组不能为空")?
        {
            guard(c, depth + 1)?
        }
    } else if n.get("children").is_some() {
        return Err("单个条件不能包含子组".into());
    }
    Ok(())
}
fn guards(row: &Value) -> Result<(), String> {
    if let Some(n) = row.get("guard") {
        guard(n, 0)?
    }
    for key in ["quickGuards", "loopGuards"] {
        if let Some(map) = row.get(key) {
            for n in map.as_object().ok_or("条件集合无效")?.values() {
                guard(n, 0)?
            }
        }
    }
    Ok(())
}
fn steps(list: &Value, ids: &mut BTreeSet<String>) -> Result<(), String> {
    for s in list.as_array().ok_or("指令列表无效")? {
        guards(s)?;
        strings(
            s,
            &[
                "source",
                "region",
                "instruction",
                "instructionName",
                "outputType",
                "end",
                "variable",
                "callee",
                "offset",
                "duration",
                "note",
                "mode",
                "pattern",
                "replacement",
            ],
        )?;
        for key in ["bindings", "outputs"] {
            if let Some(map) = s.get(key)
                && !map
                    .as_object()
                    .is_some_and(|m| m.values().all(Value::is_string))
            {
                return Err("参数映射格式无效".into());
            }
        }
        let id = s["id"].as_str().ok_or("缺少指令标识")?;
        if !ids.insert(id.to_owned()) {
            return Err("指令标识重复".into());
        }
        if !matches!(
            s["kind"].as_str(),
            Some(
                "loop"
                    | "time"
                    | "keyState"
                    | "windowInfo"
                    | "windowExists"
                    | "focusWindow"
                    | "moveWindow"
                    | "resizeWindow"
                    | "readClipboard"
                    | "writeClipboard"
                    | "transform"
                    | "textLength"
                    | "openFile"
                    | "launchApp"
                    | "notify"
                    | "waitCondition"
                    | "waitWindow"
                    | "waitScreen"
                    | "waitClipboard"
                    | "waitKey"
                    | "group"
                    | "if"
                    | "continue"
                    | "break"
                    | "set"
                    | "wait"
                    | "call"
                    | "return"
                    | "stop"
                    | "trigger"
                    | "pad"
                    | "press"
                    | "chord"
                    | "click"
                    | "move"
                    | "drag"
                    | "scroll"
                    | "text"
                    | "capture"
                    | "extension"
                    | "ocr"
                    | "findImage"
                    | "findColor"
            )
        ) || !s["value"].is_string()
        {
            return Err(format!("指令格式或类型不支持 {id}"));
        }
        if let Some(children) = s.get("children") {
            steps(children, ids)?
        }
        if let Some(branches) = s.get("alternates") {
            for b in branches.as_array().ok_or("分支格式无效")? {
                if !b["id"].is_string()
                    || !matches!(b["kind"].as_str(), Some("elif" | "else"))
                    || !b["value"].is_string()
                {
                    return Err("分支定义无效".into());
                }
                guards(b)?;
                steps(&b["children"], ids)?
            }
        }
    }
    Ok(())
}
pub fn document(doc: &Value) -> Result<(), String> {
    crate::storage::validate_container(doc)?;
    variables(doc, "globals")?;
    for field in ["tabs", "folded", "recentlyOpened"] {
        if !rows(&doc["workspace"], field)?.iter().all(Value::is_string) {
            return Err("工作区列表格式无效".into());
        }
    }
    let items = doc["items"].as_array().unwrap();
    if items.len() > 50000 {
        return Err("内容条目过多".into());
    }
    let folders: BTreeMap<_, _> = items
        .iter()
        .filter(|i| i["kind"] == "folder")
        .map(|i| (i["id"].as_str().unwrap(), i["parent"].as_str()))
        .collect();
    for it in items {
        let id = it["id"].as_str().unwrap();
        if id.starts_with('@') || !it["name"].is_string() {
            return Err("名称或内容标识不正确".into());
        }
        let mut parent = it["parent"].as_str();
        let mut depth = 0;
        while let Some(p) = parent {
            depth += 1;
            if depth > 64 {
                return Err("文件夹嵌套过深或循环".into());
            }
            parent = *folders.get(p).ok_or("缺少上级文件夹")?;
        }
        guards(it)?;
        variables(it, "variables")?;
        for field in ["pins", "wheel", "panel"] {
            if !rows(it, field)?.iter().all(Value::is_string) {
                return Err(format!("无效列表 {field}"));
            }
        }
        let mut ids = BTreeSet::new();
        for rule in rows(it, "rules")? {
            if !ids.insert(rule["id"].as_str().ok_or("缺少触发标识")?)
                || !matches!(
                    rule["kind"].as_str(),
                    Some(
                        "device"
                            | "once"
                            | "period"
                            | "startup"
                            | "string"
                            | "gesture"
                            | "edge"
                            | "event"
                    )
                )
                || !rule["enabled"].is_boolean()
            {
                return Err("触发规则无效".into());
            }
            guards(rule)?;
            if let Some(actions) = rule.get("actions") {
                for a in actions
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or("执行策略列表无效")?
                {
                    if !a["kind"].is_string()
                        || a.get("target")
                            .is_some_and(|v| v.as_str().is_none_or(str::is_empty))
                        || a.get("release").is_some_and(|v| !v.is_boolean())
                        || (a["kind"] == "count"
                            && !matches!(a["count"].as_u64(), Some(1..=1000000)))
                    {
                        return Err("执行策略参数无效".into());
                    }
                }
            }
            strings(
                rule,
                &["button", "action", "gesture", "sequence", "event", "value"],
            )?;
            for key in ["longMs", "doubleMs", "repeatMs", "distance"] {
                if rule
                    .get(key)
                    .is_some_and(|v| !v.as_u64().is_some_and(|n| (1..=60000).contains(&n)))
                {
                    return Err("触发参数超出范围".into());
                }
            }
            if let Some(at) = rule.get("at")
                && !at.as_u64().is_some_and(|n| n < 8640000000000000)
            {
                return Err("定时时间无效".into());
            }
        }
        if it["kind"] == "macro" || it.get("steps").is_some() {
            steps(&it["steps"], &mut BTreeSet::new())?
        }
    }
    for field in ["globals", "trash"] {
        if doc.get(field).is_some_and(|v| !v.is_array()) {
            return Err(format!("无效字段 {field}"));
        }
    }
    Ok(())
}
