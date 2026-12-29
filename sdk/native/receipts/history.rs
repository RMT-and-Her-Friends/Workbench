//! Compact outcomes expire. Only consumed UUIDs remain after expiry. They
//! cannot identify the object, request, result, time, or recipient.
use super::{Entry, IO, State, now};
use rmt_runtime::storage;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
};

const MAX_RESULTS: usize = 256;
const TTL: u64 = 30 * 24 * 60 * 60;
const LIMIT: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct History {
    version: u8,
    pub pending: Option<Entry>,
    results: VecDeque<Entry>,
}

fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    match storage::read(path, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.code == "notFound" => Ok(None),
        Err(_) => Err(IO.into()),
    }
}

// A v4 operation ID is already random. Partition its 16 bytes by the
// leading byte. A full/corrupt bucket fails closed, never permits reuse.
fn key(id: &str) -> Result<[u8; 16], String> {
    if !crate::domain::valid_id(id) {
        return Err(IO.into());
    }
    u128::from_str_radix(&id.replace('-', ""), 16)
        .map(u128::to_be_bytes)
        .map_err(|_| IO.into())
}
fn bucket(root: &Path, n: u8) -> std::path::PathBuf {
    root.join(format!(".rmt-spent-{n:02x}"))
}
fn spent(root: &Path, n: u8) -> Result<Vec<u8>, String> {
    let data = read(&bucket(root, n), 16 * 1024 * 1024)?.unwrap_or_default();
    if !data.len().is_multiple_of(16) {
        return Err(IO.into());
    }
    Ok(data)
}
pub(super) fn retired(root: &Path, id: &str) -> Result<bool, String> {
    let bytes = key(id)?;
    Ok(spent(root, bytes[0])?.as_chunks::<16>().0.contains(&bytes))
}
fn retire(root: &Path, ids: Vec<String>) -> Result<(), String> {
    let mut groups = BTreeMap::<u8, BTreeSet<[u8; 16]>>::new();
    for id in ids {
        let bytes = key(&id)?;
        groups.entry(bytes[0]).or_default().insert(bytes);
    }
    for (n, mut additions) in groups {
        let mut raw = spent(root, n)?;
        for old in raw.as_chunks::<16>().0 {
            additions.remove(old);
        }
        if additions.is_empty() {
            continue;
        }
        for item in additions {
            raw.extend_from_slice(&item);
        }
        if raw.len() > 16 * 1024 * 1024 {
            return Err(IO.into());
        }
        storage::write(&bucket(root, n), &raw).map_err(|_| IO)?;
    }
    Ok(())
}

impl History {
    pub fn load(root: &Path) -> Result<Self, String> {
        let Some(bytes) = read(&root.join("write-receipts.json"), LIMIT)? else {
            return Ok(Self {
                version: 1,
                pending: None,
                results: VecDeque::new(),
            });
        };
        let log: Self = serde_json::from_slice(&bytes).map_err(|_| IO)?;
        let mut ids = BTreeSet::new();
        if log.version != 1
            || log.results.len() > MAX_RESULTS
            || log.results.iter().chain(log.pending.iter()).any(|e| {
                !crate::domain::valid_id(&e.id)
                    || !ids.insert(&e.id)
                    || e.method.is_empty()
                    || e.method.len() > 96
                    || e.object.is_empty()
                    || e.object.len() > 128
                    || e.base.len() > 128
                    || e.reference.len() > 256
                    || e.request.is_empty()
                    || (e.state != State::Failed && e.revision.is_empty())
            })
            || log.pending.as_ref().is_some_and(|e| {
                !matches!(e.state, State::Staging | State::Prepared) || e.superseded
            })
            || log
                .results
                .iter()
                .any(|e| matches!(e.state, State::Staging | State::Prepared))
        {
            return Err(IO.into());
        }
        Ok(log)
    }
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.results.iter().find(|e| e.id == id)
    }
    pub fn reserve(&self, root: &Path, entry: &Entry) -> Result<(), String> {
        if let Some(e) = self.get(&entry.id) {
            if e.method != entry.method || e.object != entry.object || e.request != entry.request {
                return Err(super::MISMATCH.into());
            }
            return Err(super::USED.into());
        }
        if retired(root, &entry.id)? {
            return Err(super::USED.into());
        }
        Ok(())
    }
    pub fn intent(&mut self, root: &Path, entry: &Entry) -> Result<(), String> {
        self.pending = Some(entry.clone());
        self.save(root)
    }
    pub fn save(&self, root: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| IO)?;
        if bytes.len() > LIMIT {
            return Err(IO.into());
        }
        storage::write(&root.join("write-receipts.json"), &bytes).map_err(|_| IO.into())
    }
    // Record tombstones before dropping any result, including on retries
    // of a failed archive update. A surviving full record always wins.
    fn prune(&mut self, root: &Path, at: u64) -> Result<bool, String> {
        // System time can move backwards between writes. Expire each
        // timestamp independently, then enforce the count in commit order.
        let mut removed = vec![];
        self.results.retain(|e| {
            if at.saturating_sub(e.at) < TTL {
                return true;
            }
            removed.push(e.id.clone());
            false
        });
        while self.results.len() > MAX_RESULTS {
            removed.push(self.results.pop_front().unwrap().id);
        }
        if removed.is_empty() {
            return Ok(false);
        }
        retire(root, removed)?;
        Ok(true)
    }
    pub fn expire(&mut self, root: &Path) -> Result<(), String> {
        if self.prune(root, now())? {
            self.save(root)?;
        }
        Ok(())
    }
    // Restoring identical bytes later must not revive an old apply callback.
    pub fn supersede(&mut self, object: &str) -> bool {
        let mut changed = false;
        for e in &mut self.results {
            if e.object == object && e.state == State::Committed && !e.superseded {
                e.superseded = true;
                changed = true;
            }
        }
        changed
    }
    pub fn finish(&mut self, root: &Path, entry: Entry) -> Result<(), String> {
        self.pending = None;
        if matches!(entry.state, State::Committed | State::Unknown) {
            self.supersede(&entry.object);
        }
        self.results.push_back(entry);
        self.prune(root, now())?;
        self.save(root)
    }
}
