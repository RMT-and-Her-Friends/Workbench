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
    let mut ledger = Ledger::for_provider("a".repeat(64), "e".repeat(64));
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
    let mut ledger = Ledger::for_provider("a".repeat(64), "e".repeat(64));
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
    let mut book = Ledger::for_provider("a".repeat(64), "e".repeat(64));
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
        let mut b = Ledger::for_provider("a".repeat(64), "e".repeat(64));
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
    let mut ledger = Ledger::for_provider("a".repeat(64), "e".repeat(64));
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
        let mut book = Ledger::for_provider("a".repeat(64), "e".repeat(64));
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

// Both an earlier scoped grant and a pre-identity trusted flag lack the
// installation evidence required to resume either a manual run or a timer.
fn legacy(root: &Path, lib: &Value, tools: &[Entry]) -> Value {
    let mut old = Ledger::for_provider("a".repeat(64), "e".repeat(64));
    old.reconcile(root, lib, "macro.open", &Value::Null, None)
        .unwrap();
    let mut disk = serde_json::to_value(&old.rows).unwrap();
    let ts = &lib["items"][0]["triggers"];
    disk["parent"].as_object_mut().unwrap().remove("trusted");
    disk["parent"]["source"] = json!("导入");
    disk["parent"]["manual"] = json!(old.plan(lib, "parent", tools, None).unwrap().scope);
    disk["parent"]["automatic"] = json!(old.plan(lib, "parent", tools, Some(ts)).unwrap().scope);
    disk["child"]["source"] = json!("自建");
    disk["child"]["trusted"] = json!(true);
    disk
}

fn backup(root: &Path, bytes: &[u8]) -> std::path::PathBuf {
    root.join(format!(
        "macros/access.before-{}.json",
        crate::plugins::digest(bytes)
    ))
}

#[test]
fn scoped_storage_keeps_the_original_ledger_at_long_profile_paths() {
    let temp = Temp::new();
    let root = temp
        .0
        .join("profile".repeat(11))
        .join("plugin-data")
        .join("v1-example")
        .join("a".repeat(64))
        .join("service/data");
    fs::create_dir_all(root.join("macros")).unwrap();
    let lib = program();
    let tools = vec![external(Arc::default())];
    let original = serde_json::to_vec(&legacy(&root, &lib, &tools)).unwrap();
    fs::write(root.join("macros/access.json"), &original).unwrap();
    let saved = backup(&root, &original);
    assert!(saved.as_os_str().len() > 260);
    let mut next = Ledger::for_provider("b".repeat(64), "d".repeat(64));
    next.reconcile(&root, &lib, "macro.open", &Value::Null, None)
        .unwrap();
    assert_eq!(fs::read(saved).unwrap(), original);
    assert!(next.rows.values().all(|r| !r.trusted()));
}

