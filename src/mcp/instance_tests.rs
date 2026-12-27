use super::{Entry, Registry};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(5);

struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        // Windows may briefly retain the child process's working directory.
        let deadline = Instant::now() + LIMIT;
        while fs::remove_dir_all(&self.0).is_err() && self.0.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn fixture(policy: Value) -> (Home, Arc<Registry>) {
    let home = Home(
        dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rmt-instance-{}", rmt_workbench::storage::unique())),
    );
    let root = home.0.join("plugins/probe");
    fs::create_dir_all(&root).unwrap();
    let manifest = json!({
        "$schema": "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
        "name": "probe",
        "extensions": {"local.rmt.workbench": {"services": {"worker": policy}}}
    });
    let mcp = json!({
        "$schema": "https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
        "mcpServers": {"worker": {"type": "stdio", "command": "node", "args": ["instances.mjs"]}}
    });
    fs::write(root.join("plugin.json"), manifest.to_string()).unwrap();
    fs::write(root.join("mcp.json"), mcp.to_string()).unwrap();
    fs::write(
        root.join("instances.mjs"),
        include_bytes!("../../conformance/fixtures/instances.mjs"),
    )
    .unwrap();
    let registry = Registry::open(&home.0, |_| {});
    let snapshot = registry.snapshot();
    let plugin = snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap();
    let change = json!({"name":"probe", "stamp":plugin["stamp"], "enabled":true});
    let enabled = registry
        .reload(Some(serde_json::from_value(change).unwrap()))
        .unwrap();
    assert_eq!(run(&registry).len(), 2, "{enabled}");
    (home, registry)
}

fn run(registry: &Arc<Registry>) -> Vec<Entry> {
    registry
        .entries()
        .into_iter()
        .filter(|e| e.spec["plugin"] == "probe")
        .collect()
}

