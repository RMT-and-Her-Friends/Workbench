//! The owner serializes the last check, reservation, connection writes and
//! receipt publication. Decoding images and waiting for HTTP never blocks it.
use crate::{
    inference::{CANCELLED, Inference, Payload},
    profiles::{Store, Target},
    submissions::Submissions,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
#[cfg(test)]
mod tests;

use rmt_service_sdk::{host, receipts};
pub(super) const CHANGED: &str = "正在生成的请求已变化，请重新核对受影响的请求。";
pub(super) const UNKNOWN: &str =
    "模型请求可能已发送，未收到可确认的完整结果。请核对后再决定是否重新生成。";
const UNAVAILABLE: &str = "无法读取当前生成进度。";
const BUSY: &str = "生成任务繁忙，请稍后再试。";
const LIMIT: usize = 8;
pub(super) struct Reply {
    epoch: String,
    id: u64,
}
impl Reply {
    pub fn new(epoch: String, id: u64) -> Self {
        Self { epoch, id }
    }
    pub fn send(&self, result: Result<Value, String>) {
        host::reply(&host::Proxy, &self.epoch, self.id, result)
    }
}
type Answer = (Reply, Result<Value, String>);
enum Phase {
    Preparing(JoinHandle<Result<Payload, String>>),
    Sending(JoinHandle<Result<Value, String>>),
}
impl Phase {
    fn ready(&self) -> bool {
        match self {
            Self::Preparing(h) => h.is_finished(),
            Self::Sending(h) => h.is_finished(),
        }
    }
}
struct Job {
    reply: Reply,
    id: String,
    token: String,
    target: Target,
    scope: Option<String>,
    stream: Option<String>,
    text: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
}
impl Job {
    fn send(&self, store: &Store, payload: Payload) -> Result<Phase, String> {
        if self.stop.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        let key = store.resolve(&self.target)?;
        Submissions(store).reserve(&self.id)?;
        let stop = self.stop.clone();
        let target = self.target.clone();
        let text = self.stream.as_ref().map(|_| self.text.clone());
        thread::Builder::new()
            .spawn(move || {
                payload.send(&target, &key, stop, |delta| {
                    if let Some(buffer) = &text {
                        let Ok(mut output) = buffer.lock() else {
                            return false;
                        };
                        output.push_str(delta)
                    }
                    true
                })
            })
            .map(Phase::Sending)
            .map_err(|_| BUSY.into())
    }
    fn finish(&self, store: &Store, result: Result<Value, String>) -> Result<Value, String> {
        let answer = result.map_err(|_| UNKNOWN)?;
        Submissions(store).confirm(&self.id).map_err(|_| UNKNOWN)?;
        if self.stop.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        store.resolve(&self.target)?;
        Ok(answer)
    }
}

#[derive(Default)]
pub(super) struct Jobs(Vec<(Job, Phase)>);
impl Drop for Jobs {
    fn drop(&mut self) {
        for (job, _) in &self.0 {
            job.stop.store(true, Ordering::Release)
        }
    }
}
impl Jobs {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn start(
        &mut self,
        store: &Store,
        p: Value,
        scope: Option<String>,
        stop: Arc<AtomicBool>,
        reply: Reply,
    ) -> Result<(), String> {
        if self.0.len() >= LIMIT {
            return Err(BUSY.into());
        }
        let req = Inference::parse(p)?;
        if stop.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        if self.0.iter().any(|(job, _)| {
            job.id == req.operation_id || job.stream.is_some() && job.stream == req.stream
        }) {
            return Err(receipts::USED.into());
        }
        store.resolve(&req.target)?;
        Submissions(store).check(&req.operation_id)?;
        let job = Job {
            reply,
            id: req.operation_id.clone(),
            target: req.target.clone(),
            token: rmt_runtime::token().map_err(|_| BUSY)?,
            scope,
            stream: req.stream.clone(),
            text: Arc::default(),
            stop: stop.clone(),
        };
        let prepare = thread::Builder::new()
            .spawn(move || req.prepare(&stop))
            .map_err(|_| BUSY)?;
        self.0.push((job, Phase::Preparing(prepare)));
        Ok(())
    }
    pub fn advance(&mut self, store: &Store) -> Vec<Answer> {
        let mut done = Vec::new();
        for (job, phase) in std::mem::take(&mut self.0) {
            if !phase.ready() {
                self.0.push((job, phase));
                continue;
            }
            let result = match phase {
                Phase::Preparing(h) => match h
                    .join()
                    .unwrap_or_else(|_| Err(BUSY.into()))
                    .and_then(|p| job.send(store, p))
                {
                    Ok(next) => {
                        self.0.push((job, next));
                        continue;
                    }
                    Err(reason) => Err(reason),
                },
                Phase::Sending(h) => {
                    job.finish(store, h.join().unwrap_or_else(|_| Err(UNKNOWN.into())))
                }
            };
            done.push((job.reply, result))
        }
        done
    }
    pub fn activity(&self, connection: &str) -> Value {
        let requests: Vec<_> = self
            .0
            .iter()
            .filter(|(j, _)| j.target.connection == connection)
            .map(|(j, _)| json!({"token":j.token,"model":j.target.model}))
            .collect();
        json!({"requests":requests})
    }
    pub fn change(&self, store: &Store, method: &str, request: Value) -> Result<Value, String> {
        let mut affected = Vec::new();
        let result = store.change(method, request, |enabled, confirmation| {
            let mut tokens = if confirmation.is_null() {
                vec![]
            } else {
                serde_json::from_value::<Vec<String>>(confirmation.clone()).map_err(|_| CHANGED)?
            };
            affected = self
                .0
                .iter()
                .map(|(job, _)| job)
                .filter(|j| !enabled.contains(&j.target))
                .collect();
            let mut required: Vec<_> = affected.iter().map(|j| j.token.clone()).collect();
            required.sort();
            tokens.sort();
            if required != tokens {
                return Err(CHANGED.into());
            }
            Ok(())
        });
        if result.is_ok() || result.as_ref().err().map(String::as_str) == Some(receipts::RECHECK) {
            for job in affected {
                job.stop.store(true, Ordering::Release)
            }
        }
        result
    }

    // Progress is ephemeral. An opaque one-request stream ID is additional
    // to the caller's receipt and page scope. No text is broadcast.
    pub fn progress(
        &self,
        params: &Value,
        scope: Option<&str>,
        cancel: bool,
    ) -> Result<Value, String> {
        let job = self
            .0
            .iter()
            .map(|(j, _)| j)
            .find(|j| {
                j.scope.as_deref() == scope
                    && params["operationId"] == j.id
                    && j.stream.as_ref().is_some_and(|s| params["stream"] == *s)
            })
            .ok_or(UNAVAILABLE)?;
        if cancel {
            job.stop.store(true, Ordering::Release);
            return Ok(Value::Null);
        }
        if job.stop.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let offset = params["offset"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(UNAVAILABLE)?;
        let buffer = job.text.lock().map_err(|_| UNAVAILABLE)?;
        let remaining = buffer.get(offset..).ok_or(UNAVAILABLE)?;
        let len = remaining.floor_char_boundary((64 * 1024).min(remaining.len()));
        Ok(json!({"text":&remaining[..len],"offset":offset+len}))
    }
}