#[test]
fn legacy_and_other_service_grants_never_arm_existing_timers() {
    let Temp(ref root) = Temp::new();
    let lib = program();
    let tools = vec![external(Arc::default())];
    let original = serde_json::to_vec_pretty(&legacy(root, &lib, &tools)).unwrap();
    let file = root.join("macros/access.json");
    fs::write(&file, &original).unwrap();
    let open = |stamp: &str| {
        let mut book = Ledger::for_provider(stamp.repeat(64), "e".repeat(64));
        book.reconcile(root, &lib, "macro.open", &Value::Null, None)
            .unwrap();
        book
    };
    let require_review = |book: &Ledger, expected: bool| {
        for ts in [None, Some(&lib["items"][0]["triggers"])] {
            assert_eq!(
                book.plan(&lib, "parent", &tools, ts).unwrap().needs_review,
                expected
            );
        }
        assert_eq!(
            book.plan(&lib, "child", &tools, None).unwrap().needs_review,
            expected
        );
    };
    let mut current = open("b");
    require_review(&current, true);
    assert_eq!(current.rows["child"].source, "自建");
    assert_eq!(current.rows["parent"].source, "导入");
    assert_eq!(fs::read(backup(root, &original)).unwrap(), original);
    let plan = current.plan(&lib, "parent", &tools, None).unwrap();
    let binding = plan.binding("revision", "parent", "trust");
    let review = current.issue(binding.clone(), &plan).unwrap();
    assert!(
        review["summary"][0]
            .as_str()
            .is_some_and(|s| s.contains("将信任") || s.contains("触发器"))
    );
    current.consume(&review["ticket"], &binding).unwrap();
    current.trust(root, &plan).unwrap();
    let granted = fs::read(&file).unwrap();
    for _ in 0..3 {
        require_review(&open("b"), false);
        assert_eq!(fs::read(&file).unwrap(), granted);
    }
    // A replacement with the same library and tool metadata has no grant.
    require_review(&open("c"), true);
    assert_eq!(fs::read(backup(root, &granted)).unwrap(), granted);
    require_review(&open("b"), true);
    assert_eq!(fs::read(backup(root, &original)).unwrap(), original);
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
        "owner",
        "revision",
    ] {
        let Temp(ref root) = Temp::new();
        let mut disk = legacy(root, &lib, &tools);
        let file = root.join("macros/access.json");
        match mode {
            "content" => disk["parent"]["content"] = json!("other"),
            "owner" => disk = json!({"version":1,"providerStamp":"","rows":{}}),
            "revision" => disk = json!({"version":2,"providerStamp":"a".repeat(64),"rows":{}}),
            "backup" => (),
            flag => disk["parent"][flag] = json!(true),
        }
        let original = serde_json::to_vec(&disk).unwrap();
        fs::write(&file, &original).unwrap();
        if mode == "backup" {
            fs::write(backup(root, &original), b"unrelated").unwrap();
        }
        let mut book = Ledger::for_provider("a".repeat(64), "e".repeat(64));
        let result = book.reconcile(root, &lib, "macro.open", &Value::Null, None);
        if matches!(mode, "backup" | "unknown" | "owner" | "revision") {
            assert!(result.is_err() && !book.valid);
            assert_eq!(fs::read(&file).unwrap(), original);
            continue;
        }
        result.unwrap();
        for _ in 0..2 {
            assert_eq!(book.rows["parent"].blocked, mode == "blocked");
            for ts in [None, Some(&lib["items"][0]["triggers"])] {
                assert!(
                    !book
                        .plan(&lib, "parent", &tools, ts)
                        .is_ok_and(|p| !p.needs_review)
                );
            }
            book.reconcile(root, &lib, "macro.open", &Value::Null, None)
                .unwrap();
        }
    }
}

#[test]
fn a_copied_or_unbound_macro_ledger_keeps_prohibitions_but_not_authority() {
    let Temp(ref root) = Temp::new();
    let lib = program();
    let path = root.join("macros/access.json");
    let mut book = Ledger::for_provider("a".repeat(64), "b".repeat(64));
    book.reconcile(root, &lib, "macro.open", &Value::Null, None)
        .unwrap();
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["rows"]["parent"]["trusted"] = json!(true);
    saved["rows"]["child"]["blocked"] = json!(true);
    for version in [2, 1] {
        if version == 1 {
            saved["version"] = json!(1);
            saved.as_object_mut().unwrap().remove("storageId");
        }
        let bytes = serde_json::to_vec(&saved).unwrap();
        fs::write(&path, &bytes).unwrap();
        let mut new = Ledger::for_provider("a".repeat(64), "c".repeat(64));
        new.reconcile(root, &lib, "macro.open", &Value::Null, None)
            .unwrap();
        assert!(!new.rows["parent"].trusted);
        assert!(new.rows["child"].blocked);
        assert_eq!(fs::read(backup(root, &bytes)).unwrap(), bytes);
    }
}

#[test]
fn device_change_is_outside_the_reviewed_input_scope() {
    let Temp(ref root) = Temp::new();
    let mut lib = program();
    let mut ledger = Ledger::for_provider("a".repeat(64), "e".repeat(64));
    ledger
        .reconcile(root, &lib, "macro.open", &Value::Null, None)
        .unwrap();
    let mut tool = external(Default::default());
    tool.spec["group"] = json!("input");
    let tools = [tool];
    lib["items"][1]["steps"][0]["args"] = json!({"backend":"ahi","ahi_profile":"K1-M11"});
    let before = ledger.plan(&lib, "parent", &tools, None).unwrap();
    lib["items"][1]["steps"][0]["args"]["ahi_profile"] = json!("K2-M12");
    let after = ledger.plan(&lib, "parent", &tools, None).unwrap();
    assert!(!after.scope.is_subset(&before.scope));
}

