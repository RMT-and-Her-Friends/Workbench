use super::*;
use rmt_workbench::storage;
use std::{fs, path::PathBuf};

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("rmt-journal-{}", storage::unique()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn open(&self) -> Store {
        Store::open(&self.0, Arc::default())
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn event(index: usize) -> Entry {
    Entry {
        id: 0,
        time: now(),
        source: "macro".into(),
        level: if index.is_multiple_of(2) {
            "info"
        } else {
            "error"
        }
        .into(),
        trace: "task-1".into(),
        message: format!("运行 #{index}"),
        detail: json!({"macroId":"m1","nodeId":index,"step":"Action"}),
    }
}

#[test]
fn bounded_queue_filters_off_and_debug_before_enqueue_and_scrubs_payloads() {
    let (tx, rx) = mpsc::sync_channel(1);
    let client = Client {
        tx,
        state: Arc::default(),
    };
    let settings = Settings::default()
        .update(&json!({"level":"off","sources":{"macro":"debug"}}))
        .unwrap();
    client.state.update(&settings);
    client.record("app", "error", "", "not enabled", Value::Null);
    client.record("macro", "debug", "task-1", "Bearer PRIVATE", json!({
        "inputTokens":1,"outputTokens":2,"totalTokens":3,"nested":[{"access_token":"PRIVATE",
        "Authorization":"PRIVATE","api-key":"PRIVATE","password":"PRIVATE","url":"https://user:PRIVATE@host"}]
    }));
    client.record("macro", "error", "", "queue full", Value::Null);
    assert_eq!(client.state.dropped.load(Relaxed), 1);
    let Command::Write(entry) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(entry.trace, "task-1");
    assert!(!json!(entry).to_string().contains("PRIVATE"));
    assert_eq!(entry.detail["inputTokens"], 1);
    assert_eq!(entry.detail["outputTokens"], 2);
    assert_eq!(entry.detail["totalTokens"], 3);
    for msg in [
        "token=PRIVATE",
        "x-api-key: PRIVATE",
        "密码=PRIVATE",
        "密钥:PRIVATE",
        "验证码：PRIVATE",
        "登录口令 ＝ PRIVATE",
        "用户PIN=PRIVATE",
        "提示「令牌」：PRIVATE",
        r#"{"账户密码":"PRIVATE"}"#,
        "sk-PRIVATE",
        "http://host/a?q=PRIVATE",
        r#"{"apiKey":"PRIVATE"}"#,
    ] {
        assert!(!redact::text(msg, 128).contains("PRIVATE"));
    }
    assert!(redact::text(&"文".repeat(2000), 1024).len() <= 1024);
    assert_eq!(redact::text("monkey=2", 128), "monkey=2");
    for name in ["宏.短信验证码", "共享.pin", "局部.password"] {
        assert_eq!(
            redact::detail(&json!({"variable":name,"value":123456}))["value"],
            "[已隐藏]"
        );
    }
    assert!(
        redact::detail(&json!(vec!["文".repeat(1024); 100]))
            .to_string()
            .len()
            <= 4096
    );
}

#[test]
fn old_and_new_localized_credentials_are_hidden_in_history_and_exports() {
    let home = Home::new();
    let mut store = home.open();
    // A pre-upgrade entry stored before the free-text filter was fixed.
    let mut old = event(1);
    old.message = "密码=PRIVATE".into();
    old.detail = json!({"body":"验证码：PRIVATE"});
    store.write(old);
    drop(store);
    let mut store = home.open();
    let (tx, rx) = mpsc::sync_channel(1);
    let client = Client {
        tx,
        state: store.state.clone(),
    };
    client.record(
        "macro",
        "error",
        "令牌:PRIVATE",
        "密钥:PRIVATE",
        json!({"body":"验证码：PRIVATE"}),
    );
    let Command::Write(new) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert!(!json!(new).to_string().contains("PRIVATE"));
    store.write(new);
    let page = store.query(&json!({}), false).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert!(!page.to_string().contains("PRIVATE"));
    let export = store.query(&json!({}), true).unwrap();
    assert_eq!(export["count"], 2);
    assert!(
        !fs::read_to_string(export["path"].as_str().unwrap())
            .unwrap()
            .contains("PRIVATE")
    );
}

#[test]
fn settings_persist_and_level_overrides_apply_immediately() {
    let home = Home::new();
    let mut store = home.open();
    assert_eq!(
        store.handle("journal.settings", &Value::Null).unwrap(),
        json!({"level":"info","sources":{},"days":7,"maxMB":20})
    );
    let mut info = json!(store.settings);
    describe_sources(
        &mut info,
        ["timer".to_owned(), "app".to_owned()].into_iter(),
    );
    assert_eq!(
        info["availableSources"],
        json!(["app", "mcp", "plugin", "timer"])
    );
    assert_eq!(service_source("app"), "plugin");
    assert_eq!(service_source("timer"), "timer");
    assert!(!accepts(&store.state, "macro", "debug"));
    for patch in [
        json!({"level":"trace"}),
        json!({"days":0}),
        json!({"maxMB":513}),
        json!({"sources":{"bad/source":"debug"}}),
    ] {
        assert!(store.handle("journal.configure", &patch).is_err());
    }
    store
        .handle(
            "journal.configure",
            &json!({"level":"warn","sources":{"macro":"off","app":"debug"}}),
        )
        .unwrap();
    store.write(event(1));
    assert_eq!(store.recent.len(), 0);
    drop(store);
    let mut store = home.open();
    assert!(accepts(&store.state, "app", "debug"));
    assert!(!accepts(&store.state, "macro", "error"));
    assert!(!accepts(&store.state, "ai", "info"));
    store
        .handle("journal.configure", &json!({"sources":{}}))
        .unwrap();
    store.write(event(1));
    assert_eq!(*store.state.status.lock().unwrap(), (2, 1));
    store.handle("journal.clear", &Value::Null).unwrap();
    assert_eq!(*store.state.status.lock().unwrap(), (3, 0));
    assert_eq!(home.open().settings.level, "warn");
}

#[test]
fn pages_cross_cache_boundary_and_restart_without_repeats_and_export_ignores_cursor() {
    let home = Home::new();
    let mut store = home.open();
    for n in 0..520 {
        store.write(event(n));
    }
    let mut params = json!({"limit":500,"source":"macro","trace":"task-1","q":"ACtiOn"});
    let page = store.query(&params, false).unwrap();
    assert_eq!(page["items"][0]["detail"]["nodeId"], 519);
    assert_eq!(page["items"][0]["detail"]["itemId"], "m1");
    assert!(page["items"][0]["detail"].get("macroId").is_none());
    assert!(
        Filter::new(&json!({"itemId":"m1"}))
            .unwrap()
            .matches(&event(1))
    );
    assert_eq!(page["more"], true);
    params["before"] = page["items"][499]["id"].clone();
    let last = store.query(&params, false).unwrap();
    assert_eq!(last["items"].as_array().unwrap().len(), 20);
    assert_eq!(last["items"][0]["detail"]["nodeId"], 19);
    assert_eq!(last["more"], false);
    let first_id = page["items"][0]["id"].as_u64().unwrap();
    drop(store);
    let mut store = home.open();
    assert_eq!(store.query(&params, false).unwrap(), last);
    let mut next = event(520);
    next.time -= 10_000;
    store.write(next);
    assert!(store.last_id > first_id);
    let time = last["items"][0]["time"].as_u64().unwrap();
    let filtered = store
        .query(
            &json!({"macroId":"m1","nodeId":"19","from":time,"to":time,"level":"error"}),
            false,
        )
        .unwrap();
    assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    params["level"] = json!("error");
    params["limit"] = json!(1);
    params["path"] = json!("../../other");
    let export = store.query(&params, true).unwrap();
    let path = Path::new(export["path"].as_str().unwrap());
    assert_eq!(path.parent().unwrap(), home.0.join("exports"));
    assert_eq!(export["count"], 260);
    assert_eq!(fs::read_to_string(path).unwrap().lines().count(), 260);
    fs::write(home.0.join("logs/other.jsonl"), "keep").unwrap();
    store.handle("journal.clear", &Value::Null).unwrap();
    assert!(path.is_file());
    assert!(home.0.join("logs/other.jsonl").is_file());
    assert_eq!(
        home.open().query(&json!({}), false).unwrap()["items"],
        json!([])
    );
}

#[test]
fn rotates_by_day_and_size_and_prunes_cache_too() {
    let home = Home::new();
    let mut store = home.open();
    let mut old = event(0);
    old.time -= 86_400_000 * 3;
    store.write(old);
    store.write(event(1));
    store
        .handle("journal.configure", &json!({"days":1,"maxMB":1}))
        .unwrap();
    assert_eq!(store.recent.len(), 1);
    for i in 0..400 {
        let mut item = event(i);
        item.detail = json!({"data":"d".repeat(3500)});
        store.write(item);
    }
    assert!(store.recent.len() < 400);
    let count = store.recent.len();
    let size: u64 = fs::read_dir(home.0.join("logs"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().unwrap() == "jsonl")
        .map(|e| e.metadata().unwrap().len())
        .sum();
    assert!(size > 0 && size <= 1024 * 1024);
    drop(store);
    assert_eq!(
        home.open().query(&json!({"limit":500}), false).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        count
    );
}

#[test]
fn corrupt_records_are_skipped_and_partial_export_is_removed() {
    let home = Home::new();
    let mut store = home.open();
    store.write(event(1));
    drop(store);
    let path = fs::read_dir(home.0.join("logs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    use std::io::Write;
    fs::File::options()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(b"{")
        .unwrap();
    let mut store = home.open();
    let page = store.query(&json!({}), false).unwrap();
    assert!(page["warning"].is_string());
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert!(store.query(&json!({}), true).is_err());
    assert_eq!(fs::read_dir(home.0.join("exports")).unwrap().count(), 0);
}

#[test]
fn unavailable_storage_uses_bounded_memory_and_invalid_settings_fail_closed() {
    let home = Home::new();
    let logs = home.0.join("logs");
    fs::write(&logs, "unrelated").unwrap();
    let mut store = home.open();
    for n in 0..RECENT + 10 {
        store.write(event(n));
    }
    let page = store.query(&json!({}), false).unwrap();
    assert!(page["warning"].is_string());
    assert_eq!(store.recent.len(), RECENT);
    assert_eq!(fs::read_to_string(logs).unwrap(), "unrelated");

    let second = Home::new();
    fs::create_dir(second.0.join("logs")).unwrap();
    fs::write(second.0.join("logs/settings.json"), "{").unwrap();
    let mut store = second.open();
    store.write(event(1));
    let page = store.query(&json!({}), false).unwrap();
    assert!(page["warning"].is_string());
    assert_eq!(page["items"], json!([]));
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_neither_followed_nor_removed() {
    use std::os::unix::fs::symlink;
    let home = Home::new();
    let outside = Home::new();
    fs::create_dir(home.0.join("logs")).unwrap();
    let target = outside.0.join("note");
    let link = home.0.join("logs/rmt-log-1-1.jsonl");
    fs::write(&target, "keep").unwrap();
    symlink(&target, &link).unwrap();
    symlink(&outside.0, home.0.join("exports")).unwrap();
    let mut store = home.open();
    store.write(event(0));
    assert!(store.query(&json!({}), true).is_err());
    store.handle("journal.clear", &Value::Null).unwrap();
    assert!(link.is_symlink());
    assert_eq!(fs::read_to_string(target).unwrap(), "keep");
}
