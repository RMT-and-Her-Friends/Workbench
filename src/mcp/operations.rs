//! One writer per data home. Publish the intent before any external write,
//! release the lock during the call, then settle that exact attempt. A crash
//! can leave an unresolved intent, never a fresh opportunity to dispatch.
mod store;
#[cfg(test)]
mod tests;
use crate::domain::{
    AttemptReceipt, AttemptState, CallError, DispatchEvidence, OperationAttempt, OperationReceipt,
};
use crate::tool_grants::Source;
use rmt_tool_contract::policy::digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use store::{MAX_SPENT, Shard};

const UNAVAILABLE: &str = "无法核对工具操作记录，请检查数据目录。";
const CONFLICT: &str = "工具操作已登记或条件发生变化，已阻止重复提交。请核对原操作。";
const MISSING: &str = "当前来源无法核对这条工具操作记录。";
const RECENT: usize = 32;
const RETENTION: u64 = 30 * 24 * 60 * 60;
const ATTEMPTS: usize = 128;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// The lookup owner survives reconnect. The request fingerprint additionally
// binds the live handle, authorization revision and exact invocation inputs.
pub(super) fn owner(source: &Source, stamp: &str, spec: &Value) -> String {
    fingerprint(&(
        source,
        stamp,
        &spec["plugin"],
        &spec["server"],
        &spec["definition"],
    ))
}

pub(super) fn fingerprint(data: &impl Serialize) -> String {
    digest(&serde_json::to_vec(data).expect("serializable tool binding"))
}

