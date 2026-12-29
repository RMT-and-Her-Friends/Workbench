use super::*;
use crate::macro_engine::Engine;
use std::{fs, sync::Mutex};

struct Temp(std::path::PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(storage::unique());
        fs::create_dir_all(dir.join("macros")).unwrap();
        Self(dunce::canonicalize(dir).unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn program() -> Value {
    json!({"version":1,"items":[
        {"kind":"macro","id":"parent","name":"父宏","steps":[
            {"kind":"call","id":"first","macroId":"child","args":{"text":"a"}},
            {"kind":"call","id":"second","macroId":"child","args":{"text":"b"}}],
            "triggers":[{"kind":"interval","enabled":true,"seconds":1,"id":"timer"}]},
        {"kind":"macro","id":"child","name":"子宏","action":{"enabled":true,"inputs":[{"name":"text","type":"text","required":true}]},
        "steps":[{"kind":"tool","plugin":"demo","server":"demo/test","rawName":"write","definition":"v2:write",
            "args":{"text":{"$var":"参数.text"}},"id":"tool"}]}
    ]})
}
fn external(calls: Arc<Mutex<Vec<String>>>) -> Entry {
    Entry {
        spec: json!({"plugin":"demo","name":"demo_write","server":"demo/test","rawName":"write",
        "definition":"full","macroDefinition":"v2:write","sourceStamp":"stamp","group":"external",
        "parameters":{"type":"object","properties":{"text":{"type":"string"}}},"approval":true}),
        remember: None,
        invoke: Arc::new(move |args, _| {
            calls
                .lock()
                .unwrap()
                .push(args["text"].as_str().unwrap().into());
            Ok(json!(true))
        }),
    }
}

#[test]
fn dynamic_arguments_are_reviewed_together_and_execute_without_interaction_after_restart() {
    let Temp(ref root) = Temp::new();
    let mut lib = program();
    let mut ledger = Ledger::default();
    ledger
        .reconcile(root, &lib, "macro.open", &Value::Null, None)
        .unwrap();
    let calls = Arc::new(Mutex::new(vec![]));
    let tools = vec![external(calls.clone())];
    let ts = &lib["items"][0]["triggers"];
    let p = ledger.plan(&lib, "parent", &tools, Some(ts)).unwrap();
    assert!(p.needs_review);
    assert!(p.summary.iter().any(|l| l.contains("动态参数")));
    let binding = p.binding("rev", "parent", "save");
    let t = ledger.issue(binding.clone(), &p).unwrap();
    assert!(
        ledger
            .consume(&t["ticket"], &p.binding("rev", "child", "save"))
            .is_err()
    );
    assert!(ledger.consume(&t["ticket"], &binding).is_err());
    let t = ledger.issue(binding.clone(), &p).unwrap();
    ledger.consume(&t["ticket"], &binding).unwrap();
    ledger.trust(root, &p).unwrap();
    let mut ledger = Ledger::default();
    ledger
        .reconcile(root, &lib, "macro.open", &Value::Null, None)
        .unwrap();
    let p = ledger.plan(&lib, "parent", &tools, Some(ts)).unwrap();
    assert!(!p.needs_review);
    assert!(
        !ledger
            .plan(&lib, "child", &tools, None)
            .unwrap()
            .needs_review
    );
    for _ in 0..2 {
        let mut run = tools.clone();
        p.restrict(&mut run);
        Engine::from_library(&lib, "parent", run)
            .unwrap()
            .run(|event| {
                assert!(event.get("ticket").is_none());
                true
            })
            .unwrap();
    }
    assert_eq!(*calls.lock().unwrap(), ["a", "b", "a", "b"]);
    assert_eq!(tools[0].spec["approval"], true);
    for key in ["sourceStamp", "definition", "macroDefinition"] {
        let mut changed = tools.clone();
        changed[0].spec[key] = json!("new");
        let candidate = ledger.plan(&lib, "parent", &changed, Some(ts)).unwrap();
        assert_ne!(
            p.binding("rev", "parent", "trust"),
            candidate.binding("rev", "parent", "trust")
        );
    }
    let mut strict = tools.clone();
    strict[0].spec["strict"] = json!(true);
    assert!(ledger.plan(&lib, "parent", &strict, Some(ts)).is_err());
    assert!(ledger.plan(&lib, "parent", &[], Some(ts)).is_err());
    lib["items"][1]["steps"][0]["args"]["text"] = json!("fixed");
    let next = ledger
        .plan(&lib, "parent", &tools, Some(&lib["items"][0]["triggers"]))
        .unwrap();
    assert!(!next.needs_review);
}

#[test]
fn only_authored_additions_are_local_and_external_changes_invalidate_ancestors() {
    let Temp(ref root) = Temp::new();
    let empty = json!({"version":1,"items":[]});
    let mut lib = program();
    lib["items"][1]["steps"] = json!([{"kind":"return","id":"ret","value":1}]);
    let mut book = Ledger::default();
    book.reconcile(
        root,
        &lib,
        "macro.put",
        &json!({"created":["parent","child"]}),
        Some(&empty),
    )
    .unwrap();
    let ok = |b: &Ledger, l: &Value| !b.plan(l, "parent", &[], None).unwrap().needs_review;
    assert!(ok(&book, &lib));
    let mut edit = lib.clone();
    edit["items"][0]["name"] = json!("重命名");
    edit["items"][1]["steps"][0]["note"] = json!("备注");
    book.reconcile(root, &edit, "macro.put", &Value::Null, Some(&lib))
        .unwrap();
    assert!(ok(&book, &edit));
    edit["items"][1]["steps"][0]["value"] = json!(2);
    edit["items"][1]["trusted"] = json!(true);
    edit["items"][1]["source"] = json!("自建");
    book.reconcile(root, &edit, "macro.open", &Value::Null, None)
        .unwrap();
    assert!(!ok(&book, &edit));
    book.rows.get_mut("child").unwrap().blocked = true;
    book.save(root).unwrap();
    book.reconcile(
        root,
        &lib,
        "macro.restore",
        &json!({"item":"child"}),
        Some(&edit),
    )
    .unwrap();
    assert!(book.plan(&lib, "parent", &[], None).is_err());
    for method in ["macro.importPackage", "macro.restore", "macro.put"] {
        let mut b = Ledger::default();
        b.reconcile(root, &lib, method, &Value::Null, Some(&empty))
            .unwrap();
        assert_ne!(b.rows["child"].source, "自建");
        // A previously blocked ID must not acquire trust on reuse.
        assert!(b.rows["child"].blocked);
        assert!(!b.rows["child"].trusted());
        assert_eq!(b.rows["parent"].trusted(), method == "macro.importPackage");
    }
    fs::write(root.join("macros/access.json"), b"broken").unwrap();
    assert!(book.check(root).is_err());
    assert!(
        book.reconcile(root, &lib, "macro.open", &Value::Null, None)
            .is_err()
    );
    assert_eq!(
        fs::read(root.join("macros/access.json")).unwrap(),
        b"broken"
    );
}

#[test]
fn monitoring_includes_implicit_window_listing_and_a_separate_detector_grant() {
    let mut lib = program();
    lib["items"][0]["steps"] = json!([]);
    let mut detector = external(Arc::default());
    detector.spec["readOnly"] = json!(true);
    let mut windows = detector.clone();
    windows.spec["group"] = json!("desktop");
    windows.spec["rawName"] = json!("list_windows");
    let mut ledger = Ledger::default();
    ledger.rows.insert("parent".into(), Row::default());
    let rules = json!([{"kind":"poll","enabled":true,"node":{"plugin":"demo","server":"demo/test","rawName":"write",
        "args":{"window_id":{"$window":"测试"}}}}]);
    assert!(
        ledger
            .plan(
                &lib,
                "parent",
                std::slice::from_ref(&detector),
                Some(&rules)
            )
            .is_err()
    );
    let plan = ledger
        .plan(&lib, "parent", &[detector, windows], Some(&rules))
        .unwrap();
    assert_eq!(plan.monitors.len(), 2);
    assert!(plan.tools.is_empty());
}

#[test]
fn imported_and_local_sources_allow_edits_and_triggers_without_run_grants() {
    let Temp(ref root) = Temp::new();
    let mut lib = program();
    let triggers = lib["items"][0]["triggers"].take();
    let empty = json!({"version":1,"items":[]});
    let tools = vec![external(Arc::default())];
    for method in ["macro.put", "macro.importPackage"] {
        let mut book = Ledger::default();
        book.reconcile(
            root,
            &lib,
            method,
            &json!({"created":["parent","child"]}),
            Some(&empty),
        )
        .unwrap();
        assert!(
            !book
                .plan(&lib, "parent", &tools, None)
                .unwrap()
                .needs_review
        );
        let mut next = lib.clone();
        next["items"][0]["triggers"] = triggers.clone();
        next["items"][1]["steps"][0]["args"]["text"] = json!("edited");
        book.reconcile(root, &next, "macro.put", &Value::Null, Some(&lib))
            .unwrap();
        book.reconcile(root, &next, "macro.open", &Value::Null, None)
            .unwrap();
        for ts in [None, Some(&triggers)] {
            assert!(!book.plan(&next, "parent", &tools, ts).unwrap().needs_review);
        }
        book.rows.get_mut("child").unwrap().reset();
        assert!(
            book.plan(&next, "parent", &tools, Some(&triggers))
                .unwrap()
                .needs_review
        );
    }
}

// Construct the previous release's exact scoped permission format. The parent
// can call its child, but that never authorizes running the child separately.
fn scoped_fixture(root: &Path, lib: &Value, entries: &[Entry]) -> Value {
    let mut old = Ledger::default();
    old.reconcile(root, lib, "macro.open", &Value::Null, None)
        .unwrap();
    let mut disk = serde_json::to_value(&old.rows).unwrap();
    for row in disk.as_object_mut().unwrap().values_mut() {
        row.as_object_mut().unwrap().remove("trusted");
        row["revoked"] = json!(false);
        row["source"] = json!("导入");
    }
    disk["parent"]["manual"] = json!(old.plan(lib, "parent", entries, None).unwrap().scope);
    disk["parent"]["automatic"] = json!(
        old.plan(lib, "parent", entries, Some(&lib["items"][0]["triggers"]))
            .unwrap()
            .scope
    );
    disk
}

#[test]
fn verified_scopes_survive_restart_and_compatible_plugin_updates_without_widening() {
    let Temp(ref root) = Temp::new();
    let lib = program();
    let mut tools = vec![external(Arc::default())];
    let original = serde_json::to_vec_pretty(&scoped_fixture(root, &lib, &tools)).unwrap();
    let file = root.join("macros/access.json");
    let backup = root.join("macros/access.pre-trust.json");
    fs::write(&file, &original).unwrap();
    let open = |entries: &[Entry]| {
        let mut book = Ledger::default();
        book.reconcile_with_tools(root, &lib, "macro.open", &Value::Null, None, entries)
            .unwrap();
        book
    };
    // A disconnected plugin at first open must not discard its old grant.
    let mut offline = open(&[]);
    assert!(offline.pending());
    assert!(!offline.pin_contracts(&lib, &[]));
    assert!(offline.pin_contracts(&lib, &tools));
    assert!(!offline.pending());
    offline.save(root).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), original);
    let book = open(&tools);
    let ts = &lib["items"][0]["triggers"];
    let allowed = |b: &Ledger, entries: &[Entry], auto: bool| {
        !b.plan(&lib, "parent", entries, auto.then_some(ts))
            .unwrap()
            .needs_review
    };
    assert!(allowed(&book, &tools, true) && allowed(&book, &tools, false));
    assert!(book.plan(&lib, "child", &tools, None).unwrap().needs_review);
    let migrated = fs::read(&file).unwrap();
    tools[0].spec["sourceStamp"] = json!("new-package");
    tools[0].spec["definition"] = json!("new-presentation");
    let mut book = open(&tools);
    assert_eq!(fs::read(&file).unwrap(), migrated);
    assert!(allowed(&book, &tools, false) && allowed(&book, &tools, true));
    let mut changed = ts.clone();
    changed[0]["seconds"] = json!(30);
    assert!(
        book.plan(&lib, "parent", &tools, Some(&changed))
            .unwrap()
            .needs_review
    );
    let mut incompatible = tools.clone();
    incompatible[0].spec["macroDefinition"] = json!("v2:other");
    assert!(!allowed(&book, &incompatible, false));
    book.rows.get_mut("child").unwrap().reset();
    book.save(root).unwrap();
    assert!(!allowed(&open(&tools), &tools, true));
    assert_eq!(fs::read(&backup).unwrap(), original);
}

