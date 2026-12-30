//! Only the queued command and then its running generation own the stop flag.
//! A late stop cannot overwrite an already settled generation's final event.
use crate::{
    ai::{Command, GenerationEvents},
    domain,
    host::{self, Request},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Default)]
pub struct Inbox {
    live: HashMap<(String, String), Weak<GenerationEvents>>,
}

impl Inbox {
    pub fn dispatch(
        &mut self,
        tx: &mpsc::SyncSender<Command>,
        request: Request,
        repair_owner: Option<String>,
        cancelled: Arc<AtomicBool>,
        skills: Vec<crate::native::skills::Guide>,
    ) -> Option<Result<Value, String>> {
        let job = request.params["id"].as_str().unwrap_or_default();
        self.live.retain(|_, weak| weak.strong_count() > 0);
        let key = (request.epoch.clone(), job.to_owned());
        let existing = self.live.get(&key).and_then(Weak::upgrade);
        let mut stop = None;
        let mut idle = None;
        let mut waiting = None;
        match request.method.as_str() {
            "runtime.idle" => {
                let (probe, check) = mpsc::channel();
                idle = Some(probe);
                waiting = Some(check);
            }
            "ai.generate" if domain::valid_id(job) => {
                if existing.is_some_and(|f| !f.cancelled.load(Ordering::Acquire)) {
                    return Some(Err("该任务已经在运行".into()));
                }
                let events = Arc::new(GenerationEvents::new(&request.epoch, job, |frame| {
                    host::send(&host::Proxy, frame)
                }));
                self.live.insert(key, Arc::downgrade(&events));
                stop = Some(events);
            }
            "ai.stop" => {
                if let Some(events) = existing {
                    let settled = events.stop();
                    return Some(Ok(if settled {
                        json!({"settled":true})
                    } else {
                        Value::Null
                    }));
                }
            }
            _ => {}
        }
        let id = request.id;
        if tx
            .try_send(Command {
                idle,
                cancelled,
                request,
                stop,
                repair_owner,
                skills,
            })
            .is_err()
        {
            return Some(Err("服务繁忙".into()));
        }
        if let Some(check) = waiting {
            thread::spawn(move || {
                let idle = check.recv_timeout(std::time::Duration::from_millis(800)) == Ok(true);
                host::reply(&host::Proxy, "runtime", id, Ok(json!(idle)))
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(epoch: &str, method: &str) -> Request {
        Request {
            epoch: epoch.into(),
            method: method.into(),
            id: 7,
            params: json!({"id":"10000000-0000-4000-8000-000000000001"}),
        }
    }
    #[test]
    fn request_cancellation_is_distinct_from_stopping_a_generation() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut inbox = Inbox::default();
        for method in [
            "ai.generate",
            "ai.complete",
            "ai.editMacro",
            "ai.cancelEditMacro",
            "ai.cancelComplete",
            "ai.cancelRepair",
            "ai.cancelOrganize",
        ] {
            let flag = Arc::new(AtomicBool::new(false));
            assert!(
                inbox
                    .dispatch(&tx, command("page", method), None, flag.clone(), vec![])
                    .is_none()
            );
            let queued = rx.recv().unwrap();
            assert!(!queued.skip_cancelled());
            flag.store(true, Ordering::Release);
            assert_eq!(queued.skip_cancelled(), !method.starts_with("ai.cancel"));
            if method == "ai.generate" {
                assert!(!queued.stop.unwrap().cancelled.load(Ordering::Acquire));
            }
        }
    }

    #[test]
    fn stop_does_not_override_an_already_settled_generation() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut inbox = Inbox::default();
        assert!(
            inbox
                .dispatch(
                    &tx,
                    command("page", "ai.generate"),
                    None,
                    Default::default(),
                    vec![]
                )
                .is_none()
        );
        let events = rx.recv().unwrap().stop.unwrap();
        events.admit(None);
        events.finish(json!({"error":null}), || {});
        assert_eq!(
            inbox
                .dispatch(
                    &tx,
                    command("page", "ai.stop"),
                    None,
                    Default::default(),
                    vec![]
                )
                .unwrap()
                .unwrap(),
            json!({"settled":true})
        );
    }
    #[test]
    fn stop_reaches_only_the_selected_generation_even_when_full() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut inbox = Inbox::default();
        assert!(
            inbox
                .dispatch(
                    &tx,
                    command("a", "ai.generate"),
                    None,
                    Default::default(),
                    vec![]
                )
                .is_none()
        );
        let active = rx.recv().unwrap().stop.unwrap();
        assert!(
            inbox
                .dispatch(
                    &tx,
                    command("b", "ai.generate"),
                    None,
                    Default::default(),
                    vec![]
                )
                .is_none()
        );
        for epoch in ["b", "a"] {
            assert_eq!(
                inbox
                    .dispatch(
                        &tx,
                        command(epoch, "ai.stop"),
                        None,
                        Default::default(),
                        vec![]
                    )
                    .unwrap()
                    .unwrap(),
                Value::Null
            );
            assert_eq!(active.cancelled.load(Ordering::Acquire), epoch == "a");
        }
        assert!(
            rx.recv()
                .unwrap()
                .stop
                .unwrap()
                .cancelled
                .load(Ordering::Acquire)
        );
    }
    #[test]
    fn rejected_enqueue_neither_leaves_a_live_job_nor_starts_an_idle_waiter() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut inbox = Inbox::default();
        assert!(
            inbox
                .dispatch(
                    &tx,
                    command("a", "ai.read"),
                    None,
                    Default::default(),
                    vec![]
                )
                .is_none()
        );
        for op in ["ai.generate", "runtime.idle"] {
            assert!(
                inbox
                    .dispatch(&tx, command("a", op), None, Default::default(), vec![])
                    .unwrap()
                    .is_err()
            );
        }
        drop(rx.recv().unwrap());
        assert!(
            inbox
                .dispatch(
                    &tx,
                    command("a", "ai.generate"),
                    None,
                    Default::default(),
                    vec![]
                )
                .is_none()
        );
        assert!(rx.recv().unwrap().stop.is_some());
    }
}
