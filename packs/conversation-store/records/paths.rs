//! 分支按创建顺序存储。共享前文只引用父路径，不保存窗口当前选择。
use super::{
    BAD_CHAT, CONFLICT, Deserialize, Edit, OnDisk, Serialize, Store, Value, Write, read_record,
    revision, valid_id,
};
use serde_json::json;
use std::collections::BTreeMap;

const MAIN: &str = "main";
const INVALID: &str = "请重新核对对话路径和分叉位置。";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    id: String,
    parent: String,
    through: usize,
    name: String,
    pinned: bool,
    pub(super) tail: Vec<Value>,
}

mod manage;

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 80
}

pub(super) fn check(chat: &Value, paths: &[Branch]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut lengths = BTreeMap::from([(MAIN, chat["messages"].as_array().ok_or(BAD_CHAT)?.len())]);
    for b in paths {
        let parent = *lengths.get(b.parent.as_str()).ok_or(BAD_CHAT)?;
        if !valid_id(&b.id)
            || !valid_name(&b.name)
            || b.through > parent
            || b.tail.is_empty()
            || !(b.through + b.tail.len()).is_multiple_of(2)
            || !b.tail.iter().enumerate().all(|(i, row)| {
                let role = if (b.through + i).is_multiple_of(2) {
                    "user"
                } else {
                    "assistant"
                };
                row["role"] == role && crate::valid_message(row)
            })
            || lengths.insert(&b.id, b.through + b.tail.len()).is_some()
        {
            return Err(BAD_CHAT.into());
        }
    }
    Ok(())
}

impl OnDisk {
    // 逆序遍历，子路径也可以在父路径分叉点之前改写。
    fn view<'a>(&'a self, path: &str) -> Result<(Vec<&'a Value>, usize), String> {
        let mut wanted = path;
        let mut limit = usize::MAX;
        let mut chunks = Vec::new();
        for b in self.paths.iter().rev() {
            if wanted != b.id {
                continue;
            }
            let take = limit.saturating_sub(b.through).min(b.tail.len());
            chunks.push(&b.tail[..take]);
            limit = limit.min(b.through);
            wanted = &b.parent;
        }
        if wanted != MAIN {
            return Err(INVALID.into());
        }
        let root = self.snapshot.0["messages"].as_array().ok_or(BAD_CHAT)?;
        let n = limit.min(root.len());
        let rows = root[..n]
            .iter()
            .chain(chunks.into_iter().rev().flatten())
            .collect();
        Ok((rows, n.min(self.imported_through.unwrap_or_default())))
    }
    fn basis(&self, path: &str) -> Result<String, String> {
        let (rows, imported) = self.view(path)?;
        Ok(revision(
            &serde_json::to_vec(&(&self.snapshot.0["id"], path, imported, rows))
                .map_err(|_| BAD_CHAT)?,
        ))
    }
    fn tail(&mut self, path: &str) -> Result<&mut Vec<Value>, String> {
        if path == MAIN {
            return self.snapshot.0["messages"]
                .as_array_mut()
                .ok_or_else(|| BAD_CHAT.into());
        }
        self.paths
            .iter_mut()
            .find(|b| b.id == path)
            .map(|b| &mut b.tail)
            .ok_or_else(|| INVALID.into())
    }
}

impl Store {
    fn load_paths(&self, id: &str) -> Result<Option<OnDisk>, String> {
        if !valid_id(id) {
            return Err(INVALID.into());
        }
        read_record(&self.chats()?.join(format!("{id}.json")), id)
    }
    pub fn read_path(&self, p: &Value) -> Result<Value, String> {
        let id = p["id"].as_str().ok_or(INVALID)?;
        let record = self.load_paths(id)?.ok_or(CONFLICT)?;
        let path = p["path"].as_str().unwrap_or(MAIN);
        let (rows, imported) = record.view(path)?;
        let root = &record.snapshot.0;
        let mut chat = json!({"id":id,"title":root["title"],"created":root["created"],"updated":root["updated"],
            "revision":record.snapshot.1,"messages":rows,"basis":record.basis(path)?,
            "paths":record.paths.iter().map(|b|json!({"id":b.id,"parent":b.parent,"through":b.through,"name":b.name,"pinned":b.pinned})).collect::<Vec<_>>()});
        if !record.shelf.is_active() {
            chat["folder"] = json!(record.shelf.folder());
        }
        if imported > 0 {
            chat["importedThrough"] = json!(imported);
        }
        Ok(chat)
    }

