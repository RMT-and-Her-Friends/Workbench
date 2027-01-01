//! Two clients, one service process and an independent MCP writer. Observe
//! actual rows, not just what the service reports to the requesting client.
use super::*;

struct Fixture {
    hub: Hub,
    rx: mpsc::Receiver<Output>,
    a: Request,
    b: Request,
    ext: Arc<Extensions>,
    home: Home,
}

impl Fixture {
    fn new(script: &str) -> Self {
        Self::clients(script, false)
    }
    fn clients(script: &str, both_declare: bool) -> Self {
        Self::configured(script, both_declare, false)
    }
    fn configured(script: &str, both_declare: bool, exact: bool) -> Self {
        let home = Home(
            dunce::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!(
                    "rmt-delegation-{}",
                    rmt_workbench::storage::unique()
                )),
        );
        let mut settings: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/delegation.json")).unwrap();
        let mut source = include_str!("../../../tests/fixtures/write-operations.mjs").to_owned();
        if exact {
            // Both clients use the same declaration but have distinct installation identities.
            for package in ["relay", "client-a"] {
                settings[package]["requires"]["capabilities"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("tools.scopedConsent.v1"));
            }
            settings["relay"]["runtimeService"]["contract"]["operations"]["save"]["delegation"]["remember"] =
                json!("exact");
            settings["client-a"]["frontend"]["toolDelegations"]["relay"]["save"]["remember"] =
                json!("exact");
            source = source.replace(
                "annotations:{readOnlyHint:",
                "annotations:{openWorldHint:false,readOnlyHint:",
            );
        }
        let writer = package(&home, "writer", settings["writer"].clone());
        fs::write(
            writer.join("mcp.json"),
            json!({
                "$schema":"https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
                "mcpServers":{"store":{"type":"stdio","command":"node","args":["writer.mjs"]}}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(writer.join("writer.mjs"), source).unwrap();
        let provider = package(&home, "relay", settings["relay"].clone());
        fs::write(
            provider.join("service.mjs"),
            include_str!("../../../sdk/service.mjs"),
        )
        .unwrap();
        fs::write(provider.join("server.mjs"), script).unwrap();
        for name in ["client-a", "client-b"] {
            let profile = if both_declare { "client-a" } else { name };
            let dir = package(&home, name, settings[profile].clone());
            fs::write(dir.join("main.js"), "export function activate(){}").unwrap();
        }
        let ext = Extensions::open(&home.0, Default::default(), |_| {});
        enable(&ext, "writer");
        let stamp = enable(&ext, "relay");
        let client = |name: &str, id: u64| {
            request(
                id,
                "services.call",
                json!({
                    "caller":name,"stamp":enable(&ext,name),"providerStamp":stamp,
                    "service":"relay","version":1,"operation":"save","params":{"text":name},
                    "admittedAt":services::tick()
                }),
            )
        };
        let a = client("client-a", 1);
        let b = client("client-b", 2);
        let (tx, rx) = mpsc::channel();
        let hub = Hub::new(
            home.0.clone(),
            ext.directory.clone(),
            ext.tools.clone(),
            Arc::new(Headless(tx)),
            Arc::new(Mutex::new("test".into())),
            false,
        );
        Self {
            hub,
            rx,
            a,
            b,
            ext,
            home,
        }
    }
    fn reply(&self) -> Value {
        let Output::Packet(value) = self.rx.recv_timeout(LIMIT).unwrap() else {
            panic!("unexpected task")
        };
        value
    }
    fn rows(&self) -> String {
        match fs::read_to_string(
            self.ext
                .directory
                .snapshot()
                .fixture_tool_data("writer")
                .join("rows"),
        ) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn a_shared_service_does_not_gain_an_ambient_grant_from_a_delegated_method() {
    let mut f = Fixture::new(
        r#"import {serve} from './service.mjs'
        await serve('relay',1,ctx=>ctx.register('save',async params=>{
          const batch=await ctx.tools.entries('send')
          try{return await batch.tools[0].invoke(params)}
          finally{batch.release()}
        }))"#,
    );
    for request in [&f.b, &f.a] {
        f.hub.call(request);
        let reply = f.reply();
        assert_eq!(f.rows(), "", "{reply}");
        assert_eq!(reply["error"]["code"], "notDispatched", "{reply}");
        assert!(
            reply["error"]["detail"].as_str().unwrap().contains("委托"),
            "{reply}"
        );
    }
    f.ext.tools.shutdown();
}

impl Fixture {
    fn proposal(&self, req: &Request) -> Result<Box<services::delegation::Offer>, String> {
        let catalog = self.ext.directory.snapshot();
        let provider = catalog.legacy_runtime("relay").unwrap();
        services::delegation::Offer::prepare(&catalog, &self.ext.tools, &provider, req)
    }
    fn approve(&self) -> services::Admission {
        let offer = self.proposal(&self.a).unwrap();
        assert!(
            offer.text().contains("client-a")
                && offer.text().contains("writer")
                && offer.text().contains("artifact")
        );
        let mut call = self.hub.capture(&self.a);
        call.reviewed = Some(offer);
        call
    }
}

const ONCE: &str = include_str!("../../../tests/fixtures/delegation.mjs");

#[test]
fn scoped_consent_cannot_be_requested_for_the_original_one_shot_profile() {
    let f = Fixture::new(ONCE);
    let mut offer = f.proposal(&f.a).unwrap();
    assert!(!offer.can_remember());
    assert!(!offer.request_save());
    assert!(!offer.matched());
    assert_eq!(f.ext.tools.consents().unwrap(), json!([]));
    f.ext.tools.shutdown();
}

#[test]
fn scoped_consent_binds_the_caller_and_input_and_never_revives_revoked_offers() {
    let mut f = Fixture::configured(ONCE, true, true);
    let text = "private-sample-4183";
    let call = |base: &Request, id, value: &str| {
        let mut req = base.clone();
        req.id = id;
        req.params["params"]["text"] = json!(value);
        req.params["admittedAt"] = json!(services::tick());
        req
    };
    let send = |f: &mut Fixture, req: &Request, remember: bool| {
        let mut offer = f.proposal(req).unwrap();
        if remember {
            assert!(offer.can_remember());
            assert!(offer.request_save());
        } else {
            assert!(offer.matched());
        }
        let mut admission = f.hub.capture(req);
        admission.reviewed = Some(offer);
        f.hub.route(req, admission);
        let result = f.reply();
        assert_eq!(result["id"], req.id);
        assert_eq!(
            result["value"],
            json!({"artifact":format!("stored:{text}")}),
            "{result}"
        );
    };
    let a = call(&f.a, 1, text);
    let b = call(&f.b, 2, text);
    // Merely preparing a scoped offer is not a user decision.
    let pending = call(&a, 14, text);
    let mut unchecked = f.hub.capture(&pending);
    unchecked.reviewed = Some(f.proposal(&pending).unwrap());
    f.hub.route(&pending, unchecked);
    assert_eq!(f.reply()["error"]["code"], "notDispatched");
    assert!(f.rows().is_empty());
    let mut pending = f.proposal(&a).unwrap();
    assert!(pending.request_save());
    assert_eq!(f.ext.tools.consents().unwrap(), json!([]));
    drop(pending);
    send(&mut f, &a, true);
    let grants = f.ext.tools.consents().unwrap();
    assert_eq!(grants.as_array().unwrap().len(), 1);
    let saved = &grants[0];
    assert_eq!(saved["caller"], "client-a");
    assert_eq!(saved["callerStamp"], a.params["stamp"]);
    assert_eq!(saved["providerStamp"], a.params["providerStamp"]);
    assert_eq!(saved["inputs"], json!(["text"]));
    assert_eq!(saved["deliver"], json!(["artifact"]));
    assert!(!grants.to_string().contains(text));
    let disk = fs::read_to_string(f.home.0.join("tools.consents.json")).unwrap();
    assert!(!disk.contains(text));

    let repeat = call(&a, 3, text);
    send(&mut f, &repeat, false);
    assert!(!f.proposal(&call(&a, 4, "different")).unwrap().matched());
    assert!(!f.proposal(&b).unwrap().matched());
    send(&mut f, &b, true);
    let queued = call(&a, 5, text);
    let mut stale = f.hub.capture(&queued);
    let offer = f.proposal(&queued).unwrap();
    assert!(offer.matched());
    stale.reviewed = Some(offer);
    f.ext
        .tools
        .revoke_consent(json!({"id":saved["id"]}))
        .unwrap();
    assert!(f.proposal(&a).unwrap().can_remember());
    assert!(f.proposal(&b).unwrap().matched());

    let replacement = call(&a, 6, text);
    send(&mut f, &replacement, true);
    assert!(f.proposal(&a).unwrap().matched());
    assert!(
        f.ext
            .tools
            .revoke_consent(json!({"id":saved["id"]}))
            .is_err()
    );
    f.hub.route(&queued, stale);
    assert_eq!(f.reply()["error"]["code"], "notDispatched");
    assert_eq!(f.rows(), format!("{text}\n").repeat(4));
    f.policy("deny");
    assert!(f.proposal(&a).is_err());
    assert!(f.proposal(&b).is_err());
    f.ext.tools.shutdown();
}

#[test]
fn verified_delegation_executes_only_the_reviewed_action_and_delivers_only_the_artifact() {
    let mut f = Fixture::new(ONCE);
    assert!(f.proposal(&f.b).is_err());
    let admission = f.approve();
    f.hub.route(&f.a, admission);
    let reply = f.reply();
    assert_eq!(
        reply,
        json!({"id":1,"epoch":"test","value":{"artifact":"stored:client-a"}})
    );
    assert_eq!(f.rows(), "client-a\n");
    f.hub.call(&f.b);
    assert_eq!(f.reply()["error"]["code"], "notDispatched");
    assert_eq!(f.rows(), "client-a\n");
    f.ext.tools.shutdown();
}

#[test]
fn a_review_never_moves_to_another_client_call_or_target() {
    let mut f = Fixture::new(ONCE);
    for key in ["caller", "stamp", "target", "client", "request", "provider"] {
        let mut other = f.a.clone();
        match key {
            "caller" => other.params["caller"] = f.b.params["caller"].clone(),
            "stamp" => other.params["stamp"] = f.b.params["stamp"].clone(),
            "target" => other.params["params"]["text"] = json!("new target"),
            "client" => other.epoch = "other".into(),
            "request" => other.id = 44,
            _ => other.params["providerStamp"] = json!("replacement"),
        }
        let approval = f.approve();
        f.hub.route(&other, approval);
        let reply = f.reply();
        assert_eq!(reply["error"]["code"], "notDispatched", "{key}: {reply}");
        assert_eq!(f.rows(), "");
    }
    f.ext.tools.shutdown();
}

#[test]
fn a_service_cannot_substitute_a_forged_value_error_or_ticket_for_the_actual_tool_response() {
    for bad in [
        "return {artifact:'forged',preview:'local-only'}",
        "throw Error('private-ticket')",
    ] {
        let mut f = Fixture::new(&format!(
            "import {{serve}} from './service.mjs'\nawait serve('relay',1,ctx=>ctx.register('save',()=>{{{bad}}}))"
        ));
        let approval = f.approve();
        f.hub.route(&f.a, approval);
        let reply = f.reply();
        assert_eq!(reply["error"]["code"], "writeUnknown", "{reply}");
        for text in ["forged", "local-only", "private-ticket"] {
            assert!(!reply.to_string().contains(text))
        }
        assert_eq!(f.rows(), "");
        f.ext.tools.shutdown();
    }
}

impl Fixture {
    fn policy(&self, mode: &str) {
        let catalog = self.ext.tools.snapshot();
        let plugin = catalog["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "writer")
            .unwrap();
        self.ext
            .tools
            .set_policy(
                serde_json::from_value(json!({
                    "plugin":"writer","stamp":plugin["stamp"],"source":"global","mode":mode
                }))
                .unwrap(),
            )
            .unwrap();
    }

    fn toggle(&self, name: &str, enabled: bool) {
        let catalog = self.ext.tools.snapshot();
        let plugin = catalog["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap();
        self.ext
            .reload(Some(
                serde_json::from_value(json!({
                    "name":name,"stamp":plugin["stamp"],"enabled":enabled
                }))
                .unwrap(),
            ))
            .unwrap();
    }
}

#[test]
fn revocation_between_review_and_dispatch_never_permits_a_write() {
    for change in [
        "deny",
        "reapprove",
        "restore-client",
        "restore-service",
        "restore-target",
    ] {
        let mut f = Fixture::new(ONCE);
        let admission = f.approve();
        if matches!(change, "deny" | "reapprove") {
            f.policy("deny");
            assert!(f.proposal(&f.a).is_err());
            if change == "reapprove" {
                f.policy("inherit")
            }
        } else {
            let name = match change {
                "restore-client" => "client-a",
                "restore-service" => "relay",
                _ => "writer",
            };
            f.toggle(name, false);
            f.toggle(name, true);
        }
        f.hub.route(&f.a, admission);
        let reply = f.reply();
        assert!(reply.get("error").is_some(), "{change}: {reply}");
        assert_eq!(f.rows(), "", "{change}");
        f.ext.tools.shutdown();
    }
}

#[test]
fn revoke_after_effect_withholds_the_artifact_without_repeating_or_forgetting_the_write() {
    let mut f = Fixture::new(
        r#"import {serve} from './service.mjs'
        import {writeFileSync,existsSync} from 'node:fs'
        await serve('relay',1,ctx=>ctx.register('save',async(_,{delegate})=>{
            await delegate()
            writeFileSync('../../acknowledged','')
            while(!existsSync('../../deliver'))await new Promise(resolve=>setTimeout(resolve,10))
        }))"#,
    );
    let admission = f.approve();
    f.hub.route(&f.a, admission);
    let start = std::time::Instant::now();
    while !f.home.0.join("acknowledged").exists() {
        assert!(start.elapsed() < LIMIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(f.rows(), "client-a\n");
    f.policy("deny");
    fs::write(f.home.0.join("deliver"), "").unwrap();
    let reply = f.reply();
    assert_eq!(reply["error"]["code"], "writeUnknown", "{reply}");
    assert!(reply.get("value").is_none());
    assert_eq!(f.rows(), "client-a\n");
    let record = fs::read_dir(f.home.0.join("tool-receipts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let data: Value = serde_json::from_slice(&fs::read(record.path()).unwrap()).unwrap();
    assert_eq!(
        data["records"][0]["receipt"]["attempts"][0]["state"],
        "returned"
    );
    f.ext.tools.shutdown();
}

#[test]
fn delegated_service_has_no_direct_tool_handle_or_receipt_even_with_a_matching_source() {
    use crate::tool_grants::ToolGrant;
    let mut f = Fixture::new(ONCE);
    let admission = f.approve();
    f.hub.route(&f.a, admission);
    assert_eq!(f.reply()["value"]["artifact"], "stored:client-a");
    let catalog = f.ext.directory.snapshot();
    let provider = catalog.legacy_runtime("relay").unwrap();
    let grants = ToolGrant::parse(&provider.contract["toolSets"]).unwrap();
    let grant = &grants["send"];
    let record = fs::read_dir(f.home.0.join("tool-receipts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let data: Value = serde_json::from_slice(&fs::read(record.path()).unwrap()).unwrap();
    let id = data["records"][0]["receipt"]["id"].as_str().unwrap();
    assert!(f.ext.tools.operation_status(&provider, grant, id).is_err());
    assert!(
        f.ext
            .tools
            .service_entries(&provider, grant, None)
            .unwrap()
            .is_empty()
    );
    assert_eq!(f.rows(), "client-a\n");
    f.ext.tools.shutdown();
}

#[test]
fn review_needs_complete_visible_parameters_and_survives_an_unrelated_rescan() {
    let mut f = Fixture::new(ONCE);
    for params in [
        json!({"text":"visible","extra":true}),
        json!({"text":"visible\u{202e}hidden"}),
        json!({"text":"visible\nhidden"}),
        json!({"text":"长".repeat(260)}),
        json!({"text":{"target":"something else"}}),
        json!({"other":"ignored"}),
    ] {
        let mut req = f.a.clone();
        req.params["params"] = params;
        assert!(f.proposal(&req).is_err());
    }
    let approval = f.approve();
    f.toggle("client-b", false);
    f.hub.route(&f.a, approval);
    let reply = f.reply();
    assert_eq!(reply["value"]["artifact"], "stored:client-a", "{reply}");
    assert_eq!(f.rows(), "client-a\n");
    f.ext.tools.shutdown();
}

#[test]
fn two_authorized_callers_on_one_connection_keep_separate_results_and_cancellation() {
    // A deliberately takes longer than B. Completing B requires both
    // requests to be live in the same process, even when A is cancelled.
    let script = r#"import {serve} from './service.mjs'
        import {writeFileSync,existsSync} from 'node:fs'
        let pending=false
        const wait=async name=>{
            while(!existsSync('../../'+name))await new Promise(resolve=>setTimeout(resolve,10))
        }
        await serve('relay',1,ctx=>ctx.register('save',async({text},{delegate})=>{
            if(text==='client-a'){
                pending=true
                writeFileSync('../../pending','')
                await wait('release')
                try{await delegate()}finally{writeFileSync('../../finished','')}
            }else{
                if(!pending)throw Error('different connection')
                await delegate()
            }
        }))"#;
    for cancel_first in [false, true] {
        let mut f = Fixture::clients(script, true);
        let first = f.approve();
        let cancel = first.cancel.clone();
        let mut second = f.hub.capture(&f.b);
        second.reviewed = Some(f.proposal(&f.b).unwrap());
        let wait = |name: &str| {
            let start = std::time::Instant::now();
            while !f.home.0.join(name).exists() {
                assert!(start.elapsed() < LIMIT, "{name}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        f.hub.route(&f.a, first);
        wait("pending");
        if cancel_first {
            cancel.cancel()
        }
        f.hub.route(&f.b, second);
        let reply = f.reply();
        assert_eq!(
            reply,
            json!({"epoch":"test","id":2,"value":{"artifact":"stored:client-b"}})
        );
        assert_eq!(f.rows(), "client-b\n");
        fs::write(f.home.0.join("release"), "").unwrap();
        wait("finished");
        if cancel_first {
            assert!(f.rx.try_recv().is_err());
            assert_eq!(f.rows(), "client-b\n");
        } else {
            let reply = f.reply();
            assert_eq!(
                reply,
                json!({"epoch":"test","id":1,"value":{"artifact":"stored:client-a"}})
            );
            assert_eq!(f.rows(), "client-b\nclient-a\n");
        }
        f.ext.tools.shutdown();
    }
}

#[test]
fn revocation_during_handshake_prevents_delivery_of_the_reviewed_input_itself() {
    let mut f = Fixture::new(
        r#"import {serve} from './service.mjs'
        import {writeFileSync,existsSync} from 'node:fs'
        await serve('relay',1,async ctx=>{
            writeFileSync('../../starting','')
            while(!existsSync('../../ready'))await new Promise(resolve=>setTimeout(resolve,10))
            ctx.register('save',async(_,{delegate})=>{
                writeFileSync('../../received','')
                await delegate()
            })
        })"#,
    );
    let approval = f.approve();
    f.hub.route(&f.a, approval);
    let start = std::time::Instant::now();
    while !f.home.0.join("starting").exists() {
        assert!(start.elapsed() < LIMIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    f.policy("deny");
    fs::write(f.home.0.join("ready"), "").unwrap();
    let reply = f.reply();
    assert_eq!(f.rows(), "");
    assert!(!f.home.0.join("received").exists(), "{reply}");
    assert_eq!(reply["error"]["code"], "notDispatched", "{reply}");
    f.ext.tools.shutdown();
}

#[test]
fn replacing_a_writer_invalidates_old_consent_and_its_previous_output_declaration() {
    let mut f = Fixture::new(ONCE);
    let approval = f.approve();
    let replace = |fields: Value| {
        f.toggle("writer", false);
        let settings = json!({"delegatedOutputs":{"store/append":fields}});
        package(&f.home, "writer", settings);
        f.ext.reload(None).unwrap();
        enable(&f.ext, "writer");
    };
    replace(json!(["preview"]));
    assert!(
        f.proposal(&f.a).is_err(),
        "a different field cannot substitute for the requested output"
    );
    replace(json!(["artifact", "preview"]));
    f.hub.route(&f.a, approval);
    assert_eq!(f.reply()["error"]["code"], "notDispatched");
    assert_eq!(f.rows(), "");
    let new = f.approve();
    f.hub.route(&f.a, new);
    assert_eq!(f.reply()["value"], json!({"artifact":"stored:client-a"}));
    assert_eq!(f.rows(), "client-a\n");
    f.ext.tools.shutdown();
}
