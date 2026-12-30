//! A visible entry acknowledges exactly the rows it drew. An empty report
//! withdraws this entry, without affecting any other window. The first
//! acknowledgement releases admission. Once lost it can never be renewed.
use super::{Endpoint, Key, Service, State};
use rmt_protocol::tasks::{AdmissionReceipt, AdmissionState, TaskHandle};
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const FIRST: Duration = Duration::from_secs(3);
const FRESH: Duration = Duration::from_secs(2);

struct Entry {
    key: Key,
    phase: Phase,
}

enum Phase {
    Waiting(Instant),
    Visible(HashMap<String, Instant>),
    Lost,
}

#[derive(Default)]
pub(in crate::host::tasks) struct Indicators(HashMap<String, Entry>);

impl Indicators {
    pub(super) fn expect(&mut self, id: String, key: Key) {
        self.0.insert(
            id,
            Entry {
                key,
                phase: Phase::Waiting(Instant::now() + FIRST),
            },
        );
    }

    pub(in crate::host::tasks) fn remove(&mut self, id: &str) {
        self.0.remove(id);
    }

    pub(in crate::host::tasks) fn watching(&self) -> bool {
        !self.0.is_empty()
    }

    pub(in crate::host::tasks) fn waiting(&self, id: &str) -> bool {
        self.0
            .get(id)
            .is_some_and(|e| matches!(e.phase, Phase::Waiting(_)))
    }

    pub(super) fn lost(&self, id: &str) -> bool {
        self.0
            .get(id)
            .is_some_and(|e| matches!(e.phase, Phase::Lost))
    }
}

impl Service {
    pub(in crate::host::tasks) fn unmonitored(&mut self) {
        let waiting: Vec<_> = self.admissions.indicators.0.keys().cloned().collect();
        for id in waiting {
            self.reject_before_start(&id);
        }
    }

    #[cfg(any(windows, test))]
    pub(in crate::host::tasks) fn shown(&mut self, surface: &str, ids: &[&str], now: Instant) {
        self.observe(Some((surface, ids)), now)
    }

    pub(in crate::host::tasks) fn check_indicators(&mut self, now: Instant) {
        self.observe(None, now)
    }

    fn observe(&mut self, proof: Option<(&str, &[&str])>, now: Instant) {
        let mut first = Vec::new();
        let mut refused = Vec::new();
        let mut lost = Vec::new();
        for (id, entry) in &mut self.admissions.indicators.0 {
            // Expiry wins over a delayed response, including after a frozen UI.
            match &mut entry.phase {
                Phase::Waiting(until) if *until <= now => {
                    refused.push(id.clone());
                    continue;
                }
                Phase::Waiting(_) => {
                    let Some((surface, ids)) = proof else {
                        continue;
                    };
                    if !ids.contains(&id.as_str()) {
                        continue;
                    }
                    entry.phase =
                        Phase::Visible(HashMap::from([(surface.to_owned(), now + FRESH)]));
                    first.push(id.clone());
                    continue;
                }
                Phase::Visible(windows) => {
                    windows.retain(|_, until| *until > now);
                    if !windows.is_empty()
                        && let Some((surface, ids)) = proof
                    {
                        if ids.contains(&id.as_str()) {
                            windows.insert(surface.to_owned(), now + FRESH);
                        } else {
                            windows.remove(surface);
                        }
                    }
                    if !windows.is_empty() {
                        continue;
                    }
                    entry.phase = Phase::Lost;
                }
                Phase::Lost => {}
            }
            lost.push(id.clone());
        }
        for id in first {
            let key = &self.admissions.indicators.0[&id].key;
            let live = &self.admissions.live[key];
            let (Endpoint::Native(channel), TaskHandle::Admission(request)) =
                (&live.endpoint, &key.wire)
            else {
                unreachable!()
            };
            if channel.can_admit() {
                let confirmation = AdmissionReceipt {
                    request: *request,
                    status: AdmissionState::Active { task_id: id },
                };
                channel.reply(json!({"taskAdmission":confirmation}));
            } else {
                self.reject_before_start(&id);
            }
        }
        for id in refused {
            self.reject_before_start(&id);
        }
        for id in lost {
            // Use the ordinary priority stop route. If the writer cannot
            // accept it yet the next tick retries, never granting a restart.
            let _ = self.request_stop(&id);
        }
    }

    pub(in crate::host::tasks) fn reject_before_start(&mut self, id: &str) {
        let Some(entry) = self.admissions.indicators.0.remove(id) else {
            return;
        };
        let Some(mut task) = self.current(&entry.key).cloned() else {
            return;
        };
        let live = &self.admissions.live[&entry.key];
        if let (Endpoint::Native(channel), TaskHandle::Admission(request)) =
            (&live.endpoint, &entry.key.wire)
        {
            let receipt = AdmissionReceipt {
                request: *request,
                status: AdmissionState::Rejected,
            };
            channel.reply(json!({"taskAdmission":receipt}));
        }
        task.state = State::Stopped;
        task.result = "等待持续提示时已取消或超时，任务未开始。".into();
        let _ = self.advance(&entry.key, task, None);
    }
}