fn call(tool: &Entry) -> Value {
    let (_, reply) = start(tool.clone(), json!({}));
    reply.recv_timeout(LIMIT).unwrap().unwrap()
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !ready() {
        assert!(Instant::now() < deadline, "fixture timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

type Reply = Receiver<Result<Value, String>>;

fn start(tool: Entry, args: Value) -> (Arc<AtomicBool>, Reply) {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (started, starting) = mpsc::sync_channel(0);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        started.send(()).unwrap();
        let result = (tool.invoke)(args.as_object().unwrap().clone(), &flag);
        drop(tool);
        let _ = tx.send(result.map_err(String::from));
    });
    starting.recv_timeout(LIMIT).unwrap();
    (cancel, rx)
}

fn queued(tool: Entry) -> (Arc<AtomicBool>, Reply) {
    queued_with(tool, json!({}))
}

fn queued_with(tool: Entry, args: Value) -> (Arc<AtomicBool>, Reply) {
    let pending = start(tool, args);
    assert_eq!(
        pending.1.recv_timeout(Duration::from_millis(150)),
        Err(RecvTimeoutError::Timeout)
    );
    pending
}

fn cancel_queued(tool: Entry) {
    let (cancel, reply) = queued(tool);
    cancel.store(true, Ordering::Release);
    assert!(
        reply
            .recv_timeout(LIMIT)
            .unwrap()
            .unwrap_err()
            .contains("取消")
    );
}

#[test]
fn shared_reuses_one_process_and_limits_calls_across_runs() {
    let (_home, registry) = fixture(json!({"instance":"shared", "concurrency":2}));
    let first = call(&run(&registry)[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let (_, a) = start(run(&registry)[0].clone(), json!({"hold":1}));
    let (_, b) = start(run(&registry)[1].clone(), json!({"hold":2}));
    until(|| data.join("entered-1").exists() && data.join("entered-2").exists());
    cancel_queued(run(&registry)[0].clone());
    let (_, next) = queued(run(&registry)[1].clone());
    fs::write(data.join("release"), "").unwrap();
    for reply in [a, b] {
        assert_eq!(
            reply.recv_timeout(LIMIT).unwrap().unwrap()["identity"],
            first["identity"]
        );
    }
    let last = next.recv_timeout(LIMIT).unwrap().unwrap();
    assert_eq!(last["identity"], first["identity"]);
    assert_eq!(last["call"], 4, "cancelled request reached the service");
}

#[test]
fn isolated_tools_share_only_their_own_run_and_release_the_child() {
    let (_home, registry) = fixture(json!({"instance":"isolated"}));
    let a = run(&registry);
    let b = run(&registry);
    let first = call(&a[0])["identity"].clone();
    let second = call(&b[0])["identity"].clone();
    for key in ["instance", "dir", "pid"] {
        assert_ne!(first[key], second[key]);
    }
    assert_eq!(first["data"], second["data"]);
    let dir = Path::new(first["dir"].as_str().unwrap());
    let keep = a[1].clone();
    drop(a);
    assert_eq!(call(&keep)["identity"], first);
    drop(keep);
    let args = json!({"checkPid":first["pid"]});
    until(|| {
        !dir.exists()
            && (b[1].invoke)(args.as_object().unwrap().clone(), &AtomicBool::new(false)).unwrap()["exited"]
                == true
    });
    assert!(Path::new(first["data"].as_str().unwrap()).is_dir());
    assert_eq!(call(&b[1])["identity"], second);
}

#[test]
fn exclusive_holds_the_lease_between_calls_until_the_last_clone_drops() {
    let (_home, registry) = fixture(json!({"instance":"exclusive"}));
    let owner = run(&registry);
    let first = call(&owner[0]);
    let keep = owner[1].clone();
    drop(owner);
    cancel_queued(run(&registry)[0].clone());
    let (_, next) = queued(run(&registry)[1].clone());
    assert_eq!(call(&keep)["identity"], first["identity"]);
    drop(keep);
    let last = next.recv_timeout(LIMIT).unwrap().unwrap();
    assert_eq!(last["identity"], first["identity"]);
    assert_eq!(last["call"], 3, "cancelled request reached the service");
}

#[test]
fn cancelling_an_active_exclusive_call_retires_the_unresponsive_connection() {
    let (_home, registry) = fixture(json!({"instance":"exclusive"}));
    let owner = run(&registry);
    let first = call(&owner[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let dir = Path::new(first["identity"]["dir"].as_str().unwrap());
    fs::write(dir.join("delay-close"), "").unwrap();
    let (cancel, busy) = start(owner[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    let (_, next) = queued_with(
        run(&registry)[0].clone(),
        json!({"checkPid":first["identity"]["pid"]}),
    );
    cancel.store(true, Ordering::Release);
    assert!(
        busy.recv_timeout(LIMIT)
            .unwrap()
            .unwrap_err()
            .contains("取消")
    );
    drop(owner);
    let new = next.recv_timeout(LIMIT).unwrap().unwrap();
    assert_ne!(first["identity"]["instance"], new["identity"]["instance"]);
    assert_eq!(new["exited"], true, "exclusive processes overlapped");
    assert!(!dir.exists());
}

#[test]
fn shutdown_waits_for_owned_directories_and_preserves_other_sessions() {
    let (home, registry) = fixture(json!({"instance":"isolated"}));
    let entries = run(&registry);
    let first = call(&entries[0])["identity"].clone();
    let dir = Path::new(first["dir"].as_str().unwrap());
    let data = Path::new(first["data"].as_str().unwrap());
    let id = first["instance"].as_str().unwrap();
    fs::write(dir.join("delay-close"), "").unwrap();
    let runtime = home.0.join("runtime");
    let foreign = runtime.join("another-session");
    fs::create_dir(&foreign).unwrap();
    registry.shutdown();
    assert!(data.join(format!("cleaned-{id}")).exists());
    assert!(foreign.is_dir());
    assert_eq!(fs::read_dir(runtime).unwrap().count(), 1);
    assert!((entries[0].invoke)(Default::default(), &AtomicBool::new(false)).is_err());
}

#[test]
fn cancelled_refresh_leaves_changes_pending_for_the_background_refresh() {
    let (_home, registry) = fixture(json!({"instance":"shared"}));
    let entries = run(&registry);
    let first = call(&entries[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let server = registry
        .active
        .lock()
        .unwrap()
        .servers
        .iter()
        .find(|s| s.plugin == "probe")
        .unwrap()
        .clone();
    fs::write(data.join("changed"), "").unwrap();
    fs::write(data.join("hold-list"), "").unwrap();
    // Split the observer's change and wake so a normal caller deterministically
    // enters tools/list before the background refresh acquires the lock.
    let connection = server.state().connection.unwrap();
    connection
        .service
        .service()
        .changes
        .fetch_add(1, Ordering::Release);
    let (cancel, reply) = start(entries[0].clone(), json!({}));
    until(|| data.join("listing").exists());
    registry.wake.try_send(()).unwrap();
    cancel.store(true, Ordering::Release);
    assert!(
        reply
            .recv_timeout(LIMIT)
            .unwrap()
            .unwrap_err()
            .contains("取消")
    );
    fs::remove_file(data.join("hold-list")).unwrap();
    until(|| {
        run(&registry)
            .iter()
            .any(|e| e.spec["rawName"] == "renamed")
    });
    assert_eq!(call(&entries[0])["call"], 2);
}

#[test]
fn queued_call_rechecks_permissions_before_dispatch() {
    let (_home, registry) = fixture(json!({"instance":"shared","concurrency":1}));
    let entries = run(&registry);
    let first = call(&entries[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let (_, busy) = start(entries[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    let (_, next) = queued(run(&registry)[1].clone());
    let snapshot = registry.snapshot();
    let plugin = snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap();
    let spec = &entries[1].spec;
    registry
        .set_policy(
            serde_json::from_value(json!({
                "plugin":"probe","stamp":plugin["stamp"],"mode":"deny",
                "tool":spec["policyKey"],"definition":spec["definition"]
            }))
            .unwrap(),
        )
        .unwrap();
    fs::write(data.join("release"), "").unwrap();
    assert!(busy.recv_timeout(LIMIT).unwrap().is_ok());
    assert!(next.recv_timeout(LIMIT).unwrap().is_err());
    assert_eq!(call(&entries[0])["call"], 3);
}

#[test]
fn isolated_crash_does_not_replay_or_lose_another_callers_state() {
    let (_home, registry) = fixture(json!({"instance":"isolated"}));
    let a = run(&registry);
    let b = run(&registry);
    let before = call(&b[0]);
    let (_, crashed) = start(a[0].clone(), json!({"crash":true}));
    assert!(crashed.recv_timeout(LIMIT).unwrap().is_err());
    let (_, retry) = start(a[1].clone(), json!({}));
    assert!(retry.recv_timeout(LIMIT).unwrap().is_err());
    let after = call(&b[1]);
    assert_eq!(before["identity"], after["identity"]);
    assert_eq!(after["call"], 2);
}

#[test]
fn monitor_reuses_only_its_own_process_and_a_new_watch_starts_clean() {
    let (_home, registry) = fixture(json!({"instance":"isolated"}));
    let node = run(&registry)[0].spec.clone();
    let mut monitor = super::Monitor::default();
    let probe = |monitor: &mut super::Monitor| {
        let entries = registry.monitor_entries(&node, monitor);
        call(
            entries
                .iter()
                .find(|e| e.spec["plugin"] == "probe")
                .unwrap(),
        )
    };
    let first = probe(&mut monitor);
    assert_eq!(probe(&mut monitor)["call"], 2);
    let other = probe(&mut super::Monitor::default());
    assert_ne!(first["identity"], other["identity"]);
    drop(monitor);
    until(|| !Path::new(first["identity"]["dir"].as_str().unwrap()).exists());
    assert_eq!(probe(&mut super::Monitor::default())["call"], 1);
}

#[test]
fn disabling_a_plugin_cancels_the_holder_and_rejects_waiters_and_old_entries() {
    let (_home, registry) = fixture(json!({"instance":"exclusive"}));
    let owner = run(&registry);
    let info = call(&owner[0]);
    let data = Path::new(info["identity"]["data"].as_str().unwrap());
    let (_, busy) = start(owner[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    let (_, waiting) = queued(run(&registry)[0].clone());
    let snapshot = registry.snapshot();
    let plugin = snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap();
    let change = json!({"name":"probe","stamp":plugin["stamp"],"enabled":false});
    registry
        .reload(Some(serde_json::from_value(change).unwrap()))
        .unwrap();
    for reply in [busy, waiting, start(owner[0].clone(), json!({})).1] {
        assert!(reply.recv_timeout(LIMIT).unwrap().is_err());
    }
    assert!(run(&registry).is_empty());
    until(|| !Path::new(info["identity"]["dir"].as_str().unwrap()).exists());
}

#[test]
fn revocation_cancels_the_pending_rpc_without_disabling_sibling_tools() {
    let (_home, registry) = fixture(json!({"instance":"shared"}));
    let tools = run(&registry);
    let first = call(&tools[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let spec = &tools[0].spec;
    let stamp = registry
        .active
        .lock()
        .unwrap()
        .servers
        .iter()
        .find(|s| s.plugin == "probe")
        .unwrap()
        .stamp
        .clone();
    let (_, reply) = start(tools[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    registry
        .set_policy(crate::permissions::Change {
            plugin: "probe".into(),
            stamp,
            tool: Some(spec["policyKey"].as_str().unwrap().into()),
            definition: Some(spec["definition"].as_str().unwrap().into()),
            mode: "deny".into(),
        })
        .unwrap();
    assert_eq!(
        reply.recv_timeout(LIMIT).unwrap().unwrap_err(),
        super::CHANGED
    );
    fs::write(data.join("release"), "").unwrap();
    assert!(matches!(
        (tools[0].invoke)(Default::default(), &AtomicBool::default()),
        Err(super::CallError::Changed)
    ));
    assert_eq!(call(&tools[1])["identity"], first["identity"]);
}

#[test]
fn only_timeout_is_accepted_from_plugin_metadata_and_external_text_stays_private() {
    use rmcp::model::{CallToolResult, ContentBlock, MetaObject};
    for code in ["timeout", "permission_error", "cancelled", "unknown"] {
        let mut result = CallToolResult::error(vec![ContentBlock::text("private")]);
        let mut meta = MetaObject::new();
        meta.0.insert("local.rmt/errorCode".into(), json!(code));
        result.meta = Some(meta);
        let error = super::decode(result, true, "future_action").unwrap_err();
        assert_eq!(
            error.code(),
            if code == "timeout" {
                "timeout"
            } else {
                "execution_error"
            }
        );
        assert!(!error.message().contains("private"));
    }
}
