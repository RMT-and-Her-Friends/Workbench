use super::*;
use std::panic::{AssertUnwindSafe, catch_unwind};

struct Store(PathBuf);
impl Store {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("rmt-evidence-{}", storage::unique()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("record")
    }
    fn request(&self, n: usize) -> Value {
        json!({"operationId":format!("00000000-0000-4000-8000-{n:012x}"),"revision":current(self,"record").unwrap(),"data":n})
    }
    fn put(&self, params: &Value, bytes: &[u8]) -> Result<Value, String> {
        Write::begin(self, "test.put", "record", params)?.run(
            self,
            |_| "conflict",
            |txn| {
                let rev = txn.publish(
                    self,
                    "record",
                    params["revision"].as_str().unwrap(),
                    bytes,
                    "",
                    "conflict",
                )?;
                Ok(json!({"revision":rev}))
            },
        )
    }
    fn status(&self, params: &Value) -> Value {
        status(self, params, |commit| {
            Ok(json!({"revision":commit.revision}))
        })
        .unwrap()
    }
    fn interrupt(&self, request: &Value, point: Point) {
        FAULT.with(|flag| flag.set(Some(point)));
        let stopped = catch_unwind(AssertUnwindSafe(|| self.put(request, b"after")));
        assert!(stopped.is_err());
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Documents for Store {
    fn area(&self) -> Result<PathBuf, String> {
        Ok(self.0.clone())
    }
    fn document(&self, id: &str) -> Result<PathBuf, String> {
        assert_eq!(id, "record");
        Ok(self.path())
    }
    fn revision(&self, bytes: &[u8]) -> String {
        // A deterministic, collision-free identity for these small test records.
        format!("{bytes:?}")
    }
    fn limit(&self) -> usize {
        1024
    }
}

#[test]
fn each_side_of_publication_recovers_idempotently() {
    for point in [Point::Prepared, Point::Published] {
        let db = Store::new();
        fs::write(db.path(), "before").unwrap();
        let request = db.request(0);
        db.interrupt(&request, point);
        let first = db.status(&request);
        let committed = point == Point::Published;
        assert_eq!(
            first["state"],
            if committed { "committed" } else { "failed" }
        );
        assert_eq!(db.status(&request), first);
        assert_eq!(
            fs::read_to_string(db.path()).unwrap(),
            if committed { "after" } else { "before" }
        );
        assert_eq!(db.put(&request, b"after").unwrap_err(), USED);
        let mut other = request.clone();
        other["data"] = json!(32);
        assert_eq!(db.put(&other, b"different").unwrap_err(), MISMATCH);
    }
}
#[test]
fn seal_before_later_write_and_never_revive_an_old_projection() {
    let db = Store::new();
    let initial = db.request(1);
    db.interrupt(&initial, Point::Published);
    let second = db.request(2);
    db.put(&second, b"second").unwrap();
    let last = db.request(3);
    db.put(&last, b"after").unwrap();
    let first = db.status(&initial);
    assert_eq!(first["state"], "committed");
    assert_eq!(first["current"], false);
    assert!(first.get("value").is_none());
    assert_eq!(db.status(&last)["current"], true);
    let identical = db.request(4);
    db.put(&identical, b"after").unwrap();
    assert_eq!(db.status(&identical)["state"], "committed");
    assert_eq!(db.status(&last)["current"], false);
}
#[test]
fn changed_document_without_proof_is_not_repaired_or_retried() {
    let db = Store::new();
    let request = db.request(1);
    db.interrupt(&request, Point::Published);
    fs::write(db.path(), b"external change").unwrap();
    let result = db.status(&request);
    assert_eq!(result, json!({"state":"unknown","reason":"unverified"}));
    assert_eq!(db.put(&request, b"after").unwrap_err(), USED);
    assert_eq!(fs::read(db.path()).unwrap(), b"external change");
}
#[test]
fn damaged_or_misdirected_proof_fails_closed() {
    let db = Store::new();
    let request = db.request(1);
    db.interrupt(&request, Point::Prepared);
    let stage = History::load(&db.0).unwrap().pending.unwrap().stage(&db.0);
    fs::write(&stage, b"not our file").unwrap();
    assert!(invalidate(&db, "record").is_err());
    assert_eq!(fs::read(stage).unwrap(), b"not our file");
    assert!(!db.path().exists());
    fs::write(db.0.join("write-receipts.json"), b"{").unwrap();
    assert!(db.put(&request, b"bad").is_err());
    assert!(!db.path().exists());
}
#[test]
fn stale_revision_and_validation_error_are_not_lost_across_sessions() {
    let db = Store::new();
    let request = db.request(1);
    fs::write(db.path(), "other").unwrap();
    assert_eq!(db.put(&request, b"bad").unwrap_err(), "conflict");
    assert_eq!(db.status(&request)["code"], "conflict");
    assert_eq!(fs::read(db.path()).unwrap(), b"other");
    let cancelled = db.request(2);
    let out = Write::begin(&db, "test.put", "record", &cancelled)
        .unwrap()
        .run(&db, |_| "cancelled", |_| Err("before dispatch".into()));
    assert!(out.is_err());
    assert_eq!(db.status(&cancelled)["code"], "cancelled");
}
#[test]
fn expiry_removes_the_evidence_but_never_reopens_the_identifier() {
    let db = Store::new();
    let request = db.request(1);
    let mut transaction = Write::begin(&db, "test.put", "record", &request).unwrap();
    transaction.entry.as_mut().unwrap().at = 1;
    transaction
        .publish(&db, "record", "", b"aged", "", "no")
        .unwrap();
    assert_eq!(
        db.status(&request),
        json!({"state":"unknown","reason":"expired"})
    );
    assert_eq!(db.put(&request, b"aged").unwrap_err(), USED);
    let remains = fs::read_to_string(db.0.join("write-receipts.json")).unwrap();
    assert!(!remains.contains("test.put"));
    assert_eq!(fs::read(db.0.join(".rmt-spent-00")).unwrap().len(), 16);
}

#[test]
fn matching_bytes_do_not_prove_that_the_original_file_was_published() {
    for point in [Point::Intent, Point::Prepared, Point::Published] {
        let db = Store::new();
        let request = db.request(10);
        db.interrupt(&request, point);
        let elsewhere = db.0.join("held");
        if point == Point::Prepared {
            let stage = History::load(&db.0).unwrap().pending.unwrap().stage(&db.0);
            fs::rename(stage, &elsewhere).unwrap();
        } else if point == Point::Published {
            fs::rename(db.path(), &elsewhere).unwrap();
        }
        fs::write(db.path(), "after").unwrap();
        let result = db.status(&request);
        assert_eq!(
            result["state"],
            if point == Point::Intent {
                "failed"
            } else {
                "unknown"
            }
        );
        assert!(result.get("value").is_none());
        assert_eq!(db.put(&request, b"other").unwrap_err(), USED);
        assert_eq!(fs::read(db.path()).unwrap(), b"after");
    }
}

#[test]
fn interruption_during_recovery_cannot_turn_a_discard_into_a_commit() {
    let db = Store::new();
    let request = db.request(20);
    db.interrupt(&request, Point::Prepared);
    FAULT.with(|flag| flag.set(Some(Point::Discarded)));
    assert!(catch_unwind(AssertUnwindSafe(|| db.status(&request))).is_err());
    fs::write(db.path(), "after").unwrap();
    assert_eq!(db.status(&request)["code"], "notCommitted");
    assert_eq!(db.status(&request)["state"], "failed");
}

#[test]
fn replacing_the_committed_file_invalidates_the_edit_projection() {
    let db = Store::new();
    let request = db.request(100);
    db.put(&request, b"body").unwrap();
    assert_eq!(db.status(&request)["current"], true);
    fs::rename(db.path(), db.0.join("held")).unwrap();
    fs::write(db.path(), b"body").unwrap();
    assert_eq!(db.status(&request)["current"], false);
    invalidate(&db, "record").unwrap();
    fs::rename(db.0.join("held"), db.path()).unwrap();
    assert_eq!(db.status(&request)["current"], false);
}

#[test]
fn expiry_uses_individual_times_and_corrupt_duplicate_ids_stop_writes() {
    let db = Store::new();
    let current_op = db.request(1);
    db.put(&current_op, b"recent").unwrap();
    let older = db.request(2);
    let mut transaction = Write::begin(&db, "test.put", "record", &older).unwrap();
    transaction.entry.as_mut().unwrap().at = 1;
    transaction
        .publish(
            &db,
            "record",
            older["revision"].as_str().unwrap(),
            b"older",
            "",
            "bad",
        )
        .unwrap();
    assert_eq!(db.status(&older)["reason"], "expired");
    assert_eq!(db.status(&current_op)["state"], "committed");
    assert_eq!(db.status(&current_op)["current"], false);
    let log = db.0.join("write-receipts.json");
    let mut document: Value = serde_json::from_slice(&fs::read(&log).unwrap()).unwrap();
    let duplicate = document["results"][0].clone();
    document["results"].as_array_mut().unwrap().push(duplicate);
    fs::write(log, serde_json::to_vec(&document).unwrap()).unwrap();
    assert!(db.put(&db.request(3), b"other").is_err());
    assert_eq!(fs::read(db.path()).unwrap(), b"older");
}
