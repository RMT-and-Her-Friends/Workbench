use super::*;
use rmt_workbench::storage;
use serde_json::json;
use std::fs;

impl Ledger {
    // Legacy and delegated operations have no caller-bound history access.
    fn run(
        &self,
        attempt: &OperationAttempt,
        owner: &str,
        request: &str,
        dispatch: impl FnOnce() -> Result<Value, CallError>,
    ) -> Result<Value, CallError> {
        self.dispatch(attempt, owner, request, None, dispatch, || {
            panic!("no witness")
        })
    }
}

struct TestHome(PathBuf);
impl Drop for TestHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture() -> (TestHome, Ledger, OperationAttempt) {
    let home = TestHome(std::env::temp_dir().join(format!("rmt-attempt-{}", storage::unique())));
    let ledger = Ledger::new(&home.0);
    let attempt = OperationAttempt {
        id: rmt_workbench::token().unwrap(),
        number: 1,
    };
    (home, ledger, attempt)
}
fn owner() -> HashSet<String> {
    HashSet::from(["A".into()])
}

#[test]
fn historical_evidence_is_bound_to_the_original_write_and_never_infers_a_commit() {
    use crate::domain::Effect;
    use crate::tool_grants::Domain;
    let caller = Source::service(Domain::Automation, "test", &"a".repeat(64));
    let binding = json!({"plugin":"writer","server":"worker","rawName":"append",
        "definition":"def","sourceStamp":"stamp","argumentsDigest":fingerprint(&json!({"text":"row"}))});
    let owner = super::owner(&caller, "stamp", &binding);
    let key = history_key(
        &owner,
        "scope",
        &binding,
        binding["argumentsDigest"].as_str().unwrap(),
    );
    for (unsent, observed, expected) in [
        (true, None, Value::Null),
        (false, None, Value::Null),
        (false, Some("other"), Value::Null),
        (false, Some("applied"), json!("applied")),
        (false, Some("partial"), json!("partial")),
    ] {
        let (home, ledger, attempt) = fixture();
        let error = if unsent {
            CallError::Timeout("blocked".into()).before_dispatch()
        } else {
            CallError::Reported {
                message: "private".into(),
                hint: None,
                timeout: false,
                effect: Some(Effect::Applied),
            }
        };
        let evidence = error.evidence();
        ledger
            .dispatch(
                &attempt,
                &owner,
                "args",
                Some(&key),
                || Err(error),
                || {
                    assert!(!unsent, "not sent");
                    observed
                },
            )
            .unwrap_err();
        let reopened = Ledger::new(&home.0);
        let read = || reopened.evidence(&attempt.id, &caller, "scope", &binding);
        let result = read().unwrap();
        assert_eq!(
            result["receipt"]["attempts"][0]["evidence"],
            json!(evidence)
        );
        assert_eq!(result["verified"], expected);
        assert!(
            reopened
                .evidence(&attempt.id, &caller, "other", &binding)
                .is_err()
        );
        let path = reopened.path(&attempt.id).unwrap();
        let (shard, mut bucket) = Bucket::begin(&path, false).unwrap();
        bucket.records[0].receipt.attempts[0].started_at = 0;
        bucket.save(shard).unwrap();
        assert!(read().is_err());
    }
    // A legacy receipt remains available under the original grant checks
    // but an exact request match must not add a historical grant to it.
    let (_home, ledger, attempt) = fixture();
    ledger
        .run(&attempt, &owner, "args", || Ok(Value::Null))
        .unwrap();
    assert!(
        ledger
            .evidence(&attempt.id, &caller, "scope", &binding)
            .is_err()
    );
    assert!(ledger.status(&attempt.id, &HashSet::from([owner])).is_ok());
}

#[test]
fn only_a_proven_unsent_identical_attempt_can_continue_and_a_refusal_is_terminal() {
    let (_home, ledger, mut attempt) = fixture();
    let result = ledger.run(&attempt, "A", "args", || {
        Err(CallError::Timeout("queue".into()).before_dispatch())
    });
    assert_eq!(result.unwrap_err().evidence(), DispatchEvidence::NotSent);
    for (number, caller, request) in [
        (1, "A", "args"),
        (3, "A", "args"),
        (2, "B", "args"),
        (2, "A", "other"),
    ] {
        attempt.number = number;
        assert!(
            ledger
                .run(&attempt, caller, request, || panic!("unrelated action"))
                .is_err()
        );
    }
    attempt.number = 2;
    assert!(
        ledger
            .run(&attempt, "A", "args", || Err(
                CallError::Cancelled.before_dispatch()
            ))
            .is_err()
    );
    attempt.number = 3;
    assert!(
        ledger
            .run(&attempt, "A", "args", || panic!("cancelled action"))
            .is_err()
    );
    assert!(
        ledger
            .status(&attempt.id, &HashSet::from(["B".into()]))
            .is_err()
    );
    let status = ledger.status(&attempt.id, &owner()).unwrap();
    assert_eq!(status.attempts.len(), 2);
    assert_eq!(status.attempts[1].state, AttemptState::Blocked);
}

