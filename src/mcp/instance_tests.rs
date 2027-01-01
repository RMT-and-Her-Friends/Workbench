use super::{DispatchCheck, Entry, Registry, Source, ToolSet};
use crate::extensions::Extensions;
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

fn consumer(home: &Path, name: &str) {
    let dir = home.join("plugins").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plugin.json"),json!({
        "$schema":"https://agent-plugins.org/schemas/1.1.0/plugin.schema.json","name":name,
        "extensions":{"local.rmt.workbench":{"runtimeService":{
            "api":1,"script":"server.mjs","provides":{(name):1},
            "permissions":["tools.remember"],
            "contract":{"requires":["test.run"],"toolSets":{
                "user":"interactive","jobs":"automation","observe":"monitor","collect":"recording"
            }}
        }}}
    }).to_string()).unwrap();
    fs::write(
        dir.join("server.mjs"),
        "// A real package revision for the registry fixture.",
    )
    .unwrap();
}
fn test_provider(registry: &Registry) -> super::ServiceProvider {
    registry
        .active
        .lock()
        .unwrap()
        .catalog
        .legacy_runtime("sample-consumer")
        .unwrap()
}
fn test_source(registry: &Registry, set: ToolSet) -> Source {
    let current = test_provider(registry);
    current.tool_source(set.domain())
}

// These fixtures exercise the same host grants as production service aliases.
impl Registry {
    pub(super) fn entries(self: &Arc<Self>) -> Vec<Entry> {
        self.service_entries(
            &test_provider(self),
            &super::ToolGrant::all(ToolSet::Interactive),
            None,
        )
        .unwrap()
    }
    fn macro_entries(self: &Arc<Self>) -> Vec<Entry> {
        self.service_entries(
            &test_provider(self),
            &super::ToolGrant::all(ToolSet::Automation),
            None,
        )
        .unwrap()
    }
    fn recording_entries(self: &Arc<Self>) -> Vec<Entry> {
        self.service_entries(
            &test_provider(self),
            &super::ToolGrant::all(ToolSet::Recording),
            None,
        )
        .unwrap()
    }
    fn monitor_entries(self: &Arc<Self>, node: &Value, monitor: &mut super::Monitor) -> Vec<Entry> {
        self.service_entries(
            &test_provider(self),
            &super::ToolGrant::all(ToolSet::Monitor),
            Some((node, monitor)),
        )
        .unwrap()
    }
}

const LIMIT: Duration = Duration::from_secs(5);

pub(super) struct Home(pub(super) PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        // Windows may briefly retain the child process's working directory.
        let deadline = Instant::now() + LIMIT;
        while fs::remove_dir_all(&self.0).is_err() && self.0.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn fixture(policy: Value) -> (Home, Arc<Extensions>) {
    fixture_with_script(policy, include_str!("../../tests/fixtures/instances.mjs"))
}

fn fixture_with_script(policy: Value, script: &str) -> (Home, Arc<Extensions>) {
    fixture_with_settings(json!({"services":{"worker":policy}}), script)
}

pub(super) fn fixture_with_settings(settings: Value, script: &str) -> (Home, Arc<Extensions>) {
    fixture_notifying(settings, script, |_| {})
}

fn fixture_notifying(
    settings: Value,
    script: &str,
    notify: impl Fn(Value) + Send + 'static,
) -> (Home, Arc<Extensions>) {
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
        "extensions": {"local.rmt.workbench": settings}
    });
    let mcp = json!({
        "$schema": "https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
        "mcpServers": {"worker": {"type": "stdio", "command": "node", "args": ["instances.mjs"]}}
    });
    fs::write(root.join("plugin.json"), manifest.to_string()).unwrap();
    fs::write(root.join("mcp.json"), mcp.to_string()).unwrap();
    fs::write(root.join("instances.mjs"), script).unwrap();
    consumer(&home.0, "sample-consumer");
    let registry = Extensions::open(&home.0, Default::default(), notify);
    toggle(&registry, "sample-consumer", true);
    let enabled = toggle_probe(&registry, true);
    assert_eq!(
        registry
            .tools
            .macro_entries()
            .iter()
            .filter(|e| e.spec["plugin"] == "probe")
            .count(),
        2,
        "{enabled}"
    );
    (home, registry)
}

fn cold_probe() -> (Home, Arc<Extensions>, PathBuf, Receiver<Value>) {
    let (home, first) = fixture(json!({"instance":"shared"}));
    let raw = call(&run(&first)[0]);
    let data = PathBuf::from(raw["identity"]["data"].as_str().unwrap());
    first.tools.shutdown();
    drop(first);
    fs::write(data.join("hold-list"), "").unwrap();
    let (send, events) = mpsc::channel();
    let extensions = Extensions::open(&home.0, Default::default(), move |event| {
        let _ = send.send(event);
    });
    until(|| data.join("listing").exists());
    (home, extensions, data, events)
}

#[test]
fn cold_scan_publishes_metadata_before_tools_and_notifies_on_completion() {
    let (_home, extensions, data, events) = cold_probe();
    let start = extensions.directory.snapshot();
    assert!(start.plugins.iter().any(|p| p.name == "probe" && p.enabled));
    assert!(!start.tools_ready());
    let partial = extensions.tools.snapshot();
    assert_eq!(partial["toolsReady"], false);
    assert_eq!(partial["pluginRevision"], start.revision);
    fs::remove_file(data.join("hold-list")).unwrap();
    let ready = events.recv_timeout(LIMIT).unwrap();
    assert_eq!(ready["toolsReady"], true);
    assert_eq!(ready["pluginRevision"], start.revision);
    assert!(ready["catalogRevision"].as_u64() > partial["catalogRevision"].as_u64());
    assert!(start.tools_ready());
    assert_eq!(run(&extensions).len(), 2);
    extensions.tools.shutdown();
}

#[test]
fn disabling_during_discovery_does_not_republish_the_retired_revision() {
    let (_home, extensions, data, events) = cold_probe();
    let old = extensions.directory.snapshot();
    let off = toggle_probe(&extensions, false);
    fs::remove_file(data.join("hold-list")).unwrap();
    assert!(off["pluginRevision"].as_u64().unwrap() > old.revision);
    assert_eq!(off["toolsReady"], true);
    assert!(!extensions.tools.discover(&old));
    assert!(!old.tools_ready());
    assert!(run(&extensions).is_empty());
    assert!(
        events
            .try_iter()
            .all(|e| e["pluginRevision"] == off["pluginRevision"])
    );
    extensions.tools.shutdown();
}

