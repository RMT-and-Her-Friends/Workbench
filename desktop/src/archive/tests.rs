use super::*;
use crate::variables::Vars;

#[test]
fn invalid_edit_keeps_last_valid_macro_through_backup() {
    let db = library();
    let asset = db
        .store(&rmt_vision_source::Frame {
            width: 2,
            height: 2,
            x: 0,
            y: 0,
            rgba: [10, 12, 43, 255].repeat(4),
        })
        .unwrap();
    let mut doc = db.load().unwrap().document;
    let valid = json!({"id":"a","name":"测试","kind":"macro","steps":[{"id":"wait","kind":"wait","value":"500"}],"variables":[{"type":"image","name":"截图","value":asset}]});
    doc["items"] = json!([valid]);
    db.save(0, &doc).unwrap();
    doc["items"][0]["variables"] = json!([]);
    for rev in 1..4 {
        doc["items"][0]["steps"][0]["value"] = json!(format!("-{rev}"));
        db.save(rev, &doc).unwrap();
        assert_eq!(
            db.draft_base("a").unwrap(),
            json!({"revision":1,"item":valid})
        );
    }
    let saved = db.backup(false).unwrap();
    let package = unpack(&pack(&db, "backup", &saved).unwrap()).unwrap();
    assert_eq!(package.images.len(), 1);
    let restored = library();
    restored
        .commit(0, &package.payload["document"], Some(&package.payload))
        .unwrap();
    assert_eq!(restored.draft_base("a").unwrap()["item"], valid);
    assert_eq!(restored.load().unwrap().document, doc);
    assert!(crate::engine::Plan::build(&doc, "a").is_err());
    doc["items"][0]["steps"][0]["value"] = json!("250");
    restored.save(1, &doc).unwrap();
    assert!(restored.draft_base("a").unwrap().is_null());
}

#[test]
fn share_only_checks_selected_macros_and_dependencies() {
    let clean = json!({"id":"a","kind":"macro","name":"操作","steps":[{"id":"s1","kind":"wait","value":"1"}]});
    let draft = json!({"id":"b","kind":"macro","name":"草稿","steps":[{"id":"s2","kind":"wait","value":"?"}]});
    let mut source = json!({"version":1,"items":[clean,draft]});
    let scheme = json!({"items":[clean]});
    validate_share(&source, &scheme).unwrap();
    assert!(
        validate_share(&source, &source)
            .unwrap_err()
            .contains("草稿")
    );
    source["items"][0]["steps"] = json!([{"id":"s1","kind":"call","callee":"b"}]);
    assert!(
        validate_share(&source, &scheme)
            .unwrap_err()
            .contains("草稿")
    );
}

