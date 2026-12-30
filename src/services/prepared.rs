//! One-shot approval of an immutable proposal. Only a verified reply to
//! the preparing page can supply the text. A confirmation cannot include
//! a replacement payload, move to a new connection or become a peer call.
use super::*;
use std::collections::VecDeque;

const STALE: &str = "本次操作缺少原服务的有效预览，请重新准备并核对。";
const TTL: Duration = Duration::from_secs(180);
const KEEP: usize = 128;

pub(super) fn scope(
    caller: &Activation,
    epoch: &str,
    provider: &Activation,
    channel: &str,
) -> String {
    crate::plugins::digest(
        &serde_json::to_vec(&(caller.id(), epoch, provider.id(), channel))
            .expect("serializable activation scope"),
    )
}

#[derive(Debug)]
pub(crate) struct Proof {
    approved: bool,
    at: Instant,
    connection: String,
    scope: String,
    method: String,
    ticket: String,
    summary: String,
}
impl Proof {
    pub(super) fn matches(&self, instance: &str, scope: &str, method: &str, args: &Value) -> bool {
        self.approved
            && self.at.elapsed() < TTL
            && self.connection == instance
            && self.scope == scope
            && self.method == method
            && args.as_object().is_some_and(|o| o.len() == 1)
            && args["ticket"] == self.ticket
    }
}
#[derive(Default, Clone)]
pub(crate) struct Reviews(Arc<Mutex<VecDeque<Proof>>>);
fn valid(token: &str) -> bool {
    (16..=256).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn summary(data: &Value) -> Option<String> {
    let rows = data["summary"]
        .as_array()
        .filter(|a| (1..=40).contains(&a.len()))?;
    let lines = rows
        .iter()
        .map(|s| {
            s.as_str()
                .filter(|s| crate::plugins::service::review_text(s, 180))
        })
        .collect::<Option<Vec<_>>>()?;
    let body = lines.join("\n");
    (body.len() <= 8192 && !body.contains(data["ticket"].as_str()?)).then_some(body)
}
impl Reviews {
    pub(super) fn remember(&self, scope: String, instance: &str, method: &str, data: &Value) {
        let Some(ticket) = data["ticket"].as_str().filter(|s| valid(s)) else {
            return;
        };
        let Ok(mut entries) = self.0.lock() else {
            return;
        };
        entries.retain(|e| e.at.elapsed() < TTL);
        if let Some(item) = entries
            .iter_mut()
            .find(|e| e.scope == scope && e.ticket == ticket)
        {
            // Ambiguous reuse must never replace the reviewed content.
            item.summary.clear();
            return;
        }
        let Some(summary) = summary(data) else { return };
        if entries.len() >= KEEP {
            entries.pop_front();
        }
        entries.push_back(Proof {
            approved: false,
            scope,
            at: Instant::now(),
            connection: instance.into(),
            method: method.into(),
            ticket: ticket.into(),
            summary,
        })
    }

    fn take(&self, scope: &str, method: &str, args: &Value) -> Result<Box<Proof>, String> {
        if !args.as_object().is_some_and(|a| a.len() == 1) {
            return Err(STALE.into());
        }
        let ticket = args["ticket"].as_str().filter(|s| valid(s)).ok_or(STALE)?;
        let mut entries = self.0.lock().map_err(|_| STALE)?;
        entries.retain(|item| item.at.elapsed() < TTL);
        let index = entries
            .iter()
            .position(|p| {
                p.scope == scope
                    && p.method == method
                    && p.ticket == ticket
                    && !p.summary.is_empty()
            })
            .ok_or(STALE)?;
        entries
            .remove(index)
            .map(Box::new)
            .ok_or_else(|| STALE.into())
    }
}

impl Admission {
    pub(crate) fn has_prepared(&self) -> bool {
        self.prepared.is_some()
    }
    pub(crate) fn approve_prepared(&mut self) {
        if let Some(proof) = &mut self.prepared {
            proof.approved = true
        }
    }
    pub(crate) fn prepare_review(
        &mut self,
        book: &Reviews,
        req: &Request,
        contract: &Value,
    ) -> Result<Option<String>, String> {
        let params = &req.params;
        let op = params["operation"].as_str().ok_or(STALE)?;
        let rule = &contract["operations"][op]["approval"];
        if rule["kind"] != "prepared" {
            return Ok(None);
        }
        if self.skills.is_some() || self.reviewed.is_some() || self.binding.continuation.is_some() {
            return Err(STALE.into());
        }
        let scope = self.binding.page_scope(&req.epoch);
        let proof = book.take(&scope, op, &params["params"])?;
        let notice = rule["notice"].as_str().ok_or(STALE)?;
        let text = format!(
            "确认本次操作？\n请求插件　{}\n服务　{}.{op}\n服务插件　{}\n内容指纹　{}\n{notice}\n{}\n\n如果没有主动核对本次请求，请选择取消。",
            self.binding.caller.name,
            self.binding.service,
            self.binding.provider.name,
            self.binding.provider.stamp,
            proof.summary
        );
        self.prepared = Some(proof);
        Ok(Some(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TICKET: &str = "ab12cd34ab12cd34ab12cd34ab12cd34";
    fn proposal() -> Value {
        json!({"ticket":TICKET,"summary":["line one","line two"]})
    }
    fn args() -> Value {
        json!({"ticket":TICKET})
    }
    #[test]
    fn a_checked_preview_is_bound_to_page_method_connection_and_time() {
        let book = Reviews::default();
        book.remember("page".into(), "running", "publish", &proposal());
        assert!(book.take("other", "publish", &args()).is_err());
        assert!(book.take("page", "delete", &args()).is_err());
        assert!(
            book.take("page", "publish", &json!({"ticket":TICKET,"extra":1}))
                .is_err()
        );
        let mut proof = book.take("page", "publish", &args()).unwrap();
        assert_eq!(proof.summary, "line one\nline two");
        assert!(!proof.matches("running", "page", "publish", &args()));
        proof.approved = true;
        assert!(proof.matches("running", "page", "publish", &args()));
        assert!(!proof.matches("restarted", "page", "publish", &args()));
        assert!(!proof.matches("running", "page", "publish", &json!({"ticket":"x"})));
        assert!(book.take("page", "publish", &args()).is_err());
        proof.at -= TTL;
        assert!(!proof.matches("running", "page", "publish", &args()));
    }
    #[test]
    fn missing_truncated_forged_duplicate_and_evicted_summaries_cannot_be_confirmed() {
        let book = Reviews::default();
        for lines in [
            json!([]),
            json!([1]),
            json!(["x".repeat(181)]),
            json!(["a\nb"]),
            json!([TICKET]),
            json!(vec!["line"; 41]),
        ] {
            let mut v = proposal();
            v["summary"] = lines;
            book.remember("page".into(), "running", "publish", &v);
            assert!(book.take("page", "publish", &args()).is_err())
        }
        for _ in 0..2 {
            book.remember("page".into(), "running", "publish", &proposal())
        }
        assert!(book.take("page", "publish", &args()).is_err());
        for index in 0..=KEEP {
            book.remember(index.to_string(), "running", "publish", &proposal())
        }
        assert!(book.take("0", "publish", &args()).is_err());
        assert!(book.take(&KEEP.to_string(), "publish", &args()).is_ok());
    }
}