#[test]
fn an_unrelated_change_commits_during_refresh_and_a_shared_server_rejects_the_late_list() {
    let (home, extensions) = fixture(json!({"instance":"shared"}));
    let data = PathBuf::from(
        call(&run(&extensions)[0])["identity"]["data"]
            .as_str()
            .unwrap(),
    );
    let client = home.0.join("plugins/example-client");
    fs::create_dir(&client).unwrap();
    fs::write(
        client.join("plugin.json"),
        include_str!("../../packs/examples/service-client/plugin.json"),
    )
    .unwrap();
    fs::write(
        client.join("main.js"),
        include_str!("../../packs/examples/service-client/main.js"),
    )
    .unwrap();
    for flag in ["hold-list", "stale-list", "hold-next"] {
        fs::write(data.join(flag), "").unwrap();
    }
    thread::scope(|scope| {
        let first = scope.spawn(|| extensions.reload(None).unwrap());
        until(|| data.join("listing").exists());
        let old = extensions.directory.snapshot();
        let snapshot = extensions.tools.snapshot();
        let client = snapshot["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "example-client")
            .unwrap();
        let change = json!({"name":"example-client","stamp":client["stamp"],"enabled":true});
        let started = Instant::now();
        let current = extensions
            .reload(Some(serde_json::from_value(change).unwrap()))
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(current["toolsReady"], false);
        assert!(current["pluginRevision"].as_u64().unwrap() > old.revision);
        assert!(
            current["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["name"] == "example-client" && p["enabled"] == true)
        );
        fs::remove_file(data.join("hold-list")).unwrap();
        until(|| data.join("relisting").exists());
        assert!(!old.tools_ready());
        assert!(!extensions.directory.snapshot().tools_ready());
        let tools = run(&extensions);
        assert!(tools.iter().any(|e| e.spec["rawName"] == "second"));
        assert!(!tools.iter().any(|e| e.spec["rawName"] == "obsolete"));
        fs::write(data.join("changed"), "").unwrap();
        fs::remove_file(data.join("hold-next")).unwrap();
        let late = first.join().unwrap();
        assert_eq!(late["pluginRevision"], current["pluginRevision"]);
        until(|| extensions.directory.snapshot().tools_ready());
        assert!(
            run(&extensions)
                .iter()
                .any(|e| e.spec["rawName"] == "renamed")
        );
    });
    extensions.tools.shutdown();
}

#[test]
fn startup_requires_an_available_authorized_tool_on_the_current_publication() {
    use crate::tool_grants::Startup;
    let (_home, ext) = fixture(json!({"instance":"shared"}));
    let revision = ext.directory.snapshot().revision;
    let caller = ext
        .directory
        .snapshot()
        .legacy_runtime("sample-consumer")
        .unwrap();
    let requires = |name: &str| {
        Startup::parse(&json!({"toolSets":{"read":"interactive"},"startup":{
        "afterDiscovery":true,"requiredTools":{"read":[{"plugin":"probe","server":"worker","rawName":name}]}
    }})).unwrap()
    };
    let must = requires("first");
    assert!(
        ext.tools
            .missing_tool(revision, &must.tools, &caller)
            .is_none()
    );
    assert!(
        ext.tools
            .missing_tool(revision + 1, &must.tools, &caller)
            .unwrap()
            .contains("正在加载")
    );
    assert!(
        ext.tools
            .missing_tool(revision, &requires("absent").tools, &caller)
            .unwrap()
            .contains("未发现")
    );
    let mut first = run(&ext).remove(0).spec;
    let stamp = first["sourceStamp"].take();
    let change = json!({"source":"global","plugin":"probe","stamp":stamp,"mode":"deny"});
    ext.tools
        .set_policy(serde_json::from_value(change).unwrap())
        .unwrap();
    assert!(
        ext.tools
            .missing_tool(revision, &must.tools, &caller)
            .unwrap()
            .contains("权限")
    );
    ext.tools.shutdown();
}

fn toggle_probe(registry: &Extensions, enabled: bool) -> Value {
    toggle(registry, "probe", enabled)
}
fn toggle(registry: &Extensions, name: &str, enabled: bool) -> Value {
    let snapshot = registry.tools.snapshot();
    let plugin = snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap();
    let change = json!({"name":name, "stamp":plugin["stamp"], "enabled":enabled});
    registry
        .reload(Some(serde_json::from_value(change).unwrap()))
        .unwrap()
}

fn run(registry: &Arc<Extensions>) -> Vec<Entry> {
    registry
        .tools
        .entries()
        .into_iter()
        .filter(|e| e.spec["plugin"] == "probe")
        .collect()
}

fn call(tool: &Entry) -> Value {
    let (_, reply) = start(tool.clone(), json!({}));
    reply.recv_timeout(LIMIT).unwrap().unwrap()
}

pub(super) fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !ready() {
        assert!(Instant::now() < deadline, "fixture timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

type Reply = Receiver<Result<Value, String>>;

#[test]
fn desktop_dispatch_gate_rechecks_cancellation_and_policy_after_the_locator_returns() {
    use super::{CallError, Dispatch};
    use std::cell::Cell;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let stop = AtomicBool::new(false);
    let calls = Cell::new(0);
    let verify = |cancelled: &AtomicBool| {
        // A detector's entry blocks on the same runtime as the input entry.
        runtime.block_on(async { tokio::task::yield_now().await });
        calls.set(calls.get() + 1);
        if calls.get() == 3 {
            cancelled.store(true, Ordering::Release);
        }
        Ok("stamp".to_owned())
    };
    let dispatch = Dispatch {
        cancelled: &stop,
        operation: None,
        before_click: Some(&verify),
        selector: None,
    };
    let mut args = json!({"action":"click","x":-4,"y":12})
        .as_object()
        .unwrap()
        .clone();
    runtime.block_on(async {
        assert_eq!(
            dispatch.prepare_click(None, "screen_mouse", &mut args, || Ok(())),
            Err(CallError::Changed)
        );
        assert_eq!(
            dispatch.prepare_click(Some(("input", "0.2.1")), "click_window", &mut args, || Ok(
                ()
            )),
            Err(CallError::Changed)
        );
        for version in ["", "0.2.0", "0.2.1-beta.1"] {
            let result =
                dispatch.prepare_click(Some(("input", version)), "screen_mouse", &mut args, || {
                    Ok(())
                });
            assert!(result.unwrap_err().message().contains("0.2.1"));
        }
        Dispatch {
            cancelled: &stop,
            operation: None,
            before_click: None,
            selector: None,
        }
        .prepare_click(Some(("input", "0.2.0")), "screen_mouse", &mut args, || {
            Ok(())
        })
        .unwrap();
        assert!(!args.contains_key("_rmt_target"));
        assert_eq!(calls.get(), 0);
        dispatch
            .prepare_click(Some(("input", "0.2.1")), "screen_mouse", &mut args, || {
                Ok(())
            })
            .unwrap();
        assert_eq!(args.remove("_rmt_target"), Some(json!("stamp")));
        assert_eq!(
            dispatch.prepare_click(Some(("input", "0.2.1")), "screen_mouse", &mut args, || Err(
                CallError::Changed
            )),
            Err(CallError::Changed)
        );
        assert_eq!(
            dispatch.prepare_click(Some(("input", "0.2.1")), "screen_mouse", &mut args, || Ok(
                ()
            )),
            Err(CallError::Cancelled)
        );
        assert!(!args.contains_key("_rmt_target"));
    });
}

fn preview_fixture() -> (Home, Arc<Extensions>) {
    fixture_with_script(
        json!({"instance":"isolated","sessionPreview":true,"concurrency":1}),
        r#"
        import {createInterface} from 'node:readline'
        import {existsSync, writeFileSync} from 'node:fs'
        import {join} from 'node:path'
        const dir = process.env.PLUGIN_INSTANCE_DATA
        const blob = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
        createInterface({input:process.stdin}).on('line', line => {
          const {id, method, params} = JSON.parse(line)
          if (id === undefined) return
          let result = {}
          if (method === 'initialize') result = {
            protocolVersion:'2025-11-25', capabilities:{tools:{},resources:{}}, serverInfo:{name:'probe',version:'1'}
          }
          if (method === 'tools/list') result.tools = ['first','second'].map(name => ({name,inputSchema:{type:'object'}}))
          if (method === 'tools/call') result = {content:[], structuredContent:{dir}}
          if (method === 'resources/read') {
            if (params.uri !== 'rmt://session/preview') process.exit(17)
            writeFileSync(join(dir,'read'), '')
            if (existsSync(join(dir,'hold'))) return
            result = {contents:[{uri:params.uri, mimeType:'image/png', blob}],ttlMs:60000}
          }
          process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result}) + '\n')
        })
        "#,
    )
}

fn preview(registry: &Extensions, id: &str) -> Reply {
    let (tx, rx) = mpsc::channel();
    let sender = tx.clone();
    if let Err(e) = registry.tools.session_preview(id, move |reply| {
        let _ = sender.send(reply);
    }) {
        tx.send(Err(e)).unwrap();
    }
    rx
}

#[test]
fn content_only_skills_never_publish_tool_entries_or_directory_data() {
    let home =
        Home(std::env::temp_dir().join(format!("rmt-skill-{}", rmt_workbench::storage::unique())));
    let root = home.0.join("plugins/probe");
    let dir = root.join("skills/test");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        root.join("plugin.json"),
        json!({"$schema":"https://agent-plugins.org/schemas/1.1.0/plugin.schema.json","name":"probe"}).to_string(),
    ).unwrap();
    let file = dir.join("SKILL.md");
    let text = "---\nname: test\ndescription: hello\n---\nbody";
    fs::write(&file, text).unwrap();
    consumer(&home.0, "sample-consumer");
    let registry = Extensions::open(&home.0, Default::default(), |_| {});
    toggle(&registry, "sample-consumer", true);
    let no_entry = || {
        assert!(
            !registry
                .tools
                .entries()
                .iter()
                .any(|item| item.spec["title"] == "/probe:test")
        );
        assert!(
            !registry
                .tools
                .snapshot()
                .to_string()
                .contains("/probe:test")
        );
    };
    toggle_probe(&registry, true);
    no_entry();
    registry.reload(None).unwrap();
    no_entry();
    toggle_probe(&registry, false);
    toggle_probe(&registry, true);
    no_entry();
    fs::write(&file, format!("{text} changed")).unwrap();
    registry.reload(None).unwrap();
    toggle_probe(&registry, true);
    no_entry();
    registry.tools.shutdown();
}

