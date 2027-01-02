use super::*;
use std::{fs, process::Command};
use uuid::Uuid;

fn temp() -> std::path::PathBuf {
    std::env::temp_dir().join(Uuid::new_v4().to_string())
}

fn legacy(root: &Path) {
    drop(Library::open(root).unwrap());
    Connection::open(root.join("library.sqlite3")).unwrap().execute_batch("ALTER TABLE library DROP COLUMN bases; ALTER TABLE library DROP COLUMN operation; UPDATE library SET revision=7; PRAGMA user_version=1;").unwrap();
}

#[test]
fn default_directory_upgrade() {
    let home = temp();
    let local = home.join("AppData/Local");
    let old = local.join("com.rmtfriends.workbench.desktop");
    legacy(&old);
    fs::create_dir_all(old.join("resources")).unwrap();
    fs::write(old.join("resources/a.png"), b"sample").unwrap();
    let original = fs::read(old.join("library.sqlite3")).unwrap();
    let lock = fs::File::open(old.join("library.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(crate::data_home::default_root(&home, &local).is_err());
    drop(lock);
    let dir = crate::data_home::default_root(&home, &local).unwrap();
    assert_eq!(dir, home.join(".rmt"));
    assert_eq!(fs::read(dir.join("resources/a.png")).unwrap(), b"sample");
    let db = Library::open(&dir).unwrap();
    let mut doc = db.load().unwrap().document;
    doc["workspace"]["right"] = json!(false);
    db.save(7, &doc).unwrap();
    drop(db);
    let path = crate::data_home::default_root(&home, &local).unwrap();
    let restored = Library::open(&path).unwrap().load().unwrap();
    assert_eq!(restored.document, doc);
    assert_eq!(restored.revision, 8);
    assert_eq!(
        fs::read_dir(dir.join("backups/recovery")).unwrap().count(),
        1
    );
    assert_eq!(fs::read(old.join("library.sqlite3")).unwrap(), original);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn full_database_rolls_back_and_retry_succeeds() {
    let root = temp();
    let db = Library::open(&root).unwrap();
    let mut doc = db.load().unwrap().document;
    doc["items"] = json!([
      {"id":"a","kind":"macro","steps":[{"id":"s","kind":"wait","value":"500"}]},
      {"id":"caller","kind":"macro","steps":[{"id":"c","kind":"call","callee":"a"}]},
      {"id":"other","kind":"macro","steps":[{"id":"o","kind":"wait","value":"1"}]}
    ]);
    db.save(0, &doc).unwrap();
    let before = db.backup(true).unwrap();
    {
        let conn = db.0.lock().unwrap();
        let pages: i64 = conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap();
        conn.pragma_update(None, "max_page_count", pages).unwrap();
    }
    doc["items"][0]["steps"][0]["value"] = json!("-2");
    doc["items"][0]["steps"][0]["note"] = json!("x".repeat(262144));
    let id = Uuid::new_v4().to_string();
    let failure = db.save_operation(1, &doc, &id).unwrap_err();
    assert!(failure.contains("full"), "{failure}");
    for key in ["a", "caller"] {
        assert!(matches!(db.launch_snapshot(key),Err(message) if message.contains("尚未保存")));
    }
    assert!(db.launch_snapshot("other").is_ok());
    assert_eq!(db.backup(true).unwrap(), before);
    assert_eq!(db.load().unwrap().revision, 1);
    db.0.lock()
        .unwrap()
        .pragma_update(None, "max_page_count", 10000)
        .unwrap();
    assert_eq!(db.save_operation(1, &doc, &id), Ok(2));
    assert_eq!(db.launch_snapshot("a").unwrap().revision, 2);
    assert!(crate::engine::Plan::build(&doc, "caller").is_err());
    assert_eq!(db.draft_base("a").unwrap()["revision"], 1);
    drop(db);
    assert_eq!(Library::open(&root).unwrap().load().unwrap().document, doc);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn version_two_upgrade_preserves_receipt() {
    let root = temp();
    let db = Library::open(&root).unwrap();
    let doc = db.load().unwrap().document;
    let id = Uuid::new_v4().to_string();
    db.save_operation(0, &doc, &id).unwrap();
    drop(db);
    Connection::open(root.join("library.sqlite3"))
        .unwrap()
        .execute_batch("ALTER TABLE library DROP COLUMN bases; PRAGMA user_version=2;")
        .unwrap();
    let db = Library::open(&root).unwrap();
    assert_eq!(db.save_operation(0, &doc, &id), Ok(1));
    assert_eq!(db.load().unwrap().revision, 1);
    assert!(
        fs::read_dir(root.join("recovery"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("v2-")
    );
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verified_upgrade_and_duplicate_receipt() {
    let root = temp();
    legacy(&root);
    let dir = root.join("recovery");
    fs::write(&dir, b"blocked").unwrap();
    let path = root.join("library.sqlite3");
    let bytes = fs::read(&path).unwrap();
    assert!(Library::open(&root).is_err());
    assert_eq!(bytes, fs::read(&path).unwrap());
    fs::remove_file(&dir).unwrap();
    let db = Library::open(&root).unwrap();
    let snap = db.load().unwrap();
    assert_eq!(snap.revision, 7);
    let copy = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    assert_eq!(copy.extension().unwrap(), "sqlite3");
    let saved = Connection::open(copy).unwrap();
    assert_eq!(
        saved
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        saved
            .query_row("SELECT revision FROM library", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
    drop(saved);
    let id = Uuid::new_v4().to_string();
    let mut doc = snap.document;
    assert_eq!(db.save_operation(7, &doc, &id), Ok(8));
    drop(db);
    let db = Library::open(&root).unwrap();
    assert_eq!(db.save_operation(7, &doc, &id), Ok(8));
    doc["workspace"]["right"] = json!(false);
    assert!(db.save_operation(7, &doc, &id).is_err());
    assert!(db.save_operation(8, &doc, &id).is_err());
    assert_eq!(db.load().unwrap().revision, 8);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn refuses_empty_corrupt_and_future_database() {
    let root = temp();
    fs::create_dir(&root).unwrap();
    let path = root.join("library.sqlite3");
    for data in [b"".as_slice(), b"broken"] {
        fs::write(&path, data).unwrap();
        assert!(Library::open(&root).is_err());
        assert_eq!(fs::read(&path).unwrap(), data);
    }
    fs::remove_file(&path).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version=99;")
        .unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(Library::open(&root).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "由中断恢复测试在独立进程调用"]
fn crash_child() {
    let root = std::env::temp_dir().join(
        Uuid::parse_str(&std::env::var("RMT_TEST_UUID").unwrap())
            .unwrap()
            .to_string(),
    );
    let db = Library::open(&root).unwrap();
    let mut doc = db.load().unwrap().document;
    doc["workspace"]["tabs"] = json!(["changed"]);
    let mode = std::env::var("RMT_TEST_PHASE").unwrap();
    if mode != "save" {
        use std::io::Write;
        let bytes = image(150);
        let id = db
            .install_with(&bytes, |file, raw| {
                if mode == "partial" {
                    file.write_all(&raw[..raw.len() / 2])?;
                    file.sync_all()?;
                    std::process::exit(77)
                }
                file.write_all(raw)
            })
            .unwrap();
        doc["items"][0]["variables"][0]["value"] = json!(id);
        if mode == "installed" {
            std::process::exit(77)
        }
    }
    let backup = json!({"values":[],"runs":[],"fired":[]});
    db.0.lock()
        .unwrap()
        .commit_hook(Some(|| -> bool { std::process::exit(77) }));
    db.commit(1, &doc, (mode == "restore").then_some(&backup))
        .unwrap();
}

fn image(red: u8) -> Vec<u8> {
    Library::encode(&rmt_vision_source::Frame {
        width: 2,
        height: 2,
        x: 0,
        y: 0,
        rgba: [red, 0, 0, 255].repeat(4),
    })
    .unwrap()
}

#[test]
fn restart_after_interrupted_save_and_restore() {
    let root = temp();
    let db = Library::open(&root).unwrap();
    let mut doc = db.load().unwrap().document;
    let original = db.install(&image(25)).unwrap();
    doc["items"] = json!([{"id":"a","kind":"macro","name":"测试","steps":[{"id":"x","kind":"wait","value":"20"}],"variables":[{"name":"原图","type":"image","value":original}]}]);
    db.save(0, &doc).unwrap();
    db.first_fire("timer", 1).unwrap();
    db.set_paused(false).unwrap();
    db.begin("run", &json!({"id":"a"})).unwrap();
    db.finish("run", "completed", json!([])).unwrap();
    let before = db.backup(true).unwrap();
    drop(db);
    for phase in ["save", "partial", "installed", "import", "restore"] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "storage::recovery::crash_child", "--ignored"])
            .env("RMT_TEST_UUID", root.file_name().unwrap())
            .env("RMT_TEST_PHASE", phase);
        assert_eq!(command.status().unwrap().code(), Some(77));
        let recovered = Library::open(&root).unwrap();
        assert_eq!(recovered.load().unwrap().revision, 1);
        assert_eq!(recovered.backup(true).unwrap(), before);
        assert_eq!(recovered.image_bytes(&original).unwrap(), image(25));
        let new_id = crate::vision::digest(&image(150));
        if matches!(phase, "save" | "partial") {
            assert!(recovered.image_bytes(&new_id).is_err());
        } else {
            assert_eq!(recovered.image_bytes(&new_id).unwrap(), image(150));
        }
        assert!(!recovered.paused().unwrap());
        assert!(!recovered.first_fire("timer", 1).unwrap());
    }
    fs::remove_dir_all(root).unwrap();
}
