//! 纯文本交换只保存展示内容，不传递本机身份与执行状态。
use super::{CONFLICT, Edit, Store, Value, Write, revision, valid_chat, valid_id};
use serde_json::json;

const FORMAT: &str = "conversation.text.v1";
const INVALID: &str = "需要含有完整问答的纯文本迁移包，原资料未改动。";

fn validate(packet: &Value) -> Result<usize, String> {
    let messages = packet["messages"].as_array().ok_or(INVALID)?;
    let (pairs, remainder) = messages.as_chunks::<2>();
    if packet["format"] != FORMAT
        || packet.as_object().is_none_or(|o| o.len() != 3)
        || packet["title"]
            .as_str()
            .is_none_or(|s| s.chars().count() > 80)
        || messages.is_empty()
        || !remainder.is_empty()
        || !pairs.iter().all(|[q, a]| {
            q["role"] == "user"
                && q.as_object().is_some_and(|o| o.len() == 2)
                && q["content"].as_str().is_some_and(|s| !s.trim().is_empty())
                && a["role"] == "assistant"
                && a.as_object().is_some_and(|o| o.len() == 3)
                && a["content"].is_string()
                && matches!(a["status"].as_str(), Some("done" | "error" | "stopped"))
        })
    {
        return Err(INVALID.into());
    }
    Ok(messages.len())
}

fn preview(p: &Value, scope: &str) -> Result<Value, String> {
    let op = p["operationId"]
        .as_str()
        .filter(|s| valid_id(s))
        .ok_or(INVALID)?;
    let packet = &p["packet"];
    let messages = validate(packet)?;
    let bytes = serde_json::to_vec(&(scope, op, packet)).map_err(|_| INVALID)?;
    Ok(
        json!({"title":packet["title"],"messages":messages,"missing":[],"confirmation":revision(&bytes)}),
    )
}

impl Store {
    pub fn export(&self, p: &Value, text: bool) -> Result<Value, String> {
        let chat = self.read(p["id"].as_str().ok_or(INVALID)?)?;
        if chat["revision"] != p["revision"] {
            return Err(CONFLICT.into());
        }
        let mut messages = Vec::new();
        for row in chat["messages"].as_array().ok_or(INVALID)? {
            if row.get("steps").is_some() || row.get("interrupted").is_some() {
                return Err("纯文本包尚不支持工具步骤或回答版本。".into());
            }
            let mut item = json!({"role":row["role"],"content":row["content"]});
            if let Some(status) = row.get("status") {
                item["status"] = status.clone();
            }
            messages.push(item);
        }
        let packet = json!({"format":FORMAT,"title":chat["title"],"messages":messages});
        validate(&packet)?;
        if !text {
            return Ok(packet);
        }
        let mut body = chat["title"].as_str().ok_or(INVALID)?.to_owned();
        let imported = chat["importedThrough"].as_u64().unwrap_or_default();
        for (i, row) in messages.iter().enumerate() {
            let role = match row["status"].as_str() {
                Some("error") => "助手（未完成）",
                Some("stopped") => "助手（已停止）",
                Some(_) => "助手",
                None => "用户",
            };
            if i == 0 && imported > 0 {
                body.push_str("\n\n【导入历史】");
            }
            if i > 0 && i as u64 == imported {
                body.push_str("\n\n【本机对话】");
            }
            body.push_str(&format!(
                "\n\n{role}\n{}",
                row["content"].as_str().ok_or(INVALID)?
            ));
        }
        Ok(json!({"text":body}))
    }

    pub fn preview_import(&self, p: &Value, scope: &str) -> Result<Value, String> {
        preview(p, scope)
    }

    pub fn import_copy(
        &self,
        p: &Value,
        scope: &str,
        id: &str,
        time: u64,
    ) -> Result<Value, String> {
        if preview(p, scope)?["confirmation"] != p["confirmation"] {
            return Err("请重新核对迁移包。".into());
        }
        let packet = &p["packet"];
        let chat = json!({"id":id,"created":time,"updated":time,"title":packet["title"],"messages":packet["messages"]});
        if !valid_chat(&chat, id) {
            return Err(INVALID.into());
        }
        let write = Write::begin(self, "conversation.importCopy", id, p)?;
        write.run(self, crate::service_error_code, |txn| {
            let rev = self.write_record(txn, &chat, None, None, Edit::Import)?;
            Ok(json!({"id":id,"revision":rev}))
        })
    }
}
