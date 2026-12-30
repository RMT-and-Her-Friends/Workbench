use super::*;
use std::cell::Cell;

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
        fs::create_dir(home.join("notes")).unwrap();
        fs::write(home.join("notes/entry"), b"before").unwrap();
        fs::write(home.join("history"), b"copy").unwrap();
        fs::write(home.join("other"), b"not owned").unwrap();
        Self { home, owner }
    }
    fn grant(&self) -> Grant {
        Grant {
            owner: self.owner.clone(),
            name: "example".into(),
            home: self.home.clone(),
            exchange: false,
            entries: vec!["notes".to_string(), "history".to_string()],
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

#[test]
#[cfg(windows)]
fn capacity_is_checked_in_the_actual_long_owner_directory() {
    use std::os::windows::ffi::OsStrExt;
    let f = Fixture::new();
    let dir = f.home.join("north".repeat(25)).join("south".repeat(29));
    fs::create_dir_all(&dir).unwrap();
    assert!(dir.as_os_str().encode_wide().count() > 260);
    assert!(copy::available(&dir).is_ok());
}

#[test]
fn cleared_owner_does_not_restore_old_records_or_purge_user_exports() {
    use crate::plugins::{Directory, erasure::Erasure};
    let f = Fixture::new();
    let mut grant = f.grant();
    grant.exchange = true;
    let first = grant.open().unwrap();
    let exported = first.exchange.unwrap().join("keep.txt");
    fs::write(&exported, "mine").unwrap();
    assert_eq!(fs::read(first.directory.join("history")).unwrap(), b"copy");
    let catalog = Directory::open(&f.home).0.snapshot();
    let offer = catalog
        .storage_request(
            "plugins.storage.erasePreview",
            &serde_json::json!({"name":"example","owner":grant.owner.key()}),
        )
        .unwrap();
    let approval = Erasure::review(&catalog, &offer).unwrap();
    let receipt = approval.apply(&catalog).unwrap();
    let reopened = grant.open().unwrap();
    assert_ne!(first.id, reopened.id);
    assert!(fs::read_dir(&reopened.directory).unwrap().next().is_none());
    assert_eq!(fs::read(f.home.join("history")).unwrap(), b"copy");
    assert_eq!(fs::read(exported).unwrap(), b"mine");
    let new_record = reopened.directory.join("history");
    fs::write(&new_record, "fresh").unwrap();
    assert_eq!(approval.apply(&catalog).unwrap(), receipt);
    assert_eq!(fs::read(new_record).unwrap(), b"fresh");
    assert_eq!(grant.open().unwrap().id, reopened.id);
}

#[test]
fn unknown_installs_cannot_claim_historical_paths_or_request_a_shared_root() {
    let f = Fixture::new();
    for name in history().keys() {
        let grant = Grant::new(name, &f.home, &f.owner, false);
        assert!(grant.entries.is_empty());
    }
    let mut issued = f.owner.clone();
    issued.lineage = Lineage::Distribution;
    assert!(
        Grant::new("unlisted", &f.home, &issued, false)
            .entries
            .is_empty()
    );
    for (name, keys) in history() {
        assert_eq!(Grant::new(name, &f.home, &issued, false).entries, *keys);
    }
    let private = Grant::new("example", &f.home, &f.owner, false)
        .open()
        .unwrap();
    assert_ne!(private.directory, f.home);
    assert!(fs::read_dir(private.directory).unwrap().next().is_none());
    assert!(private.exchange.is_none());
}

#[test]
fn historical_copy_is_verified_and_committed_once_without_rolling_back_new_edits() {
    let f = Fixture::new();
    let grant = f.grant();
    let first = grant.open().unwrap();
    let saved = first.directory.join("notes/entry");
    assert_eq!(fs::read(&saved).unwrap(), b"before");
    assert_eq!(fs::read(first.directory.join("history")).unwrap(), b"copy");
    assert!(!first.directory.join("other").exists());
    fs::write(&saved, "after").unwrap();
    assert_eq!(fs::read(f.home.join("notes/entry")).unwrap(), b"before");
    fs::write(f.home.join("notes/entry"), "older app").unwrap();
    let next = grant.open().unwrap();
    assert_eq!(first, next);
    assert_eq!(fs::read(&saved).unwrap(), b"after");
    fs::remove_dir_all(&first.directory).unwrap();
    assert!(grant.open().is_err());
    assert!(!first.directory.exists());
}

#[test]
fn insufficient_space_and_edited_sources_do_not_publish_partial_files() {
    let f = Fixture::new();
    let grant = f.grant();
    assert!(grant.provision(|_| Ok(3), |_| Ok(())).is_err());
    assert!(!grant.live().exists());
    let changed = Cell::new(false);
    let result = grant.provision(
        |_| Ok(u64::MAX),
        |point| {
            if point == Checkpoint::Copied {
                fs::write(f.home.join("notes/entry"), b"change").unwrap();
                changed.set(true)
            }
            Ok(())
        },
    );
    assert!(changed.get());
    assert!(result.is_err());
    assert!(!grant.live().exists());
    let saved = grant.open().unwrap();
    assert_eq!(
        fs::read(saved.directory.join("notes/entry")).unwrap(),
        b"change"
    );
}

#[test]
fn interruption_before_or_after_publication_recovers_without_replaying_migration() {
    for checkpoint in [
        Checkpoint::Reserved,
        Checkpoint::Copied,
        Checkpoint::Published,
    ] {
        let f = Fixture::new();
        let grant = f.grant();
        assert!(
            grant
                .provision(
                    |_| Ok(u64::MAX),
                    |point| {
                        if point == checkpoint {
                            Err("stopped".into())
                        } else {
                            Ok(())
                        }
                    }
                )
                .is_err()
        );
        assert_eq!(grant.live().is_dir(), checkpoint == Checkpoint::Published);
        if checkpoint == Checkpoint::Published {
            fs::write(f.home.join("history"), "other").unwrap()
        }
        let data = grant.open().unwrap();
        assert_eq!(fs::read(data.directory.join("history")).unwrap(), b"copy");
        assert_eq!(grant.open().unwrap(), data);
        assert!(fs::read_dir(f.owner.location()).unwrap().all(|item| {
            !item
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".staging-")
        }));
    }
}

#[test]
fn unexpected_files_in_the_copy_block_delivery_even_after_a_restart() {
    for checkpoint in [Checkpoint::Copied, Checkpoint::Published] {
        let f = Fixture::new();
        let grant = f.grant();
        let result = grant.provision(
            |_| Ok(u64::MAX),
            |point| {
                if point != checkpoint {
                    return Ok(());
                }
                let journal: Journal = read(&grant.state()).unwrap();
                let root = if point == Checkpoint::Published {
                    grant.live()
                } else {
                    grant.stage(&journal.publication.id)
                };
                fs::write(root.join("data/foreign"), b"unexpected").unwrap();
                if point == Checkpoint::Published {
                    return Err("stopped".into());
                }
                Ok(())
            },
        );
        assert!(result.is_err());
        if checkpoint == Checkpoint::Published {
            assert!(grant.open().is_err());
        } else {
            assert!(!grant.live().exists());
        }
        assert_eq!(fs::read(f.home.join("history")).unwrap(), b"copy");
    }
}

#[test]
fn an_ambiguous_file_or_damaged_marker_never_falls_back_to_legacy_or_empty_data() {
    let f = Fixture::new();
    let grant = f.grant();
    let alias = f.home.join("notes/alias");
    fs::hard_link(f.home.join("other"), &alias).unwrap();
    assert!(grant.open().is_err());
    fs::remove_file(alias).unwrap();
    let data = grant.open().unwrap();
    let raw = fs::read(data.directory.join("history")).unwrap();
    fs::write(grant.state(), b"{").unwrap();
    assert!(grant.open().is_err());
    assert_eq!(fs::read(data.directory.join("history")).unwrap(), raw);
    assert_eq!(fs::read(grant.state()).unwrap(), b"{");
}

#[test]
fn file_exchange_is_separate_from_the_private_copy_and_requires_its_own_permission() {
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
fn deep_existing_records_survive_verbatim_drive_paths_without_following_links() {
    let f = Fixture::new();
    let relative = Path::new("notes").join("x".repeat(72)).join("y".repeat(72));
    let source = f.home.join(&relative);
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("entry.json"), b"original").unwrap();
    let store = f.grant().open().unwrap();
    let path = store.directory.join(relative).join("entry.json");
    assert!(path.as_os_str().len() > 260);
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(fs::read(source.join("entry.json")).unwrap(), b"original");
}

#[cfg(windows)]
#[test]
fn a_redirected_history_folder_never_supplies_initial_records() {
    use std::os::windows::process::CommandExt;
    let f = Fixture::new();
    let empty = f.home.join("other-records");
    fs::create_dir(&empty).unwrap();
    fs::write(empty.join("outside"), b"original").unwrap();
    let alias = f.home.join("notes/junction");
    assert!(
        std::process::Command::new("cmd.exe")
            .current_dir(&f.home)
            .args([
                "/d",
                "/c",
                "mklink",
                "/J",
                r"notes\junction",
                "other-records"
            ])
            .creation_flags(0x08000000)
            .output()
            .unwrap()
            .status
            .success()
    );
    let g = f.grant();
    assert!(g.open().is_err());
    assert!(!g.live().exists());
    fs::remove_dir(alias).unwrap();
    assert_eq!(fs::read(empty.join("outside")).unwrap(), b"original");
}