#[test]
fn automatic_input_requires_a_stop_key_even_inside_a_child() {
    let Temp(ref root) = Temp::new();
    let lib = program();
    let mut ledger = Ledger::for_provider("a".repeat(64), "e".repeat(64));
    ledger
        .reconcile(root, &lib, "macro.open", &Value::Null, None)
        .unwrap();
    let calls = Arc::new(Mutex::new(vec![]));
    let mut tool = external(calls.clone());
    tool.spec["group"] = json!("input");
    let plan = ledger
        .plan(&lib, "parent", &[tool], Some(&lib["items"][0]["triggers"]))
        .unwrap();
    let mut permit = Permit {
        automatic: true,
        input: plan.input,
        ..Default::default()
    };
    assert!(permit.check_stop_key(false).is_err());
    assert!(permit.check_stop_key(true).is_ok());
    permit.automatic = false;
    assert!(permit.check_stop_key(false).is_ok());
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn asynchronous_launch_refreshes_presets_and_checks_the_original_grant() {
    use crate::macros::tasks::Context;
    let Temp(ref root) = Temp::new();
    let mut manager = Manager {
        access: Ledger::for_provider("a".repeat(64), "b".repeat(64)),
        ..Default::default()
    };
    let lib = json!({"version":1,"items":[
        {"kind":"macro","id":"parent","name":"父","steps":[
          {"kind":"call","id":"spawn","mode":"async","macroId":"child","args":{},"linkedPresetId":"p"}]},
        {"kind":"macro","id":"child","name":"子","steps":[
          {"kind":"return","id":"r","value":{"$var":"参数.x"}}],
          "action":{"enabled":true,"inputs":[{"id":"i","name":"x","type":"number","default":1}],
          "presets":[{"id":"p","name":"常用","args":{"x":7}}]}}
    ]});
    let save = |m: &mut Manager, library: Value| {
        let previous = m.book.snapshot_before_edit();
        let params =
            json!({"revision":m.book.revision(),"library":library,"created":["parent","child"]});
        m.book.save(&mut Default::default(), root, &params).unwrap();
        m.access
            .reconcile(
                root,
                m.book.current().unwrap(),
                "macro.put",
                &params,
                Some(
                    previous
                        .as_deref()
                        .unwrap_or(&json!({"version":1,"items":[]})),
                ),
            )
            .unwrap();
    };
    save(&mut manager, lib);
    let mut permit = Permit::default();
    manager
        .check_run(root, "parent", &json!({}), &mut vec![], &mut permit)
        .unwrap();
    let revision = manager.book.revision().to_owned();
    let snapshot = manager.book.program(root, &revision).unwrap();
    let engine = Engine::from_library(&snapshot, "parent", vec![]).unwrap();
    let context = Context::root(
        manager.runs.tasks.clone(),
        snapshot.clone(),
        (Arc::new(Registry::open(root)), permit),
        &engine,
        Arc::new(|_, _| true),
        "job",
        "parent",
    )
    .unwrap();
    let mut updated = snapshot.as_ref().clone();
    updated["items"][1]["action"]["presets"][0]["args"]["x"] = json!(19);
    save(&mut manager, updated.clone());
    let launch = || context.prepare_spawn("child", Some("p"), Default::default());
    assert_eq!(launch().unwrap().0.run(|_| true).unwrap(), Some(json!(19)));
    let safe = updated.clone();
    updated["items"][1]["steps"] = json!([{"id":"extra","kind":"variable","op":"set","scope":"shared","name":"unexpected","value":1}]);
    save(&mut manager, updated);
    assert!(launch().is_err());
    save(&mut manager, safe);
    assert!(launch().is_ok());
    manager.access.rows.get_mut("child").unwrap().reset();
    manager.access.save(root).unwrap();
    assert!(launch().is_err());
}
