//! A pure service client has no workspace, no ambient tool authority, and
//! no right to borrow the selection of a sibling in the same process.
use super::*;

fn link() -> Value {
    json!({"version":1,"publisher":"sample.lab","contractId":"meter",
        "permissions":["meter.read"],"operations":["read"]})
}

fn install_bridge(home: &Home, name: &str, script: &str) {
    let scope = |id: &str| {
        json!({"links":{"meter":link()},
        "contract":{"publisher":"sample.lab","contractId":id,"requires":["display.read"],
            "operations":{"report":{"params":{"type":"object"},"result":{"type":"object"}}}}})
    };
    let dir = package(
        home,
        name,
        json!({
            "requires":{"runtime":{"node":">=22"},"capabilities":["services.bindings.v1","services.channels.v1","services.clients.v1"]},
            "runtimeService":{"api":1,"script":"server.mjs","provides":{"chart":1,"table":1},
                "channels":{"chart":scope("chart"),"table":scope("table")}}
        }),
    );
    fs::write(
        dir.join("service.mjs"),
        include_str!("../../../../sdk/service.mjs"),
    )
    .unwrap();
    fs::write(dir.join("server.mjs"), script).unwrap();
}

fn select(
    ext: &Extensions,
    client: &str,
    channel: &str,
    service: &str,
    target: &str,
) -> Result<Box<Proposal>, String> {
    let stamp = installation(ext, client)["stamp"].clone();
    Proposal::prepare(
        &ext.directory.snapshot(),
        &json!({"consumer":client,"stamp":stamp,
        "channel":channel,"service":service,"previous":null,"provider":installation(ext,target)}),
    )
}

fn setup(home: &Home) {
    for site in ["north", "south"] {
        install_meter(home, site, 1, "sample.lab");
        change_package(home, site, |m| {
            m["extensions"]["local.rmt.workbench"]["runtimeService"]["contract"]["operations"]["read"]
                ["params"] = json!({"type":"object"});
        });
    }
}

#[test]
fn each_service_has_a_separate_explicit_choice_even_in_a_shared_process() {
    let home = home();
    setup(&home);
    install_bridge(&home, "dashboard", "// metadata only");
    for initial in [true, false] {
        let ext = Extensions::open(&home.0, Default::default(), |_| {});
        let requirements = || {
            let catalog = ext.directory.snapshot();
            catalog
                .plugins
                .iter()
                .find(|p| p.name == "dashboard")
                .unwrap()
                .service_requirements(&catalog)
        };
        if initial {
            for site in ["north", "south"] {
                enable(&ext, site);
            }
            let needs = requirements();
            assert_eq!(needs.as_array().map(Vec::len), Some(2), "{needs}");
            for need in needs.as_array().unwrap() {
                assert_eq!(need["choices"].as_array().map(Vec::len), Some(2), "{need}");
                assert_eq!(need["selected"], Value::Null);
                assert_eq!(need["operations"], json!(["read"]));
            }
            assert!(select(&ext, "dashboard", "missing", "meter", "north").is_err());
            assert!(propose(&ext, "dashboard", Value::Null, installation(&ext, "north")).is_err());
            for (channel, site) in [("chart", "north"), ("table", "south")] {
                let candidate = select(&ext, "dashboard", channel, "meter", site).unwrap();
                assert!(
                    candidate.text.contains(channel)
                        && candidate.text.contains("meter.read")
                        && candidate.text.contains("read")
                );
                ext.select_provider(*candidate).unwrap();
            }
            enable(&ext, "dashboard");
        }
        let needs = requirements();
        assert_eq!(needs.as_array().unwrap().len(), 2);
        for (channel, site) in [("chart", "north"), ("table", "south")] {
            let need = needs
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["channel"] == channel)
                .unwrap();
            assert_eq!(need["selected"], installation(&ext, site));
        }
        ext.tools.shutdown();
    }
}

