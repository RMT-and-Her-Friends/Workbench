//! Each preview belongs to the receiving connection, caller page and request.
//! It can produce a change to the working copy once. Only macro.put can save.
mod ledger;
use super::{editor::Editor, *};
use crate::native::services::Services;
use crate::{
    host::{self, Proxy, Request},
    macro_engine::Repair,
    macros::{Manager, library},
    mcp::Registry,
};
use ledger::Desk;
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
            review.context(),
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
        match review.purpose() {
            Purpose::Edit
                if matches!(review.context()["mode"].as_str(), Some("draft" | "edit")) =>
            {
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

    fn check_binding(
        &self,
        review: &Review,
        binding: &Binding,
        adopting: bool,
    ) -> Result<Option<Editor>, String> {
        match binding {
            Binding::None => Ok(None),
            Binding::Editor { working, stamp } => {
                let editor = self.editor(review, working, adopting)?;
                require(&editor.stamp() == stamp, STALE)?;
                Ok(Some(editor))
            }
            Binding::Failure(failure, _) => {
                failure.check()?;
                Ok(None)
            }
        }
    }
}
enum Source {
    Local(String),
    External(String),
}
struct Draft {
    review: Review,
    binding: Binding,
    advisor: Source,
}

struct Call<'a> {
    env: &'a Environment,
    services: Option<Services>,
    stop: &'a Arc<AtomicBool>,
}
impl Call<'_> {
    fn current(&self, proposal: &Proposal, adopting: bool) -> Result<Option<Editor>, String> {
        match &proposal.advisor {
            Source::Local(selection) => require(
                local::current(
                    proposal.review.purpose(),
                    &self.env.registry.assistants(),
                    selection,
                ),
                STALE,
            )?,
            Source::External(selection) => {
                external::select(
                    self.services,
                    proposal.review.purpose(),
                    selection,
                    self.stop,
                )?;
            }
        }
        self.env
            .check_binding(&proposal.review, &proposal.binding, adopting)
    }
    fn prepare(
        &self,
        key: Key,
        mut params: Value,
        repair: Option<Failure>,
        remote: bool,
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

        let review = Review::read(purpose, params["context"].take(), images, self.stop)?;
        let binding = self.env.bind(&review, &params, repair)?;
        let id = params["provider"].as_str().ok_or(INVALID)?.to_owned();
        if !remote {
            let answer = local::suggest(&review, self.env.registry.assistants(), &id, self.stop)?;
            return self.finish(
                key,
                Draft {
                    review,
                    binding,
                    advisor: Source::Local(id),
                },
                answer,
            );
        }
        let (_, choice) = external::select(self.services, purpose, &id, self.stop)?;
        let summary = choice.summary(&review)?;
        let data = Draft {
            review,
            binding,
            advisor: Source::External(id),
        };
        let ticket = Desk::stage(&self.env.desk, key, data, self.stop.clone())?;
        Ok(json!({"review":{"ticket":ticket,"summary":summary}}))
    }

    fn send(&self, key: Key, draft: Draft) -> Result<Value, String> {
        let Source::External(id) = &draft.advisor else {
            return Err(STALE.into());
        };
        let selected = external::select(self.services, draft.review.purpose(), id, self.stop)?;
        self.env
            .check_binding(&draft.review, &draft.binding, false)?;
        let answer = external::suggest(selected, &draft.review, &key.1, self.stop)?;
        self.finish(key, draft, answer)
    }
    fn finish(&self, key: Key, draft: Draft, answer: Value) -> Result<Value, String> {
        let Draft {
            mut review,
            binding,
            advisor,
        } = draft;
        let purpose = review.purpose();
        // The ledger has no need for images, recording details or locators.
        review.discard_disclosed();
        let proposal = Proposal {
            review,
            answer,
            advisor,
            binding,
            cancelled: self.stop.clone(),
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
            let changes = proposal.review.select(&proposal.answer, &json!(all))?;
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
            self.env
                .desk
                .lock()
                .map_err(|_| STALE)?
                .publish(key, proposal)?;
        }
        Ok(reply)
    }

    fn adopt(&self, proposal: Proposal, selected: &Value) -> Result<Value, String> {
        let editor = self.current(&proposal, true)?;
        let chosen = proposal.review.select(&proposal.answer, selected)?;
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
    advisor: Source,
    binding: Binding,
    cancelled: Arc<AtomicBool>,
    // Stable between preview and adoption. The one-use ticket never enters the document.
    node_seed: String,
    ticket: String,
    at: Instant,
}
impl Proposal {
    fn edit_selection(&self) -> Vec<usize> {
        let count = if self.review.context()["mode"] == "draft" {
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
        services: Option<Services>,
        stop: Arc<AtomicBool>,
        macros: &Manager,
    ) -> Result<Option<Value>, String> {
        self.idle();
        let params = request.params.take();
        let scope = scope.ok_or(STALE)?;
        let (key, draft) = if matches!(operation, Operation::Send) {
            require(fields(&params, &["ticket"]), INVALID)?;
            let (key, draft) = self
                .environment
                .desk
                .lock()
                .map_err(|_| STALE)?
                .begin(&scope, params["ticket"].as_str().ok_or(STALE)?)?;
            (key, Some(draft))
        } else {
            let id = params["id"]
                .as_str()
                .filter(|s| crate::valid_id(s))
                .ok_or(INVALID)?
                .to_owned();
            ((scope, id), None)
        };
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
                .cancel(&key);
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
                    !self.jobs.iter().any(|j| j.key == key) && !desk.occupied(&key),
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
                    let call = Call {
                        env: &env,
                        services,
                        stop: &flag,
                    };
                    let answer = match operation {
                        Operation::Options => {
                            let purpose = purpose(&params)?;
                            json!({"plugins":local::options(purpose,&env.registry.assistants())})
                        }
                        Operation::External => {
                            external::options(services, purpose(&params)?, &flag)?
                        }
                        Operation::Suggest => call.prepare(task, params, repair, false)?,
                        Operation::Prepare => call.prepare(task, params, repair, true)?,
                        Operation::Send => call.send(task, draft.ok_or(STALE)?)?,
                        Operation::Adopt => {
                            call.adopt(proposal.ok_or(STALE)?, &params["selection"])?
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
            advisor: Source::Local("current".into()),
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
