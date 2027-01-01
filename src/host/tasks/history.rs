//! Only the writer serializes snapshots. A progress tick shares the two
//! history lists, and a newer tick can supersede it before any encoding.
use super::{HISTORY, Service, State, Task};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine};
use rmt_local_path::save::{SaveError, lock_source, save};
use rmt_workbench::data_home::{LEGACY_TASK_HISTORY_VERSION, TASK_HISTORY_VERSION as VERSION};
use rmt_workbench::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool, mpsc},
    thread,
};

const LIMIT: usize = 8 * 1024 * 1024;
// Previous writers had no size check. Read a bounded legacy file once,
// preserving the full original before publishing a smaller snapshot.
const LEGACY_LIMIT: usize = 64 * 1024 * 1024;
const DETAILS: usize = 1024;

fn legacy_version() -> u8 {
    LEGACY_TASK_HISTORY_VERSION
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    #[serde(default = "legacy_version")]
    version: u8,
    revision: u64,
    active: Vec<Task>,
    recent: Arc<VecDeque<Task>>,
    failures: Arc<VecDeque<Task>>,
}

// A later writer may no longer have any of our fields. Check the header
// independently before treating an unfamiliar document as damaged.
fn unsupported_version(bytes: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Header {
        #[serde(default = "legacy")]
        version: Value,
    }
    fn legacy() -> Value {
        json!(legacy_version())
    }
    serde_json::from_slice::<Header>(bytes)
        .is_ok_and(|h| h.version != legacy_version() && h.version != VERSION)
}

impl Snapshot {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let record: Self = serde_json::from_slice(bytes).ok()?;
        let mut ids = HashSet::new();
        if record
            .active
            .iter()
            .any(|t| !t.valid_identity() || t.state.terminal() || !ids.insert(&t.id))
            || record
                .recent
                .iter()
                .any(|t| !t.valid_identity() || !t.state.terminal() || ids.contains(&t.id))
            || record.failures.iter().any(|t| {
                !t.valid_identity() || t.state != State::Error || t.count == 0 || !ids.insert(&t.id)
            })
            || record
                .failures
                .iter()
                .try_fold(0u64, |sum, t| sum.checked_add(t.count))
                .is_none_or(|n| n > u64::MAX / 2)
        {
            return None;
        }
        Some(record)
    }

    fn encode(mut self) -> Option<Vec<u8>> {
        if let Some(bytes) = self.bounded_json() {
            return Some(bytes);
        }
        // A long timeline repeated in the recent list and the pinned list
        // can be larger than the entire budget. Preserve identity and counts.
        for item in Arc::make_mut(&mut self.failures)
            .iter_mut()
            .chain(Arc::make_mut(&mut self.recent))
            .chain(&mut self.active)
        {
            item.timeline.clear();
            item.artifacts.clear();
            item.result = item.result.chars().take(256).collect();
            item.name = item.name.chars().take(128).collect();
            item.stage = item.stage.chars().take(64).collect();
            item.kind = item.kind.chars().take(64).collect();
            item.parent_name = None;
            item.save_as = None;
        }
        loop {
            if let Some(bytes) = self.bounded_json() {
                return Some(bytes);
            }
            // JSON escaping of IDs and owner names can expand up to sixfold.
            // Retain identities for acknowledgement, aggregate the oldest rows.
            let keep = self.failures.len() / 2;
            if keep <= 2 {
                return None;
            }
            summarize(Arc::make_mut(&mut self.failures), keep);
        }
    }

    fn bounded_json(&self) -> Option<Vec<u8>> {
        struct Buffer(Vec<u8>);
        impl std::io::Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if bytes.len() > LIMIT - self.0.len() {
                    return Err(std::io::ErrorKind::FileTooLarge.into());
                }
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut out = Buffer(Vec::new());
        serde_json::to_writer(&mut out, self).ok()?;
        Some(out.0)
    }
}

// Pin a count for evicted failures rather than silently acknowledging them.
// Keep transient page tasks separate from tasks that survive a page change.
pub(super) fn bound(failures: &mut VecDeque<Task>) {
    if failures.len() <= DETAILS {
        return;
    }
    summarize(failures, DETAILS - 128);
}

fn summarize(failures: &mut VecDeque<Task>, keep: usize) {
    let mut counts = [0u64; 2];
    let mut end = 0;
    while failures.len() > keep {
        let old = failures.pop_front().unwrap();
        counts[usize::from(old.native || old.external)] += old.count;
        end = end.max(old.ended_at);
    }
    for (i, count) in counts.into_iter().enumerate().filter(|(_, n)| *n > 0) {
        let summary = json!({"id":format!("history:{}",storage::unique()),
            "source":"host:history","name":"更早的任务失败","kind":"历史汇总","state":"error",
            "native":i==1,"count":count,"endedAt":end,"result":"待确认的失败记录较多，早期记录已合并。"});
        failures.push_front(serde_json::from_value(summary).unwrap());
    }
}

