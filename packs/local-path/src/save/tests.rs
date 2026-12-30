use super::*;

#[cfg(windows)]
#[test]
fn creation_and_replacement_preserve_conflict_checks_in_long_directories() {
    use std::os::windows::ffi::OsStrExt;
    // TEMP can use an 8.3 user name, which is intentionally not an
    // approvable location. Use the same root as the other publish tests.
    let root = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("rmt-long-{:016x}", getrandom::u64().unwrap()));
    let folder = root.join("first".repeat(26)).join("second".repeat(22));
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("资料.csv");
    assert!(path.as_os_str().encode_wide().count() > 260);
    assert!(crate::validate_mutation(path.to_str().unwrap()).is_ok());
    assert!(!crate::allowed_name("Users", "RUNNER~1"));
    let cancel = AtomicBool::new(false);
    save(&path, b"first", None, &cancel).unwrap();
    assert!(matches!(
        save(&path, b"second", None, &cancel),
        Err(SaveError::Unchanged(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"first");
    let mut handles = open_path(&path, false, &cancel).unwrap();
    let source = lock_source(&path, handles.pop().unwrap()).unwrap();
    save(&path, b"last", Some((&source, b"first")), &cancel).unwrap();
    drop(source);
    drop(handles);
    assert_eq!(fs::read(&path).unwrap(), b"last");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}

// Inject the competing operation after the final source check and use the
// real OS exchange. Never rely on thread scheduling to hit this narrow gap.
fn race(
    during: impl FnOnce(&Path, &Path, &Path) -> Exchange,
    assert_result: impl FnOnce(&Path, &Path, &Path, SaveError),
) {
    publish(during, discard, assert_result)
}

fn publish(
    during: impl FnOnce(&Path, &Path, &Path) -> Exchange,
    discard_backup: impl FnOnce(&Path, &File) -> Result<(), String>,
    assert_result: impl FnOnce(&Path, &Path, &Path, SaveError),
) {
    let exe = std::env::current_exe().unwrap();
    let root = exe.with_file_name(format!("rmt-save-{:016x}", getrandom::u64().unwrap()));
    fs::create_dir(&root).unwrap();
    let path = root.join("note.csv");
    fs::write(&path, b"before").unwrap();
    let cancel = AtomicBool::new(false);
    let mut handles = open_path(&path, false, &cancel).unwrap();
    let source = lock_source(&path, handles.pop().unwrap()).unwrap();
    let mut paths = None;
    let error = save_with(
        &path,
        b"ours",
        Some((&source, b"before")),
        &cancel,
        |temp, target, backup| {
            paths = Some((temp.to_owned(), backup.to_owned()));
            during(temp, target, backup)
        },
        discard_backup,
    )
    .unwrap_err();
    drop(source);
    drop(handles);
    let (temp, backup) = paths.unwrap();
    assert_result(&temp, &path, &backup, error);
    fs::remove_dir_all(root).unwrap();
}

fn assert_retained(path: &Path, backup: &Path, error: SaveError, other: &[u8]) {
    let SaveError::Unknown(error) = error else {
        panic!("unexpected status: {error:?}");
    };
    assert!(
        error.contains("冲突") && error.contains(backup.to_str().unwrap()),
        "{error}"
    );
    assert_eq!(fs::read(path).unwrap(), b"ours");
    assert_eq!(fs::read(backup).unwrap(), other);
}

#[test]
fn late_replacement_retains_actual_displaced_file_even_for_identical_bytes() {
    for other in [b"theirs", b"before"] {
        race(
            |temp, target, backup| {
                fs::rename(target, target.with_extension("old")).unwrap();
                fs::write(target, other).unwrap();
                exchange(temp, target, backup)
            },
            |_, path, backup, error| assert_retained(path, backup, error, other),
        );
    }
}

#[test]
fn late_hard_link_does_not_discard_or_overwrite_the_linked_data() {
    race(
        |temp, target, backup| {
            fs::rename(target, target.with_extension("old")).unwrap();
            let other = target.with_extension("linked");
            fs::write(&other, b"theirs").unwrap();
            fs::hard_link(&other, target).unwrap();
            exchange(temp, target, backup)
        },
        |_, path, backup, _| {
            assert_eq!(fs::read(path.with_extension("linked")).unwrap(), b"theirs");
            let retained = if backup.exists() { backup } else { path };
            assert_eq!(fs::read(retained).unwrap(), b"theirs");
        },
    );
}

#[test]
fn late_symlink_cannot_change_the_referenced_document() {
    race(
        |temp, target, backup| {
            fs::rename(target, target.with_extension("old")).unwrap();
            let other = target.with_extension("document");
            fs::write(&other, b"theirs").unwrap();
            #[cfg(windows)]
            if let Err(error) = std::os::windows::fs::symlink_file(&other, target) {
                assert_eq!(error.raw_os_error(), Some(1314));
                eprintln!("Skipping symlink exchange: Windows did not grant symlink privileges.");
                return Exchange::Failed;
            }
            #[cfg(unix)]
            std::os::unix::fs::symlink(&other, target).unwrap();
            exchange(temp, target, backup)
        },
        |_, path, _, _| {
            assert_eq!(
                fs::read(path.with_extension("document")).unwrap(),
                b"theirs"
            );
        },
    );
}

#[test]
fn never_roll_back_over_another_edit_after_publication() {
    race(
        |temp, target, backup| {
            let result = exchange(temp, target, backup);
            fs::rename(target, target.with_extension("saved")).unwrap();
            fs::write(target, b"newest").unwrap();
            result
        },
        |_, path, backup, error| {
            let SaveError::Unknown(error) = error else {
                panic!("unexpected status: {error:?}");
            };
            assert!(error.contains(backup.to_str().unwrap()), "{error}");
            assert_eq!(fs::read(path).unwrap(), b"newest");
            assert_eq!(fs::read(path.with_extension("saved")).unwrap(), b"ours");
            assert_eq!(fs::read(backup).unwrap(), b"before");
        },
    );
}

#[test]
fn failure_before_exchange_cleans_only_our_stage() {
    race(
        |_, target, _| {
            fs::rename(target, target.with_extension("old")).unwrap();
            fs::write(target, b"theirs").unwrap();
            Exchange::Failed
        },
        |temp, path, _, error| {
            assert_eq!(error, SaveError::Unchanged(REPLACE_ERROR.into()));
            assert!(!temp.exists());
            assert_eq!(fs::read(path).unwrap(), b"theirs");
            assert_eq!(fs::read(path.with_extension("old")).unwrap(), b"before");
        },
    );
}

#[test]
fn backup_cleanup_failure_reports_an_applied_edit() {
    publish(
        exchange,
        |_, _| Err(WRITE_ERROR.into()),
        |_, path, backup, error| {
            let SaveError::Applied(message) = error else {
                panic!("unexpected status: {error:?}");
            };
            assert!(message.contains(backup.to_str().unwrap()));
            assert_eq!(fs::read(path).unwrap(), b"ours");
            assert_eq!(fs::read(backup).unwrap(), b"before");
        },
    );
}

#[cfg(windows)]
#[test]
fn partial_replace_retains_both_versions_and_reports_recovery_paths() {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    race(
        |_, target, backup| {
            fs::rename(target, backup).unwrap();
            fs::write(target, b"newest").unwrap();
            exchange_result(backup, Err(ERROR_ACCESS_DENIED.to_hresult().into()))
        },
        |temp, path, backup, error| {
            let SaveError::Unknown(error) = error else {
                panic!("unexpected status: {error:?}");
            };
            assert!(error.contains(backup.to_str().unwrap()), "{error}");
            assert!(error.contains(temp.to_str().unwrap()), "{error}");
            assert_eq!(fs::read(path).unwrap(), b"newest");
            assert_eq!(fs::read(temp).unwrap(), b"ours");
            assert_eq!(fs::read(backup).unwrap(), b"before");
        },
    );
}

#[cfg(unix)]
#[test]
fn non_cooperating_writer_changes_same_inode_during_exchange() {
    race(
        |temp, target, backup| {
            let mut writer = File::options().write(true).open(target).unwrap();
            let result = exchange(temp, target, backup);
            writer.write_all(b"theirs").unwrap();
            result
        },
        |_, path, backup, error| assert_retained(path, backup, error, b"theirs"),
    );
}