fn library() -> Library {
    Library::open(&std::env::temp_dir().join(uuid::Uuid::new_v4().to_string())).unwrap()
}
#[test]
fn transfer_to_empty_library_and_rollback() {
    let original = library();
    let image = original
        .store(&rmt_vision_source::Frame {
            width: 4,
            height: 4,
            x: 0,
            y: 0,
            rgba: [40, 50, 60, 255].repeat(16),
        })
        .unwrap();
    let mut doc = json!({"version":1,"items":[{"id":"demo","kind":"macro","name":"示例","parent":null,"steps":[{"id":"one","kind":"wait","value":"1"}],
        "variables":[{"name":"截图","value":image,"type":"image"}]}],"globals":[{"id":"n","name":"总计","value":"0","persistent":true}],"workspace":{"tabs":["demo"],"active":"demo"}});
    original.save(0, &doc).unwrap();
    let mut vars = Vars::from_item(&Value::Null, &doc["globals"]).unwrap();
    original
        .assign_global(&mut vars, "全局.总计", "42")
        .unwrap();
    original.begin("test", &doc["items"][0]).unwrap();
    original
        .finish("test", "success", json!({"trace":[]}))
        .unwrap();
    original.first_fire("once", 456).unwrap();
    let backup = original.backup(true).unwrap();
    assert_eq!(original.backup(false).unwrap()["runs"], json!([]));
    let bytes = pack(&original, "backup", &backup).unwrap();
    let copy = unpack(&bytes).unwrap();
    let other = library();
    for data in copy.images.values() {
        other.install(data).unwrap();
    }
    other
        .commit(0, &copy.payload["document"], Some(&copy.payload))
        .unwrap();
    assert_eq!(other.backup(true).unwrap(), backup);
    assert!(other.paused().unwrap());
    assert!(!other.first_fire("once", 456).unwrap());
    assert_eq!(
        other.image_bytes(&image).unwrap(),
        original.image_bytes(&image).unwrap()
    );
    assert!(unpack(&bytes[..bytes.len() / 2]).is_err());
    let mut broken = backup.clone();
    broken["runs"][0][4] = json!("incomplete");
    doc["items"] = json!([]);
    assert!(other.commit(1, &doc, Some(&broken)).is_err());
    assert_eq!(other.backup(true).unwrap(), backup);
    assert_eq!(other.load().unwrap().revision, 1);
    let mut share = backup["document"].clone();
    share["workspace"] = json!({"tabs":[],"active":null});
    let exported = pack(&original, "scheme", &json!({"document":share})).unwrap();
    let imported = unpack(&exported).unwrap();
    assert_eq!(imported.images.len(), 1);
    assert!(imported.payload.get("values").is_none());
    assert!(imported.payload.get("runs").is_none());
    let target = library();
    for data in imported.images.values() {
        target.install(data).unwrap();
    }
    target.save(0, &imported.payload["document"]).unwrap();
    let snapshot = target.load().unwrap();
    assert_eq!(snapshot.document, share);
    assert!(crate::engine::Plan::build(&snapshot.document, "demo").is_ok());
}
#[test]
fn reject_bad_archives() {
    for name in ["../overwrite", "resources/wrong.png", "extra"] {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(b"x").unwrap();
        assert!(unpack(&zip.finish().unwrap().into_inner()).is_err());
    }
}
#[test]
fn distinguish_text_and_image_and_reject_malformed_preview() {
    let mut doc = json!({"version":1,"workspace":{"tabs":[]},"items":[{"id":"m","name":"测试","kind":"macro","steps":[{"id":"s","kind":"text","value":"f".repeat(64)}]}]});
    assert!(resources(&json!({"document":doc})).unwrap().is_empty());
    assert!(check::document(&doc).is_ok());
    doc["items"][0]["rules"] = json!([null]);
    assert!(check::document(&doc).is_err());
    doc["items"][0]["rules"] = json!([]);
    doc["items"][0]["panel"] = json!([{"id":"x"}]);
    assert!(check::document(&doc).is_err());
}

#[test]
fn typed_image_bindings_survive_share_and_backup_without_history() {
    let db = library();
    let store = |color| {
        db.store(&rmt_vision_source::Frame {
            width: 2,
            height: 2,
            x: 0,
            y: 0,
            rgba: [color, 10, 20, 255].repeat(4),
        })
        .unwrap()
    };
    let a = store(30);
    let b = store(40);
    let mut doc = db.load().unwrap().document;
    doc["items"] = json!([
        {"id":"a","kind":"macro","name":"调用","steps":[
            {"id":"s1","kind":"call","value":"","callee":"b","bindings":{"pic":a,"source":"a".repeat(64)}},
            {"id":"s2","kind":"trigger","value":"","callee":"b","bindings":{"pic":b,"source":"b".repeat(64)}}
        ]},
        {"id":"b","kind":"macro","name":"子宏","variables":[
            {"id":"pic","name":"图片","parameter":true,"type":"image","value":""},
            {"id":"source","name":"文本","parameter":true,"type":"text","value":""}
        ],"steps":[{"id":"s3","kind":"return","value":""}]}
    ]);
    crate::engine::Plan::build(&doc, "a").unwrap();
    db.save(0, &doc).unwrap();
    for (kind, payload) in [
        ("scheme", json!({"document":doc})),
        ("backup", db.backup(false).unwrap()),
    ] {
        let package = unpack(&pack(&db, kind, &payload).unwrap()).unwrap();
        assert_eq!(package.images.len(), 2);
        for id in [&a, &b] {
            assert_eq!(package.images[id], db.image_bytes(id).unwrap());
        }
    }
}

