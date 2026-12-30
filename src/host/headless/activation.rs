//! Two publications can pass between supervisor ticks. Never use the
//! polling interval to decide whether a connection is still authorized.
use super::*;
use std::time::Instant;

pub(super) fn reactivate(ext: &Extensions, name: &str, stamp: &Value) {
    let active = || {
        ext.directory
            .snapshot()
            .activation(name, stamp.as_str().unwrap())
            .unwrap()
            .clone()
    };
    let old = active();
    for enabled in [false, true] {
        ext.reload(Some(
            serde_json::from_value(json!({"name":name,"stamp":stamp,"enabled":enabled})).unwrap(),
        ))
        .unwrap();
    }
    assert_ne!(active(), old);
}

fn packet(rx: &mpsc::Receiver<Output>) -> Value {
    let until = Instant::now() + LIMIT;
    loop {
        if let Output::Packet(packet) = rx
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            return packet;
        }
    }
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < LIMIT,
            "timed out waiting for the test service"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn queued_calls_cannot_follow_either_plugin_into_a_new_activation() {
    run_with_directory(
        r#"import {serve} from "./service.mjs"
        import {writeFileSync} from "node:fs"
        writeFileSync("../../started","yes")
        await serve("echo",1,ctx=>ctx.register("say",()=>true))"#,
        |hub, mut req, rx, ext, home| {
            let gateway =
                services::Gateway::new(&ext.directory, &ext.tools, tasks::Registry::default());
            let mut replacement = req.clone();
            replacement.params["expectedProvider"] = json!("different");
            assert!(
                gateway
                    .admit(&mut replacement)
                    .unwrap_err()
                    .contains("更换")
            );
            for (name, key, hint) in [
                ("example-client", "stamp", "callerActivation"),
                ("example-service", "providerStamp", "expectedActivation"),
            ] {
                // Old clients with no activation hints are pinned as soon
                // as their request reaches the host, before a native prompt.
                let (queued, _) = gateway.admit(&mut req).unwrap();
                let mut inspection = request(
                    2,
                    "services.list",
                    json!({
                        "caller":"example-client","stamp":req.params["stamp"],
                        "verify":{"service":"echo","stamp":req.params["providerStamp"]}
                    }),
                );
                gateway.pin(&mut inspection).unwrap();
                let mut stale = req.clone();
                stale.params[hint] = json!(
                    ext.directory
                        .snapshot()
                        .activation(name, req.params[key].as_str().unwrap())
                        .unwrap()
                        .id()
                );
                reactivate(ext, name, &req.params[key]);
                let reason = gateway.admit(&mut stale).unwrap_err();
                assert!(
                    reason.contains(if key == "stamp" {
                        "调用方"
                    } else {
                        "启用标识"
                    }),
                    "{reason}"
                );
                assert!(gateway.pin(&mut inspection).is_err());
                hub.route(&req, queued);
                assert_eq!(packet(rx)["error"]["code"], "notDispatched");
                assert!(!home.0.join("started").exists());
                req.id += 1;
            }
            hub.call(&req);
            assert_eq!(packet(rx)["value"], true);
        },
    );
}

#[test]
fn an_unconfirmed_exit_blocks_a_new_activation_even_if_the_old_provider_was_absent() {
    run_with_directory(
        r#"import {serve} from "./service.mjs"
        await serve("echo",1,ctx=>ctx.register("say",()=>true))"#,
        |hub, mut req, rx, ext, _| {
            hub.call(&req);
            assert_eq!(packet(rx)["value"], true);
            let pending = hub.delayed_exit_failure("echo");
            let name = json!("example-service");
            let retired = hub.retire(&name, &req.params["providerStamp"]).unwrap();
            ext.reload(Some(
                serde_json::from_value(json!({
                    "name":name,"stamp":req.params["providerStamp"],"enabled":false
                }))
                .unwrap(),
            ))
            .unwrap();
            hub.maintain();
            pending();
            assert!(retired.commit(|| Ok(())).is_err());
            hub.maintain();
            assert_eq!(enable(ext, "example-service"), req.params["providerStamp"]);
            let state = hub
                .catalog(&request(90, "services.list", Value::Null))
                .unwrap();
            assert_eq!(state[0]["health"]["status"], "unconfirmed", "{state}");
            assert!(state[0]["health"].get("instance").is_none());
            req.id += 1;
            hub.call(&req);
            let result = packet(rx);
            assert_eq!(result["error"]["code"], "notDispatched");
            assert!(
                result["error"]["detail"]
                    .as_str()
                    .unwrap()
                    .contains("进程组退出状态未核实")
            );
        },
    );
}