#[test]
fn an_interruption_or_late_result_cannot_replace_another_attempt() {
    let (home, ledger, mut a) = fixture();
    ledger.claim(&a, "A", "a", None).unwrap();
    let b = OperationAttempt {
        id: rmt_workbench::token().unwrap(),
        number: 1,
    };
    ledger.run(&b, "A", "b", || Ok(json!(123))).unwrap();
    assert!(
        ledger
            .run(&a, "A", "a", || panic!("duplicate in flight"))
            .is_err()
    );
    let reopened = Ledger::new(&home.0);
    assert_eq!(
        reopened.status(&a.id, &owner()).unwrap().attempts[0].state,
        AttemptState::Unresolved
    );
    for n in [1, 2] {
        a.number = n;
        assert!(
            reopened
                .run(&a, "A", "a", || panic!("unresolved write"))
                .is_err()
        );
    }
    assert!(
        reopened
            .settle(&b, "A", "b", &Err(CallError::Changed), None)
            .is_err()
    );
    assert_eq!(
        reopened.status(&b.id, &owner()).unwrap().attempts[0].state,
        AttemptState::Returned
    );
}

#[test]
fn a_late_first_reply_cannot_replace_or_release_a_retry_in_flight() {
    let (_home, ledger, first) = fixture();
    let second = OperationAttempt {
        number: 2,
        ..first.clone()
    };
    ledger.claim(&first, "A", "a", None).unwrap();
    ledger
        .settle(
            &first,
            "A",
            "a",
            &Err(CallError::Timeout("busy".into()).before_dispatch()),
            None,
        )
        .unwrap();
    ledger.claim(&second, "A", "a", None).unwrap();
    assert!(
        ledger
            .settle(&first, "A", "a", &Ok(json!("late")), None)
            .is_err()
    );
    let record = ledger.status(&first.id, &owner()).unwrap();
    assert_eq!(record.attempts[0].state, AttemptState::Failed);
    assert_eq!(record.attempts[1].state, AttemptState::Unresolved);
    ledger
        .settle(&second, "A", "a", &Ok(json!("fresh")), None)
        .unwrap();
    assert_eq!(
        ledger.status(&first.id, &owner()).unwrap().attempts[1].state,
        AttemptState::Returned
    );
}

#[test]
fn a_contradictory_attempt_history_cannot_authorize_another_dispatch() {
    let (_home, ledger, mut a) = fixture();
    ledger.run(&a, "A", "a", || Ok(json!("committed"))).unwrap();
    let path = ledger.path(&a.id).unwrap();
    let (shard, mut data) = Bucket::begin(&path, false).unwrap();
    let record = &mut data.records[0].receipt;
    let mut spurious = record.attempts[0].clone();
    spurious.number = 2;
    spurious.state = AttemptState::Failed;
    spurious.evidence = DispatchEvidence::NotSent;
    record.attempts.push(spurious);
    data.save(shard).unwrap();
    assert!(ledger.status(&a.id, &owner()).is_err());
    a.number = 3;
    assert!(ledger.run(&a, "A", "a", || panic!("completed")).is_err());
}

#[test]
fn a_broken_record_never_becomes_an_empty_store() {
    let (_home, ledger, a) = fixture();
    ledger.run(&a, "A", "a", || Ok(Value::Null)).unwrap();
    let path = ledger.path(&a.id).unwrap();
    fs::write(&path, b"partial intent").unwrap();
    assert!(
        ledger
            .run(&a, "A", "a", || panic!("unrecorded action"))
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"partial intent");
}