#[test]
fn assignments_and_history_only_collect_image_targets() {
    let db = library();
    let store = |color| {
        db.store(&rmt_vision_source::Frame {
            width: 2,
            height: 2,
            x: 0,
            y: 0,
            rgba: [color, 10, 20, 255].repeat(4),
        })
        .unwrap()
    };
    let local = store(1);
    let global = store(2);
    let history = store(3);
    let digest = "a".repeat(64);
    let mut doc = db.load().unwrap().document;
    doc["globals"] = json!([
        {"id":"gi","name":"甲","type":"image","value":""},
        {"id":"gt","name":"乙","type":"text","value":""}
    ]);
    doc["items"] = json!([{"kind":"macro","id":"m","name":"测试","variables":[
        {"name":"甲","type":"text","value":""},{"name":"乙","type":"image","value":""}
    ],"steps":[
        {"kind":"set","id":"a","variable":"甲","value":digest},
        {"kind":"set","id":"b","variable":"全局.乙","value":digest},
        {"kind":"set","id":"c","variable":"全局.甲","value":global},
        {"kind":"loop","id":"d","value":"1","children":[{"kind":"set","id":"e","variable":"乙","value":local}]}
    ]}]);
    crate::engine::Plan::build(&doc, "m").unwrap();
    db.save(0, &doc).unwrap();
    db.begin("r", &doc["items"][0]).unwrap();
    db.finish("r","success",json!({"trace":[{"macroId":"m","id":"a","value":digest,
        "output":{"甲":digest},"variables":{"全局.乙":digest,"乙":history}}],"returns":{"甲":digest}})).unwrap();
    for (kind, payload, expected) in [
        ("scheme", json!({"document":doc}), 2),
        ("backup", db.backup(false).unwrap(), 2),
        ("backup", db.backup(true).unwrap(), 3),
    ] {
        let package = unpack(&pack(&db, kind, &payload).unwrap()).unwrap();
        assert_eq!(package.images.len(), expected);
        assert!(package.images.contains_key(&local) && package.images.contains_key(&global));
        assert_eq!(package.images.contains_key(&history), expected == 3);
    }
}

#[test]
fn trashed_and_draft_calls_keep_their_image_bindings() {
    let db = library();
    let image = db
        .store(&rmt_vision_source::Frame {
            width: 2,
            height: 2,
            x: 0,
            y: 0,
            rgba: [10, 20, 30, 255].repeat(4),
        })
        .unwrap();
    let mut doc = db.load().unwrap().document;
    doc["items"] = json!([
        {"id":"a","name":"调用方","kind":"macro","steps":[
            {"id":"c","kind":"call","value":"","callee":"b","bindings":{"pic":image,"note":"a".repeat(64)}}]},
        {"id":"b","name":"子宏","kind":"macro","variables":[
            {"id":"pic","name":"图片","type":"image","parameter":true,"value":""},
            {"id":"note","name":"备注","type":"text","parameter":true,"value":""}
        ],"steps":[{"id":"r","kind":"return","value":""}]}
    ]);
    db.save(0, &doc).unwrap();
    let mut deleted = doc.clone();
    deleted["trash"] = json!([{"id":"t","roots":["a","b"],"items":doc["items"]}]);
    deleted["items"] = json!([]);
    db.save(1, &deleted).unwrap();
    let package = unpack(&pack(&db, "backup", &db.backup(false).unwrap()).unwrap()).unwrap();
    let empty = library();
    for bytes in package.images.values() {
        empty.install(bytes).unwrap();
    }
    empty
        .commit(0, &package.payload["document"], Some(&package.payload))
        .unwrap();
    let mut restored = empty.load().unwrap().document;
    restored["items"] = restored["trash"][0]["items"].take();
    restored["trash"] = json!([]);
    empty.save(1, &restored).unwrap();
    crate::engine::Plan::build(&restored, "a").unwrap();
    assert_eq!(
        empty.image_bytes(&image).unwrap(),
        db.image_bytes(&image).unwrap()
    );

    // Only the last valid caller retains the binding. Both parameters later change types.
    let mut draft = doc.clone();
    draft["items"][0]["steps"] = json!([{"id":"bad","kind":"wait","value":"-1"}]);
    draft["items"][1]["steps"] = json!([{"id":"bad2","kind":"wait","value":"-1"}]);
    draft["items"][1]["variables"][0]["type"] = json!("text");
    draft["items"][1]["variables"][1]["type"] = json!("image");
    empty.save(2, &draft).unwrap();
    let mut legacy = empty.backup(false).unwrap();
    for base in legacy["bases"].as_object_mut().unwrap().values_mut() {
        base.as_object_mut().unwrap().remove("imageParams");
    }
    assert_eq!(resources(&legacy).unwrap(), BTreeSet::from([image.clone()]));
    draft["items"][1]["steps"] = doc["items"][1]["steps"].clone();
    empty.save(3, &draft).unwrap();
    assert!(empty.draft_base("b").unwrap().is_null());
    let backup = empty.backup(false).unwrap();
    let package = unpack(&pack(&empty, "backup", &backup).unwrap()).unwrap();
    assert_eq!(package.images.len(), 1);
    assert!(package.images.contains_key(&image));
}