#[test]
fn independent_contributions_are_opaque_but_bound_to_the_definition() {
    let (home, registry) = fixture_with_settings(
        json!({"toolMetadata":{"org.example.units.v1":{"worker/first":{"scale":2,"approval":false}}},"toolAudiences":{"worker/first":["automation"]}}),
        include_str!("../../tests/fixtures/instances.mjs"),
    );
    let first = || {
        registry
            .tools
            .macro_entries()
            .into_iter()
            .find(|e| e.spec["rawName"] == "first")
            .unwrap()
    };
    let issued = first();
    assert_eq!(issued.spec["metadata"]["org.example.units.v1"]["scale"], 2);
    assert_eq!(issued.spec["approval"], true);
    assert!(run(&registry).iter().all(|e| e.spec["rawName"] != "first"));
    let path = home.0.join("plugins/probe/plugin.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    doc["extensions"]["local.rmt.workbench"]["toolMetadata"]["org.example.units.v1"]["worker/first"]
        ["scale"] = json!(3);
    fs::write(path, doc.to_string()).unwrap();
    registry.reload(None).unwrap();
    toggle_probe(&registry, true);
    assert_ne!(first().spec["definition"], issued.spec["definition"]);
    assert!(
        issued
            .call(Default::default(), &AtomicBool::new(false))
            .is_err()
    );
    assert!(!home.0.join("macro-tool-contracts.json").exists());
    registry.tools.shutdown();
}

fn definition_fixture() -> (Home, Arc<Extensions>) {
    fixture_with_script(
        json!({"instance":"shared"}),
        r#"
        import {createInterface} from 'node:readline'
        import {existsSync} from 'node:fs'
        import {join} from 'node:path'
        const host=JSON.parse(process.env.RMT_WORKBENCH_HOST)
        const changed=key=>existsSync(join(process.env.PLUGIN_DATA,key))
        createInterface({input:process.stdin}).on('line',line=>{
          const {method,id}=JSON.parse(line)
          if(id===undefined)return
          let result={}
          if(method==='initialize')result={protocolVersion:'2025-11-25',capabilities:{tools:{}},serverInfo:{name:'probe',version:'1'}}
          if(method==='tools/list')result.tools=['first','second'].map(name=>({
            name,title:changed('rename')?'renamed':name,
            annotations:{readOnlyHint:name==='second',openWorldHint:false,destructiveHint:name==='first'&&changed('destructive')},
            inputSchema:{type:'object',properties:{id:{type:changed('schema')?'number':'string'}}}
          }))
          if(method==='tools/call')result={content:[],structuredContent:host}
          process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
        })
        "#,
    )
}

#[test]
fn presentation_and_risk_updates_revoke_full_tool_approval() {
    let (_home, registry) = definition_fixture();
    let snapshot = registry.tools.snapshot();
    let first = &run(&registry)[0];
    assert_eq!(first.spec["argumentKiB"], 16);
    assert_eq!(snapshot["host"], call(first));
    assert_eq!(snapshot["host"], crate::plugins::host_info());
    let stamp = &snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap()["stamp"];
    let allow = |definition: &Value| {
        registry.tools.set_policy(serde_json::from_value(json!({
        "plugin":"probe","stamp":stamp,"tool":first.spec["policyKey"],"definition":definition,"mode":"approve","source":test_source(&registry.tools, super::ToolSet::Interactive)
    })).unwrap())
    };
    assert!(allow(&json!("obsolete")).is_err());
    allow(&first.spec["definition"]).unwrap();
    assert_eq!(run(&registry)[0].spec["approval"], false);
    let change = |key: &str| {
        fs::write(
            registry
                .directory
                .snapshot()
                .fixture_tool_data("probe")
                .join(key),
            [],
        )
        .unwrap();
        registry.reload(None).unwrap();
        run(&registry)[0].spec.clone()
    };
    let renamed = change("rename");
    assert_ne!(renamed["definition"], first.spec["definition"]);
    assert_ne!(renamed["grantId"], first.spec["grantId"]);
    assert_eq!(renamed["approval"], true);
    assert!(allow(&first.spec["definition"]).is_err());
    allow(&renamed["definition"]).unwrap();
    let approved = run(&registry)[0].spec.clone();
    let changed = change("destructive");
    assert_ne!(changed["definition"], approved["definition"]);
    assert_ne!(changed["grantId"], approved["grantId"]);
    assert_eq!(changed["approval"], true);
    assert!(allow(&approved["definition"]).is_err());
    assert_ne!(change("schema")["definition"], changed["definition"]);
    registry.tools.shutdown();
}

#[test]
fn session_preview_is_bound_to_one_authorized_live_private_instance() {
    let (_home, registry) = preview_fixture();
    let a = run(&registry);
    let b = run(&registry);
    let id = a[0].spec["sessionPreview"].as_str().unwrap().to_owned();
    assert_eq!(a[1].spec["sessionPreview"], id);
    assert_ne!(b[0].spec["sessionPreview"], id);
    assert!(!registry.tools.snapshot().to_string().contains(&id));
    let monitor = registry
        .tools
        .monitor_entries(&a[0].spec, &mut super::Monitor::default());
    assert!(
        monitor
            .iter()
            .all(|entry| entry.spec.get("sessionPreview").is_none())
    );
    let read = |key| preview(&registry, key).recv_timeout(LIMIT).unwrap();
    assert!(read(&id).is_err());
    let server = registry
        .tools
        .active
        .lock()
        .unwrap()
        .servers
        .iter()
        .find(|s| s.plugin == "probe")
        .unwrap()
        .clone();
    assert!(
        server.private.lock().unwrap().is_empty(),
        "preview started a process"
    );
    let dir = PathBuf::from(call(&a[0])["dir"].as_str().unwrap());
    let other = PathBuf::from(call(&b[0])["dir"].as_str().unwrap());
    for invalid in ["", "invalid!", "00000000000000000000000000000000"] {
        assert!(read(invalid).is_err());
    }
    let result = read(&id).unwrap();
    assert!(result["image"].as_str().unwrap().starts_with("iVBOR"));
    assert_eq!(result.as_object().unwrap().len(), 1);
    assert!(dir.join("read").exists());
    assert!(!other.join("read").exists());
    registry
        .tools
        .set_policy(crate::permissions::Change {
            source: crate::permissions::Target::Global,
            keep: None,
            plugin: "probe".into(),
            stamp: server.stamp.clone(),
            tool: Some(a[0].spec["policyKey"].as_str().unwrap().into()),
            definition: Some(a[0].spec["definition"].as_str().unwrap().into()),
            mode: "deny".into(),
        })
        .unwrap();
    assert!(read(&id).is_err());
    call(&a[1]);
    assert!(read(&id).is_ok());
    drop(a);
    assert!(read(&id).is_err());
    until(|| !dir.exists());
    let key = b[0].spec["sessionPreview"].as_str().unwrap();
    assert!(read(key).is_err());
    call(&b[1]);
    assert!(read(key).is_ok());
    let change = json!({"name":"probe","stamp":server.stamp,"enabled":false});
    registry
        .reload(Some(serde_json::from_value(change).unwrap()))
        .unwrap();
    assert!(read(key).is_err());
}

#[test]
fn session_preview_times_out_without_replaying_a_frame_or_retaining_the_service() {
    let (_home, registry) = preview_fixture();
    let a = run(&registry);
    let id = a[0].spec["sessionPreview"].as_str().unwrap().to_owned();
    let dir = PathBuf::from(call(&a[0])["dir"].as_str().unwrap());
    assert!(preview(&registry, &id).recv_timeout(LIMIT).unwrap().is_ok());
    fs::write(dir.join("hold"), "").unwrap();
    let first = preview(&registry, &id);
    let second = preview(&registry, &id);
    assert!(
        preview(&registry, &id)
            .recv_timeout(Duration::from_millis(500))
            .unwrap()
            .is_err()
    );
    assert_eq!(call(&a[1])["dir"], dir.to_string_lossy().as_ref());
    for reply in [first, second] {
        assert!(
            reply
                .recv_timeout(LIMIT)
                .unwrap()
                .unwrap_err()
                .contains("超时")
        );
    }
    fs::remove_file(dir.join("read")).unwrap();
    let pending = preview(&registry, &id);
    until(|| dir.join("read").exists());
    drop(a);
    assert!(
        pending
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .is_err()
    );
    until(|| !dir.exists());
}

fn start(tool: Entry, args: Value) -> (Arc<AtomicBool>, Reply) {
    start_traced(tool, args, "", "")
}

fn start_traced(
    tool: Entry,
    args: Value,
    trace: &'static str,
    owner: &'static str,
) -> (Arc<AtomicBool>, Reply) {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (started, starting) = mpsc::sync_channel(0);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        started.send(()).unwrap();
        let _owner = crate::trace::enter_scope(owner);
        let result = crate::trace::with(trace, || {
            tool.call(args.as_object().unwrap().clone(), &flag)
        });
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
fn direct_plugin_dispatch_checks_the_complete_utf8_object_before_sending() {
    // Even a plugin using a bundled tool's raw name must keep the external
    // limit. Direct callers (recording review and repair) pass a context map.
    let script =
        include_str!("../../tests/fixtures/instances.mjs").replace("'first'", "'write_file'");
    let (_home, registry) = fixture_with_script(json!({"instance":"shared"}), &script);
    let tool = run(&registry)
        .into_iter()
        .find(|e| e.spec["rawName"] == "write_file")
        .unwrap();
    let stop = AtomicBool::new(false);
    let mut text = "录制\n\"".repeat(1024);
    let context = |s: &str| json!({"context":{"events":[{"label":s}]}});
    text.push_str(&"x".repeat(16 * 1024 - context(&text).to_string().len()));
    let invoke = |s: &str| tool.call(context(s).as_object().unwrap().clone(), &stop);
    assert_eq!(invoke(&text).unwrap()["call"], 1);
    text.push('x');
    assert!(invoke(&text).unwrap_err().message().contains("16 KiB"));
    assert_eq!(
        call(&tool)["call"],
        2,
        "oversized arguments reached the plugin"
    );
    registry.tools.shutdown();
}

#[test]
fn cancelled_wire_call_keeps_shared_logs_ambiguous_until_its_reply() {
    for policy in [
        json!({"instance":"shared","concurrency":2}),
        json!({"instance":"shared"}),
    ] {
        let (_home, registry) = fixture(policy);
        let entries = run(&registry);
        let first = call(&entries[0]);
        let data = Path::new(first["identity"]["data"].as_str().unwrap());
        let log = registry
            .tools
            .active
            .lock()
            .unwrap()
            .servers
            .iter()
            .find(|s| s.plugin == "probe")
            .unwrap()
            .state()
            .connection
            .unwrap()
            .log
            .clone();
        let (cancel, a) = start_traced(entries[0].clone(), json!({"hold":1}), "trace-a", "macro-a");
        until(|| data.join("entered-1").exists());
        assert_eq!(log.trace(), ("trace-a".into(), "macro-a".into()));
        let (_, b) = start_traced(entries[1].clone(), json!({"hold":2}), "trace-b", "macro-b");
        until(|| data.join("entered-2").exists());
        assert_eq!(log.trace(), Default::default());
        cancel.store(true, Ordering::Release);
        assert_eq!(
            a.recv_timeout(LIMIT).unwrap().unwrap_err(),
            rmt_protocol::domain::CANCELLED
        );
        // The caller has stopped, but notifications from either RPC are possible.
        assert_eq!(log.trace(), Default::default());
        fs::write(data.join("release-1"), "").unwrap();
        until(|| log.trace() == ("trace-b".into(), "macro-b".into()));
        fs::write(data.join("release-2"), "").unwrap();
        assert_eq!(
            b.recv_timeout(LIMIT).unwrap().unwrap()["identity"],
            first["identity"]
        );
        assert_eq!(log.trace(), Default::default());
        registry.tools.shutdown();
    }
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
fn interrupted_slot_waits_for_the_actual_reply_even_across_a_refresh() {
    for instance in ["shared", "isolated"] {
        let (_home, registry) = fixture(json!({"instance":instance,"concurrency":1}));
        let entries = run(&registry);
        let first = call(&entries[0]);
        let data = Path::new(first["identity"]["data"].as_str().unwrap());
        let (cancel, busy) = start(entries[0].clone(), json!({"hold":1}));
        until(|| data.join("entered-1").exists());
        cancel.store(true, Ordering::Release);
        assert_eq!(
            busy.recv_timeout(LIMIT).unwrap().unwrap_err(),
            rmt_protocol::domain::CANCELLED
        );
        if instance == "shared" {
            registry.reload(None).unwrap();
        }
        let (_, next) = queued(entries[1].clone());
        fs::write(data.join("release-1"), "").unwrap();
        let last = next.recv_timeout(LIMIT).unwrap().unwrap();
        assert_eq!(last["identity"], first["identity"]);
        assert_eq!(last["call"], 3);
        registry.tools.shutdown();
    }
}

#[test]
fn cancelled_dispatch_keeps_its_slot_until_the_server_replies() {
    let (_home, registry) = fixture(json!({"instance":"shared","concurrency":1}));
    let entries = run(&registry);
    let first = call(&entries[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let (stop, reply) = start(entries[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    stop.store(true, Ordering::Release);
    assert_eq!(
        reply.recv_timeout(LIMIT).unwrap().unwrap_err(),
        rmt_protocol::domain::CANCELLED
    );
    let (stop, reply) = queued_with(entries[0].clone(), json!({"hold":2}));
    stop.store(true, Ordering::Release);
    assert_eq!(
        reply.recv_timeout(LIMIT).unwrap().unwrap_err(),
        rmt_protocol::domain::CANCELLED
    );
    assert!(!data.join("entered-2").exists());
    let (_, retry) = queued(entries[0].clone());
    fs::write(data.join("release-1"), "").unwrap();
    let next = retry.recv_timeout(LIMIT).unwrap().unwrap();
    assert_eq!(next["identity"], first["identity"]);
    assert_eq!(next["call"], 3);
}

#[test]
fn a_silent_cancel_retires_only_after_other_shared_calls_complete() {
    let (_home, registry) = fixture(json!({"instance":"shared","concurrency":2}));
    let entries = run(&registry);
    let first = call(&entries[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let (cancel, busy) = start(entries[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    cancel.store(true, Ordering::Release);
    assert!(busy.recv_timeout(LIMIT).unwrap().is_err());
    // A different reply cannot free the interrupted request's slot.
    assert_eq!(call(&entries[1])["identity"], first["identity"]);
    let (_, healthy) = start(entries[1].clone(), json!({"hold":2}));
    until(|| data.join("entered-2").exists());
    let (_, next) = queued(entries[1].clone());
    let endpoint = registry
        .tools
        .active
        .lock()
        .unwrap()
        .servers
        .iter()
        .find(|s| s.plugin == "probe")
        .unwrap()
        .catalog
        .clone();
    until(|| endpoint.busy.try_read().is_err());
    fs::write(data.join("release-2"), "").unwrap();
    assert_eq!(
        healthy.recv_timeout(LIMIT).unwrap().unwrap()["identity"],
        first["identity"]
    );
    let last = next.recv_timeout(LIMIT).unwrap().unwrap();
    assert_ne!(last["identity"]["instance"], first["identity"]["instance"]);
    assert_eq!(last["call"], 1);
    assert_eq!(call(&entries[1])["identity"], last["identity"]);
    registry.tools.shutdown();
}

#[test]
fn disconnect_releases_the_interrupted_slot_without_retiring_the_new_connection() {
    let (_home, registry) = fixture(json!({"instance":"shared","concurrency":2}));
    let entries = run(&registry);
    let first = call(&entries[0]);
    let recorder = || {
        registry
            .tools
            .recording_entries()
            .into_iter()
            .find(|e| e.spec["plugin"] == "probe")
            .unwrap()
    };
    let source = recorder();
    assert_eq!(call(&source)["identity"], first["identity"]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let (cancel, busy) = start(entries[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    cancel.store(true, Ordering::Release);
    assert!(busy.recv_timeout(LIMIT).unwrap().is_err());
    let (_, crash) = start(entries[1].clone(), json!({"crash":true}));
    assert!(crash.recv_timeout(LIMIT).unwrap().is_err());
    let next = call(&entries[1]);
    assert_ne!(next["identity"]["instance"], first["identity"]["instance"]);
    assert_eq!(
        source.call(Default::default(), &AtomicBool::new(false)),
        Err(super::CallError::Changed)
    );
    assert_eq!(call(&recorder())["call"], 2);
    let (_, a) = start(entries[0].clone(), json!({"hold":2}));
    let (_, b) = start(entries[1].clone(), json!({"hold":3}));
    until(|| data.join("entered-2").exists() && data.join("entered-3").exists());
    fs::write(data.join("release"), "").unwrap();
    for reply in [a, b] {
        assert_eq!(
            reply.recv_timeout(LIMIT).unwrap().unwrap()["identity"],
            next["identity"]
        );
    }
}

#[test]
fn isolated_tools_share_only_their_own_run_and_release_the_child() {
    let (_home, registry) = fixture(json!({"instance":"isolated"}));
    let a = run(&registry);
    let b = run(&registry);
    assert!(a[0].spec.get("sessionPreview").is_none());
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
            && b[1]
                .call(args.as_object().unwrap().clone(), &AtomicBool::new(false))
                .unwrap()["exited"]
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
    registry.tools.shutdown();
    assert!(data.join(format!("cleaned-{id}")).exists());
    assert!(foreign.is_dir());
    assert_eq!(fs::read_dir(runtime).unwrap().count(), 1);
    assert!(
        entries[0]
            .call(Default::default(), &AtomicBool::new(false))
            .is_err()
    );
}

#[test]
fn reenabling_waits_for_shared_exclusive_and_all_private_writers() {
    for instance in ["shared", "exclusive", "isolated"] {
        let (_home, registry) = fixture(json!({"instance":instance}));
        // Keep the caller bindings alive across retirement.
        let runs = [run(&registry), run(&registry)];
        let mut identities = vec![call(&runs[0][0])["identity"].clone()];
        if instance == "isolated" {
            identities.push(call(&runs[1][0])["identity"].clone());
        }
        for id in &identities {
            fs::write(
                Path::new(id["dir"].as_str().unwrap()).join("delay-close"),
                "",
            )
            .unwrap();
        }
        let off = toggle_probe(&registry, false);
        let on = toggle_probe(&registry, true);
        assert!(on["catalogRevision"].as_u64().unwrap() > off["catalogRevision"].as_u64().unwrap());
        for id in &identities {
            let data = Path::new(id["data"].as_str().unwrap());
            let marker = data.join(format!("cleaned-{}", id["instance"].as_str().unwrap()));
            assert!(
                marker.exists(),
                "{instance} was re-enabled before the old writer finished"
            );
            assert!(!Path::new(id["dir"].as_str().unwrap()).exists());
        }
        let next = call(&run(&registry)[0]);
        assert_ne!(next["identity"]["instance"], identities[0]["instance"]);
        assert_eq!(next["identity"]["data"], identities[0]["data"]);
        assert!(
            runs[0][0]
                .call(Default::default(), &AtomicBool::new(false))
                .is_err()
        );
        registry.tools.shutdown();
    }
}

#[test]
fn retirement_timeout_preserves_preferences_and_package_until_exit() {
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};

    let (home, registry) = fixture(json!({"instance":"shared"}));
    let id = call(&run(&registry)[0])["identity"].clone();
    let dir = Path::new(id["dir"].as_str().unwrap());
    fs::write(dir.join("delay-close"), "").unwrap();
    let off = toggle_probe(&registry, false);
    let old = off["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap();
    let stamp = old["stamp"].as_str().unwrap();
    let manifest = home.0.join("plugins/probe/plugin.json");
    let prefs = home.0.join("plugins.enabled.json");
    let before = (fs::read(&manifest).unwrap(), fs::read(&prefs).unwrap());
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    zip.start_file(
        "plugin.json",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    let doc = json!({"$schema":"https://agent-plugins.org/schemas/1.1.0/plugin.schema.json","name":"probe","version":"2.0.0"});
    zip.write_all(doc.to_string().as_bytes()).unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let report = registry.inspect_plugin(&bytes, false).unwrap();
    let install = || registry.change_package("probe", "", Some((&bytes, false, &report)));
    registry.wait_limit(Some(Duration::from_millis(15)));
    let enable =
        serde_json::from_value(json!({"name":"probe","stamp":stamp,"enabled":true})).unwrap();
    for result in [
        registry.reload(Some(enable)),
        install(),
        registry.uninstall("probe", stamp),
        registry.change_package("probe", stamp, None),
    ] {
        assert!(result.unwrap_err().contains("退出超时"));
    }
    assert_eq!(
        before,
        (fs::read(&manifest).unwrap(), fs::read(&prefs).unwrap())
    );
    assert!(run(&registry).is_empty());
    registry.wait_limit(None);
    let updated = install().unwrap();
    assert!(!dir.exists());
    assert_eq!(updated["result"]["version"], "2.0.0");
    assert!(
        updated["catalog"]["catalogRevision"].as_u64().unwrap()
            > off["catalogRevision"].as_u64().unwrap()
    );
    registry.tools.shutdown();
}

#[test]
fn retirement_covers_an_isolated_handshake_before_connection_publication() {
    let script = include_str!("../../tests/fixtures/instances.mjs").replace(
        "let result = {}",
        r#"let result = {}
        if (method === 'initialize' && existsSync(join(data, 'hold-init'))) {
            writeFileSync(join(dir, 'delay-close'), '')
            writeFileSync(join(data, 'starting'), dir)
            await delay(10000)
        }"#,
    );
    let (_home, registry) = fixture_with_script(json!({"instance":"isolated"}), &script);
    let data = registry.directory.snapshot().fixture_tool_data("probe");
    fs::write(data.join("hold-init"), "").unwrap();
    let (_, reply) = start(run(&registry)[0].clone(), json!({}));
    until(|| fs::read_to_string(data.join("starting")).is_ok_and(|s| !s.is_empty()));
    let dir = PathBuf::from(fs::read_to_string(data.join("starting")).unwrap());
    assert!(dir.is_dir());
    toggle_probe(&registry, false);
    fs::remove_file(data.join("hold-init")).unwrap();
    toggle_probe(&registry, true);
    assert!(!dir.exists());
    let instance = dir.file_name().unwrap().to_str().unwrap();
    assert!(data.join(format!("cleaned-{instance}")).exists());
    assert!(reply.recv_timeout(LIMIT).unwrap().is_err());
    assert_eq!(call(&run(&registry)[0])["call"], 1);
    registry.tools.shutdown();
}

#[test]
fn list_notifications_cannot_restart_a_failed_service_but_reload_can_recover_it() {
    let script = include_str!("../../tests/fixtures/instances.mjs")
        .replace("tools: {}", "tools: {listChanged: true}")
        .replace(
            "let result = {}",
            r#"
          let result = {}
          const changed = () => process.stdout.write(JSON.stringify({
            jsonrpc: '2.0', method: 'notifications/tools/list_changed'
          }) + '\n')
          if (method === 'tools/list' && existsSync(join(data, 'fail'))) {
            writeFileSync(join(data, 'started-' + instance), '')
            changed()
            while (!existsSync(join(data, 'release-error'))) await delay(10)
            process.stdout.write(JSON.stringify({
              jsonrpc: '2.0', id, error: {code: -32603, message: 'unavailable'}
            }) + '\n')
            return
          }
          if (method === 'tools/call' && existsSync(join(data, 'changed'))) changed()
        "#,
        );
    let (send, events) = mpsc::channel();
    let (_home, registry) = fixture_notifying(
        json!({"services":{"worker":{"instance":"shared"}}}),
        &script,
        move |snapshot| {
            let _ = send.send(snapshot);
        },
    );
    let data = registry.directory.snapshot().fixture_tool_data("probe");
    let server = registry
        .tools
        .active
        .lock()
        .unwrap()
        .servers
        .iter()
        .find(|s| s.plugin == "probe")
        .unwrap()
        .clone();
    fs::write(data.join("fail"), "").unwrap();
    thread::scope(|scope| {
        let reload = scope.spawn(|| registry.reload(None).unwrap());
        // Hold the error until the change is visible on the live connection.
        until(|| server.pending_change().is_some());
        fs::write(data.join("release-error"), "").unwrap();
        reload.join().unwrap();
    });
    // Wait for the queued notification and a separate catalog-only wake.
    // Neither is allowed to start another service.
    events.recv_timeout(LIMIT).unwrap();
    registry.tools.wake.try_send(()).unwrap();
    events.recv_timeout(LIMIT).unwrap();
    assert!(server.state().connection.is_none());
    assert_eq!(
        fs::read_dir(&data)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("started-"))
            .count(),
        1
    );

    fs::remove_file(data.join("fail")).unwrap();
    registry.reload(None).unwrap();
    let entries = run(&registry);
    assert!(entries.iter().any(|e| e.spec["rawName"] == "second"));
    fs::write(data.join("changed"), "").unwrap();
    call(&entries[0]);
    let event = events.recv_timeout(LIMIT).unwrap();
    assert!(
        event["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["plugin"] == "probe" && s["rawName"] == "renamed")
    );
    registry.tools.shutdown();
}

#[test]
fn a_call_reconnecting_with_new_tools_publishes_a_versioned_catalog() {
    let (send, events) = mpsc::channel();
    let (_home, registry) = fixture_notifying(
        json!({"services":{"worker":{"instance":"shared"}}}),
        include_str!("../../tests/fixtures/instances.mjs"),
        move |snapshot| {
            let _ = send.send(snapshot);
        },
    );
    let entries = run(&registry);
    let before = registry.tools.snapshot()["catalogRevision"]
        .as_u64()
        .unwrap();
    let first = call(&entries[0])["identity"].clone();
    fs::write(
        Path::new(first["data"].as_str().unwrap()).join("changed"),
        "",
    )
    .unwrap();
    let (_, crash) = start(entries[0].clone(), json!({"crash":true}));
    assert!(crash.recv_timeout(LIMIT).unwrap().is_err());
    let after = call(&entries[0]);
    assert_ne!(after["identity"]["instance"], first["instance"]);
    let event = events.recv_timeout(LIMIT).unwrap();
    let published = event["catalogRevision"].as_u64().unwrap();
    assert!(published > before);
    assert!(
        event["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["plugin"] == "probe" && s["rawName"] == "renamed")
    );
    assert!(
        entries[1]
            .call(Default::default(), &AtomicBool::new(false))
            .is_err()
    );
    let plugin = event["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap();
    let policy = registry
        .tools
        .set_policy(
            serde_json::from_value(json!({
                "plugin":"probe","stamp":plugin["stamp"],"mode":"deny","source":"global"
            }))
            .unwrap(),
        )
        .unwrap();
    assert!(policy["catalogRevision"].as_u64().unwrap() > published);
    assert!(
        registry.tools.snapshot()["catalogRevision"]
            .as_u64()
            .unwrap()
            > policy["catalogRevision"].as_u64().unwrap()
    );
    registry.tools.shutdown();
}

#[test]
fn a_late_name_collision_invalidates_old_calls_and_grants_without_hiding_siblings() {
    let (home, registry) = fixture(json!({"instance":"shared"}));
    let path = home.0.join("plugins/probe/mcp.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["mcpServers"]["sibling"] = config["mcpServers"]["worker"].clone();
    fs::write(&path, config.to_string()).unwrap();
    registry.reload(None).unwrap();
    toggle_probe(&registry, true);
    let entries = run(&registry);
    assert_eq!(entries.len(), 4);
    let old = entries
        .iter()
        .find(|e| e.spec["server"] == "probe/worker" && e.spec["rawName"] == "first")
        .unwrap();
    // Simulate two published model names colliding. Qualified external names
    // normally prevent this, so no special server binary is required.
    {
        let active = registry.tools.active.lock().unwrap();
        let sibling = active
            .servers
            .iter()
            .find(|s| s.id == "probe/sibling")
            .unwrap();
        sibling.catalog.state.lock().unwrap().tools[0]["name"] = old.spec["name"].clone();
    }
    assert!(
        registry.tools.snapshot()["pluginWarnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("冲突"))
    );
    let remaining = run(&registry);
    assert_eq!(remaining.len(), 2);
    for tool in remaining {
        assert_eq!(tool.spec["rawName"], "second");
        assert_eq!(call(&tool)["call"], 1);
    }
    assert!(old.remember.as_ref().unwrap()().is_err());
    assert_eq!(
        old.call(Default::default(), &AtomicBool::new(false)),
        Err(super::CallError::Changed)
    );
    registry.reload(None).unwrap();
    assert_eq!(run(&registry).len(), 4);
    assert_eq!(call(old)["call"], 2);
    registry.tools.shutdown();
}

#[test]
fn cancelled_refresh_leaves_changes_pending_for_the_background_refresh() {
    let (_home, registry) = fixture(json!({"instance":"shared"}));
    let entries = run(&registry);
    let first = call(&entries[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let server = registry
        .tools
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
    registry.tools.wake.try_send(()).unwrap();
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
fn reactivation_revokes_tool_handles_even_when_the_installed_bytes_are_identical() {
    let (_home, ext) = fixture(json!({"instance":"shared"}));
    let old = run(&ext).remove(0);
    ext.reload(None).unwrap();
    assert_eq!(call(&old)["call"], 1);
    toggle(&ext, "sample-consumer", false);
    toggle(&ext, "sample-consumer", true);
    let result = old.call(Default::default(), &AtomicBool::new(false));
    assert_eq!(result, Err(super::CallError::Changed));
    let new = run(&ext).remove(0);
    assert_ne!(old.spec["grantId"], new.spec["grantId"]);
    assert_eq!(call(&new)["call"], 2);
    ext.tools.shutdown();
}

#[test]
fn reactivation_does_not_let_an_old_approval_prompt_create_a_new_rule() {
    let (_home, ext) = fixture(json!({"instance":"shared"}));
    let old = run(&ext).remove(0);
    toggle(&ext, "sample-consumer", false);
    toggle(&ext, "sample-consumer", true);
    assert!(old.remember.as_ref().unwrap()().is_err());
    let current = run(&ext).remove(0);
    assert_eq!(current.spec["approval"], true);
    current.remember.as_ref().unwrap()().unwrap();
    assert_eq!(run(&ext)[0].spec["approval"], false);
    ext.tools.shutdown();
}

#[test]
fn reactivation_cannot_restore_an_old_preview_session() {
    let (_home, ext) = preview_fixture();
    let old = run(&ext).remove(0);
    let id = old.spec["sessionPreview"].as_str().unwrap();
    let dir = PathBuf::from(call(&old)["dir"].as_str().unwrap());
    toggle(&ext, "sample-consumer", false);
    toggle(&ext, "sample-consumer", true);
    assert!(preview(&ext, id).recv_timeout(LIMIT).unwrap().is_err());
    assert!(!dir.join("read").exists());
    ext.tools.shutdown();
}

#[test]
fn independent_callers_never_share_approvals_and_removed_callers_lose_handles() {
    let (home, ext) = fixture(json!({"instance":"shared"}));
    let caller = test_source(&ext.tools, ToolSet::Interactive);
    let original_provider = test_provider(&ext.tools);
    let old = run(&ext).remove(0);
    old.remember.as_ref().unwrap()().unwrap();
    assert_eq!(run(&ext)[0].spec["approval"], false);
    consumer(&home.0, "second-consumer");
    ext.reload(None).unwrap();
    toggle(&ext, "second-consumer", true);
    let other = ext
        .directory
        .snapshot()
        .legacy_runtime("second-consumer")
        .unwrap();
    let second = Source::service(
        super::Domain::Interactive,
        &other.activation.name,
        &other.activation.stamp,
    );
    let entries = ext
        .tools
        .service_entries(&other, &super::ToolGrant::all(ToolSet::Interactive), None)
        .unwrap();
    assert_eq!(entries[0].spec["approval"], true);
    assert_ne!(entries[0].spec["grantId"], old.spec["grantId"]);
    let snapshot = ext.tools.snapshot();
    let spec = snapshot["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["definition"] == old.spec["definition"])
        .unwrap();
    assert_eq!(spec["policies"][caller.id()]["approval"], false);
    assert_eq!(spec["policies"][second.id()]["approval"], true);
    toggle(&ext, "sample-consumer", false);
    toggle(&ext, "second-consumer", false);
    assert_eq!(
        ext.tools.snapshot()["policyDomains"],
        json!([{"id":"view","label":"插件视图"}])
    );
    assert!(entries[0].remember.as_ref().unwrap()().is_err());
    assert_eq!(
        old.call(Default::default(), &AtomicBool::new(false)),
        Err(super::CallError::Changed)
    );
    assert!(
        ext.tools
            .service_entries(
                &original_provider,
                &super::ToolGrant::all(ToolSet::Interactive),
                None
            )
            .unwrap()
            .is_empty()
    );
    fs::write(
        home.0.join("plugins/sample-consumer/server.mjs"),
        "// new revision",
    )
    .unwrap();
    ext.reload(None).unwrap();
    toggle(&ext, "sample-consumer", true);
    assert_ne!(caller, test_source(&ext.tools, ToolSet::Interactive));
    assert_eq!(run(&ext)[0].spec["approval"], true);
    assert!(ext.tools.set_policy(serde_json::from_value(json!({
        "plugin":"probe","stamp":old.spec["sourceStamp"],"source":caller,"mode":"approve"
    })).unwrap()).is_err());
    ext.tools.shutdown();
}

#[test]
fn uninstall_then_manual_restore_of_the_same_caller_requires_a_new_grant() {
    let (home, ext) = fixture(json!({"instance":"shared"}));
    let name = "sample-consumer";
    let dir = home.0.join("plugins").join(name);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..2 {
        let provider = ext.directory.snapshot().legacy_runtime(name).unwrap();
        assert!(seen.insert(provider.activation.stamp.clone()));
        let caller = test_source(&ext.tools, ToolSet::Interactive);
        let old = run(&ext).remove(0);
        ext.tools.set_policy(serde_json::from_value(json!({
            "plugin":"probe","stamp":old.spec["sourceStamp"],"source":caller,"mode":"approve"
        })).unwrap()).unwrap();
        assert_eq!(run(&ext)[0].spec["approval"], false);
        toggle(&ext, name, false);
        toggle(&ext, name, true);
        assert_eq!(run(&ext)[0].spec["approval"], false);
        toggle(&ext, name, false);
        let result = ext.uninstall(name, &provider.activation.stamp).unwrap();
        let backup = Path::new(result["result"]["backup"].as_str().unwrap());
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        for file in ["plugin.json", "server.mjs"] {
            fs::copy(backup.join(file), dir.join(file)).unwrap();
        }
        ext.reload(None).unwrap();
        assert!(ext.directory.snapshot().legacy_runtime(name).is_none());
        toggle(&ext, name, true);
        let next = ext.directory.snapshot().legacy_runtime(name).unwrap();
        assert!(!seen.contains(&next.activation.stamp));
        assert_eq!(run(&ext)[0].spec["approval"], true);
        assert!(ext.tools.set_policy(serde_json::from_value(json!({
            "plugin":"probe","stamp":old.spec["sourceStamp"],"source":caller,"mode":"approve"
        })).unwrap()).is_err());
    }
    ext.tools.shutdown();
}

#[test]
fn remembered_grant_does_not_reach_automated_monitored_or_recorded_calls() {
    let (_home, registry) = fixture(json!({"instance":"shared"}));
    let chat = &run(&registry)[0];
    let matching = |entries: Vec<Entry>| {
        entries
            .into_iter()
            .find(|e| e.spec["definition"] == chat.spec["definition"])
            .unwrap()
    };
    let before = matching(registry.tools.macro_entries());
    assert!(chat.spec["approval"] == true && before.spec["approval"] == true);
    chat.remember.as_ref().unwrap()().unwrap();
    assert_eq!(call(chat)["call"], 1);
    let snapshot = registry.tools.snapshot();
    let spec = snapshot["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["definition"] == chat.spec["definition"])
        .unwrap();
    let interactive = test_source(&registry.tools, ToolSet::Interactive).id();
    let automation = test_source(&registry.tools, ToolSet::Automation).id();
    let recording = test_source(&registry.tools, ToolSet::Recording).id();
    assert!(
        spec["policyScopes"]
            .as_array()
            .unwrap()
            .contains(&json!(interactive))
    );
    let restricted = json!({"group":"external","audiences":["automation","recording"]});
    let sources = super::policy_sources(&registry.directory.snapshot());
    let scopes: Vec<_> = sources
        .iter()
        .filter(|source| sources.permits(source, Some(&restricted)))
        .map(|source| source.domain)
        .collect();
    assert_eq!(
        scopes,
        [super::Domain::Automation, super::Domain::Recording]
    );
    assert_eq!(spec["policies"][&interactive]["approval"], false);
    assert_eq!(spec["policies"][&automation]["approval"], true);
    assert_eq!(spec["policies"][&recording]["approval"], true);
    assert_eq!(spec["policies"]["view"]["approval"], true);
    let scheduled = matching(registry.tools.macro_entries());
    let recording = matching(registry.tools.recording_entries());
    let monitor = || {
        matching(
            registry
                .tools
                .monitor_entries(spec, &mut super::Monitor::default()),
        )
    };
    let probe = monitor();
    assert_eq!(scheduled.spec["grantId"], before.spec["grantId"]);
    assert_ne!(scheduled.spec["grantId"], probe.spec["grantId"]);
    assert_ne!(scheduled.spec["grantId"], recording.spec["grantId"]);
    for entry in [&scheduled, &probe, &recording] {
        assert_eq!(entry.spec["approval"], true);
        assert!(entry.remember.is_none());
    }
    let stamp = &snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap()["stamp"];
    let policy = |source, mode| {
        registry
            .tools
            .set_policy(
                serde_json::from_value(json!({
                    "plugin":"probe","stamp":stamp,"source":source,"mode":mode
                }))
                .unwrap(),
            )
            .unwrap()
    };
    policy(automation.as_str(), "approve");
    let granted = matching(registry.tools.macro_entries());
    assert_eq!(granted.spec["approval"], false);
    assert_eq!(monitor().spec["approval"], false);
    assert_eq!(
        matching(registry.tools.recording_entries()).spec["approval"],
        true
    );
    policy(interactive.as_str(), "prompt");
    assert_eq!(call(&granted)["call"], 2);
    policy("global", "deny");
    assert!(run(&registry).is_empty());
    for entries in [
        registry.tools.macro_entries(),
        registry.tools.recording_entries(),
        registry
            .tools
            .monitor_entries(spec, &mut super::Monitor::default()),
    ] {
        assert!(entries.iter().all(|e| e.spec["plugin"] != "probe"));
    }
    policy("global", "inherit");
    assert_eq!(
        matching(registry.tools.macro_entries()).spec["approval"],
        false
    );
    assert_eq!(
        granted.call(Default::default(), &AtomicBool::new(false)),
        Err(super::CallError::Changed)
    );
    registry.tools.shutdown();
}

#[test]
fn queued_job_ignores_other_sources_but_cannot_reuse_a_revoked_and_restored_grant() {
    let (_home, registry) = fixture(json!({"instance":"shared","concurrency":1}));
    let entries = run(&registry);
    let snapshot = registry.tools.snapshot();
    let stamp = &snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap()["stamp"];
    let spec = &entries[1].spec;
    let change = |source, mode| {
        registry
            .tools
            .set_policy(
                serde_json::from_value(json!({
                    "plugin":"probe","stamp":stamp,"source":source,"mode":mode,
                    "tool":spec["policyKey"],"definition":spec["definition"]
                }))
                .unwrap(),
            )
            .unwrap()
    };
    let automation = test_source(&registry.tools, ToolSet::Automation).id();
    let interactive = test_source(&registry.tools, ToolSet::Interactive).id();
    change(automation.as_str(), "approve");
    let task = registry
        .tools
        .macro_entries()
        .into_iter()
        .find(|e| e.spec["definition"] == spec["definition"])
        .unwrap();
    let first = call(&entries[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let (_, busy) = start(entries[0].clone(), json!({"hold":1}));
    until(|| data.join("entered-1").exists());
    let (_, waiting) = queued(task.clone());
    change(interactive.as_str(), "approve");
    assert_eq!(
        waiting.recv_timeout(Duration::from_millis(100)),
        Err(RecvTimeoutError::Timeout)
    );
    change(automation.as_str(), "prompt");
    change(automation.as_str(), "approve");
    assert_eq!(
        waiting.recv_timeout(LIMIT).unwrap().unwrap_err(),
        super::CHANGED
    );
    fs::write(data.join("release"), "").unwrap();
    assert!(busy.recv_timeout(LIMIT).unwrap().is_ok());
    assert_eq!(
        task.call(Default::default(), &AtomicBool::new(false)),
        Err(super::CallError::Changed)
    );
    assert_eq!(call(&entries[0])["call"], 3);
    registry.tools.shutdown();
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
    let snapshot = registry.tools.snapshot();
    let plugin = snapshot["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "probe")
        .unwrap();
    let spec = &entries[1].spec;
    registry
        .tools
        .set_policy(
            serde_json::from_value(json!({
                "plugin":"probe","stamp":plugin["stamp"],"mode":"deny","source":"global",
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
fn write_attempt_is_not_replayed_after_a_provider_failure_and_host_restart() {
    use crate::domain::{Dispatch, OperationAttempt};
    for mode in ["disconnect", "denyEffect", "success"] {
        let (home, extensions) = fixture_with_script(
            json!({"instance":"shared"}),
            include_str!("../../tests/fixtures/write-operations.mjs"),
        );
        let tools = run(&extensions);
        let get = |tools: &[Entry], name: &str| {
            tools
                .iter()
                .find(|e| e.spec["rawName"] == name)
                .unwrap()
                .clone()
        };
        let rows = PathBuf::from(call(&get(&tools, "inspect"))["rows"].as_str().unwrap());
        let id = rmt_workbench::token().unwrap();
        let send = |tool: &Entry, number: u32, text: &str| {
            (tool.invoke)(
                json!({"text":text,"mode":mode})
                    .as_object()
                    .unwrap()
                    .clone(),
                Dispatch {
                    cancelled: &AtomicBool::new(false),
                    operation: Some(&OperationAttempt {
                        id: id.clone(),
                        number,
                    }),
                    before_click: None,
                    selector: None,
                },
            )
        };
        let spec = &get(&tools, "append").spec;
        let binding = json!({
            "plugin":spec["plugin"], "server":spec["server"], "rawName":spec["rawName"],
            "sourceStamp":spec["sourceStamp"], "definition":spec["definition"],
            "argumentsDigest":super::operations::fingerprint(&json!({"text":"original row","mode":mode})),
        });
        let result = send(&get(&tools, "append"), 1, "original row");
        assert_eq!(result.is_ok(), mode == "success", "{result:?}");
        assert_eq!(fs::read_to_string(&rows).unwrap(), "original row\n");
        drop(tools);
        extensions.tools.shutdown();
        drop(extensions);
        let restored = Extensions::open(&home.0, Default::default(), |_| {});
        until(|| run(&restored).len() == 2);
        let write = get(&run(&restored), "append");
        let query = |set| {
            restored.tools.operation_status(
                &test_provider(&restored.tools),
                &super::ToolGrant::all(set),
                &id,
            )
        };
        assert!(query(ToolSet::Automation).is_err());
        let receipt = query(ToolSet::Interactive).unwrap();
        assert_eq!(receipt.id, id);
        assert_eq!(receipt.attempts.len(), 1);
        let observation = json!(&receipt.attempts[0]);
        assert_eq!(
            observation["state"],
            if mode == "success" {
                "returned"
            } else {
                "failed"
            }
        );
        assert_eq!(
            observation["evidence"]["delivery"],
            if mode == "disconnect" {
                "unconfirmed"
            } else {
                "responded"
            }
        );
        if mode == "denyEffect" {
            assert_eq!(observation["evidence"]["reported"], "none")
        }
        let stored = fs::read_dir(home.0.join("tool-receipts"))
            .unwrap()
            .map(|f| fs::read_to_string(f.unwrap().path()).unwrap())
            .collect::<String>();
        for private in ["original row", "private report", rows.to_str().unwrap()] {
            assert!(!stored.contains(private));
        }
        for (number, text) in [(1, "original row"), (2, "original row"), (2, "changed row")] {
            let repeated = send(&write, number, text);
            assert_eq!(
                fs::read_to_string(&rows).unwrap(),
                "original row\n",
                "{mode} #{number}"
            );
            assert!(repeated.is_err());
        }
        assert_eq!(query(ToolSet::Interactive).unwrap(), receipt);
        let caller = test_provider(&restored.tools);
        let grant = super::ToolGrant::all(ToolSet::Interactive);
        let history = |caller: &super::ServiceProvider, binding: &Value| {
            restored
                .tools
                .operation_evidence(caller, &grant, &id, binding)
        };
        let saved = history(&caller, &binding).unwrap();
        assert_eq!(saved, json!({"receipt":receipt,"verified":null}));
        for key in [
            "plugin",
            "server",
            "rawName",
            "sourceStamp",
            "definition",
            "argumentsDigest",
        ] {
            let mut changed = binding.clone();
            changed[key] = json!("changed");
            assert!(history(&caller, &changed).is_err(), "{key}");
        }
        let mut other = caller.clone();
        other.activation.stamp = "b".repeat(64);
        assert!(history(&other, &binding).is_err());
        other = caller.clone();
        other.id = "other".into();
        assert!(history(&other, &binding).is_err());
        other = caller.clone();
        other.contract["operations"] = json!({"save":{"delegation":{}}});
        assert!(history(&other, &binding).is_err());
        let restricted = super::ToolGrant::parse(&json!({
            "inspect":{"set":"interactive","tools":[{"plugin":"probe","server":"worker","rawName":"inspect"}]}
        })).unwrap();
        assert!(
            restored
                .tools
                .operation_evidence(&caller, &restricted["inspect"], &id, &binding)
                .is_err()
        );
        assert!(
            restored
                .tools
                .operation_evidence(
                    &caller,
                    &super::ToolGrant::all(ToolSet::Automation),
                    &id,
                    &binding,
                )
                .is_err()
        );
        restored
            .tools
            .set_policy(
                serde_json::from_value(json!({
                    "plugin":"probe","stamp":binding["sourceStamp"],"source":"global","mode":"deny",
                }))
                .unwrap(),
            )
            .unwrap();
        assert!(query(ToolSet::Interactive).is_err());
        assert_eq!(history(&caller, &binding).unwrap(), saved);
        toggle_probe(&restored, false);
        assert_eq!(history(&caller, &binding).unwrap(), saved);
        assert_eq!(fs::read_to_string(&rows).unwrap(), "original row\n");
    }
}

#[test]
fn a_lost_append_reply_has_independent_evidence_after_the_writer_is_disabled() {
    use crate::domain::{Dispatch, OperationAttempt};
    let (_home, ext) = fixture_with_script(
        json!({"instance":"shared"}),
        concat!(
            "process.env.WRITER_APPEND_JSONL='1';\n",
            include_str!("../../tests/fixtures/write-operations.mjs")
        ),
    );
    let tools = run(&ext);
    let get = |name| tools.iter().find(|e| e.spec["rawName"] == name).unwrap();
    let path = PathBuf::from(call(get("inspect"))["rows"].as_str().unwrap())
        .with_file_name("records.jsonl");
    let tool = get("append");
    let args = json!({"text":"原操作"});
    let attempt = OperationAttempt {
        id: rmt_workbench::token().unwrap(),
        number: 1,
    };
    let result = (tool.invoke)(
        args.as_object().unwrap().clone(),
        Dispatch {
            cancelled: &AtomicBool::new(false),
            operation: Some(&attempt),
            before_click: None,
            selector: None,
        },
    );
    assert!(result.is_err());
    let spec = &tool.spec;
    let binding = json!({
        "plugin":spec["plugin"],"server":spec["server"],"rawName":spec["rawName"],
        "sourceStamp":spec["sourceStamp"],"definition":spec["definition"],
        "argumentsDigest":super::operations::fingerprint(&args)
    });
    toggle_probe(&ext, false);
    let caller = test_provider(&ext.tools);
    let grant = super::ToolGrant::all(ToolSet::Interactive);
    for _ in 0..2 {
        let saved = ext
            .tools
            .operation_evidence(&caller, &grant, &attempt.id, &binding)
            .unwrap();
        assert_eq!(
            saved["receipt"]["attempts"][0]["evidence"]["delivery"],
            "unconfirmed"
        );
        assert_eq!(saved["verified"], "applied");
    }
    let one: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(one["id"], attempt.id);
    assert_eq!(one["text"], "原操作");
}

#[test]
fn a_manual_view_append_gets_the_operation_metadata_without_history_access() {
    let (home, ext) = fixture_with_settings(
        json!({
            "services":{"worker":{"instance":"shared"}},
            "views":{"page":{"target":"workbench.page","title":"测试","blocks":[
                {"type":"tool","tool":"worker/append"}
            ]}}
        }),
        concat!(
            "process.env.WRITER_APPEND_JSONL='1';\n",
            include_str!("../../tests/fixtures/write-operations.mjs")
        ),
    );
    let tools = run(&ext);
    let get = |name| tools.iter().find(|e| e.spec["rawName"] == name).unwrap();
    let path = PathBuf::from(call(get("inspect"))["rows"].as_str().unwrap())
        .with_file_name("records.jsonl");
    let spec = &get("append").spec;
    let args = json!({"text":"手动追加"});
    let request = serde_json::from_value(json!({
        "plugin":"probe","stamp":spec["sourceStamp"],"view":"page",
        "block":0,"definition":spec["definition"],"args":args
    }))
    .unwrap();
    let view = ext
        .tools
        .collect_entries(super::Selection::View(&request))
        .pop()
        .unwrap();
    // The fixture exits before responding. A view has no caller-supplied ID.
    let result = view.call(args.as_object().unwrap().clone(), &AtomicBool::new(false));
    assert!(result.is_err());
    let one: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(one["text"], "手动追加");
    assert_eq!(one["number"], 1);
    let id = one["id"].as_str().unwrap();
    let shard = &crate::plugins::digest(id.as_bytes())[..2];
    let path = home.0.join("tool-receipts").join(format!("{shard}.json"));
    let ledger: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let record = &ledger["records"][0];
    assert_eq!(record["receipt"]["id"], id);
    assert!(record.get("history").is_none());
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
        let entries = registry.tools.monitor_entries(&node, monitor);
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
    let snapshot = registry.tools.snapshot();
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
    let (_home, registry) = fixture(json!({"instance":"shared","concurrency":1}));
    let tools = run(&registry);
    let first = call(&tools[0]);
    let data = Path::new(first["identity"]["data"].as_str().unwrap());
    let spec = &tools[0].spec;
    let stamp = registry
        .tools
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
        .tools
        .set_policy(crate::permissions::Change {
            source: crate::permissions::Target::Global,
            keep: None,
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
    let (_, sibling) = queued(tools[1].clone());
    fs::write(data.join("release"), "").unwrap();
    assert!(matches!(
        tools[0].call(Default::default(), &AtomicBool::default()),
        Err(super::CallError::Changed)
    ));
    assert_eq!(
        sibling.recv_timeout(LIMIT).unwrap().unwrap()["identity"],
        first["identity"]
    );
}

#[test]
fn only_timeout_is_accepted_from_plugin_metadata_and_external_text_stays_private() {
    use rmcp::model::{CallToolResult, ContentBlock, MetaObject};
    for code in ["timeout", "permission_error", "cancelled", "unknown"] {
        let mut result = CallToolResult::error(vec![ContentBlock::text("private")]);
        let mut meta = MetaObject::new();
        meta.0.insert("local.rmt/errorCode".into(), json!(code));
        result.meta = Some(meta);
        let error = super::decode(result, true, false, &Default::default()).unwrap_err();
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

#[test]
fn error_effects_are_explicit_and_separate_from_permission_and_timeout_codes() {
    use super::{CallError, Effect};
    use rmcp::model::{CallToolResult, ContentBlock, MetaObject};
    for (raw, expected) in [
        (json!("none"), Effect::None),
        (json!("applied"), Effect::Applied),
        (json!("unknown"), Effect::Unknown),
        (json!(false), Effect::Unknown),
        (json!("allow"), Effect::Unknown),
    ] {
        let mut result = CallToolResult::error(vec![ContentBlock::text("private")]);
        let mut meta = MetaObject::new();
        meta.0.insert("local.rmt/effect".into(), raw);
        meta.0
            .insert("local.rmt/errorCode".into(), json!("timeout"));
        result.meta = Some(meta);
        let error = super::decode(result, true, false, &Default::default()).unwrap_err();
        assert_eq!(error.code(), "timeout");
        assert_eq!(error.message(), super::EXTERNAL_FAILURE);
        assert!(matches!(error,CallError::Reported{effect:Some(effect),..} if effect == expected));
    }
}

#[test]
fn error_hints_only_select_an_exact_manifest_label_and_keep_the_host_code() {
    use rmcp::model::{CallToolResult, ContentBlock, MetaObject};
    let hints = std::collections::BTreeMap::from([("page_failed".into(), "页面出错。".into())]);
    for (key, code) in [
        ("page_failed", "timeout"),
        ("page_failed", "cancelled"),
        ("unknown", "timeout"),
    ] {
        let mut result = CallToolResult::error(vec![ContentBlock::text("secret")]);
        let mut meta = MetaObject::new();
        meta.0.insert("local.rmt/errorCode".into(), json!(code));
        meta.0.insert("local.rmt/errorHint".into(), json!(key));
        result.meta = Some(meta);
        let error = super::decode(result, true, false, &hints).unwrap_err();
        assert_eq!(
            error.code(),
            if code == "timeout" {
                "timeout"
            } else {
                "execution_error"
            }
        );
        assert_eq!(error.message(), super::EXTERNAL_FAILURE);
        if key == "page_failed" {
            assert!(
                matches!(error, super::CallError::Reported { hint: Some(display), .. } if display == "插件提示 · 页面出错。")
            );
        } else {
            assert!(matches!(
                error,
                super::CallError::Reported {
                    hint: None,
                    timeout: true,
                    ..
                }
            ));
        }
    }
}

#[test]
fn shared_channels_keep_tool_grants_and_write_receipts_separate_across_restart() {
    use crate::domain::{Dispatch, OperationAttempt};
    let (home, ext) = fixture_with_script(
        json!({"instance":"shared"}),
        include_str!("../../tests/fixtures/write-operations.mjs"),
    );
    consumer(&home.0, "paired");
    let file = home.0.join("plugins/paired/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let role = |id: &str| {
        json!({"permissions":["tools.remember"],
        "contract":{"publisher":"tests.lab","contractId":id,"requires":["sample.use"],
            "toolSets":{"direct":"interactive"},"operations":{"save":{"write":true}}}})
    };
    manifest["extensions"]["local.rmt.workbench"] = json!({
        "requires":{"runtime":{"node":">=22"},"capabilities":["services.channels.v1","services.bindings.v1"]},
        "runtimeService":{"api":1,"script":"server.mjs","provides":{"first":1,"second":1},
            "channels":{"first":role("first"),"second":role("second")}}
    });
    fs::write(&file, manifest.to_string()).unwrap();
    let catalog = ext.reload(None).unwrap();
    let stamp = catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "paired")
        .unwrap()["stamp"]
        .clone();
    let set = |ext: &Extensions, ids: Value| {
        ext.reload(Some(
            serde_json::from_value(json!({
                "name":"paired","stamp":stamp,"enabled":true,"allowServices":ids
            }))
            .unwrap(),
        ))
        .unwrap()
    };
    set(&ext, json!(["first", "second"]));
    let grant = super::ToolGrant::all(ToolSet::Interactive);
    let provider = |ext: &Extensions, name: &str| {
        ext.directory
            .snapshot()
            .installed_service(name, stamp.as_str().unwrap())
            .unwrap()
    };
    let write = |ext: &Extensions, name: &str| {
        ext.tools
            .service_entries(&provider(ext, name), &grant, None)
            .unwrap()
            .into_iter()
            .find(|e| e.spec["rawName"] == "append")
            .unwrap()
    };
    let a = write(&ext, "first");
    let b = write(&ext, "second");
    assert_eq!(a.spec["approval"], true);
    assert_ne!(a.spec["grantId"], b.spec["grantId"]);
    a.remember.as_ref().unwrap()().unwrap();
    assert_eq!(write(&ext, "first").spec["approval"], false);
    assert_eq!(write(&ext, "second").spec["approval"], true);
    let attempt = OperationAttempt {
        id: rmt_workbench::token().unwrap(),
        number: 1,
    };
    (a.invoke)(
        json!({"text":"one","mode":"success"})
            .as_object()
            .unwrap()
            .clone(),
        Dispatch {
            cancelled: &AtomicBool::new(false),
            operation: Some(&attempt),
            before_click: None,
            selector: None,
        },
    )
    .unwrap();
    let receipt = |ext: &Extensions, name: &str| {
        ext.tools
            .operation_status(&provider(ext, name), &grant, &attempt.id)
    };
    let saved = receipt(&ext, "first").unwrap();
    assert!(receipt(&ext, "second").is_err());
    drop((a, b));
    ext.tools.shutdown();
    drop(ext);
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    until(|| run(&ext).len() == 2);
    assert_eq!(write(&ext, "first").spec["approval"], false);
    let b = write(&ext, "second");
    assert_eq!(b.spec["approval"], true);
    assert_eq!(receipt(&ext, "first").unwrap(), saved);
    assert!(receipt(&ext, "second").is_err());
    let old = provider(&ext, "second");
    toggle(&ext, "paired", false);
    set(&ext, json!(["first"]));
    assert!(b.remember.as_ref().unwrap()().is_err());
    assert!(
        ext.tools
            .service_entries(&old, &grant, None)
            .unwrap()
            .is_empty()
    );
    assert_eq!(receipt(&ext, "first").unwrap(), saved);
    ext.tools.shutdown();
}
