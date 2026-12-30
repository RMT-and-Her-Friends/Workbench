//! A content-only guide, two consumers with different service permissions
//! and a directory-only client. No MCP server or official plugin is needed.
use super::*;

struct Fixture {
    desk: Desk,
    ext: Arc<Extensions>,
    template: PathBuf,
    home: Home,
}

impl Fixture {
    fn new() -> Self {
        let home = home();
        let docs = package(&home, "style-notes", json!({}));
        let guide = docs.join("skills/check");
        fs::create_dir_all(guide.join("references")).unwrap();
        let template = guide.join("references/letters.md");
        fs::write(&template, "reference prose").unwrap();
        fs::write(guide.join("SKILL.md"),"---\nname: check\ndescription: local guide\nx-workbench:\n  version: 1.0.0\n  resources: [{id: letters, kind: reference, version: 1.0.0, path: references/letters.md}]\n  optional: {capabilities: [example.extra]}\n---\nexplicitly chosen").unwrap();
        fs::create_dir_all(docs.join("skills/blocked")).unwrap();
        fs::write(docs.join("skills/blocked/SKILL.md"),"---\nname: blocked\ndescription: need format service\ndisable-model-invocation: true\nx-workbench:\n  requires:\n    services: [{name: meter, version: 1, publisher: example.lab, contractId: meter}]\n    tools: [{plugin: writer, server: store, rawName: append}]\n---\nnot available").unwrap();
        for id in ["outline", "counter"] {
            let dir = package(
                &home,
                id,
                json!({
                    "requires":{"runtime":{"node":">=22"},"capabilities":["skills.access.v1"]},
                    "runtimeService":{"api":1,"script":"server.mjs","provides":{(id):1},
                        "permissions":["skills.read","skills.manual","skills.automatic"],
                        "contract":{"contractId":format!("sample.{id}/v1"),"requires":["format.read"],
                            "toolSets":{"review":"interactive"},
                            "operations":{"use":{"skills":{"modes":["read","manual","automatic"],"toolSet":"review","selection":"tools"}}}}}
                }),
            );
            fs::write(
                dir.join("service.mjs"),
                include_str!("../../../../sdk/service.mjs"),
            )
            .unwrap();
            fs::write(dir.join("server.mjs"),format!(r#"
                import {{serve}} from './service.mjs'
                await serve('{id}',1,ctx=>ctx.register('use',(_params,{{skills}})=>{{
                    if(!skills?.length)return {{count:0}}
                    const [s]=skills
                    return {{mode:s.mode,provider:'{id}',count:skills.length,words:s.instructions.split(' ').length,
                        body:'{id}'==='outline'?s.instructions:null,reference:s.resources[0]?.text}}
                }}))
            "#)).unwrap();
        }
        for (name, id, permissions) in [
            (
                "letters",
                "outline",
                json!(["skills.catalog", "skills.read", "skills.manual"]),
            ),
            (
                "stats",
                "counter",
                json!([
                    "skills.catalog",
                    "skills.read",
                    "skills.discover",
                    "skills.automatic"
                ]),
            ),
            ("index", "outline", json!(["skills.catalog"])),
            ("legacy", "outline", json!(["tools.catalog"])),
        ] {
            let dir = package(
                &home,
                name,
                json!({"requires":{"capabilities":["skills.access.v1","services.bindings.v1"]},
                "frontend":{"api":1,"views":["titlebar"],"permissions":permissions,
                "requiresServices":{(id):1},"uses":{"meter":1},
                "serviceContracts":{"meter":{"publisher":"example.lab","contractId":"meter"}},
                "servicePermissions":{"meter":["meter.read"],(id):["format.read"]}}}),
            );
            fs::write(dir.join("main.js"), "export function activate(){}").unwrap();
        }
        let ext = Extensions::open(&home.0, Default::default(), |_| {});
        for name in [
            "style-notes",
            "outline",
            "counter",
            "letters",
            "stats",
            "index",
            "legacy",
        ] {
            enable(&ext, name);
        }
        let desk = Desk::open(&ext, &home);
        Self {
            desk,
            ext,
            template,
            home,
        }
    }
    fn req(&self, client: &str) -> Request {
        let service = if client == "stats" {
            "counter"
        } else {
            "outline"
        };
        request(
            1,
            "services.call",
            json!({"caller":client,"stamp":installation(&self.ext,client)["stamp"],
            "service":service,"version":1,"operation":"use","params":{"tools":[]}}),
        )
    }
    fn list(&mut self, client: &str, automatic: bool) -> Result<Value, String> {
        self.catalog(client, automatic, &[])
    }
    fn catalog(
        &mut self,
        client: &str,
        automatic: bool,
        tools: &[String],
    ) -> Result<Value, String> {
        let mut req = self.req(client);
        req.method = "services.list".into();
        let catalog = self.ext.directory.snapshot();
        let p = catalog
            .legacy_runtime(req.params["service"].as_str().unwrap())
            .unwrap();
        req.params["skillsFor"] = json!({"service":p.id,"stamp":p.activation.stamp,"version":1,
            "activationId":p.activation.id(),"operation":"use","automatic":automatic,"tools":tools});
        self.desk.gateway.pin(&mut req)?;
        self.desk.hub.catalog(&req)
    }
    fn choice(&mut self, client: &str, mode: &str) -> Value {
        let list = self.list(client, mode == "automatic").unwrap();
        let item = list
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["command"] == "/style-notes:check")
            .unwrap();
        json!({"id":item["id"],"revision":item["revision"],"context":item["context"],"mode":mode,"resources":[]})
    }
    fn prepare(
        &self,
        client: &str,
        choice: &Value,
    ) -> Result<(Request, services::Admission), String> {
        let mut req = self.req(client);
        req.params["skills"] = json!([choice]);
        let (admission, _) = self.desk.gateway.admit(&mut req)?;
        Ok((req, admission))
    }
    fn send(&mut self, req: &Request, approval: services::Admission) -> Value {
        self.desk.hub.route(req, approval);
        loop {
            if let Output::Packet(v) = self.desk.rx.recv_timeout(LIMIT).unwrap() {
                return v;
            }
        }
    }
}

#[test]
fn a_catalog_or_another_consumers_choice_cannot_supply_instructions() {
    let mut f = Fixture::new();
    assert!(f.list("legacy", false).is_err());
    let list = f.list("index", false).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);
    for item in list.as_array().unwrap() {
        assert_eq!(item["modes"], json!([]));
    }
    assert!(!list.to_string().contains("explicitly chosen"));
    assert!(!list.to_string().contains("reference prose"));
    let denied = f.choice("index", "read");
    assert!(f.prepare("index", &denied).is_err());
    assert!(f.list("letters", true).is_err());
    let manual = f.list("letters", false).unwrap();
    let blocked = &manual[0];
    assert_eq!(blocked["command"], "/style-notes:blocked");
    assert_eq!(blocked["missing"].as_array().unwrap().len(), 2);
    // The method can display reference text but cannot load an incomplete
    // guide as instructions for this work.
    assert_eq!(blocked["modes"], json!(["read"]));
    let blocked_choice = json!({"id":blocked["id"],"revision":blocked["revision"],"context":blocked["context"],"mode":"manual"});
    assert!(f.prepare("letters", &blocked_choice).is_err());
    assert_eq!(manual[1]["limited"].as_array().unwrap().len(), 1);
    let mut choice = f.choice("letters", "manual");
    choice["resources"] = json!(["letters"]);
    assert!(f.prepare("stats", &choice).is_err());
    let (call, mut approved) = f.prepare("letters", &choice).unwrap();
    let text = approved.skill_text().unwrap();
    assert!(
        text.contains("letters") && text.contains("outline") && !text.contains("explicitly chosen")
    );
    let (other, unapproved) = f.prepare("letters", &choice).unwrap();
    assert!(f.send(&other, unapproved)["error"].is_object());
    approved.approve_skills();
    f.ext.reload(None).unwrap();
    let got = f.send(&call, approved);
    assert_eq!(got["value"]["body"], "explicitly chosen", "{got}");
    assert_eq!(got["value"]["reference"], "reference prose");
    let mut plain = f.req("letters");
    plain.params["params"] = json!({"command":"/style-notes:check","skills":[choice]});
    assert_eq!(f.desk.issue(plain)["value"]["count"], 0);
    let auto = f.list("stats", true).unwrap();
    assert_eq!(auto.as_array().unwrap().len(), 1);
    let auto = f.choice("stats", "automatic");
    let (req, mut other) = f.prepare("stats", &auto).unwrap();
    other.approve_skills();
    let reply = f.send(&req, other);
    assert_eq!(
        reply["value"],
        json!({"provider":"counter","words":2,"mode":"automatic","count":1,"body":null})
    );
    f.ext.tools.shutdown();
}

