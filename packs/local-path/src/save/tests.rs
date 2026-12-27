use super::*;

// Inject the competing operation after the final source check and use the
// real OS exchange. Never rely on thread scheduling to hit this narrow gap.
fn race(
    during: impl FnOnce(&Path, &Path, &Path) -> Exchange,
    assert_result: impl FnOnce(&Path, &Path, &Path, &str),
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
    )
    .unwrap_err();
    drop(source);
    drop(handles);
    let (temp, backup) = paths.unwrap();
    assert_result(&temp, &path, &backup, &error);
    fs::remove_dir_all(root).unwrap();
}

fn assert_retained(path: &Path, backup: &Path, error: &str, other: &[u8]) {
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
            assert_eq!(error, REPLACE_ERROR);
            assert!(!temp.exists());
            assert_eq!(fs::read(path).unwrap(), b"theirs");
            assert_eq!(fs::read(path.with_extension("old")).unwrap(), b"before");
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
