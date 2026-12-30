//! The host's task ID names one admission. A producer's run ID is a
//! correlation value. Its private connection handle is only for the return
//! path; it never enters task history, a snapshot or a control request.
mod indicator;
mod receipts;
use super::{INVALID, Service, State, Task};
use crate::services::TaskChannel;
use rmt_protocol::tasks::TaskHandle;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Producer {
    Native(String),
    Plugin(String),
    View(String, Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    producer: Producer,
    wire: TaskHandle,
}

impl Producer {
    pub fn address(self, wire: TaskHandle) -> Key {
        Key {
            producer: self,
            wire,
        }
    }

    pub fn key(&self, wire: &str) -> Key {
        Key {
            producer: self.clone(),
            wire: TaskHandle::Report(wire.into()),
        }
    }
}

pub(super) enum Endpoint {
    Native(TaskChannel),
    Plugin(tokio::sync::mpsc::WeakSender<Value>),
    View,
}

#[derive(Clone, PartialEq)]
struct Registration {
    source: String,
    run: String,
    digest: [u8; 32],
    from_call: Option<u64>,
}

struct Live {
    task: String,
    endpoint: Endpoint,
    sequence: u64,
    registration: Registration,
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Endpoint::Native(channel) = &self.endpoint {
            channel.release(&self.task);
        }
    }
}

#[derive(Default)]
pub(super) struct Admissions {
    pub(super) indicators: indicator::Indicators,
    live: HashMap<Key, Live>,
    receipts: HashMap<Producer, receipts::Book>,
}

impl Admissions {
    pub(super) fn origin(&self, id: &str) -> Option<crate::services::TaskOrigin> {
        let live = self.live.values().find(|l| l.task == id)?;
        let Endpoint::Native(channel) = &live.endpoint else {
            return None;
        };
        if !channel.open() {
            return None;
        }
        channel.origin().cloned()
    }
    pub fn release_views(&mut self) {
        self.live
            .retain(|key, _| !matches!(key.producer, Producer::View(..)));
    }

    // A control request is addressed exclusively by the public admission.
    // No resolution from a provider name, a display row, or a local ID.
    pub fn dispatch(&self, id: &str, action: &str) -> Result<bool, String> {
        let (key, live) = self
            .live
            .iter()
            .find(|(_, v)| v.task == id)
            .ok_or(INVALID)?;
        match &live.endpoint {
            Endpoint::Native(channel) => {
                channel.dispatch(&key.wire, action).map_err(|_| INVALID)?
            }
            Endpoint::Plugin(tx) => tx
                .upgrade()
                .ok_or(INVALID)?
                .try_send(json!({"id":key.wire,"action":action}))
                .map_err(|_| INVALID)?,
            Endpoint::View => return Ok(false),
        }
        Ok(true)
    }
}

impl Task {
    fn registration(&self, from_call: Option<u64>) -> Registration {
        let bytes = serde_json::to_vec(self).expect("serializable task");
        Registration {
            source: self.source.clone(),
            run: self.run().into(),
            digest: Sha256::digest(bytes).into(),
            from_call,
        }
    }

    pub(super) fn run(&self) -> &str {
        // Historical rows from before admission IDs are display-only.
        self.run_id.as_deref().unwrap_or(&self.id)
    }

    fn identify(&mut self) -> Result<(), String> {
        if !self.valid_identity() {
            return Err(INVALID.into());
        }
        let id = rmt_workbench::token().map_err(|_| INVALID)?;
        let wire = std::mem::replace(&mut self.id, id);
        self.run_id.get_or_insert(wire);
        Ok(())
    }
}

impl Service {
    pub(super) fn admit(
        &mut self,
        key: Key,
        endpoint: Endpoint,
        mut task: Task,
    ) -> Result<String, String> {
        match &endpoint {
            Endpoint::Native(channel) if !channel.open() => return Err(INVALID.into()),
            Endpoint::Plugin(tx) if tx.upgrade().is_none_or(|tx| tx.is_closed()) => {
                return Err(INVALID.into());
            }
            _ => {}
        }
        if task.indicator
            && !(matches!(endpoint, Endpoint::Native(_))
                && matches!(key.wire, TaskHandle::Admission(_)))
        {
            return Err(INVALID.into());
        }
        let from_call = match &endpoint {
            Endpoint::Native(channel) => channel.origin().map(|o| o.call()),
            _ => None,
        };
        let registration = task.registration(from_call);
        if let Some(live) = self.admissions.live.get(&key) {
            return if live.registration == registration {
                Ok(live.task.clone())
            } else {
                Err(INVALID.into())
            };
        }
        task.identify()?;
        let id = task.id.clone();
        let indicator = task.indicator;
        if let Endpoint::Native(channel) = &endpoint {
            task.audience = super::access::Audience::native(channel);
            let name = task.name.clone();
            channel.admit(&id, &name, || self.report("start", task))?;
        } else {
            self.report("start", task)?;
        }
        if indicator {
            self.admissions.indicators.expect(id.clone(), key.clone());
        }
        self.admissions.live.insert(
            key,
            Live {
                task: id.clone(),
                endpoint,
                sequence: 0,
                registration,
            },
        );
        Ok(id)
    }

