//! Ordered, single-writer commit protocol. The service owns the document
//! path, byte format, revision comparison and outcome projection. The SDK
//! records only identifiers, fingerprints and an optional small reference.
//! All writers (including checkpoints and deletes) resolve a pending rename
//! before changing a document. Recovery never executes the original request.
mod history;
use history::History;
use rmt_runtime::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const IO: &str = "无法核对写入记录。请保留当前编辑并检查数据目录。";
pub const USED: &str = "保存操作编号已使用，请核对原操作结果。";
pub const RECHECK: &str = "写入已经发布，更新界面前请核对提交结果。";
pub const MISMATCH: &str = "保存操作编号对应另一项请求，已拒绝写入。";

pub trait Documents {
    fn area(&self) -> Result<PathBuf, String>;
    fn document(&self, object: &str) -> Result<PathBuf, String>;
    fn revision(&self, bytes: &[u8]) -> String;
    fn limit(&self) -> usize;
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Deserialize, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum State {
    Staging,
    Prepared,
    Committed,
    Failed,
    Unknown,
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    at: u64,
    method: String,
    object: String,
    request: String,
    base: String,
    revision: String,
    state: State,
    reference: String,
    superseded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<[u64; 2]>,
}
impl Entry {
    fn stage(&self, root: &Path) -> PathBuf {
        root.join(format!(".rmt-publish-{}.tmp", self.id))
    }
    fn matches_file(&self, path: &Path) -> Result<bool, String> {
        Ok(Some(file_identity(path)?) == self.file)
    }
    fn failed(mut self, code: &str) -> Self {
        self.file = None;
        self.state = State::Failed;
        self.reference = code.into();
        self.revision.clear();
        self
    }
}

// A byte-for-byte external replacement has the same document revision,
// but cannot certify that this transaction's staged file was published.
fn file_identity(path: &Path) -> Result<[u64; 2], String> {
    let meta = fs::symlink_metadata(path).map_err(|_| IO)?;
    if !meta.is_file() || !rmt_local_path::ordinary(&meta) {
        return Err(IO.into());
    }
    let handle = fs::File::open(path).map_err(|_| IO)?;
    let id = rmt_local_path::identity(&handle).map_err(|_| IO)?;
    #[cfg(windows)]
    let result = [u64::from(id.0), (u64::from(id.1) << 32) | u64::from(id.2)];
    #[cfg(unix)]
    let result = [id.0, id.1];
    Ok(result)
}

fn current(store: &dyn Documents, object: &str) -> Result<String, String> {
    let path = store.document(object)?;
    match storage::read(&path, store.limit()) {
        Ok(bytes) => Ok(store.revision(&bytes)),
        Err(e) if e.code == "notFound" => Ok(String::new()),
        Err(_) => Err(IO.into()),
    }
}

fn load(store: &dyn Documents, root: &Path) -> Result<History, String> {
    let mut log = History::load(root)?;
    if let Some(mut e) = log.pending.take() {
        // Only publishing the prepared bytes consumes the staging name.
        // Unexpected changes to either file must not be repaired by writing
        // back the old bytes or installing the pending copy.
        let stage = e.stage(root);
        match storage::read(&stage, store.limit()) {
            Ok(bytes) if store.revision(&bytes) == e.revision => {
                if e.file.is_some() && !e.matches_file(&stage)? {
                    return Err(IO.into());
                }
                // An abort also consumes the staging name. Make it impossible
                // to mistake an interrupted cleanup for a completed rename.
                if e.state == State::Prepared {
                    e.state = State::Staging;
                    log.intent(root, &e)?;
                }
                fs::remove_file(&stage).map_err(|_| IO)?;
                interrupt(Point::Discarded, root);
                e = e.failed("notCommitted");
            }
            Err(error) if error.code == "notFound" => {
                if e.state == State::Staging {
                    e = e.failed("notCommitted");
                } else if current(store, &e.object)? == e.revision
                    && e.matches_file(&store.document(&e.object)?)?
                {
                    e.state = State::Committed;
                } else {
                    e.state = State::Unknown;
                }
            }
            _ => return Err(IO.into()),
        }
        log.finish(root, e)?;
    }
    log.expire(root)?;
    Ok(log)
}

/// Call under the same writer lease before a deletion or external change.
/// Returning identical bytes later must not revive an old projection.
pub fn invalidate(store: &dyn Documents, object: &str) -> Result<(), String> {
    let root = store.area()?;
    let mut log = load(store, &root)?;
    if log.supersede(object) {
        log.save(&root)?;
    }
    Ok(())
}

#[derive(Default)]
pub struct Write {
    entry: Option<Entry>,
    published: bool,
}

/// Capture the complete request before the business layer removes private
/// transport fields. A duplicate never enters validation with side effects.
impl Write {
    pub fn begin(
        store: &dyn Documents,
        method: &str,
        object: &str,
        params: &Value,
    ) -> Result<Self, String> {
        let Some(value) = params.get("operationId") else {
            return Ok(Self::default());
        };
        let id = value
            .as_str()
            .filter(|s| crate::domain::valid_id(s))
            .ok_or("保存操作编号无效。")?;
        if object.is_empty() || object.len() > 128 || method.len() > 96 {
            return Err(IO.into());
        }
        let base = params["revision"].as_str().unwrap_or_default();
        if base.len() > 128 {
            return Err(IO.into());
        }
        let entry = Entry {
            id: id.into(),
            method: method.into(),
            object: object.into(),
            at: now(),
            base: base.into(),
            request: store.revision(&serde_json::to_vec(params).map_err(|_| IO)?),
            state: State::Staging,
            file: None,
            superseded: false,
            revision: String::new(),
            reference: String::new(),
        };
        let root = store.area()?;
        load(store, &root)?.reserve(&root, &entry)?;
        Ok(Self {
            entry: Some(entry),
            published: false,
        })
    }

