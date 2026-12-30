//! Each preview belongs to the receiving connection, caller page and request.
//! It can produce a change to the working copy once. Only macro.put can save.
use super::{editor::Editor, *};
use crate::{
    host::{self, Proxy, Request},
    macro_engine::Repair,
    macros::{Manager, library},
    mcp::Registry,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
const STALE: &str = "本次辅助预览已过期或来源已变化，请重新核对。";
const CANCELLED: &str = "已取消。";
const BUSY: &str = "正在处理其他辅助请求，请稍后重试。";
const LIMIT: usize = 8;
const LIFE: Duration = Duration::from_secs(10 * 60);

type Key = (String, String);
struct Failure {
    live: Weak<Repair>,
    ticket: String,
}
impl Failure {
    fn check(&self) -> Result<(), String> {
        require(
            self.live
                .upgrade()
                .is_some_and(|r| r.reviewing(&self.ticket)),
            STALE,
        )
    }
}

enum Binding {
    None,
    Editor { working: Value, stamp: String },
    Failure(Failure, locator::Locators),
}

#[derive(Clone)]
struct Environment {
    root: PathBuf,
    registry: Arc<Registry>,
    desk: Arc<Mutex<Desk>>,
}
impl Environment {
    fn editor(&self, review: &Review, working: &Value, adopting: bool) -> Result<Editor, String> {
        let item = library::assistance_item(&self.root, working, adopting)?;
        Editor::bind(
            &review.context,
            working,
            &item,
            &self.registry.action_specs()?,
        )
    }

    fn bind(
        &self,
        review: &Review,
        params: &Value,
        repair: Option<Failure>,
    ) -> Result<Binding, String> {
        match review.purpose {
            Purpose::Edit if matches!(review.context["mode"].as_str(), Some("draft" | "edit")) => {
                let working = params["working"].clone();
                let editor = self.editor(review, &working, false)?;
                Ok(Binding::Editor {
                    working,
                    stamp: editor.stamp(),
                })
            }
            Purpose::Repair => {
                let failure = repair.ok_or(STALE)?;
                failure.check()?;
                Ok(Binding::Failure(
                    failure,
                    locator::Locators::bind(review, &params["selectors"])?,
                ))
            }
            _ => Ok(Binding::None),
        }
    }

    fn current(&self, proposal: &Proposal, adopting: bool) -> Result<Option<Editor>, String> {
        require(
            proposal
                .review
                .purpose
                .current(&self.registry.assistants(), &proposal.advisor),
            STALE,
        )?;
        match &proposal.binding {
            Binding::None => Ok(None),
            Binding::Editor { working, stamp } => {
                let editor = self.editor(&proposal.review, working, adopting)?;
                require(&editor.stamp() == stamp, STALE)?;
                Ok(Some(editor))
            }
            Binding::Failure(failure, _) => {
                failure.check()?;
                Ok(None)
            }
        }
    }

    fn suggest(
        &self,
        key: Key,
        mut params: Value,
        repair: Option<Failure>,
        stop: &Arc<AtomicBool>,
    ) -> Result<Value, String> {
        let purpose = purpose(&params)?;
        let images = match purpose {
            Purpose::Edit => {
                require(
                    fields(
                        &params,
                        &["purpose", "id", "provider", "context", "working"],
                    ),
                    INVALID,
                )?;
                vec![]
            }
            Purpose::Organize => {
                require(
                    fields(&params, &["purpose", "id", "provider", "context", "frames"]),
                    INVALID,
                )?;
                match params["frames"].take() {
                    Value::Null => vec![],
                    Value::Array(frames) => frames,
                    _ => return Err(INVALID.into()),
                }
            }
            Purpose::Repair => {
                require(
                    fields(
                        &params,
                        &[
                            "purpose",
                            "id",
                            "provider",
                            "context",
                            "runId",
                            "failureTicket",
                            "image",
                            "selectors",
                        ],
                    ),
                    INVALID,
                )?;
                match params["image"].take() {
                    Value::Null => vec![],
                    v => vec![v],
                }
            }
        };
        let mut review = Review::read(purpose, params["context"].take(), images, stop)?;
        let binding = self.bind(&review, &params, repair)?;
        let advisor = params["provider"].as_str().ok_or(INVALID)?.to_string();
        let answer = review.local(self.registry.assistants(), &advisor, stop)?;
        // The ledger has no need for images, recording details or locators.
        review.images.clear();
        if purpose != Purpose::Edit {
            review.context = Value::Null;
        }
        let proposal = Proposal {
            review,
            answer,
            advisor,
            binding,
            cancelled: stop.clone(),
            node_seed: rmt_runtime::storage::unique(),
            ticket: rmt_runtime::token().map_err(|_| BUSY)?,
            at: Instant::now(),
        };
        let editor = self.current(&proposal, false)?;
        let mut reply = json!({"summary":proposal.answer["summary"]});
        let can_adopt = if let Some(editor) = editor {
            let all = proposal.edit_selection();
            if all.is_empty() {
                return Ok(reply);
            }
            let changes = proposal.review.adopt(&proposal.answer, &json!(all))?;
            reply["plan"] = editor.apply(&changes, &proposal.node_seed)?;
            reply["selection"] = json!(all);
            true
        } else if purpose != Purpose::Edit {
            reply["suggestions"] = proposal.answer["suggestions"].clone();
            reply["suggestions"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        } else {
            false
        };
        if can_adopt {
            reply["ticket"] = json!(proposal.ticket);
            self.desk
                .lock()
                .map_err(|_| STALE)?
                .publish(key, proposal)?;
        }
        Ok(reply)
    }

    fn adopt(&self, proposal: Proposal, selected: &Value) -> Result<Value, String> {
        let editor = self.current(&proposal, true)?;
        let chosen = proposal.review.adopt(&proposal.answer, selected)?;
        if let Some(editor) = editor {
            return editor.apply(&chosen, &proposal.node_seed);
        }
        if let Binding::Failure(_, locators) = &proposal.binding {
            return locators.apply(&chosen);
        }
        Ok(chosen)
    }
}

struct Proposal {
    review: Review,
    answer: Value,
    advisor: String,
    binding: Binding,
    cancelled: Arc<AtomicBool>,
    // Stable between preview and adoption. The one-use ticket never enters the document.
    node_seed: String,
    ticket: String,
    at: Instant,
}
impl Proposal {
    fn edit_selection(&self) -> Vec<usize> {
        let count = if self.review.context["mode"] == "draft" {
            usize::from(
                self.answer["steps"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()),
            )
        } else {
            self.answer["changes"].as_array().map_or(0, Vec::len)
        };
        (1..=count).collect()
    }
}

#[derive(Default)]
struct Desk(BTreeMap<Key, Proposal>);
impl Desk {
    fn sweep(&mut self) {
        self.0
            .retain(|_, p| p.at.elapsed() < LIFE && !p.cancelled.load(Ordering::Acquire));
    }
    fn publish(&mut self, key: Key, proposal: Proposal) -> Result<(), String> {
        require(!proposal.cancelled.load(Ordering::Acquire), CANCELLED)?;
        self.sweep();
        require(!self.0.contains_key(&key), STALE)?;
        if self.0.len() >= LIMIT {
            let oldest = self
                .0
                .iter()
                .min_by_key(|(_, p)| p.at)
                .map(|(k, _)| k.clone())
                .ok_or(BUSY)?;
            self.0.remove(&oldest);
        }
        self.0.insert(key, proposal);
        Ok(())
    }
    fn take(&mut self, key: &Key, ticket: &str) -> Result<Proposal, String> {
        self.sweep();
        require(self.0.get(key).is_some_and(|p| p.ticket == ticket), STALE)?;
        self.0.remove(key).ok_or_else(|| STALE.into())
    }
}

fn purpose(params: &Value) -> Result<Purpose, String> {
    serde_json::from_value(params["purpose"].clone()).map_err(|_| INVALID.into())
}

struct Job {
    key: Key,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}
pub(crate) struct Advisors {
    environment: Environment,
    jobs: Vec<Job>,
}
impl Advisors {
    pub fn new(root: &Path, registry: Arc<Registry>) -> Self {
        Self {
            environment: Environment {
                root: root.into(),
                registry,
                desk: Default::default(),
            },
            jobs: vec![],
        }
    }
    pub fn idle(&mut self) -> bool {
        self.jobs.retain(|j| !j.thread.is_finished());
        if let Ok(mut desk) = self.environment.desk.lock() {
            desk.sweep();
        }
        self.jobs.is_empty()
    }
    pub fn dispatch(
        &mut self,
        operation: Operation,
        request: &mut Request,
        scope: Option<String>,
        stop: Arc<AtomicBool>,
        macros: &Manager,
    ) -> Result<Option<Value>, String> {
        self.idle();
        let params = request.params.take();
        let scope = scope.ok_or(STALE)?;
        let id = params["id"]
            .as_str()
            .filter(|s| crate::valid_id(s))
            .ok_or(INVALID)?
            .to_owned();
        let key = (scope, id);
        if matches!(operation, Operation::Cancel) {
            for job in &self.jobs {
                if job.key == key {
                    job.stop.store(true, Ordering::Release);
                }
            }
            self.environment
                .desk
                .lock()
                .map_err(|_| STALE)?
                .0
                .remove(&key);
            return Ok(Some(Value::Null));
        }
        require(self.jobs.len() < LIMIT, BUSY)?;
        let mut proposal = None;
        {
            let mut desk = self.environment.desk.lock().map_err(|_| STALE)?;
            if matches!(operation, Operation::Adopt) {
                proposal = Some(desk.take(&key, params["ticket"].as_str().ok_or(STALE)?)?);
            } else {
                require(
                    !self.jobs.iter().any(|j| j.key == key) && !desk.0.contains_key(&key),
                    BUSY,
                )?;
            }
        }
        let repair = if params.get("runId").is_some() {
            let live = macros
                .pending_repair(params["runId"].as_str().ok_or(STALE)?)
                .ok_or(STALE)?;
            let failure = Failure {
                live,
                ticket: params["failureTicket"].as_str().ok_or(STALE)?.into(),
            };
            failure.check()?;
            Some(failure)
        } else {
            None
        };
        let task = key.clone();
        let flag = stop.clone();
        let origin = request.epoch.clone();
        let nonce = request.id;
        let env = self.environment.clone();
        let worker = thread::Builder::new()
            .name("macro-advisor".into())
            .spawn(move || {
                let result = (|| {
                    require(!flag.load(Ordering::Acquire), CANCELLED)?;
                    let answer = match operation {
                        Operation::Options => {
                            let purpose = purpose(&params)?;
                            json!({"plugins":purpose.options(&env.registry.assistants())})
                        }
                        Operation::Suggest => env.suggest(task, params, repair, &flag)?,
                        Operation::Adopt => {
                            env.adopt(proposal.ok_or(STALE)?, &params["selection"])?
                        }
                        #[cfg(windows)]
                        Operation::Capture => {
                            let failure = repair.ok_or(STALE)?;
                            failure.check()?;
                            let image = scene::capture(&env.registry, &params, &flag)?;
                            failure.check()?;
                            json!(image)
                        }
                        Operation::Cancel => unreachable!(),
                    };
                    require(!flag.load(Ordering::Acquire), CANCELLED)?;
                    Ok(answer)
                })();
                host::reply(&Proxy, &origin, nonce, result);
            })
            .map_err(|_| BUSY)?;
        self.jobs.push(Job {
            key,
            stop,
            thread: worker,
        });
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(now: Instant) -> Proposal {
        let review = Review::new(
            Purpose::Repair,
            json!({"error":"失败","scope":"desktop","methods":[{"type":"text"}],"candidates":[]}),
            vec![],
        )
        .unwrap();
        Proposal {
            review,
            answer: json!({"summary":"仅预览","suggestions":[{"text":"确定","reason":"可见"}]}),
            advisor: "current".into(),
            binding: Binding::None,
            cancelled: Arc::new(AtomicBool::new(false)),
            node_seed: "node".into(),
            ticket: "ticket".into(),
            at: now,
        }
    }
    #[test]
    fn only_the_originating_page_can_consume_a_live_preview_once() {
        let mut desk = Desk::default();
        let key = ("page".into(), "job".into());
        let other = ("other".into(), "job".into());
        let now = Instant::now();
        desk.publish(key.clone(), sample(now)).unwrap();
        assert!(desk.take(&other, "ticket").is_err());
        assert!(desk.take(&key, "different").is_err());
        assert!(desk.take(&key, "ticket").is_ok());
        assert!(desk.take(&key, "ticket").is_err());
        let stopped = sample(now);
        stopped.cancelled.store(true, Ordering::Release);
        assert!(desk.publish(key.clone(), stopped).is_err());
        assert!(desk.take(&key, "ticket").is_err());
        let lost = sample(now);
        let flag = lost.cancelled.clone();
        desk.publish(key.clone(), lost).unwrap();
        flag.store(true, Ordering::Release);
        assert!(desk.take(&key, "ticket").is_err());
        desk.publish(key.clone(), sample(now - LIFE)).unwrap();
        assert!(desk.take(&key, "ticket").is_err());
    }
}