#[test]
fn rescan_preserves_one_process_but_reactivation_cannot_inherit_its_state() {
    run_with_directory(
        r#"import {serve} from "./service.mjs"
        let counter=0
        await serve("echo",1,ctx=>ctx.register("say",()=>++counter))"#,
        |hub, mut req, rx, ext, _| {
            let issue = |hub: &mut Hub, req: &mut Request, id: u64| {
                req.id = id;
                req.params["admittedAt"] = json!(services::tick());
                hub.call(req);
                packet(rx)
            };
            let view = |hub: &mut Hub| {
                hub.catalog(&request(98, "services.list", Value::Null))
                    .unwrap()[0]
                    .clone()
            };
            assert_eq!(issue(hub, &mut req, 1)["value"], 1);
            let first = view(hub);
            assert_eq!(first["online"], true);
            ext.reload(None).unwrap();
            assert_eq!(issue(hub, &mut req, 2)["value"], 2);
            assert_eq!(view(hub)["health"]["instance"], first["health"]["instance"]);
            reactivate(ext, "example-service", &req.params["providerStamp"]);
            assert_eq!(view(hub)["online"], false);
            wait_for(|| {
                let result = issue(hub, &mut req, 3);
                if result["error"]["code"] == "notDispatched" {
                    hub.maintain();
                    return false;
                }
                assert_eq!(result["value"], 1, "{result}");
                true
            });
            assert_ne!(view(hub)["health"]["instance"], first["health"]["instance"]);
        },
    );
}

const GATE: &str = r#"import {serve} from "./service.mjs"
    import {existsSync,writeFileSync} from "node:fs"
    async function gate(){
        writeFileSync("../../ready","ready")
        while(!existsSync("../../release")) await new Promise(resolve=>setTimeout(resolve,5))
    }
    await serve("echo",1,async ctx=>{
        if(BEFORE_SEND) await gate()
        ctx.register("say",async ()=>{
            writeFileSync("../../executed","executed")
            if(!BEFORE_SEND) await gate()
            return "private result"
        })
    })"#;

#[test]
fn reactivating_the_caller_during_startup_blocks_old_parameters() {
    run_with_directory(
        &GATE.replace("BEFORE_SEND", "true"),
        |hub, req, rx, ext, home| {
            hub.call(&req);
            wait_for(|| home.0.join("ready").exists());
            reactivate(ext, "example-client", &req.params["stamp"]);
            fs::write(home.0.join("release"), "ok").unwrap();
            let result = packet(rx);
            assert_eq!(result["error"]["code"], "notDispatched", "{result}");
            assert!(!home.0.join("executed").exists());
        },
    );
}

#[test]
fn invalidated_write_results_stay_uncertain_across_disabling_the_provider() {
    run_with_service(
        &GATE.replace("BEFORE_SEND", "false"),
        |plugin| plugin["runtimeService"]["contract"]["operations"]["say"]["write"] = json!(true),
        |hub, mut req, rx, ext, home| {
            req.params["params"]["operationId"] = json!("work-1");
            hub.call(&req);
            wait_for(|| home.0.join("ready").exists());
            reactivate(ext, "example-client", &req.params["stamp"]);
            fs::write(home.0.join("release"), "ok").unwrap();
            let result = packet(rx);
            assert!(home.0.join("executed").exists());
            assert_eq!(result["error"]["code"], "writeUnknown", "{result}");
            assert!(!result.to_string().contains("private result"));

            let view = |hub: &mut Hub| {
                hub.catalog(&request(90, "services.list", Value::Null))
                    .unwrap()
            };
            let before = view(hub);
            assert_eq!(before[0]["health"]["unknownWrites"], 1);
            let change = |enabled: bool| {
                ext.reload(Some(serde_json::from_value(json!({
                "name":"example-service","stamp":req.params["providerStamp"],"enabled":enabled
            })).unwrap())).unwrap()
            };
            change(false);
            assert_eq!(view(hub), json!([]));
            change(true);
            let after = view(hub);
            assert_eq!(after[0]["online"], false);
            assert!(after[0]["health"]["instance"].is_null());
            assert_eq!(after[0]["health"]["unknownWrites"], 1, "{after}");
        },
    );
}

#[test]
fn reactivating_the_caller_after_dispatch_withholds_the_reply_without_claiming_non_delivery() {
    run_with_directory(
        &GATE.replace("BEFORE_SEND", "false"),
        |hub, req, rx, ext, home| {
            hub.call(&req);
            wait_for(|| home.0.join("ready").exists());
            reactivate(ext, "example-client", &req.params["stamp"]);
            fs::write(home.0.join("release"), "ok").unwrap();
            let result = packet(rx);
            assert!(home.0.join("executed").exists());
            assert_eq!(result["error"]["code"], "callerChanged", "{result}");
            assert!(!result.to_string().contains("private result"));
        },
    );
}