    pub fn run(
        mut self,
        store: &dyn Documents,
        code: fn(&str) -> &'static str,
        commit: impl FnOnce(&mut Self) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let result = commit(&mut self);
        if self.entry.is_some() && self.published && result.is_err() {
            return Err(RECHECK.into());
        }
        if let Some(entry) = self.entry
            && !self.published
        {
            // Validation, conflict, cancellation or a failed publication.
            // Never mark an existing prepared/committed record as failed.
            let Err(error) = &result else {
                return Err(IO.into());
            };
            let root = store.area()?;
            let mut log = load(store, &root)?;
            if log.get(&entry.id).is_none() {
                log.reserve(&root, &entry)?;
                log.finish(&root, entry.failed(code(error)))?;
            }
        }
        result
    }

    // The document revision is its digest, calculated from the exact bytes
    // used for publication. Neither the payload nor a live session secret is
    // copied to the evidence log. Only this function publishes tracked data.
    pub fn publish(
        &mut self,
        store: &dyn Documents,
        object: &str,
        base: &str,
        bytes: &[u8],
        reference: &str,
        conflict: &str,
    ) -> Result<String, String> {
        if self.published || bytes.len() > store.limit() || reference.len() > 256 {
            return Err(IO.into());
        }
        let root = store.area()?;
        let mut log = load(store, &root)?;
        let target = store.document(object)?;
        let revision = store.revision(bytes);
        if current(store, object)? != base {
            return Err(conflict.into());
        }
        if let Some(entry) = &mut self.entry {
            if object != entry.object || base != entry.base {
                return Err(conflict.into());
            }
            log.reserve(&root, entry)?;
            entry.revision = revision.clone();
            entry.reference = reference.into();
            if base != revision {
                let stage = entry.stage(&root);
                if stage.try_exists().map_err(|_| IO)? {
                    return Err(IO.into());
                }
                log.intent(&root, entry)?;
                interrupt(Point::Intent, &root);
                storage::write(&stage, bytes).map_err(|_| IO)?;
                entry.file = Some(file_identity(&stage)?);
                entry.state = State::Prepared;
                log.intent(&root, entry)?;
                interrupt(Point::Prepared, &root);
                if current(store, object)? != base {
                    return Err(conflict.into());
                }
                if !entry.matches_file(&stage)? {
                    return Err(IO.into());
                }
                fs::rename(&stage, &target).map_err(|_| IO)?;
                self.published = true;
                interrupt(Point::Published, &root);
                entry.state = State::Committed;
                // The rename is the commit point. If compaction fails the
                // durable intent is sufficient for the next reader/writer.
                let _ = log.finish(&root, entry.clone());
            } else {
                // Identical bytes have no rename to witness. The atomic log
                // replacement itself is the sole commit for this operation.
                entry.file = Some(file_identity(&target)?);
                entry.state = State::Committed;
                log.finish(&root, entry.clone())?;
            }
        } else if revision != base {
            if log.supersede(object) {
                log.save(&root)?;
            }
            storage::write(&target, bytes).map_err(|_| IO)?;
        }
        self.published = true;
        Ok(revision)
    }
}

pub struct Commit<'a> {
    pub method: &'a str,
    pub object: &'a str,
    pub revision: &'a str,
    pub reference: &'a str,
}