const BRIDGE: &str = r#"
import {serveChannels} from './service.mjs'
const service={version:1,activate(ctx) {
    let saved
    ctx.register('report', async ({mode},request)=>{
        if(mode==='old')return saved.call('read',{})
        const meter=await request.services.discover('meter',1)
        if(!meter)return {unavailable:true}
        if(mode==='keep')saved=meter
        if(mode==='extra')return meter.call('save',{})
        if(mode==='bad')return meter.call('read',7)
        const data=await meter.call('read',{})
        return {data,channel:ctx.id,methods:meter.operations,selected:meter.plugin,pid:process.pid}
    })
}}
await serveChannels({chart:service,table:service})
"#;

fn viewer(home: &Home) {
    let dir = package(
        home,
        "viewer",
        json!({
            "requires":{"capabilities":["services.bindings.v1"]},
            "frontend":{"api":1,"permissions":[],"views":["titlebar"],
                "uses":{"chart":1,"table":1},
                "serviceContracts":{"chart":{"publisher":"sample.lab","contractId":"chart"},
                    "table":{"publisher":"sample.lab","contractId":"table"}},
                "servicePermissions":{"chart":["display.read"],"table":["display.read"]}}
        }),
    );
    fs::write(dir.join("main.js"), "export function activate(){}").unwrap();
}
fn connect(ext: &Extensions) {
    enable(ext, "dashboard");
    for service in ["chart", "table"] {
        let candidate = Proposal::prepare(
            &ext.directory.snapshot(),
            &json!({"consumer":"viewer","stamp":installation(ext,"viewer")["stamp"],
            "service":service,"previous":null,"provider":installation(ext,"dashboard")}),
        )
        .unwrap();
        ext.select_provider(*candidate).unwrap();
    }
    enable(ext, "viewer");
}

fn report(ext: &Extensions, channel: &str, mode: &str) -> Request {
    request(
        1,
        "services.call",
        json!({"caller":"viewer","stamp":installation(ext,"viewer")["stamp"],
    "service":channel,"version":1,"operation":"report","params":{"mode":mode}}),
    )
}
fn issue(desk: &mut Desk, mut req: Request) -> Value {
    desk.seq += 1;
    req.id = desk.seq;
    let (admission, _) = desk.gateway.admit(&mut req).unwrap();
    desk.hub.route(&req, admission);
    let until = std::time::Instant::now() + LIMIT;
    loop {
        desk.hub.poll();
        match desk.rx.recv_timeout(Duration::from_millis(5)) {
            Ok(Output::Packet(reply)) if reply["id"] == desk.seq => return reply,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < until => {}
            _ => panic!("client request stalled"),
        }
    }
}

#[test]
fn a_service_request_uses_only_its_own_selected_connection_and_operations() {
    let home = home();
    setup(&home);
    install_bridge(&home, "dashboard", BRIDGE);
    viewer(&home);
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    for (channel, site) in [("chart", "north"), ("table", "south")] {
        enable(&ext, site);
        ext.select_provider(*select(&ext, "dashboard", channel, "meter", site).unwrap())
            .unwrap();
    }
    connect(&ext);
    let mut desk = Desk::open(&ext, &home);
    let mut read = |channel: &str, mode: &str| issue(&mut desk, report(&ext, channel, mode));
    let x = read("chart", "keep");
    assert_eq!(x["value"]["data"]["site"], "north", "{x}");
    assert_eq!(x["value"]["methods"], json!(["read"]));
    let y = read("table", "read");
    assert_eq!(y["value"]["data"]["site"], "south", "{y}");
    assert_eq!(x["value"]["pid"], y["value"]["pid"]);
    assert_ne!(x["value"]["data"]["pid"], y["value"]["data"]["pid"]);
    for mode in ["extra", "bad", "old"] {
        let failed = read("chart", mode);
        assert!(failed["error"].is_object(), "{mode} {failed}");
    }
    assert_eq!(read("chart", "read")["value"]["data"]["n"], 2);
    toggle(&ext, "north", false);
    let absent = read("chart", "read");
    assert_eq!(absent["value"]["unavailable"], true, "{absent}");
    assert_eq!(read("table", "read")["value"]["data"]["site"], "south");
    desk.hub.stop_all();
    ext.tools.shutdown();
}

