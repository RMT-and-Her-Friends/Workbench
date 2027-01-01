use super::*;
use crate::plugins::Directory;
use std::sync::Arc;

impl Erasure {
    pub(in crate::plugins) fn stop_after_commit(&self, catalog: &Publication) {
        let result = self.commit(
            catalog,
            || Ok(()),
            |p| {
                assert_eq!(p, Checkpoint::Committed);
                Err("interrupted".into())
            },
        );
        assert_eq!(result.unwrap_err(), "interrupted");
    }
}

struct F {
    home: PathBuf,
    catalog: Arc<Publication>,
    live: PathBuf,
    item: Value,
}
impl F {
    fn new() -> Self {
        let home = std::env::temp_dir().join(format!("rmt-clear-{}", storage::unique()));
        fs::create_dir(&home).unwrap();
        let home = dunce::canonicalize(home).unwrap();
        let id = "b".repeat(64);
        let live = home.join("plugin-data/v1-test").join(&id);
        let item = json!({"name":"test","owner":id});
        fs::create_dir_all(live.join("tools/files")).unwrap();
        fs::write(live.join("tools/files/first"), b"one").unwrap();
        fs::write(live.join("tools/files/second"), b"two").unwrap();
        fs::write(live.join("workspace.json"), b"opaque damaged data").unwrap();
        let catalog = Directory::open(&home).0.snapshot();
        Self {
            home,
            catalog,
            live,
            item,
        }
    }
    fn state_dir(&self) -> PathBuf {
        self.live
            .with_file_name(format!(".cleared-{}", self.item["owner"].as_str().unwrap()))
    }
    fn plan(&self) -> Box<Erasure> {
        let p = inspect(&self.catalog, "plugins.storage.erasePreview", &self.item).unwrap();
        Erasure::review(&self.catalog, &p).unwrap()
    }
    fn query(&self, decision: &Erasure) -> Value {
        json!({"name":"test","owner":self.item["owner"],"operation":decision.0.operation})
    }
    fn stop_at(&self, point: Checkpoint) -> Value {
        let decision = self.plan();
        let query = self.query(&decision);
        assert_eq!(
            decision
                .commit(
                    &self.catalog,
                    || Ok(()),
                    |p| if p == point {
                        Err("interrupted".into())
                    } else {
                        Ok(())
                    }
                )
                .unwrap_err(),
            "interrupted"
        );
        assert_eq!(last_clear(&self.live).unwrap_err(), BUSY);
        let receipt = inspect(&self.catalog, "plugins.storage.eraseReceipt", &query).unwrap();
        assert_eq!(receipt["files"], 3);
        assert_ne!(receipt["state"], "complete");
        query
    }
}
impl Drop for F {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

#[test]
fn an_unknown_retained_owner_is_shown_as_an_independent_copy() {
    let f = F::new();
    let list = list(&f.catalog).unwrap();
    assert_eq!(list["items"][0]["sourceKind"], "copy");
    assert!(f.plan().text().contains("资料来源　已卸载 · 独立副本"));
}

#[test]
fn restarting_at_every_boundary_only_continues_the_confirmed_retirement() {
    for point in [
        Checkpoint::Committed,
        Checkpoint::Renamed,
        Checkpoint::Detached,
        Checkpoint::Removed,
        Checkpoint::Receipt,
    ] {
        let f = F::new();
        let query = f.stop_at(point);
        let retired = Ledger::at(&f.live).unwrap();
        let locked = retired.current().unwrap().unwrap();
        assert!(
            !serde_json::to_string(&locked)
                .unwrap()
                .contains("tools/files")
        );
        if point != Checkpoint::Committed {
            fs::create_dir(&f.live).unwrap();
            fs::write(f.live.join("new"), "later").unwrap();
        }
        let cold = Directory::open(&f.home).0.snapshot();
        let receipt = resume(&cold, &query).unwrap();
        assert_eq!(receipt["state"], "complete");
        assert_eq!(receipt, resume(&cold, &query).unwrap());
        assert_eq!(
            receipt,
            inspect(&cold, "plugins.storage.eraseReceipt", &query).unwrap()
        );
        if point != Checkpoint::Committed {
            assert_eq!(fs::read(f.live.join("new")).unwrap(), b"later");
        } else {
            assert!(!f.live.exists())
        }
        assert_eq!(last_clear(&f.live).unwrap().unwrap(), query["operation"]);
        assert_eq!(fs::read_dir(f.state_dir()).unwrap().count(), 2);
    }
}

#[test]
fn adding_unconfirmed_content_stops_recovery_without_removing_it() {
    for point in [
        Checkpoint::Committed,
        Checkpoint::Detached,
        Checkpoint::Removed,
    ] {
        let f = F::new();
        let query = f.stop_at(point);
        let dir = if point == Checkpoint::Committed {
            f.live.clone()
        } else {
            f.state_dir()
                .join(format!("retired-{}", query["operation"].as_str().unwrap()))
        };
        let added = dir.join("tools/keep");
        fs::write(&added, "new file").unwrap();
        assert!(resume(&f.catalog, &query).is_err());
        assert_eq!(fs::read(&added).unwrap(), b"new file");
        assert!(last_clear(&f.live).is_err());
        fs::remove_file(added).unwrap();
        assert_eq!(resume(&f.catalog, &query).unwrap()["state"], "complete");
    }
}

#[test]
fn no_raw_path_hard_link_or_unrecognized_root_is_accepted() {
    let f = F::new();
    for name in ["..", "../else", "TEST", "~1", ".", "x/y", "test."] {
        assert!(
            inspect(
                &f.catalog,
                "plugins.storage.erasePreview",
                &json!({"name":name,"owner":f.item["owner"]})
            )
            .is_err()
        )
    }
    let file = f.home.join("outside");
    fs::write(&file, b"unrelated").unwrap();
    let linked = f.live.join("tools/hardlink");
    fs::hard_link(&file, &linked).unwrap();
    assert!(inspect(&f.catalog, "plugins.storage.erasePreview", &f.item).is_err());
    fs::remove_file(linked).unwrap();
    fs::write(f.live.join("unexpected"), "backup").unwrap();
    assert!(inspect(&f.catalog, "plugins.storage.erasePreview", &f.item).is_err());
    assert_eq!(fs::read(file).unwrap(), b"unrelated");
}

#[test]
fn replay_cannot_remove_a_second_generation_even_after_an_identical_recreation() {
    let f = F::new();
    let first = f.plan();
    let q = f.query(&first);
    let receipt = first.apply(&f.catalog).unwrap();
    fs::create_dir_all(f.live.join("tools/files")).unwrap();
    fs::write(f.live.join("tools/files/first"), b"one").unwrap();
    fs::write(f.live.join("tools/files/second"), b"two").unwrap();
    fs::write(f.live.join("workspace.json"), b"opaque damaged data").unwrap();
    assert_eq!(receipt, first.apply(&f.catalog).unwrap());
    let second = f.plan();
    assert_ne!(first.0.operation, second.0.operation);
    let next = second.apply(&f.catalog).unwrap();
    assert_ne!(receipt, next);
    assert_eq!(resume(&f.catalog, &q).unwrap(), receipt);
    assert_eq!(
        inspect(&f.catalog, "plugins.storage.eraseReceipt", &q).unwrap(),
        receipt
    );
}

#[test]
fn corrupt_state_and_an_unacknowledged_retirement_block_data_access() {
    let f = F::new();
    let query = f.stop_at(Checkpoint::Detached);
    let dir = f.state_dir();
    fs::write(dir.join("state.json"), "{").unwrap();
    assert!(last_clear(&f.live).is_err());
    assert!(resume(&f.catalog, &query).is_err());
    assert!(
        dir.join(format!("retired-{}", query["operation"].as_str().unwrap()))
            .exists()
    );
}