#[test]
fn loss_of_final_persistence_does_not_convert_a_response_to_safe_replay() {
    let (_home, ledger, a) = fixture();
    let result = ledger.run(&a, "A", "a", || {
        fs::write(ledger.path(&a.id).unwrap(), b"lost").unwrap();
        Ok(json!("done"))
    });
    assert!(matches!(result, Err(CallError::Refused(_))));
    assert!(
        ledger
            .run(&a, "A", "a", || panic!("unsafe replay"))
            .is_err()
    );
}

#[test]
fn expired_or_compacted_ids_remain_spent() {
    let (_home, ledger, a) = fixture();
    ledger.run(&a, "A", "a", || Ok(Value::Null)).unwrap();
    let path = ledger.path(&a.id).unwrap();
    let (shard, mut bucket) = Bucket::begin(&path, false).unwrap();
    bucket.records[0].receipt.attempts[0].started_at = 0;
    bucket.save(shard).unwrap();
    let (mut shard, mut bucket) = Bucket::begin(&path, false).unwrap();
    assert!(ledger.status(&a.id, &owner()).is_err());
    bucket
        .reserve(
            &mut shard,
            &HashSet::new(),
            &rmt_workbench::token().unwrap(),
            now(),
        )
        .unwrap();
    assert!(bucket.records.is_empty());
    bucket.save(shard).unwrap();
    assert!(
        ledger
            .run(&a, "A", "a", || panic!("expired id reused"))
            .is_err()
    );
}

#[test]
fn losing_a_complete_archived_id_must_not_revive_an_operation() {
    for fault in ["delete", "truncate", "substitute"] {
        let (home, ledger, a) = fixture();
        ledger.run(&a, "A", "a", || Ok(Value::Null)).unwrap();
        let path = ledger.path(&a.id).unwrap();
        let (mut shard, mut data) = Bucket::begin(&path, false).unwrap();
        data.records[0].receipt.attempts[0].started_at = 0;
        data.reserve(
            &mut shard,
            &HashSet::new(),
            &rmt_workbench::token().unwrap(),
            now(),
        )
        .unwrap();
        data.save(shard).unwrap();
        let spent = path.with_extension("spent");
        match fault {
            "delete" => fs::remove_file(&spent).unwrap(),
            "truncate" => fs::write(&spent, []).unwrap(),
            _ => fs::write(&spent, rmt_workbench::token().unwrap()).unwrap(),
        }
        let reopened = Ledger::new(&home.0);
        let mut count = 1;
        let result = reopened.run(&a, "A", "a", || {
            count += 1;
            Ok(Value::Null)
        });
        assert_eq!(
            count, 1,
            "{fault} made the original action executable again"
        );
        assert!(result.is_err());
    }
}

#[test]
fn a_missing_published_shard_must_not_be_treated_as_unused() {
    let (home, ledger, a) = fixture();
    ledger.run(&a, "A", "a", || Ok(Value::Null)).unwrap();
    let path = ledger.path(&a.id).unwrap();
    fs::remove_file(path).unwrap();
    let reopened = Ledger::new(&home.0);
    let mut count = 1;
    let result = reopened.run(&a, "A", "a", || {
        count += 1;
        Ok(Value::Null)
    });
    assert_eq!(
        count, 1,
        "lost shard made the original action executable again"
    );
    assert!(result.is_err());
}

// Find another ordinary operation that exercises the same shard, or
// explicitly another one. The IDs carry no authority or input data.
fn another(ledger: &Ledger, a: &OperationAttempt, same: bool) -> OperationAttempt {
    let path = ledger.path(&a.id).unwrap();
    (0..100_000u32)
        .map(|n| OperationAttempt {
            id: format!("{n:032x}"),
            number: 1,
        })
        .find(|b| b.id != a.id && (ledger.path(&b.id).unwrap() == path) == same)
        .unwrap()
}