fn relay_chain(home: &Home) -> (Arc<Extensions>, Desk) {
    setup(home);
    let sample = package(
        home,
        "probe",
        json!({
            "requires":{"runtime":{"node":">=22"},"capabilities":["services.bindings.v1"]},
            "runtimeService":{"api":1,"script":"server.mjs","provides":{"probe":1},
              "contract":{"publisher":"sample.lab","contractId":"probe","requires":["probe.read"],
                "operations":{"read":{"params":{"type":"object"},"result":{"type":"integer"}},
                "publish":{"params":{"type":"object"},"result":{"type":"integer"},"write":true,"requires":["probe.publish"]}}}}
        }),
    );
    fs::write(
        sample.join("service.mjs"),
        include_str!("../../../../sdk/service.mjs"),
    )
    .unwrap();
    fs::write(sample.join("server.mjs"),r#"
        import {serve} from "./service.mjs"
        import {appendFileSync} from 'node:fs'
        const mark=label=>appendFileSync(MARK,label+'\n')
        await serve('probe',1,ctx=>{
          ctx.register('read',async ({mode},request)=>{
            if(request.services||request.callerScope||request.skills||request.delegate||request.task||request.owner)
              throw Error('unexpected upstream state')
            if(mode==='invalid')return 'untyped value'
            if(mode==='block'){
              mark('waiting')
              await new Promise(done=>request.signal.addEventListener('abort',()=>{mark('cancelled');done()},{once:true}))
            }
            return 27
          })
          ctx.register('publish',()=>{mark('applied');process.exit(23)})
        })
    "#.replace("MARK",&json!(home.0.join("trace.log")).to_string())).unwrap();
    change_package(home, "north", |m| {
        let w = &mut m["extensions"]["local.rmt.workbench"];
        w["requires"]["capabilities"] = json!(["services.bindings.v1", "services.clients.v1"]);
        w["runtimeService"]["links"] = json!({"probe":{"version":1,"publisher":"sample.lab","contractId":"probe",
            "permissions":["probe.read","probe.publish"],"operations":["read","publish"]}});
    });
    fs::write(home.0.join("plugins/north/server.mjs"),r#"
        import {serve} from './service.mjs'
        await serve('meter',1,ctx=>{
          ctx.register('save',()=>false)
          ctx.register('read',async ({mode},request)=>{
            if(request.callerScope||request.skills||request.delegate||request.task||request.owner)throw Error('scope leak')
            const probe=await request.services.discover('probe',1)
            let site='north',n=-1
            try{
              n=await probe.call(mode==='commit'?'publish':'read',{mode,operationId:'sample-1'})
            }catch(error){site=error.code||error.message}
            return {site,n,pid:process.pid}
          })
        })
    "#).unwrap();
    install_bridge(
        home,
        "dashboard",
        &BRIDGE.replace(
            "const data=await meter.call('read',{})",
            "const data=await meter.call('read',{mode})",
        ),
    );
    viewer(home);
    let ext = Extensions::open(&home.0, Default::default(), |_| {});
    enable(&ext, "probe");
    ext.select_provider(*select(&ext, "north", "meter", "probe", "probe").unwrap())
        .unwrap();
    enable(&ext, "north");
    ext.select_provider(*select(&ext, "dashboard", "chart", "meter", "north").unwrap())
        .unwrap();
    connect(&ext);
    let desk = Desk::open(&ext, home);
    (ext, desk)
}

fn wait_for_mark(home: &Home, desk: &mut Desk, mark: &str) {
    let until = std::time::Instant::now() + LIMIT;
    loop {
        desk.hub.poll();
        let lines = fs::read_to_string(home.0.join("trace.log")).unwrap_or_default();
        if lines.lines().any(|row| row == mark) {
            return;
        }
        assert!(std::time::Instant::now() < until, "{mark} {lines}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn nested_cancellation_reaches_the_original_leaf_and_never_spills_into_another_call() {
    let home = home();
    let (ext, mut desk) = relay_chain(&home);
    let no_link = issue(&mut desk, report(&ext, "table", "read"));
    assert_eq!(no_link["value"]["unavailable"], true, "{no_link}");
    let mut req = report(&ext, "chart", "block");
    req.id = 901;
    let (admission, _) = desk.gateway.admit(&mut req).unwrap();
    let stop = admission.cancel.clone();
    desk.hub.route(&req, admission);
    wait_for_mark(&home, &mut desk, "waiting");
    let second = issue(&mut desk, report(&ext, "chart", "ok"));
    assert_eq!(second["value"]["data"]["n"], 27, "{second}");
    stop.cancel();
    wait_for_mark(&home, &mut desk, "cancelled");
    let final_read = issue(&mut desk, report(&ext, "chart", "ok"));
    assert_eq!(final_read["value"]["data"]["n"], 27, "{final_read}");
    assert_eq!(desk.diagnostic("probe")["health"]["unknownWrites"], 0);
    desk.hub.stop_all();
    ext.tools.shutdown();
}

#[test]
fn nested_bad_results_and_lost_write_receipts_remain_distinguishable() {
    let home = home();
    let (ext, mut desk) = relay_chain(&home);
    let malformed = issue(&mut desk, report(&ext, "chart", "invalid"));
    assert_eq!(
        malformed["value"]["data"]["site"], "serviceProtocol",
        "{malformed}"
    );
    let lost = issue(&mut desk, report(&ext, "chart", "commit"));
    assert_eq!(lost["value"]["data"]["site"], "writeUnknown", "{lost}");
    assert_eq!(desk.diagnostic("probe")["health"]["unknownWrites"], 1);
    assert_eq!(desk.diagnostic("north")["health"]["unknownWrites"], 0);
    let records = fs::read_to_string(home.0.join("trace.log")).unwrap();
    assert_eq!(records.lines().collect::<Vec<_>>(), ["applied"]);
    desk.hub.stop_all();
    ext.tools.shutdown();
}

#[test]
fn the_outer_deadline_stops_nested_io_and_the_next_request_gets_a_fresh_budget() {
    let home = home();
    let (ext, mut desk) = relay_chain(&home);
    let warm = issue(&mut desk, report(&ext, "chart", "ok"));
    assert_eq!(warm["value"]["data"]["n"], 27);
    let mut req = report(&ext, "chart", "block");
    req.params["timeout"] = json!(850);
    let timed = issue(&mut desk, req);
    assert_eq!(timed["error"]["code"], "hostTimeout", "{timed}");
    wait_for_mark(&home, &mut desk, "cancelled");
    let live = issue(&mut desk, report(&ext, "chart", "ok"));
    assert_eq!(live["value"]["data"]["n"], 27);
    desk.hub.stop_all();
    ext.tools.shutdown();
}

#[test]
fn losing_the_middle_service_never_reparents_the_original_child_to_a_fresh_activation() {
    let home = home();
    let (ext, mut desk) = relay_chain(&home);
    let mut req = report(&ext, "chart", "block");
    req.id = 501;
    let (admission, _) = desk.gateway.admit(&mut req).unwrap();
    desk.hub.route(&req, admission);
    wait_for_mark(&home, &mut desk, "waiting");
    let old = desk.diagnostic("north");
    toggle(&ext, "north", false);
    toggle(&ext, "north", true);
    desk.hub.maintain();
    wait_for_mark(&home, &mut desk, "cancelled");
    let until = std::time::Instant::now() + LIMIT;
    loop {
        desk.hub.poll();
        let current = desk.diagnostic("north");
        if current["health"]["phase"] == "dormant" {
            break;
        }
        assert!(std::time::Instant::now() < until, "{current}");
        std::thread::sleep(Duration::from_millis(5));
        desk.hub.maintain();
    }
    let again = issue(&mut desk, report(&ext, "chart", "ok"));
    assert_eq!(again["value"]["data"]["n"], 27, "{again}");
    assert_ne!(
        desk.diagnostic("north")["health"]["instance"],
        old["health"]["instance"]
    );
    assert_eq!(
        fs::read_to_string(home.0.join("trace.log"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["waiting", "cancelled"]
    );
    desk.hub.stop_all();
    ext.tools.shutdown();
}