    pub(super) fn activity(&mut self, mut task: Task) -> Result<(), String> {
        if task.indicator {
            return Err(INVALID.into());
        }
        task.identify()?;
        self.report("activity", task)
    }

    pub(super) fn current(&self, key: &Key) -> Option<&Task> {
        let id = &self.admissions.live.get(key)?.task;
        self.active.iter().find(|t| &t.id == id)
    }

    pub(super) fn advance(
        &mut self,
        key: &Key,
        mut task: Task,
        sequence: Option<u64>,
    ) -> Result<String, String> {
        let live = self.admissions.live.get(key).ok_or(INVALID)?;
        if sequence.is_some_and(|n| n <= live.sequence) {
            return Err(INVALID.into());
        }
        let old = self.current(key).ok_or(INVALID)?;
        let terminal = task.state.terminal();
        if (self.admissions.indicators.waiting(&old.id)
            && !matches!(task.state, State::Error | State::Stopped))
            || (old.state == State::Stopping && !terminal)
            || task.run_id.as_deref().is_some_and(|run| run != old.run())
            || old.native != task.native
            || old.external != task.external
        {
            return Err(INVALID.into());
        }
        let id = old.id.clone();
        task.id.clone_from(&id);
        task.run_id.clone_from(&old.run_id);
        self.report(if terminal { "finish" } else { "update" }, task)?;
        if terminal {
            if let Some(ended) = self.admissions.live.remove(key)
                && let Some(book) = self.admissions.receipts.get_mut(&key.producer)
            {
                book.finish(key, &ended)
            }
        } else if let Some(n) = sequence {
            self.admissions
                .live
                .get_mut(key)
                .expect("same live task")
                .sequence = n;
        }
        Ok(id)
    }

    pub(super) fn disconnect(&mut self, producer: Producer) {
        self.admissions.receipts.remove(&producer);
        let mut closed = Vec::new();
        self.admissions.live.retain(|key, live| {
            if key.producer != producer {
                return true;
            }
            closed.push(live.task.clone());
            false
        });
        for id in closed {
            let Some(mut task) = self.active.iter().find(|t| t.id == id).cloned() else {
                continue;
            };
            task.state = State::Error;
            task.result = if task.native {
                "执行服务已断开，任务中断。"
            } else {
                "插件连接已断开，未收到执行结果。"
            }
            .into();
            let notification = task.native.then(|| super::Interruption {
                provider_activation: task
                    .audience
                    .producer
                    .as_ref()
                    .map(|p| p.activation.clone()),
                id: task.run().into(),
                task_id: id,
                source: task.source.clone(),
            });
            if self.report("finish", task).is_ok()
                && let Some(data) = notification
            {
                self.interrupted.push(data);
            }
        }
    }

    // A local correlation may be ambiguous after replacement or reuse.
    // Never turn an arbitrary matching row into proof of completion.
    pub(super) fn lookup(&self, params: &Value, access: &super::access::Access) -> Value {
        let mut matches = self
            .active
            .iter()
            .chain(self.recent.iter())
            .chain(self.failures.iter())
            .filter(|t| t.native && params["source"] == t.source && access.manages(t))
            .filter(|t| match params.get("taskId") {
                Some(id) => id == &t.id && params.get("id").is_none_or(|run| run == t.run()),
                None => params["id"] == t.run(),
            });
        let Some(t) = matches.next() else {
            return Value::Null;
        };
        if matches.any(|other| other.id != t.id) {
            return Value::Null;
        }
        json!({"taskId":t.id,"state":t.state,"terminal":t.state.terminal(),
               "result":t.result,"ms":t.ms,"timedOut":t.timed_out})
    }
}