pub(super) struct HistoryWriter {
    latest: Arc<Mutex<Option<Snapshot>>>,
    wake: Option<mpsc::SyncSender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

fn log(message: &str, data: Value) {
    crate::journal::record("app", "error", "", message, data);
}

// Only the first change to an older or damaged document takes this path.
// A retry can reuse an identical backup but cannot displace a changed file.
fn migrate(path: &Path, previous: &[u8], bytes: &[u8]) -> Result<(), String> {
    if !Snapshot::decode(bytes).is_some_and(|s| s.version == VERSION)
        || storage::read(path, LEGACY_LIMIT).as_deref().ok() != Some(previous)
    {
        return Err("原任务历史已变更或转换结果无效，暂停改写。".into());
    }
    let cancel = AtomicBool::new(false);
    let mut handles = rmt_local_path::open_path(path, false, &cancel)?;
    let source = lock_source(path, handles.pop().ok_or("无法核对原任务历史。")?)?;
    let digest = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(previous));
    let name = format!("task-history.backup-{digest}.json");
    crate::upgrade::preserve(&path.with_file_name(&name), previous, "任务历史")?;
    match save(path, bytes, Some((&source, previous)), &cancel) {
        Ok(()) => {}
        Err(SaveError::Applied(message)) => log(&message, json!({"file":name})),
        Err(SaveError::Unchanged(message) | SaveError::Unknown(message)) => return Err(message),
    }
    crate::journal::record(
        "app",
        "info",
        "",
        "已升级任务历史并保留原始备份",
        json!({"file":name,"version":VERSION}),
    );
    Ok(())
}

impl HistoryWriter {
    fn new(path: PathBuf, mut original: Option<Vec<u8>>) -> Self {
        let latest = Arc::new(Mutex::new(None::<Snapshot>));
        let pending = latest.clone();
        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let worker = thread::spawn(move || {
            while rx.recv().is_ok() {
                let Some(snapshot) = pending.lock().unwrap().take() else {
                    continue;
                };
                let Some(bytes) = snapshot.encode() else {
                    log("任务历史超过存储上限，保留上次记录", Value::Null);
                    continue;
                };
                if let Some(previous) = original.as_ref() {
                    match migrate(&path, previous, &bytes) {
                        Ok(()) => original = None,
                        Err(message) => log("任务历史未能安全升级", json!({"detail":message})),
                    }
                    continue;
                }
                if storage::write(&path, &bytes).is_err() {
                    log("任务历史写入失败", Value::Null);
                }
            }
        });
        Self {
            latest,
            wake: Some(tx),
            worker: Some(worker),
        }
    }

    fn enqueue(&self, data: Snapshot) {
        *self.latest.lock().unwrap() = Some(data);
        if let Some(tx) = &self.wake {
            let _ = tx.try_send(());
        }
    }
}

impl Drop for HistoryWriter {
    fn drop(&mut self) {
        self.wake.take();
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}

impl Service {
    pub fn restore(&mut self, root: &Path) {
        let path = root.join("task-history.json");
        let bytes = match storage::read(&path, LEGACY_LIMIT) {
            Ok(bytes) => bytes,
            Err(e) if e.code == "notFound" => {
                self.store = Some(HistoryWriter::new(path, None));
                return;
            }
            Err(e) => {
                log(
                    "任务历史不可读，已暂停写入并保留原文件",
                    json!({"code":e.code}),
                );
                return;
            }
        };
        if unsupported_version(&bytes) {
            log("任务历史版本不受支持，已暂停写入并保留原文件", Value::Null);
            return;
        }
        let Some(snapshot) = Snapshot::decode(&bytes) else {
            log("任务历史格式异常，下次写入前将备份原文件", Value::Null);
            self.store = Some(HistoryWriter::new(path, Some(bytes)));
            return;
        };
        let migrate = bytes.len() > LIMIT
            || snapshot.failures.len() > DETAILS
            || snapshot.recent.len() > HISTORY;
        let interrupted = !snapshot.active.is_empty();
        self.recent = snapshot.recent;
        Arc::make_mut(&mut self.recent).truncate(HISTORY);
        self.failures = snapshot.failures;
        bound(Arc::make_mut(&mut self.failures));
        self.revision = snapshot.revision.min(u64::MAX / 2) + 1;
        self.errors = self.failures.iter().map(|t| t.count).sum();
        self.active = snapshot.active;
        for mut t in self.active.clone() {
            t.state = State::Error;
            t.result = "上次退出时未收到执行结果，运行已中断。".into();
            let _ = self.report("finish", t);
        }
        self.history_revision = self.revision;
        let backup = migrate || snapshot.version < VERSION;
        self.store = Some(HistoryWriter::new(path, backup.then_some(bytes)));
        if migrate || interrupted {
            self.persist();
        }
    }
    pub fn persist(&self) {
        if let Some(tx) = &self.store {
            tx.enqueue(Snapshot {
                version: VERSION,
                revision: self.revision,
                active: self.active.clone(),
                recent: self.recent.clone(),
                failures: self.failures.clone(),
            });
        }
    }
}
