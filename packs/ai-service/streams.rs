//! Short-lived streaming snapshots. Tickets and partial text stay inside the
//! AI service. They are never included in the platform task history.
use crate::{ai_store::Store, host};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
struct Stream {
    service_writes: bool,
    dirty: bool,
    last: Option<Instant>,
    owner: String,
    content: String,
    tools: Vec<Value>,
    approval: Option<Value>,
    round: Value,
    end: Option<(Instant, Value)>,
    revision: String,
    kind: String,
    model: String,
    base: String,
    selection: Vec<Value>,
    count: usize,
}
static LIVE: LazyLock<Mutex<HashMap<String, Stream>>> = LazyLock::new(Default::default);

pub fn observe(event: &str, d: &Value) {
    let Some(id) = d["id"].as_str() else { return };
    let mut current = LIVE.lock().unwrap();
    if event == "ai.lifecycle" {
        let owner = d["owner"].as_str().unwrap_or_default().to_owned();
        current.retain(|_, s| s.owner != owner);
        current.insert(
            id.into(),
            Stream {
                owner,
                service_writes: d["serviceWrites"] == true,
                revision: d["revision"].as_str().unwrap_or_default().into(),
                kind: d["kind"].as_str().unwrap_or("ask").into(),
                model: d["model"].as_str().unwrap_or_default().into(),
                base: d["base"].as_str().unwrap_or_default().into(),
                selection: d["tools"].as_array().cloned().unwrap_or_default(),
                count: d["count"].as_u64().unwrap_or_default() as usize,
                ..Default::default()
            },
        );
        return;
    }
    let Some(s) = current.get_mut(id) else { return };
    if s.end.is_some() {
        return;
    }
    if matches!(event, "ai.delta" | "ai.tool" | "ai.done") {
        s.dirty = true;
    }
    if event == "ai.tool" {
        s.last = None;
    }
    match event {
        "ai.delta" => s.content.push_str(d["text"].as_str().unwrap_or_default()),
        "ai.tool" => {
            let step = &d["step"];
            if s.round != step["round"] {
                s.round = step["round"].clone();
                s.content.clear()
            }
            if let Some(idx) = step["seq"]
                .as_u64()
                .and_then(|v| v.checked_sub(1))
                .map(|v| v as usize)
            {
                if idx == s.tools.len() {
                    s.tools.push(step.clone())
                } else if let Some(t) = s.tools.get_mut(idx) {
                    *t = step.clone()
                }
            }
            s.approval = (!d["ticket"].is_null()).then(|| d.clone());
        }
        "ai.done" => {
            s.last = None;
            s.approval = None;
            s.end = Some((Instant::now(), d.clone()));
        }
        _ => {}
    }
}
// Only follow the acknowledged revision chain of the same in-flight answer.
// A different writer, replacement, deletion or a finished reply breaks it.
pub fn saved(id: &str, before: &str, after: &str) {
    for stream in LIVE.lock().unwrap().values_mut() {
        if stream.owner == id && stream.revision == before {
            stream.revision = after.into();
        }
    }
}
pub fn remove(owner: &str) {
    LIVE.lock().unwrap().retain(|_, s| s.owner != owner);
}
pub fn resume(store: &Store, request: &host::Request) {
    // The snapshot is sent while holding the same lock as the next delta.
    let _lock = host::EVENTS.lock().unwrap();
    host::reply(
        &host::Proxy,
        &request.epoch,
        request.id,
        Ok(snapshot(store)),
    );
}