#[test]
fn the_index_selects_one_commit_across_interrupted_detail_publication() {
    let (home, ledger, a) = fixture();
    let path = ledger.path(&a.id).unwrap();
    let index = ledger.root.with_extension("index");
    let pending = path.with_added_extension("pending");
    assert!(ledger.status(&a.id, &owner()).is_err());
    assert!(!index.exists() && !ledger.root.exists());
    ledger.claim(&a, "A", "a", None).unwrap();
    let intent = fs::read(&path).unwrap();
    let unpublished = fs::read(&index).unwrap();
    ledger.settle(&a, "A", "a", &Ok(Value::Null), None).unwrap();
    let published = fs::read(&index).unwrap();

    // The process disappears just before, then just after, the index
    // replacement. Both cases have the exact same pair of data files.
    fs::rename(&path, &pending).unwrap();
    fs::write(&path, &intent).unwrap();
    for (bytes, expected) in [
        (unpublished, AttemptState::Unresolved),
        (published, AttemptState::Returned),
    ] {
        fs::write(&index, bytes).unwrap();
        let reopened = Ledger::new(&home.0);
        assert_eq!(
            reopened.status(&a.id, &owner()).unwrap().attempts[0].state,
            expected
        );
        assert!(pending.exists(), "query must not publish a pending file");
        assert_eq!(fs::read(&path).unwrap(), intent);
    }
    let reopened = Ledger::new(&home.0);
    let b = another(&reopened, &a, true);
    reopened.run(&b, "A", "b", || Ok(Value::Null)).unwrap();
    assert!(!pending.exists());
    assert_eq!(
        reopened.status(&a.id, &owner()).unwrap().attempts[0].state,
        AttemptState::Returned
    );
    assert!(
        reopened
            .run(&a, "A", "a", || panic!("late replay"))
            .is_err()
    );
}

#[test]
fn interrupted_archive_publication_recovers_both_members_before_the_next_write() {
    let (home, ledger, a) = fixture();
    ledger.run(&a, "A", "a", || Ok(Value::Null)).unwrap();
    let path = ledger.path(&a.id).unwrap();
    let spent = path.with_extension("spent");
    let (shard, mut bucket) = Bucket::begin(&path, false).unwrap();
    bucket.records[0].receipt.attempts[0].started_at = 0;
    bucket.save(shard).unwrap();
    let old = fs::read(&path).unwrap();
    let b = another(&ledger, &a, true);
    ledger.run(&b, "A", "b", || Ok(Value::Null)).unwrap();
    fs::rename(&spent, spent.with_added_extension("pending")).unwrap();
    fs::rename(&path, path.with_added_extension("pending")).unwrap();
    fs::write(&path, old).unwrap();
    let reopened = Ledger::new(&home.0);
    assert_eq!(
        reopened.status(&b.id, &owner()).unwrap().attempts[0].state,
        AttemptState::Returned
    );
    assert!(
        reopened
            .run(&a, "A", "a", || panic!("revived archived ID"))
            .is_err()
    );
    assert_eq!(fs::read(&spent).unwrap(), a.id.as_bytes());
    assert!(!spent.with_added_extension("pending").exists());
    assert!(!path.with_added_extension("pending").exists());
    assert!(reopened.status(&a.id, &owner()).is_err());
    assert!(reopened.status(&b.id, &owner()).is_ok());
}

#[test]
fn replacing_a_terminal_detail_with_an_older_unsent_detail_does_not_authorize_a_retry() {
    let (home, ledger, mut a) = fixture();
    let path = ledger.path(&a.id).unwrap();
    let _ = ledger.run(&a, "A", "a", || {
        Err(CallError::Timeout("queue".into()).before_dispatch())
    });
    let unsent = fs::read(&path).unwrap();
    a.number = 2;
    ledger.run(&a, "A", "a", || Ok(Value::Null)).unwrap();
    let returned = fs::read(&path).unwrap();
    fs::write(&path, unsent).unwrap();
    let reopened = Ledger::new(&home.0);
    assert!(
        reopened
            .run(&a, "A", "a", || panic!("stale retry"))
            .is_err()
    );
    assert!(reopened.status(&a.id, &owner()).is_err());
    let peer = another(&reopened, &a, false);
    reopened.run(&peer, "A", "b", || Ok(Value::Null)).unwrap();
    fs::write(&path, returned).unwrap();
    assert_eq!(
        reopened.status(&a.id, &owner()).unwrap().attempts[1].state,
        AttemptState::Returned
    );
    assert!(reopened.status(&peer.id, &owner()).is_ok());
}

