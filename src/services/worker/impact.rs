//! Recovery always targets the process that owns the reviewed connection.
//! Acknowledgements come from the host ledger. Local handles and request
//! payloads never cross into the recovery UI.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(PartialEq)]
struct Member {
    slot: Slot,
    instance: String,
    rejected: bool,
    frozen: bool,
    tasks: BTreeMap<String, String>,
    calls: BTreeSet<(u64, bool)>,
    tools: BTreeSet<u64>,
}

#[derive(PartialEq)]
pub(in crate::services) struct Impact(Vec<Member>);

impl Impact {
    pub(super) fn tasks(runs: &BTreeMap<String, String>) -> Value {
        Value::Array(
            runs.iter()
                .map(|(id, name)| json!({"id":id,"name":name}))
                .collect(),
        )
    }

    pub(in crate::services) fn forced(&self) -> bool {
        self.0.iter().any(|m| m.frozen)
    }

    pub(in crate::services) fn idle(&self) -> bool {
        self.0
            .iter()
            .all(|m| m.tasks.is_empty() && m.calls.is_empty() && m.tools.is_empty())
    }

    pub(in crate::services) fn describe(&self) -> Value {
        Value::Array(
            self.0
                .iter()
                .map(|m| {
                    json!({
                        "service":m.slot.service,"version":m.slot.major,"instance":m.instance,
                        "rejected":m.rejected,"unresponsive":m.frozen,"calls":m.calls.len()+m.tools.len(),
                        "tasks":Self::tasks(&m.tasks)
                    })
                })
                .collect(),
        )
    }
}

impl Worker {
    pub(in crate::services) fn members(&self) -> Vec<Slot> {
        self.supervisor
            .members()
            .map(|c| c.provider.slot())
            .collect()
    }
    pub(in crate::services) fn rejected(&self) -> bool {
        !self.live() && self.connection.monitor.rejection().is_some()
    }
    pub(in crate::services) fn impact(&self) -> Option<Impact> {
        self.review_group(Some)
    }

    pub(in crate::services) fn stop_reviewed(&self, previous: &Impact) -> bool {
        self.review_group(|now| {
            if &now != previous {
                return None;
            }
            self.stop();
            Some(())
        })
        .is_some()
    }

    // Acquire in channel name order. Do not wait for any process, task
    // ledger or client while locked. stop() only fences and wakes dispatch.
    fn review_group<T>(&self, review: impl FnOnce(Impact) -> Option<T>) -> Option<T> {
        let group = self
            .supervisor
            .members()
            .map(|c| {
                (
                    c,
                    c.controls.runs.lock().unwrap(),
                    c.pending.lock().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        let mut members = vec![];
        for (c, runs, flights) in &group {
            let rejected = c.monitor.rejection().is_some();
            if !c.phase.online() && !rejected {
                return None;
            }
            members.push(Member {
                slot: c.provider.slot(),
                instance: c.monitor.instance.clone(),
                rejected,
                frozen: !rejected && c.monitor.frozen(),
                tasks: runs.active.clone(),
                tools: runs.tools.clone(),
                calls: flights
                    .iter()
                    .filter(|(_, f)| !matches!(f.dest, Destination::Internal(_)))
                    .map(|(id, f)| (*id, f.sent))
                    .collect(),
            });
        }
        review(Impact(members))
    }
}
