use super::*;

fn query(tool: &str, args: Value) -> Result<Value, String> {
    execute(tool, &args.to_string(), &AtomicBool::new(false))
}

#[test]
fn filters_by_pid_and_case_insensitive_name_without_disclosing_paths() {
    let pid = std::process::id();
    let name = std::env::current_exe()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let value = query("list_processes", json!({"pid":pid})).unwrap();
    assert_eq!(value["count"], 1);
    assert_eq!(value["truncated"], false);
    let item = &value["processes"][0];
    assert_eq!(item["pid"], pid);
    assert_eq!(item["name"], name);
    assert_eq!(item["process_id"], Process::open(pid).unwrap().id());
    assert_eq!(item.as_object().unwrap().len(), 3);
    for args in [
        json!({"pid":pid}),
        json!({"name":name.to_ascii_uppercase()}),
        json!({"name":name,"pid":pid}),
    ] {
        assert_eq!(query("process_exists", args).unwrap()["exists"], true);
    }
    let mismatch = json!({"pid":pid,"name":"unrelated.exe"});
    assert_eq!(
        query("process_exists", mismatch.clone()).unwrap()["exists"],
        false
    );
    assert_eq!(query("list_processes", mismatch).unwrap()["count"], 0);
}

#[test]
fn invalid_filters_and_cancelled_queries_fail_closed() {
    for args in [
        json!({}),
        json!({"name":""}),
        json!({"pid":0}),
        json!({"pid":-1}),
        json!({"name":"*.exe"}),
        json!({"name":"C:\\test.exe"}),
        json!({"pid":1,"force":true}),
    ] {
        assert!(query("process_exists", args).is_err());
    }
    for tool in ["process_exists", "list_processes", "close_process"] {
        assert_eq!(
            execute(tool, "{}", &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
    }
}

#[test]
fn rejects_stale_or_protected_targets_and_never_accepts_a_bare_pid() {
    let pid = std::process::id();
    let mut current = Process::open(pid).unwrap();
    assert_eq!(
        close(&current.id(), &AtomicBool::new(false)).unwrap_err(),
        PROTECTED
    );
    current.created += 1;
    assert_eq!(
        close(&current.id(), &AtomicBool::new(false)).unwrap_err(),
        STALE
    );
    for args in [
        json!({"pid":pid}),
        json!({"process_id":pid.to_string()}),
        json!({"process_id":current.id(),"force":true}),
    ] {
        assert_eq!(query("close_process", args).unwrap_err(), BAD_ARGS);
    }
}