#[test]
fn missing_index_damaged_index_or_missing_directory_cannot_bootstrap_a_clean_store() {
    let (home, ledger, a) = fixture();
    ledger.run(&a, "A", "a", || Ok(Value::Null)).unwrap();
    let index = ledger.root.with_extension("index");
    let original = fs::read(&index).unwrap();
    let refuse = || {
        let reopened = Ledger::new(&home.0);
        assert!(reopened.status(&a.id, &owner()).is_err());
        assert!(
            reopened
                .run(&a, "A", "a", || panic!("lost history"))
                .is_err()
        );
    };
    fs::remove_file(&index).unwrap();
    refuse();
    assert!(!index.exists());
    let mut altered: Value = serde_json::from_slice(&original).unwrap();
    altered["shards"] = json!({});
    fs::write(&index, altered.to_string()).unwrap();
    refuse();
    assert_eq!(fs::read_to_string(&index).unwrap(), altered.to_string());
    fs::write(&index, original).unwrap();
    let moved = home.0.join("saved");
    fs::rename(&ledger.root, &moved).unwrap();
    refuse();
    assert!(!ledger.root.exists());
    fs::rename(&moved, &ledger.root).unwrap();
    assert_eq!(
        ledger.status(&a.id, &owner()).unwrap().attempts[0].state,
        AttemptState::Returned
    );
}

#[test]
fn process_exit_between_side_effect_and_receipt_requires_reconciliation() {
    use std::{env, io::Write, process};
    const CHILD: &str = "RMT_TEST_RECEIPT_EXIT_ID";
    let home_for = |id: &str| env::temp_dir().join(format!("rmt-commit-exit-{id}"));
    if let Ok(id) = env::var(CHILD) {
        assert!(OperationAttempt::valid_id(&id));
        let home = home_for(&id);
        assert!(home.is_dir());
        let ledger = Ledger::new(&home);
        let _ = ledger.run(&OperationAttempt { id, number: 1 }, "A", "args", || {
            let mut file = fs::File::create_new(home.join("rows")).unwrap();
            file.write_all(b"one\n").unwrap();
            file.sync_all().unwrap();
            // No destructor or settle step runs in this child.
            process::exit(86);
        });
        panic!("the test writer never dispatched");
    }

    let mut a = OperationAttempt {
        id: rmt_workbench::token().unwrap(),
        number: 1,
    };
    let path = home_for(&a.id);
    fs::create_dir(&path).unwrap();
    let home = TestHome(path);
    let output = process::Command::new(env::current_exe().unwrap())
        .args(["--exact", "mcp::operations::tests::process_exit_between_side_effect_and_receipt_requires_reconciliation"])
        .env(CHILD, &a.id)
        .output().unwrap();
    assert_eq!(output.status.code(), Some(86), "{output:?}");
    let ledger = Ledger::new(&home.0);
    let receipt = ledger.status(&a.id, &owner()).unwrap();
    assert_eq!(receipt.attempts.len(), 1);
    assert_eq!(receipt.attempts[0].state, AttemptState::Unresolved);
    assert_eq!(receipt.attempts[0].evidence, DispatchEvidence::Unconfirmed);
    for number in [1, 2] {
        a.number = number;
        assert!(
            ledger
                .run(&a, "A", "args", || {
                    fs::OpenOptions::new()
                        .append(true)
                        .open(home.0.join("rows"))
                        .unwrap()
                        .write_all(b"again\n")
                        .unwrap();
                    Ok(Value::Null)
                })
                .is_err()
        );
    }
    assert_eq!(fs::read(home.0.join("rows")).unwrap(), b"one\n");
}

#[test]
fn capacity_compaction_keeps_the_in_flight_attempt_and_rejects_the_evicted_id() {
    let (home, ledger, active) = fixture();
    ledger.claim(&active, "A", "held", None).unwrap();
    let path = ledger.path(&active.id).unwrap();
    let candidates: Vec<_> = (0..100_000u32)
        .map(|n| OperationAttempt {
            id: format!("{n:032x}"),
            number: 1,
        })
        .filter(|a| a.id != active.id && ledger.path(&a.id).unwrap() == path)
        .take(RECENT)
        .collect();
    assert_eq!(candidates.len(), RECENT);
    for next in &candidates {
        ledger.run(next, "A", "step", || Ok(Value::Null)).unwrap();
    }
    ledger
        .settle(&active, "A", "held", &Ok(Value::Null), None)
        .unwrap();
    let reopened = Ledger::new(&home.0);
    assert_eq!(
        reopened.status(&active.id, &owner()).unwrap().attempts[0].state,
        AttemptState::Returned
    );
    assert_eq!(
        fs::read(path.with_extension("spent")).unwrap(),
        candidates[0].id.as_bytes()
    );
    assert!(reopened.status(&candidates[0].id, &owner()).is_err());
    assert!(
        reopened
            .run(&candidates[0], "A", "step", || panic!("evicted operation"))
            .is_err()
    );
    for current in &candidates[1..] {
        assert!(reopened.status(&current.id, &owner()).is_ok());
    }
}
