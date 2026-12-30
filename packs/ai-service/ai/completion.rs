//! One-shot text generation for service clients. No chat, tools or event stream.
use super::{Proxy, Request, Store, ai_transport, confirmed_connection, reply, valid_id};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

pub(super) struct Job {
    thread: JoinHandle<()>,
    stop: Arc<AtomicBool>,
}
impl Job {
    pub(super) fn finished(&self) -> bool {
        self.stop.load(Ordering::Acquire) || self.thread.is_finished()
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release)
    }
}

const MAX_PROMPT: usize = 400 * 1024;

pub(super) fn target(store: &Store) -> Result<Value, String> {
    let (base, model, _) = store.connection()?;
    Ok(json!({"base":base,"model":model}))
}

pub(super) fn key(params: &Value) -> Result<String, String> {
    let id = params["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or("请求编号无效。")?;
    Ok(id.to_owned())
}

fn messages(params: &Value) -> Result<[Value; 1], String> {
    let prompt = params["prompt"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .ok_or("请输入生成要求。")?;
    if prompt.len() > MAX_PROMPT {
        return Err("生成要求和上下文合计不能超过 400 KiB。".into());
    }
    Ok([json!({"role":"user","content":prompt})])
}

pub(super) fn start(
    store: &Store,
    active: &mut HashMap<String, Job>,
    proxy: Proxy,
    request: &Request,
    cancelled: Arc<AtomicBool>,
) -> Result<(), String> {
    let key = key(&request.params)?;
    if active.contains_key(&key) {
        return Err("该请求正在生成。".into());
    }
    if active.len() >= 4 {
        return Err("当前请求较多，请稍后重试。".into());
    }
    let input = messages(&request.params)?;
    let (base, model, credential) = confirmed_connection(store, &request.params)?;
    let epoch = request.epoch.clone();
    let serial = request.id;
    let stop = cancelled.clone();
    let trace = key.clone();
    let thread = thread::Builder::new()
        .name("text-completion".into())
        .spawn(move || {
            let result = super::tracked(&trace, "complete", "单次文本生成", "model", || {
                let answer = ai_transport::chat_cancellable(
                    &base,
                    &credential,
                    &model,
                    &input,
                    &[],
                    cancelled.clone(),
                    |_| true,
                );
                if cancelled.swap(true, Ordering::AcqRel) {
                    return Err("已取消".into());
                }
                Ok(json!({"text":answer?.content}))
            });
            reply(&proxy, &epoch, serial, result);
        })
        .map_err(|_| "无法启动请求。")?;
    active.insert(key, Job { thread, stop });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_only_the_bounded_prompt_as_plain_user_text() {
        let prompt = "/demo:example\n  code  \n";
        let params = json!({"prompt":prompt,"tools":["unused"],"messages":[{"role":"system"}]});
        assert_eq!(
            messages(&params).unwrap(),
            [json!({"role":"user","content":prompt})]
        );
        for invalid in [
            Value::Null,
            json!("  "),
            json!("兔".repeat(MAX_PROMPT / 3 + 1)),
        ] {
            assert!(messages(&json!({"prompt":invalid})).is_err());
        }
        assert!(messages(&json!({"prompt":"x".repeat(MAX_PROMPT)})).is_ok());
    }

    #[test]
    fn cancellation_targets_one_text_request_only() {
        let a = json!({"id":"723ab9cf-0e6d-4ced-92e6-b028024370a2"});
        let b = json!({"id":"5c5ed752-210c-4773-9865-472c7dd2d907"});
        let mut jobs = std::collections::HashSet::from([key(&a).unwrap(), key(&b).unwrap()]);
        assert!(jobs.remove(&key(&a).unwrap()));
        assert!(!jobs.remove(&key(&a).unwrap()));
        assert!(jobs.contains(&key(&b).unwrap()));
        assert_eq!(jobs.len(), 1);
        assert!(key(&json!({"id":""})).is_err());
    }
}
