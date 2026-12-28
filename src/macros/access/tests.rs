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
        .reconcile(root, &lib, "macro.open", &Value::Null, None, None)
        .unwrap();
    let calls = Arc::new(Mutex::new(vec![]));
    let tools = vec![external(calls.clone())];
    let ts = &lib["items"][0]["triggers"];
    let p = ledger.plan(&lib, "parent", &tools, Some(ts)).unwrap();
    assert!(!ledger.allowed("parent", &p, true));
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
    ledger
        .reconcile(
            root,
            &lib,
            "macro.put",
            &Value::Null,
            Some(&lib),
            Some(("parent".into(), p.scope)),
        )
        .unwrap();
    let mut ledger = Ledger::default();
    ledger
        .reconcile(root, &lib, "macro.open", &Value::Null, None, None)
        .unwrap();
    let p = ledger.plan(&lib, "parent", &tools, Some(ts)).unwrap();
    assert!(ledger.allowed("parent", &p, true));
    assert!(!ledger.allowed(
        "child",
        &ledger.plan(&lib, "child", &tools, None).unwrap(),
        false
    ));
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
        assert!(!ledger.allowed("parent", &candidate, true));
    }
    let mut strict = tools.clone();
    strict[0].spec["strict"] = json!(true);
    assert!(ledger.plan(&lib, "parent", &strict, Some(ts)).is_err());
    assert!(ledger.plan(&lib, "parent", &[], Some(ts)).is_err());
    lib["items"][1]["steps"][0]["args"]["text"] = json!("fixed");
    let next = ledger
        .plan(&lib, "parent", &tools, Some(&lib["items"][0]["triggers"]))
        .unwrap();
    assert!(!ledger.allowed("parent", &next, true));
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
        None,
    )
    .unwrap();
    let ok = |b: &Ledger, l: &Value| {
        b.allowed("parent", &b.plan(l, "parent", &[], None).unwrap(), false)
    };
    assert!(ok(&book, &lib));
    let mut edit = lib.clone();
    edit["items"][0]["name"] = json!("重命名");
    edit["items"][1]["steps"][0]["note"] = json!("备注");
    book.reconcile(root, &edit, "macro.put", &Value::Null, Some(&lib), None)
        .unwrap();
    assert!(ok(&book, &edit));
    edit["items"][1]["steps"][0]["value"] = json!(2);
    edit["items"][1]["trusted"] = json!(true);
    edit["items"][1]["source"] = json!("自建");
    book.reconcile(root, &edit, "macro.open", &Value::Null, None, None)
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
        None,
    )
    .unwrap();
    assert!(book.plan(&lib, "parent", &[], None).is_err());
    for method in ["macro.importPackage", "macro.restore", "macro.put"] {
        let mut b = Ledger::default();
        b.reconcile(root, &lib, method, &Value::Null, Some(&empty), None)
            .unwrap();
        assert_ne!(b.rows["child"].source, "自建");
        assert!(b.rows["child"].manual.is_none());
    }
    fs::write(root.join("macros/access.json"), b"broken").unwrap();
    assert!(book.check(root).is_err());
    assert!(
        book.reconcile(root, &lib, "macro.open", &Value::Null, None, None)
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