#[test]
fn replacement_after_confirmation_does_not_deliver_the_old_or_new_text() {
    let mut f = Fixture::new();
    let mut choice = f.choice("letters", "manual");
    choice["resources"] = json!(["../not-authorized"]);
    assert!(f.prepare("letters", &choice).is_err());
    choice["resources"] = json!([]);
    let (mut req, mut approval) = f.prepare("letters", &choice).unwrap();
    approval.approve_skills();
    req.params["params"]["something"] = json!("different");
    assert!(f.send(&req, approval)["error"].is_object());
    let (req, mut approval) = f.prepare("letters", &choice).unwrap();
    approval.approve_skills();
    toggle(&f.ext, "style-notes", false);
    toggle(&f.ext, "style-notes", true);
    assert!(f.send(&req, approval)["error"].is_object());
    assert!(f.prepare("letters", &choice).is_err());
    let fresh = f.choice("letters", "manual");
    let (req, mut approval) = f.prepare("letters", &fresh).unwrap();
    approval.approve_skills();
    fs::write(&f.template, "updated template").unwrap();
    let rejected = f.send(&req, approval);
    assert!(rejected["error"].is_object(), "{rejected}");
    assert!(!rejected.to_string().contains("updated template"));
    f.ext.reload(None).unwrap();
    toggle(&f.ext, "style-notes", true);
    let new = f.choice("letters", "manual");
    assert_ne!(new["revision"], fresh["revision"]);
    assert!(f.prepare("letters", &fresh).is_err());
    f.ext.tools.shutdown();
}