    pub fn admit_turn(&self, p: &Value, time: u64, answer: Value) -> Result<String, String> {
        let id = p["id"].as_str().ok_or(INVALID)?;
        let path = p["path"].as_str().unwrap_or(MAIN);
        let text = p["text"].as_str().ok_or(INVALID)?;
        let mut record = match self.load_paths(id)? {
            None if path == MAIN
                && ["revision", "basis", "fork"]
                    .iter()
                    .all(|k| p.get(*k).is_none()) =>
            {
                OnDisk {
                    snapshot: (
                        json!({"id":id,"title":text.chars().take(40).collect::<String>(),"created":time,"updated":time,"messages":[]}),
                        String::new(),
                        None,
                    ),
                    paths: vec![],
                    legacy: None,
                    imported_through: None,
                    shelf: super::Shelf::Active,
                }
            }
            Some(r)
                if r.snapshot.2.is_none()
                    && r.shelf.is_active()
                    && match (p.get("revision"), p.get("basis")) {
                        (Some(v), None) => v == &r.snapshot.1,
                        (None, Some(v)) => v == &r.basis(path)?,
                        _ => false,
                    } =>
            {
                r
            }
            _ => return Err(CONFLICT.into()),
        };
        let question = json!({"role":"user","content":text});
        let dest = if let Some(f) = p.get("fork") {
            let name = f["name"]
                .as_str()
                .filter(|s| valid_name(s))
                .ok_or(INVALID)?;
            let through = f["through"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(INVALID)?;
            let (source, _) = record.view(path)?;
            if through > source.len() {
                return Err(INVALID.into());
            }
            let tail = if through.is_multiple_of(2) {
                vec![question, answer]
            } else {
                if *source[through - 1] != question {
                    return Err(INVALID.into());
                }
                vec![answer]
            };
            let new = p["operationId"].as_str().ok_or(INVALID)?;
            record.paths.push(Branch {
                id: new.into(),
                parent: path.into(),
                through,
                name: name.into(),
                pinned: f["pinned"].as_bool().ok_or(INVALID)?,
                tail,
            });
            new
        } else {
            let rows = record.tail(path)?;
            if rows.last().is_some_and(|m| m["status"] == "streaming") {
                return Err(CONFLICT.into());
            }
            rows.extend([question, answer]);
            path
        };
        record.snapshot.0["updated"] = json!(time);
        let basis = record.basis(dest)?;
        let (chat, rev, _) = record.snapshot;
        let expected = (!rev.is_empty()).then_some(rev.as_str());
        // 路径依据通过后，回执仍须锁定本次实际合并的整份文件修订号。
        let mut request = p.clone();
        if p.get("basis").is_some() {
            request["revision"] = json!(rev);
        }
        let write = Write::begin(self, "conversation.send", id, &request)?;
        write.run(self, crate::service_error_code, |txn| {
            self.write_record(txn, &chat, expected, None, Edit::Paths(record.paths))
                .map(Value::String)
        })?;
        Ok(basis)
    }

    pub fn finish_turn(
        &self,
        id: &str,
        path: &str,
        basis: &str,
        answer: Value,
        time: u64,
    ) -> Result<String, String> {
        let mut record = self.load_paths(id)?.ok_or(CONFLICT)?;
        if record.basis(path)? != basis {
            return Err(CONFLICT.into());
        }
        *record.tail(path)?.last_mut().ok_or(CONFLICT)? = answer;
        let (mut chat, revision, _) = record.snapshot;
        chat["updated"] = json!(time);
        self.write_record(
            &mut Write::default(),
            &chat,
            Some(&revision),
            None,
            Edit::Paths(record.paths),
        )
    }
}