// The caller's installation, domain and original tool revision are already
// included in owner. Bind the narrower endpoint, tool set and actual inputs
// too. Neither the invocation nor a client-supplied digest can grant access.
pub(super) fn history_key(
    owner: &str,
    scope: &str,
    spec: &Value,
    arguments_digest: &str,
) -> String {
    fingerprint(&(owner, scope, &spec["rawName"], arguments_digest))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Verified {
    Applied,
    Partial,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    owner: String,
    request: String,
    receipt: OperationReceipt,
    // Older receipts, delegated calls and views have no history grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified: Option<Verified>,
}

impl Record {
    fn fresh(&self, time: u64) -> bool {
        self.receipt.attempts.first().is_some_and(|a| {
            time.checked_sub(a.started_at)
                .is_some_and(|age| age < RETENTION)
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bucket {
    version: u8,
    records: VecDeque<Record>,
}

impl Bucket {
    fn begin(path: &Path, create: bool) -> Result<(Shard<'_>, Self), &'static str> {
        let (shard, bytes) = Shard::begin(path, create)?;
        Ok((shard, Self::decode(bytes)?))
    }

    fn decode(bytes: Option<Vec<u8>>) -> Result<Self, &'static str> {
        let Some(bytes) = bytes else {
            return Ok(Self {
                version: 1,
                records: VecDeque::new(),
            });
        };
        let data: Self = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
        let mut seen = HashSet::new();
        if data.version != 1
            || data.records.len() > RECENT
            || data.records.iter().any(|r| {
                let id = &r.receipt.id;
                !seen.insert(id)
                    || !r.receipt.well_formed()
                    || r.receipt.attempts.len() > ATTEMPTS
                    || (r.verified.is_some()
                        && (r.history.is_none()
                            || r.receipt.attempts.last().is_none_or(|a| {
                                a.state == AttemptState::Unresolved
                                    || a.evidence == DispatchEvidence::NotSent
                            })))
            })
        {
            return Err(UNAVAILABLE);
        }
        Ok(data)
    }

    fn save(&self, shard: Shard<'_>) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(self).map_err(|_| UNAVAILABLE)?;
        shard.commit(&bytes)
    }

    // Compact expired/evicted records to opaque IDs before removing them.
    // A truncated, unreadable or full spent-ID file closes this shard.
    fn reserve(
        &mut self,
        shard: &mut Shard<'_>,
        active: &HashSet<String>,
        id: &str,
        time: u64,
    ) -> Result<(), &'static str> {
        let mut spent = shard.archive()?;
        if !spent.len().is_multiple_of(32) {
            return Err(UNAVAILABLE);
        }
        let contains =
            |spent: &[u8], id: &str| spent.as_chunks::<32>().0.iter().any(|k| k == id.as_bytes());
        if contains(&spent, id) {
            return Err(CONFLICT);
        }
        let before = spent.len();
        let mut full = self.records.len() >= RECENT;
        self.records.retain(|r| {
            let prior = &r.receipt.id;
            if active.contains(prior) || (!full && r.fresh(time)) {
                return true;
            }
            full = false;
            if !contains(&spent, prior) {
                spent.extend_from_slice(prior.as_bytes())
            }
            false
        });
        if full || spent.len() > MAX_SPENT {
            return Err(UNAVAILABLE);
        }
        if before != spent.len() {
            shard.replace_archive(spent);
        }
        Ok(())
    }
}

pub(super) struct Ledger {
    root: PathBuf,
    active: Mutex<HashSet<String>>,
}

impl Ledger {
    pub fn new(home: &Path) -> Self {
        Self {
            root: home.join("tool-receipts"),
            active: Mutex::default(),
        }
    }

    fn path(&self, id: &str) -> Result<PathBuf, &'static str> {
        if !OperationAttempt::valid_id(id) {
            return Err(MISSING);
        }
        Ok(self
            .root
            .join(format!("{}.json", &digest(id.as_bytes())[..2])))
    }

    fn claim(
        &self,
        attempt: &OperationAttempt,
        owner: &str,
        request: &str,
        history: Option<&str>,
    ) -> Result<(), &'static str> {
        if !attempt.valid() || attempt.number as usize > ATTEMPTS {
            return Err(CONFLICT);
        }
        let mut active = self.active.lock().map_err(|_| UNAVAILABLE)?;
        let id = &attempt.id;
        if active.contains(id) {
            return Err(CONFLICT);
        }
        let path = self.path(id)?;
        let (mut shard, mut bucket) = Bucket::begin(&path, attempt.number == 1)?;
        let time = now();
        let record = if let Some(record) = bucket.records.iter_mut().find(|r| r.receipt.id == *id) {
            let last = record.receipt.attempts.last().ok_or(UNAVAILABLE)?;
            if record.owner != owner
                || record.request != request
                || record.history.as_deref() != history
                || !record.fresh(time)
                || attempt.number != last.number + 1
                || !last.permits_successor()
            {
                return Err(CONFLICT);
            }
            record
        } else {
            if attempt.number != 1 {
                return Err(CONFLICT);
            }
            bucket.reserve(&mut shard, &active, id, time)?;
            bucket.records.push_back(Record {
                owner: owner.to_owned(),
                request: request.to_owned(),
                history: history.map(str::to_owned),
                verified: None,
                receipt: OperationReceipt {
                    id: id.clone(),
                    attempts: vec![],
                },
            });
            bucket.records.back_mut().unwrap()
        };
        record.receipt.attempts.push(AttemptReceipt {
            number: attempt.number,
            started_at: time,
            state: AttemptState::Unresolved,
            evidence: DispatchEvidence::Unconfirmed,
        });
        bucket.save(shard)?;
        active.insert(id.clone());
        Ok(())
    }

    fn settle(
        &self,
        attempt: &OperationAttempt,
        owner: &str,
        request: &str,
        result: &Result<Value, CallError>,
        verified: Option<Verified>,
    ) -> Result<(), &'static str> {
        let mut active = self.active.lock().map_err(|_| UNAVAILABLE)?;
        if !active.contains(&attempt.id) {
            return Err(CONFLICT);
        }
        let path = self.path(&attempt.id)?;
        let (shard, mut bucket) = Bucket::begin(&path, false)?;
        let record = bucket
            .records
            .iter_mut()
            .find(|r| r.receipt.id == attempt.id && r.owner == owner && r.request == request)
            .ok_or(CONFLICT)?;
        let last = record
            .receipt
            .attempts
            .last_mut()
            .filter(|a| a.state == AttemptState::Unresolved && a.number == attempt.number)
            .ok_or(CONFLICT)?;
        active.remove(&attempt.id);
        (last.state, last.evidence) = match result {
            Ok(_) => (
                AttemptState::Returned,
                DispatchEvidence::Responded { reported: None },
            ),
            Err(e) => {
                let state = if matches!(e.code(), "timeout" | "execution_error") {
                    AttemptState::Failed
                } else {
                    AttemptState::Blocked
                };
                (state, e.evidence())
            }
        };
        record.verified = verified;
        bucket.save(shard)
    }

    pub fn dispatch(
        &self,
        attempt: &OperationAttempt,
        owner: &str,
        request: &str,
        history: Option<&str>,
        dispatch: impl FnOnce() -> Result<Value, CallError>,
        verify: impl FnOnce() -> Option<&'static str>,
    ) -> Result<Value, CallError> {
        self.claim(attempt, owner, request, history)
            .map_err(|e| CallError::Refused(e.into()).before_dispatch())?;
        let result = dispatch();
        // A provider's own report cannot establish a verified effect. Check
        // independently, without holding the ledger lock or retrying the call.
        let verified = if history.is_none()
            || matches!(&result, Err(e) if e.evidence() == DispatchEvidence::NotSent)
        {
            None
        } else {
            match verify() {
                Some("applied") => Some(Verified::Applied),
                Some("partial") => Some(Verified::Partial),
                _ => None,
            }
        };
        if self
            .settle(attempt, owner, request, &result, verified)
            .is_err()
        {
            return Err(CallError::Refused(
                "无法保存工具回执，实际效果待核对。".into(),
            ));
        }
        result
    }

    fn record(&self, id: &str) -> Result<Record, &'static str> {
        let _active = self.active.lock().map_err(|_| UNAVAILABLE)?;
        let path = self.path(id)?;
        let data = Bucket::decode(Shard::inspect(&path)?)?;
        data.records
            .into_iter()
            .find(|r| r.receipt.id == id && r.fresh(now()))
            .ok_or(MISSING)
    }

    pub fn status(
        &self,
        id: &str,
        owners: &HashSet<String>,
    ) -> Result<OperationReceipt, &'static str> {
        let record = self.record(id)?;
        owners
            .contains(&record.owner)
            .then_some(record.receipt)
            .ok_or(MISSING)
    }

    pub fn evidence(
        &self,
        id: &str,
        source: &Source,
        scope: &str,
        binding: &Value,
    ) -> Result<Value, &'static str> {
        let stamp = binding["sourceStamp"].as_str().ok_or(MISSING)?;
        let args = binding["argumentsDigest"].as_str().ok_or(MISSING)?;
        let owner = owner(source, stamp, binding);
        let history = history_key(&owner, scope, binding, args);
        let record = self.record(id)?;
        if record.owner != owner || record.history.as_ref() != Some(&history) {
            return Err(MISSING);
        }
        Ok(json!({"receipt":record.receipt,"verified":record.verified}))
    }
}
