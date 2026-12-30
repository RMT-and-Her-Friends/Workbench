use super::*;

struct HistoryDir {
    path: std::path::PathBuf,
    session: Option<rmt_workbench::session::Session>,
}
impl HistoryDir {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("rmt-tasks-{}", rmt_workbench::storage::unique()));
        std::fs::create_dir(&dir).unwrap();
        // Windows may spell TEMP with an 8.3 alias. As in window::run,
        // use the canonical home held by a live session. Local file
        // replacement deliberately rejects aliases in raw paths.
        let session = rmt_workbench::session::Session::acquire(dir).unwrap();
        Self {
            path: session.root.clone(),
            session: Some(session),
        }
    }
}
impl Drop for HistoryDir {
    fn drop(&mut self) {
        drop(self.session.take());
        std::fs::remove_dir_all(&self.path).unwrap();
    }
}

#[test]
fn failed_restore_never_publishes_an_empty_history_over_the_original() {
    for bytes in [
        b"{broken".to_vec(),
        br#"{"revision":4,"active":[],"recent":[],"failures":[false]}"#.to_vec(),
        vec![b' '; 8 * 1024 * 1024 + 1],
    ] {
        let root = HistoryDir::new();
        let file = root.path.join("task-history.json");
        std::fs::write(&file, &bytes).unwrap();
        let mut s = Service::default();
        s.restore(&root.path);
        drop(s);
        assert!(std::fs::read(&file).unwrap() == bytes);
    }
}

impl HistoryDir {
    fn history(&self) -> std::path::PathBuf {
        self.path.join("task-history.json")
    }
    fn load(&self) -> Service {
        let mut s = Service::default();
        s.restore(&self.path);
        s.begin("page");
        s
    }
    fn backups(&self) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(&self.path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("task-history.backup-")
            })
            .collect()
    }
}

#[test]
fn legacy_task_numbers_are_read_only_history_and_backed_up_on_first_change() {
    let root = HistoryDir::new();
    let original=br#"{"revision":4,"active":[],"recent":[{"id":"1","state":"success","source":"sample","kind":"transfer","name":"file","native":true}],"failures":[]}"#;
    std::fs::write(root.history(), original).unwrap();
    drop(root.load());
    assert_eq!(std::fs::read(root.history()).unwrap(), original);
    assert!(root.backups().is_empty());
    let mut s = root.load();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    s.native(crate::services::Report{ instance:"new".into(),channel:tx.into(),data:Some(json!({
        "id":"1","start":true,"name":"next","source":"sample","kind":"transfer","state":"running","canStop":true
    }))});
    assert!(
        call(
            &mut s,
            "control",
            json!({"id":"1","source":"sample","action":"stop"})
        )
        .is_err()
    );
    assert!(rx.try_recv().is_err());
    assert!(
        call(&mut s, "lookup", json!({"id":"1","source":"sample"}))
            .unwrap()
            .is_null()
    );
    let current = s.active[0].id.clone();
    assert_ne!(current, "1");
    s.persist();
    drop(s);
    let saved: Value = serde_json::from_slice(&std::fs::read(root.history()).unwrap()).unwrap();
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["active"][0]["runId"], "1");
    assert_eq!(saved["recent"][0]["id"], "1");
    let mut restored = root.load();
    assert!(restored.active.is_empty());
    assert_eq!(restored.counts(), (0, 1));
    assert_eq!(
        call(
            &mut restored,
            "lookup",
            json!({"taskId":current,"source":"sample"})
        )
        .unwrap()["state"],
        "error"
    );
    assert_eq!(
        call(
            &mut restored,
            "lookup",
            json!({"taskId":"1","source":"sample"})
        )
        .unwrap()["state"],
        "success"
    );
    drop(restored);
    assert_eq!(root.load().counts(), (0, 1));
    assert_eq!(root.backups().len(), 1);
    assert_eq!(std::fs::read(&root.backups()[0]).unwrap(), original);
}

#[test]
fn migration_never_replaces_a_changed_original_or_a_future_format() {
    let legacy = br#"{"revision":1,"active":[],"recent":[],"failures":[]}"#;
    let future =
        br#"{"version":3,"revision":1,"active":[],"recent":[],"failures":[],"custom":true}"#;
    for replace in [false, true] {
        let root = HistoryDir::new();
        std::fs::write(
            root.history(),
            if replace {
                legacy.as_slice()
            } else {
                future.as_slice()
            },
        )
        .unwrap();
        let mut s = root.load();
        if replace {
            std::fs::write(root.history(), future).unwrap();
        }
        report(&mut s, "ui", "tick", "activity", "skipped").unwrap();
        s.persist();
        drop(s);
        assert_eq!(std::fs::read(root.history()).unwrap(), future);
        assert!(root.backups().is_empty());
    }
}