#[test]
fn availability_uses_this_binding_and_the_selected_tools_without_invoking_them() {
    let mut f = Fixture::new();
    let writer = package(&f.home, "writer", json!({}));
    fs::write(
        writer.join("mcp.json"),
        json!({
            "$schema":"https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
            "mcpServers":{"store":{"type":"stdio","command":"node","args":["writer.mjs"]}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        writer.join("writer.mjs"),
        include_str!("../../../../conformance/fixtures/write-operations.mjs"),
    )
    .unwrap();
    install_meter(&f.home, "meter-alpha", 1, "example.lab");
    install_meter(&f.home, "meter-other", 1, "different.lab");
    f.ext.reload(None).unwrap();
    enable(&f.ext, "meter-other");
    enable(&f.ext, "writer");
    let tool = f.ext.tools.snapshot()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["rawName"] == "append")
        .unwrap()["name"]
        .as_str()
        .unwrap()
        .to_string();
    let tools = vec![tool];
    let entry = |f: &mut Fixture, selected: &[String]| {
        f.catalog("letters", false, selected).unwrap()[0].clone()
    };
    assert_eq!(
        entry(&mut f, &tools)["missing"].as_array().unwrap().len(),
        1
    );
    enable(&f.ext, "meter-alpha");
    assert_eq!(
        entry(&mut f, &tools)["missing"].as_array().unwrap().len(),
        1,
        "installation is not a binding"
    );
    toggle(&f.ext, "letters", false);
    assert!(
        propose(
            &f.ext,
            "letters",
            Value::Null,
            installation(&f.ext, "meter-other")
        )
        .is_err()
    );
    let proposal = propose(
        &f.ext,
        "letters",
        Value::Null,
        installation(&f.ext, "meter-alpha"),
    )
    .unwrap();
    f.ext.select_provider(*proposal).unwrap();
    enable(&f.ext, "letters");
    assert_eq!(entry(&mut f, &[])["missing"].as_array().unwrap().len(), 1);
    let fresh = entry(&mut f, &tools);
    assert_eq!(fresh["missing"], json!([]), "{fresh}");
    let mut req = f.req("letters");
    req.params["skills"] = json!([{"id":fresh["id"],"revision":fresh["revision"],"context":fresh["context"],"mode":"manual"}]);
    assert!(f.desk.gateway.admit(&mut req.clone()).is_err());
    req.params["params"]["tools"] = json!(tools);
    let (mut approval, _) = f.desk.gateway.admit(&mut req).unwrap();
    approval.approve_skills();
    let policy = |mode: &str| {
        f.ext.tools.set_policy(serde_json::from_value(json!({
        "plugin":"writer","stamp":installation(&f.ext,"writer")["stamp"],"source":"global","mode":mode
    })).unwrap()).unwrap()
    };
    policy("deny");
    policy("inherit");
    assert!(f.send(&req, approval)["error"].is_object());
    let restored = entry(&mut f, &tools);
    assert_ne!(fresh["context"], restored["context"]);
    assert!(
        restored["modes"]
            .as_array()
            .unwrap()
            .contains(&json!("manual"))
    );
    toggle(&f.ext, "meter-alpha", false);
    assert_eq!(entry(&mut f, &tools)["modes"], json!(["read"]));
    assert!(
        !f.ext
            .directory
            .snapshot()
            .fixture_tool_data("writer")
            .join("rows")
            .exists()
    );
    f.ext.tools.shutdown();
}
