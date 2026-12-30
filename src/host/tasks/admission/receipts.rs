//! A producer numbers its admission requests on one connection. Completion
//! keeps the mapping even when the display history rotates. Eviction removes
//! the ability to query details, never the high-water mark.
use super::{Endpoint, Key, Live, Registration, Service, State, Task, TaskChannel};
use rmt_protocol::tasks::{AdmissionReceipt, AdmissionState, TaskHandle};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Book {
    highest: u64,
    ended: BTreeMap<u64, (String, Registration)>,
}

impl Book {
    pub(super) fn finish(&mut self, key: &Key, live: &Live) {
        let TaskHandle::Admission(n) = key.wire else {
            return;
        };
        self.ended
            .insert(n, (live.task.clone(), live.registration.clone()));
        if self.ended.len() > 128 {
            self.ended.pop_first();
        }
    }
}

impl Service {
    pub(in crate::host::tasks) fn registration(
        &mut self,
        key: Key,
        channel: TaskChannel,
        n: u64,
        patch: Value,
    ) {
        self.check_indicators(std::time::Instant::now());
        let status = self
            .register_or_query(key, &channel, n, patch)
            .unwrap_or(AdmissionState::Rejected);
        if let AdmissionState::Active { task_id } = &status
            && self.admissions.indicators.waiting(task_id)
        {
            return;
        }
        let response = AdmissionReceipt { request: n, status };
        channel.reply(json!({"taskAdmission":response}));
    }

    fn register_or_query(
        &mut self,
        key: Key,
        channel: &TaskChannel,
        n: u64,
        patch: Value,
    ) -> Option<AdmissionState> {
        if !channel.open() || patch["activity"] == true {
            return None;
        }
        let query = patch["query"] == true;
        if query == (patch["start"] == true) {
            return None;
        }
        // Consume every new start before validation. A refused request is
        // final as well. Queries cannot consume future sequence numbers.
        let fresh = if query {
            false
        } else {
            let book = self
                .admissions
                .receipts
                .entry(key.producer.clone())
                .or_default();
            let fresh = n > book.highest;
            book.highest = book.highest.max(n);
            fresh
        };
        let from_call = if let Some(call) = patch.get("fromCall") {
            if query {
                return None;
            }
            Some(call.as_u64()?)
        } else {
            None
        };
        let source = patch["source"].as_str()?.to_owned();
        let run = patch["runId"].as_str()?.to_owned();
        let task = if query {
            None
        } else {
            let mut task = serde_json::from_value::<Task>(patch).ok()?;
            if task.state != State::Queued
                || task.name.trim().is_empty()
                || task.kind.trim().is_empty()
                || task.run_id.is_none()
                || !task.can_stop
                || task.can_pause
                || task.can_resume
                || !task.valid_identity()
            {
                return None;
            }
            task.native = true;
            task.external = false;
            Some(task)
        };
        let matches = |expected: &Registration| {
            expected.source == source
                && expected.run == run
                && task
                    .as_ref()
                    .is_none_or(|t| t.registration(from_call) == *expected)
        };
        if let Some(live) = self.admissions.live.get(&key) {
            if !matches(&live.registration) {
                return None;
            }
            let task_id = live.task.clone();
            return Some(
                if self.current(&key)?.state == State::Stopping
                    || self.admissions.indicators.lost(&task_id)
                {
                    AdmissionState::Stopping { task_id }
                } else {
                    AdmissionState::Active { task_id }
                },
            );
        }
        if let Some((id, original)) = self
            .admissions
            .receipts
            .get(&key.producer)
            .and_then(|b| b.ended.get(&n))
        {
            return matches(original).then(|| AdmissionState::Terminal {
                task_id: id.clone(),
            });
        }
        let Some(task) = task else {
            return Some(AdmissionState::Unknown);
        };
        if !fresh || from_call != channel.origin().map(|o| o.call()) {
            return None;
        }
        let id = self
            .admit(key, Endpoint::Native(channel.clone()), task)
            .ok()?;
        Some(AdmissionState::Active { task_id: id })
    }
}
