//! 单条对话内定位与分支整理。删除沿实际引用的消息范围传播。
use super::{
    BTreeMap, CONFLICT, Edit, INVALID, MAIN, OnDisk, Store, Value, Write, json, revision, valid_id,
    valid_name,
};
use std::collections::BTreeSet;

impl OnDisk {
    fn drop_plan(&mut self, p: &Value, scope: &str) -> Result<Value, String> {
        let target = p["path"].as_str().ok_or(INVALID)?;
        let source = self.paths.iter().find(|b| b.id == target).ok_or(INVALID)?;
        let parent = source.parent.clone();
        let shared = source.through;
        let mut removed = BTreeSet::new();
        let mut ids = vec![];
        let mut messages = 0;
        self.paths.retain_mut(|b| {
            if b.id != target {
                if !removed.contains(&b.parent) {
                    return true;
                }
                if b.through <= shared {
                    b.parent.clone_from(&parent);
                    return true;
                }
            }
            messages += b.tail.len();
            removed.insert(b.id.clone());
            ids.push(b.id.clone());
            false
        });
        let confirmation = revision(
            &serde_json::to_vec(&(
                scope,
                &p["operationId"],
                &self.snapshot.0["id"],
                &self.snapshot.1,
                &ids,
                messages,
            ))
            .map_err(|_| INVALID)?,
        );
        Ok(json!({"paths":ids,"messages":messages,"confirmation":confirmation}))
    }
}

impl Store {
    pub fn locate(&self, p: &Value, cancelled: impl Fn() -> bool) -> Result<Value, String> {
        let id = p["id"].as_str().ok_or(INVALID)?;
        let record = self.load_paths(id)?.ok_or(CONFLICT)?;
        let query = p["query"].as_str().ok_or(INVALID)?.trim().to_lowercase();
        let mut limits = BTreeMap::new();
        let mut wanted = p
            .get("path")
            .map(|v| v.as_str().ok_or(INVALID))
            .transpose()?;
        let mut end = usize::MAX;
        for b in record.paths.iter().rev() {
            if let Some(path) = wanted {
                if path != b.id {
                    continue;
                }
                wanted = Some(&b.parent);
            }
            limits.insert(b.id.as_str(), end);
            if wanted.is_some() {
                end = end.min(b.through);
            }
        }
        if wanted.is_some_and(|s| s != MAIN) {
            return Err(INVALID.into());
        }
        let mut hits = Vec::new();
        let mut scan =
            |path: &str, start: usize, rows: &[Value], limit: usize| -> Result<(), String> {
                for (index, row) in rows.iter().take(limit.saturating_sub(start)).enumerate() {
                    if cancelled() {
                        return Err("搜索已取消。".into());
                    }
                    if !query.is_empty()
                        && row["content"]
                            .as_str()
                            .is_some_and(|s| s.to_lowercase().contains(&query))
                    {
                        hits.push(json!({"path":path,"position":start+index+1}));
                    }
                }
                Ok(())
            };
        scan(
            MAIN,
            0,
            record.snapshot.0["messages"].as_array().ok_or(INVALID)?,
            end,
        )?;
        for b in &record.paths {
            if let Some(limit) = limits.get(b.id.as_str()) {
                scan(&b.id, b.through, &b.tail, *limit)?;
            }
        }
        Ok(json!({"revision":record.snapshot.1,"hits":hits}))
    }

    pub fn manage_path(&self, p: &Value, scope: &str, method: &str) -> Result<Value, String> {
        let id = p["id"].as_str().ok_or(INVALID)?;
        let mut record = self.load_paths(id)?.ok_or(CONFLICT)?;
        if !record.shelf.is_active()
            || p["revision"] != record.snapshot.1
            || !p["operationId"].as_str().is_some_and(valid_id)
        {
            return Err(CONFLICT.into());
        }
        match method {
            "conversation.updatePath" => {
                let b = record
                    .paths
                    .iter_mut()
                    .find(|b| p["path"] == b.id)
                    .ok_or(INVALID)?;
                b.name = p["name"]
                    .as_str()
                    .filter(|s| valid_name(s))
                    .ok_or(INVALID)?
                    .into();
                b.pinned = p["pinned"].as_bool().ok_or(INVALID)?;
            }
            "conversation.previewDropPath" => return record.drop_plan(p, scope),
            "conversation.dropPath" => {
                if record.drop_plan(p, scope)?["confirmation"] != p["confirmation"] {
                    return Err("分支清理范围已变化，请重新预览。".into());
                }
            }
            _ => return Err(INVALID.into()),
        }
        let (chat, rev, _) = record.snapshot;
        let write = Write::begin(self, method, id, p)?;
        write.run(self, crate::service_error_code, |txn| {
            let revision =
                self.write_record(txn, &chat, Some(&rev), None, Edit::Paths(record.paths))?;
            Ok(json!({"revision":revision}))
        })
    }
}