pub(crate) fn snapshot(store: &Store) -> Value {
    let current = LIVE.lock().unwrap();
    let mut rows = vec![];
    for (id, s) in current.iter() {
        let Ok(mut chat) = store.conversations.read(&s.owner) else {
            continue;
        };
        if chat["revision"] != s.revision || !s.prepare(&mut chat) {
            continue;
        }
        rows.push(json!({
            "id":id,"chat":chat,"kind":s.kind,"model":s.model,
            "base":s.base,"tools":s.selection,"text":s.content,"steps":s.tools,
            "approval":s.approval,"round":s.round,"done":s.end.as_ref().map(|(_,v)|v)
        }));
    }
    Value::Array(rows)
}
impl Stream {
    // Keep the published answer visible until an authenticated replacement
    // exists. A provisional retry with tool traces is a separate final row.
    fn prepare(&self, chat: &mut Value) -> bool {
        let Some(messages) = chat["messages"].as_array_mut() else {
            return false;
        };
        let pending = messages.last().is_some_and(|m| m["status"] == "streaming");
        if self.kind == "retry" && messages.len() == self.count + 1 && pending {
            messages.pop();
        }
        self.count > 0 && messages.len() == self.count && (self.kind != "ask" || pending)
    }
}
// Checkpoint through Delivery's normal revision, recipient and retry checks.
// Release the stream lock before storage I/O or a write acknowledgement.
pub fn checkpoint(
    store: &Store,
    force: bool,
    mut commit: impl FnMut(Value) -> Result<Value, String>,
) {
    // 复制本轮待写内容后释放锁，磁盘写入期间到达的后续事件继续标记待写。
    let pending: Vec<_> = LIVE
        .lock()
        .unwrap()
        .iter_mut()
        .filter_map(|(id, s)| {
            if !s.service_writes
                || !s.dirty
                || s.end.is_some()
                || (s.kind != "ask" && (s.kind != "retry" || s.tools.is_empty()))
                || (!force && s.last.is_some_and(|t| t.elapsed() < Duration::from_secs(2)))
            {
                return None;
            }
            s.dirty = false;
            s.last = Some(Instant::now());
            Some((id.clone(), s.clone()))
        })
        .collect();
    for (id, s) in pending {
        let result = (|| {
            let mut chat = store.conversations.read(&s.owner)?;
            if chat["revision"] != s.revision || !s.prepare(&mut chat) {
                return Err(crate::ai_store::CONFLICT.into());
            }
            let mut reply = json!({"role":"assistant","model":s.model,"content":s.content,"status":"streaming"});
            if !s.tools.is_empty() {
                reply["steps"] = json!(s.tools);
            }
            let messages = chat["messages"].as_array_mut().unwrap();
            if s.kind == "retry" {
                messages.push(reply);
            } else {
                *messages.last_mut().unwrap() = reply;
            }
            commit(chat)
        })();
        if result.is_err() {
            if let Some(live) = LIVE.lock().unwrap().get_mut(&id) {
                live.dirty = true;
            }
            crate::journal::record("ai", "error", &id, "无法保存生成进度", Value::Null);
        }
    }
    let finished: Vec<_> = LIVE
        .lock()
        .unwrap()
        .extract_if(|_, s| {
            s.end.as_ref().is_some_and(|(at, _)| {
                force
                    || if s.service_writes {
                        s.last.is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
                    } else {
                        at.elapsed() >= Duration::from_secs(2)
                    }
            })
        })
        .collect();
    for (id, s) in finished {
        let Some((_, end)) = &s.end else { continue };
        let mut chat = match store.conversations.read(&s.owner) {
            Ok(chat) if chat["revision"] == s.revision => {
                let mut chat = chat;
                if !s.prepare(&mut chat) {
                    retain_failed(id, s);
                    continue;
                }
                chat
            }
            _ => {
                retain_failed(id, s);
                continue;
            }
        };
        let status = if end["stopped"] == true {
            "stopped"
        } else if end["error"].is_string() {
            "error"
        } else {
            "done"
        };
        let mut reply =
            json!({"role":"assistant","model":s.model,"content":s.content,"status":status});
        if let Some(error) = end["error"].as_str() {
            reply["error"] = error.into();
        }
        if !s.tools.is_empty() {
            reply["steps"] = json!(s.tools);
            for step in reply["steps"].as_array_mut().unwrap() {
                if matches!(
                    step["state"].as_str(),
                    Some("running" | "queued" | "approval")
                ) {
                    step["state"] = json!("stopped");
                }
            }
        }
        let messages = chat["messages"].as_array_mut().unwrap();
        if s.kind != "ask" && (status != "done" || s.content.trim().is_empty()) {
            if s.tools.is_empty() {
                continue;
            }
            if status == "done" {
                reply["status"] = "stopped".into();
            }
            messages.push(reply);
        } else {
            *messages.last_mut().unwrap() = reply;
        }
        if commit(chat).is_err() {
            crate::journal::record("ai", "error", &id, "无法保存后台回复", Value::Null);
            retain_failed(id, s);
        }
    }
}

fn retain_failed(id: String, mut stream: Stream) {
    if stream.service_writes {
        stream.last = Some(Instant::now());
        LIVE.lock().unwrap().insert(id, stream);
    }
}

pub fn pending_final(owner: &str) -> bool {
    LIVE.lock()
        .unwrap()
        .values()
        .any(|s| s.service_writes && s.owner == owner && s.end.is_some())
}