#[test]
fn migration_preserves_revocation_and_detects_changes_and_backup_conflicts() {
    let lib = program();
    let tools = vec![external(Arc::default())];
    for mode in [
        "blocked",
        "revoked",
        "auto_revoked",
        "content",
        "backup",
        "unknown",
    ] {
        let Temp(ref root) = Temp::new();
        let mut disk = scoped_fixture(root, &lib, &tools);
        let file = root.join("macros/access.json");
        match mode {
            "backup" => fs::write(root.join("macros/access.pre-trust.json"), b"unrelated").unwrap(),
            "content" => disk["child"]["content"] = json!("changed"),
            "unknown" => {
                disk.as_object_mut().unwrap().remove("parent");
            }
            _ => disk["parent"][mode] = json!(true),
        }
        let original = serde_json::to_vec(&disk).unwrap();
        fs::write(&file, &original).unwrap();
        let mut book = Ledger::default();
        let result =
            book.reconcile_with_tools(root, &lib, "macro.open", &Value::Null, None, &tools);
        if mode == "backup" {
            assert!(result.is_err() && !book.valid);
            assert_eq!(fs::read(file).unwrap(), original);
            continue;
        }
        result.unwrap();
        for _ in 0..2 {
            let manual = book.plan(&lib, "parent", &tools, None);
            assert_eq!(
                manual.is_ok_and(|p| !p.needs_review),
                mode == "auto_revoked",
                "{mode}"
            );
            assert!(
                !book
                    .plan(&lib, "parent", &tools, Some(&lib["items"][0]["triggers"]))
                    .is_ok_and(|p| !p.needs_review)
            );
            book.reconcile(root, &lib, "macro.open", &Value::Null, None)
                .unwrap();
        }
    }
}