#[test]
fn damaged_history_is_backed_up_byte_for_byte_before_the_first_real_change() {
    let root = HistoryDir::new();
    let original = b"{\xffbroken\n";
    std::fs::write(root.history(), original).unwrap();
    let mut s = root.load();
    assert!(root.backups().is_empty());
    for id in ["new-a", "new-b"] {
        let task = serde_json::from_value(json!({"id":id,"name":"待核对",
            "kind":"test","source":"sample","state":"error","native":true}))
        .unwrap();
        s.report("activity", task).unwrap();
        s.persist();
    }
    drop(s);
    let backups = root.backups();
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read(&backups[0]).unwrap(), original);
    assert_eq!(root.load().counts(), (0, 2));
}

#[test]
fn oversized_legacy_history_migrates_and_marks_interrupted_work_only_once() {
    let root = HistoryDir::new();
    let original = serde_json::to_vec(&json!({"revision":42,
        "active":[{"id":"running","name":"进行中","kind":"test","source":"sample",
            "state":"running","native":true,"startedAt":100}],
        "recent":[],
        "failures":[{"id":"old","name":"旧记录","kind":"test","source":"sample","state":"error",
            "count":41,"native":true,"result":"x".repeat(8*1024*1024)}]}))
    .unwrap();
    std::fs::write(root.history(), &original).unwrap();
    {
        let s = root.load();
        assert_eq!(s.counts(), (0, 42));
        assert!(s.active.is_empty());
        assert_eq!(s.recent[0].id, "running");
        assert!(s.recent[0].result.contains("中断"));
    }
    assert!(root.history().metadata().unwrap().len() <= 8 * 1024 * 1024);
    let backups = root.backups();
    assert_eq!(backups.len(), 1);
    assert!(std::fs::read(&backups[0]).unwrap() == original);
    let mut s = root.load();
    assert_eq!(s.counts(), (0, 42));
    assert_eq!(s.recent.len(), 1);
    call(&mut s, "ack", json!({"id":"old","count":41})).unwrap();
    s.persist();
    drop(s);
    let restored = root.load();
    assert_eq!(restored.counts(), (0, 1));
    assert_eq!(restored.failures[0].id, "running");
    assert_eq!(root.backups(), backups);
}

#[test]
fn unreadable_legacy_file_blocks_further_writes_for_the_session() {
    let root = HistoryDir::new();
    let size = 64 * 1024 * 1024 + 1;
    let file = std::fs::File::create(root.history()).unwrap();
    file.set_len(size).unwrap();
    drop(file);
    let mut s = root.load();
    report(&mut s, "timer", "tick", "activity", "skipped").unwrap();
    s.persist();
    drop(s);
    assert_eq!(root.history().metadata().unwrap().len(), size);
    assert!(root.backups().is_empty());
}

#[test]
fn failure_backlog_fits_the_reader_and_preserves_counts_and_recent_tasks() {
    let root = HistoryDir::new();
    let mut s = Service::default();
    s.restore(&root.path);
    for i in 0..2800 {
        let item = serde_json::from_value(json!({"id":format!("id{i}"),"name":format!("job{i}"),
            "kind":"test","source":"sample","state":"error","native":true,"result":"错".repeat(1024)})).unwrap();
        s.report("activity", item).unwrap();
    }
    s.persist();
    drop(s);
    assert!(
        root.path
            .join("task-history.json")
            .metadata()
            .unwrap()
            .len()
            <= 8 * 1024 * 1024
    );
    let mut s = Service::default();
    s.restore(&root.path);
    s.begin("page");
    assert_eq!(s.counts(), (0, 2800));
    assert_eq!(s.recent.len(), HISTORY);
    assert_eq!(s.recent[0].id, "id2799");
    let first = s.failures[0].clone();
    call(&mut s, "ack", json!({"id":first.id,"count":1})).unwrap();
    assert_eq!(s.counts(), (0, 2799));
}

#[test]
fn conflicting_backup_blocks_publication_and_an_identical_one_resumes_the_upgrade() {
    use base64::prelude::*;
    use sha2::{Digest, Sha256};
    let root = HistoryDir::new();
    let original = br#"{"revision":5,"active":[],"recent":[],"failures":[]}"#;
    let digest = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(original));
    let backup = root.path.join(format!("task-history.backup-{digest}.json"));
    std::fs::write(root.history(), original).unwrap();
    std::fs::write(&backup, b"other recovery point").unwrap();
    let mut s = root.load();
    report(&mut s, "timer", "tick", "activity", "skipped").unwrap();
    s.persist();
    drop(s);
    assert_eq!(std::fs::read(root.history()).unwrap(), original);
    assert_eq!(std::fs::read(&backup).unwrap(), b"other recovery point");
    // Model a restart after making the original backup but before publishing the new format.
    std::fs::write(&backup, original).unwrap();
    let mut s = root.load();
    report(&mut s, "timer", "tick", "activity", "skipped").unwrap();
    s.persist();
    drop(s);
    assert_eq!(root.backups(), vec![backup.clone()]);
    assert_eq!(std::fs::read(&backup).unwrap(), original);
    let saved: Value = serde_json::from_slice(&std::fs::read(root.history()).unwrap()).unwrap();
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["recent"][0]["runId"], "tick");
}
