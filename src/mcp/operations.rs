//! One writer per data home. Publish the intent before any external write,
//! release the lock during the call, then settle that exact attempt. A crash
//! can leave an unresolved intent, never a fresh opportunity to dispatch.
#[cfg(test)]
mod tests;
use crate::domain::{
    AttemptReceipt, AttemptState, CallError, DispatchEvidence, OperationAttempt, OperationReceipt,
};
use crate::{plugins, tool_grants::Source};
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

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
    plugins::digest(&serde_json::to_vec(data).expect("serializable tool binding"))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    owner: String,
    request: String,
    receipt: OperationReceipt,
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

fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, &'static str> {
    match storage::read(path, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.code == "notFound" => Ok(None),
        _ => Err(UNAVAILABLE),
    }
}

impl Bucket {
    fn open(path: &Path) -> Result<Self, &'static str> {
        let Some(bytes) = read(path, 1024 * 1024)? else {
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
                !seen.insert(id) || !r.receipt.well_formed() || r.receipt.attempts.len() > ATTEMPTS
            })
        {
            return Err(UNAVAILABLE);
        }
        Ok(data)
    }

    fn save(&self, path: &Path) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(self).map_err(|_| UNAVAILABLE)?;
        if bytes.len() > 1024 * 1024 {
            return Err(UNAVAILABLE);
        }
        storage::write(path, &bytes).map_err(|_| UNAVAILABLE)
    }

    // Compact expired/evicted records to opaque IDs before removing them.
    // A truncated, unreadable or full spent-ID file closes this shard.
    fn reserve(
        &mut self,
        path: &Path,
        active: &HashSet<String>,
        id: &str,
        time: u64,
    ) -> Result<(), &'static str> {
        const MAX_SPENT: usize = 16 * 1024 * 1024;
        let spent_path = path.with_extension("spent");
        let mut spent = read(&spent_path, MAX_SPENT)?.unwrap_or_default();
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
            storage::write(&spent_path, &spent).map_err(|_| UNAVAILABLE)?;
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
        let meta = fs::symlink_metadata(&self.root).map_err(|_| UNAVAILABLE)?;
        if !meta.is_dir() || !rmt_local_path::ordinary(&meta) {
            return Err(UNAVAILABLE);
        }
        Ok(self
            .root
            .join(format!("{}.json", &plugins::digest(id.as_bytes())[..2])))
    }

    fn claim(
        &self,
        attempt: &OperationAttempt,
        owner: &str,
        request: &str,
    ) -> Result<(), &'static str> {
        if !attempt.valid() || attempt.number as usize > ATTEMPTS {
            return Err(CONFLICT);
        }
        let mut active = self.active.lock().map_err(|_| UNAVAILABLE)?;
        let id = &attempt.id;
        if active.contains(id) {
            return Err(CONFLICT);
        }
        fs::create_dir_all(&self.root).map_err(|_| UNAVAILABLE)?;
        let path = self.path(id)?;
        let mut bucket = Bucket::open(&path)?;
        let time = now();
        let record = if let Some(record) = bucket.records.iter_mut().find(|r| r.receipt.id == *id) {
            let last = record.receipt.attempts.last().ok_or(UNAVAILABLE)?;
            if record.owner != owner
                || record.request != request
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
            bucket.reserve(&path, &active, id, time)?;
            bucket.records.push_back(Record {
                owner: owner.to_owned(),
                request: request.to_owned(),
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
        bucket.save(&path)?;
        active.insert(id.clone());
        Ok(())
    }

    fn settle(
        &self,
        attempt: &OperationAttempt,
        owner: &str,
        request: &str,
        result: &Result<Value, CallError>,
    ) -> Result<(), &'static str> {
        let mut active = self.active.lock().map_err(|_| UNAVAILABLE)?;
        if !active.contains(&attempt.id) {
            return Err(CONFLICT);
        }
        let path = self.path(&attempt.id)?;
        let mut bucket = Bucket::open(&path)?;
        let last = bucket
            .records
            .iter_mut()
            .find(|r| r.receipt.id == attempt.id && r.owner == owner && r.request == request)
            .and_then(|r| r.receipt.attempts.last_mut())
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
        bucket.save(&path)
    }

    pub fn run(
        &self,
        attempt: &OperationAttempt,
        owner: &str,
        request: &str,
        dispatch: impl FnOnce() -> Result<Value, CallError>,
    ) -> Result<Value, CallError> {
        self.claim(attempt, owner, request)
            .map_err(|e| CallError::Refused(e.into()).before_dispatch())?;
        let result = dispatch();
        if self.settle(attempt, owner, request, &result).is_err() {
            return Err(CallError::Refused(
                "无法保存工具回执，实际效果待核对。".into(),
            ));
        }
        result
    }

    pub fn status(
        &self,
        id: &str,
        owners: &HashSet<String>,
    ) -> Result<OperationReceipt, &'static str> {
        let _active = self.active.lock().map_err(|_| UNAVAILABLE)?;
        let data = Bucket::open(&self.path(id)?)?;
        data.records
            .into_iter()
            .find(|r| r.receipt.id == id && owners.contains(&r.owner) && r.fresh(now()))
            .map(|r| r.receipt)
            .ok_or(MISSING)
    }
}