/// Rebuild only current results. Later changes or deletion do not turn an
/// old receipt into permission to install a stale snapshot.
pub fn status(
    store: &dyn Documents,
    params: &Value,
    project: impl FnOnce(Commit<'_>) -> Result<Value, String>,
) -> Result<Value, String> {
    let unknown = json!({"state":"unknown"});
    let Some(id) = params["operationId"]
        .as_str()
        .filter(|id| crate::domain::valid_id(id))
    else {
        return Ok(unknown);
    };
    let root = store.area()?;
    let log = load(store, &root)?;
    let Some(e) = log.get(id) else {
        return Ok(if history::retired(&root, id)? {
            json!({"state":"unknown","reason":"expired"})
        } else {
            unknown
        });
    };
    match e.state {
        State::Failed => Ok(
            json!({"state":"failed","code":e.reference,"error":"上次写入没有提交，请核对磁盘版本。"}),
        ),
        State::Committed => {
            let fresh = !e.superseded
                && current(store, &e.object).is_ok_and(|r| r == e.revision)
                && store
                    .document(&e.object)
                    .is_ok_and(|path| e.matches_file(&path).unwrap_or(false));
            let mut result = json!({"state":"committed","current":fresh,"method":e.method,
                "object":e.object,"baseRevision":e.base,"revision":e.revision,"digest":e.revision});
            if fresh {
                result["value"] = project(Commit {
                    method: &e.method,
                    object: &e.object,
                    revision: &e.revision,
                    reference: &e.reference,
                })?;
            }
            Ok(result)
        }
        State::Unknown | State::Staging | State::Prepared => {
            Ok(json!({"state":"unknown","reason":"unverified"}))
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Point {
    Intent,
    Discarded,
    Prepared,
    Published,
}
fn interrupt(_point: Point, _area: &Path) {
    #[cfg(all(debug_assertions, feature = "receipt-fixture"))]
    if let Some(home) = _area.parent()
        && home.parent() == Some(std::env::temp_dir().as_path())
        && home
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("rmt-receipts-"))
        && std::env::var_os("RMT_RECEIPT_TEST_HOME").as_deref() == Some(home.as_os_str())
        && let Ok(point) = std::env::var("RMT_RECEIPT_TEST_EXIT")
        && point
            == match _point {
                Point::Intent => "intent",
                Point::Discarded => "discarded",
                Point::Prepared => "prepared",
                Point::Published => "published",
            }
    {
        std::process::exit(81)
    }
    #[cfg(test)]
    FAULT.with(|fault| {
        if fault.get() == Some(_point) {
            fault.set(None);
            panic!("simulated process loss")
        }
    });
}
#[cfg(test)]
thread_local! {static FAULT:std::cell::Cell<Option<Point>>=const{std::cell::Cell::new(None)};}

#[cfg(test)]
mod tests;
