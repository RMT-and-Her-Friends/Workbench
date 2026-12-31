use super::*;
use serde_json::json;

struct Fixture {
    home: PathBuf,
    owner: Owner,
}

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("rmt-store-{}", storage::unique()));
        fs::create_dir(&path).unwrap();
        let home = dunce::canonicalize(path).unwrap();
        let owner = Owner::resolve(
            "example",
            &home,
            None,
            &"a".repeat(64),
            &"b".repeat(64),
            &home,
        );
        Self { home, owner }
    }
    fn grant(&self) -> Grant {
        Grant::new("example", &self.home, &self.owner, false)
    }
    fn installed(&self, source: &str, revision: &str) -> Grant {
        let name = "rmt-macro-service";
        let tree = package_digest(revision.as_bytes());
        let receipt = serde_json::from_value(json!({
            "name":name,"folder":name,"source":source,"revision":revision,"current":tree
        }))
        .unwrap();
        let owner = Owner::resolve(
            name,
            &self.home.join(name),
            Some(&receipt),
            &tree,
            &tree,
            &self.home,
        );
        Grant::new(name, &self.home, &owner, false)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

#[test]
fn service_starts_empty_and_verified_updates_keep_the_original_instance() {
    let f = Fixture::new();
    fs::create_dir(f.home.join("macros")).unwrap();
    let unrelated = f.home.join("macros/library.json");
    fs::write(&unrelated, b"unrelated").unwrap();
    let grant = f.installed("default", "one");
    let store = grant.open().unwrap();
    assert_ne!(store.directory, f.home);
    assert!(fs::read_dir(&store.directory).unwrap().next().is_none());
    let saved = store.directory.join("value");
    fs::write(&saved, b"private").unwrap();
    assert_eq!(f.installed("default", "two").open().unwrap(), store);
    assert_eq!(f.installed("rollback", "one").open().unwrap(), store);
    assert_eq!(fs::read(saved).unwrap(), b"private");
    assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
}

#[test]
fn cleared_owner_does_not_restore_old_records_or_purge_user_exports() {
    use crate::plugins::{
        Directory,
        erasure::{Erasure, resume},
    };
    let f = Fixture::new();
    let mut grant = f.grant();
    grant.exchange = true;
    let first = grant.open().unwrap();
    let exported = first.exchange.unwrap().join("keep.txt");
    fs::write(&exported, "mine").unwrap();
    fs::write(first.directory.join("history"), b"private").unwrap();
    let catalog = Directory::open(&f.home).0.snapshot();
    let offer = catalog
        .storage_request(
            "plugins.storage.erasePreview",
            &json!({"name":"example","owner":grant.owner.key()}),
        )
        .unwrap();
    let approval = Erasure::review(&catalog, &offer).unwrap();
    approval.stop_after_commit(&catalog);
    assert!(grant.open().is_err());
    let receipt = resume(
        &catalog,
        &json!({
            "name":"example", "owner":grant.owner.key(), "operation":offer["operation"]
        }),
    )
    .unwrap();
    assert_eq!(receipt["state"], "complete");
    let reopened = grant.open().unwrap();
    assert_ne!(first.id, reopened.id);
    assert!(fs::read_dir(&reopened.directory).unwrap().next().is_none());
    assert_eq!(fs::read(exported).unwrap(), b"mine");
    let new_record = reopened.directory.join("history");
    fs::write(&new_record, "fresh").unwrap();
    assert_eq!(approval.apply(&catalog).unwrap(), receipt);
    assert_eq!(fs::read(new_record).unwrap(), b"fresh");
    assert_eq!(grant.open().unwrap().id, reopened.id);
}

#[test]
fn a_committed_instance_keeps_its_original_receipts_and_private_data() {
    let f = Fixture::new();
    let grant = f.grant();
    grant.owner.prepare().unwrap();
    let data = grant.live().join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("value"), b"edited").unwrap();
    let id = "c".repeat(64);
    let publication = json!({
        "schema":1, "name":"example", "owner":grant.owner.key(), "id":id,
        "source":{"digest":"d".repeat(64),"entries":2,"bytes":5}
    });
    write(&grant.live().join("receipt.json"), &publication).unwrap();
    write(
        &grant.state(),
        &json!({"committed":true, "publication":publication}),
    )
    .unwrap();
    let original = fs::read(grant.state()).unwrap();
    let storage = grant.open().unwrap();
    assert_eq!(storage.id, id);
    assert_eq!(storage.directory, data);
    assert_eq!(fs::read(data.join("value")).unwrap(), b"edited");
    assert_eq!(fs::read(grant.state()).unwrap(), original);
    fs::remove_dir_all(&data).unwrap();
    assert!(grant.open().is_err());
    assert!(!data.exists());
}

