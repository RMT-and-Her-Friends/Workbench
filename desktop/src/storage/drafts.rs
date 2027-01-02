use super::*;
use crate::engine::Plan;
use std::collections::HashMap;

// 工作文档始终用于编辑和启动校验。只有草稿与有效版分离时才写入额外副本。
pub(super) fn read(db: &Connection) -> Result<Value, String> {
    let raw: String = db
        .query_row("SELECT bases FROM library WHERE id=1", [], |r| r.get(0))
        .map_err(error)?;
    serde_json::from_str(&raw).map_err(error)
}

pub(super) fn advance(
    db: &Connection,
    revision: i64,
    next: &Value,
    backup: Option<&Value>,
) -> Result<Value, String> {
    if let Some(payload) = backup {
        return Ok(payload.get("bases").cloned().unwrap_or_else(|| json!({})));
    }
    let mut bases = read(db)?;
    let map = bases.as_object_mut().ok_or("草稿基准格式错误")?;
    let raw: String = db
        .query_row("SELECT document FROM library WHERE id=1", [], |r| r.get(0))
        .map_err(error)?;
    let old: Value = serde_json::from_str(&raw).map_err(error)?;
    if old["items"] == next["items"]
        && old["globals"] == next["globals"]
        && old["defaults"] == next["defaults"]
        && old["trash"] == next["trash"]
    {
        return Ok(bases);
    }
    let previous: HashMap<_, _> = old["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|it| Some((it["id"].as_str()?, it)))
        .collect();
    let mut retained = std::collections::HashSet::new();
    for item in next["items"].as_array().ok_or("缺少内容")? {
        if item["kind"] != "macro" {
            continue;
        }
        let id = item["id"].as_str().ok_or("缺少标识")?;
        retained.insert(id);
        let prior = previous.get(id).copied();
        if prior == Some(item) && !map.contains_key(id) {
            continue;
        }
        if Plan::build(next, id).is_ok() {
            map.remove(id);
        } else if !map.contains_key(id)
            && let Some(valid) = prior
            && let Ok(plan) = Plan::build(&old, id)
        {
            let mut base = json!({"revision":revision,"item":valid});
            if plan.items.len() > 1 {
                // A callee may change its parameter types while this caller remains a draft.
                base["imageParams"] = json!(crate::archive::image_params(plan.items.values()));
            }
            map.insert(id.to_owned(), base);
        }
    }
    for entry in next["trash"].as_array().into_iter().flatten() {
        for item in entry["items"].as_array().into_iter().flatten() {
            if let Some(id) = item["id"].as_str() {
                retained.insert(id);
            }
        }
    }
    map.retain(|id, _| retained.contains(id.as_str()));
    Ok(bases)
}

impl Library {
    pub fn draft_base(&self, id: &str) -> Result<Value, String> {
        let db = self.0.lock().map_err(error)?;
        Ok(read(&db)?[id].take())
    }
}
