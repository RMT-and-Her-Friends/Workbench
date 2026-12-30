use super::*;
use serde_json::json;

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
    ledger.claim(&a, "A", "a").unwrap();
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
            .settle(&b, "A", "b", &Err(CallError::Changed))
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
    ledger.claim(&first, "A", "a").unwrap();
    ledger
        .settle(
            &first,
            "A",
            "a",
            &Err(CallError::Timeout("busy".into()).before_dispatch()),
        )
        .unwrap();
    ledger.claim(&second, "A", "a").unwrap();
    assert!(ledger.settle(&first, "A", "a", &Ok(json!("late"))).is_err());
    let record = ledger.status(&first.id, &owner()).unwrap();
    assert_eq!(record.attempts[0].state, AttemptState::Failed);
    assert_eq!(record.attempts[1].state, AttemptState::Unresolved);
    ledger
        .settle(&second, "A", "a", &Ok(json!("fresh")))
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
    let mut data = Bucket::open(&path).unwrap();
    let record = &mut data.records[0].receipt;
    let mut spurious = record.attempts[0].clone();
    spurious.number = 2;
    spurious.state = AttemptState::Failed;
    spurious.evidence = DispatchEvidence::NotSent;
    record.attempts.push(spurious);
    data.save(&path).unwrap();
    assert!(ledger.status(&a.id, &owner()).is_err());
    a.number = 3;
    assert!(ledger.run(&a, "A", "a", || panic!("completed")).is_err());
}

#[test]
fn a_broken_record_never_becomes_an_empty_store() {
    let (_home, ledger, a) = fixture();
    fs::create_dir_all(&ledger.root).unwrap();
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
    let mut bucket = Bucket::open(&path).unwrap();
    bucket.records[0].receipt.attempts[0].started_at = 0;
    bucket.save(&path).unwrap();
    assert!(ledger.status(&a.id, &owner()).is_err());
    bucket
        .reserve(
            &path,
            &HashSet::new(),
            &rmt_workbench::token().unwrap(),
            now(),
        )
        .unwrap();
    assert!(bucket.records.is_empty());
    bucket.save(&path).unwrap();
    assert!(
        ledger
            .run(&a, "A", "a", || panic!("expired id reused"))
            .is_err()
    );
}