#[test]
fn pending_publication_recovers_the_reserved_id_and_never_adopts_unexpected_data() {
    for published in [false, true] {
        for foreign in [false, true] {
            let f = Fixture::new();
            let grant = f.grant();
            grant.owner.prepare().unwrap();
            let journal = grant.journal().unwrap();
            let id = &journal.publication.id;
            let stage = grant.stage(id);
            if published {
                grant.publish(&journal).unwrap();
            }
            let root = if published {
                grant.live()
            } else {
                stage.clone()
            };
            if foreign {
                let data = root.join("data");
                fs::create_dir_all(&data).unwrap();
                let file = data.join("foreign");
                fs::write(&file, b"unexpected").unwrap();
                assert!(grant.open().is_err());
                assert!(grant.open().is_err());
                assert_eq!(fs::read(file).unwrap(), b"unexpected");
                assert_eq!(grant.live().exists(), published);
            } else {
                let store = grant.open().unwrap();
                assert_eq!(&store.id, id);
                assert_eq!(grant.open().unwrap(), store);
                assert!(!stage.exists());
                assert!(fs::read_dir(store.directory).unwrap().next().is_none());
            }
        }
    }
}

#[test]
fn lock_contention_and_damaged_receipts_never_replace_existing_data() {
    let f = Fixture::new();
    let grant = f.grant();
    let store = grant.open().unwrap();
    let saved = store.directory.join("value");
    fs::write(&saved, b"private").unwrap();
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .open(grant.owner.location().join("service-storage.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    assert_eq!(grant.open().unwrap_err(), BUSY);
    drop(lock);
    assert_eq!(grant.open().unwrap(), store);
    let marker = grant.live().join("receipt.json");
    let original = fs::read(&marker).unwrap();
    let alias = f.home.join("alias");
    fs::hard_link(&marker, &alias).unwrap();
    assert!(grant.open().is_err());
    fs::remove_file(alias).unwrap();
    fs::write(&marker, b"{").unwrap();
    assert!(grant.open().is_err());
    fs::write(&marker, original).unwrap();
    fs::remove_file(grant.state()).unwrap();
    assert!(grant.open().is_err());
    assert!(!grant.state().exists());
    assert_eq!(fs::read(saved).unwrap(), b"private");
}

#[test]
fn file_exchange_is_separate_from_private_storage_and_requires_its_own_permission() {
    let f = Fixture::new();
    let mut grant = f.grant();
    let private = grant.open().unwrap();
    assert!(private.exchange.is_none());
    grant.exchange = true;
    let exported = grant.open().unwrap().exchange.unwrap();
    assert!(exported.is_dir() && !exported.starts_with(f.owner.location()));
    fs::write(exported.join("user-copy"), b"export").unwrap();
    grant.exchange = false;
    assert!(grant.open().unwrap().exchange.is_none());
    assert_eq!(fs::read(exported.join("user-copy")).unwrap(), b"export");
}

#[test]
fn reopening_private_storage_preserves_deep_records() {
    let f = Fixture::new();
    let grant = f.grant();
    let store = grant.open().unwrap();
    let dir = store.directory.join("x".repeat(72)).join("y".repeat(72));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("entry.json");
    assert!(path.as_os_str().len() > 260);
    fs::write(&path, b"original").unwrap();
    assert_eq!(grant.open().unwrap(), store);
    assert_eq!(fs::read(path).unwrap(), b"original");
}
