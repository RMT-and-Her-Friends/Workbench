#![allow(dead_code)]
#![cfg(not(test))]
#[path = "../../sdk/native/mod.rs"]
mod native;
mod streams;
mod tasks;
use host::{Proxy, reply};
use native::{domain, host, journal, trace};
mod mcp;
mod plugins {
    use serde::Deserialize;
    use sha2::{Digest, Sha256};
    use std::{collections::BTreeMap, sync::LazyLock};
    include!("../../src/builtin_policy.rs");
}

use serde_json::{Value, json};
use std::{sync::Arc, thread};
mod ai;
mod ai_agent;
mod ai_store;
mod ai_transport;
#[path = "../../src/tool_executor.rs"]
mod tool_executor;
#[path = "../../src/tools.rs"]
mod tools;
#[path = "../../src/upgrade.rs"]
mod upgrade;
use std::{
    collections::HashMap,
    sync::{
        Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
fn service_error_code(_: &str) -> &'static str {
    "ai"
}
fn main() -> Result<(), String> {
    host::set_hooks(
        |event, data| {
            tasks::observe(event, data);
            event != "ai.lifecycle"
        },
        service_error_code,
    );
    let root = native::connect("ai")?;
    let (tx, rx) = mpsc::sync_channel(rmt_workbench::config::HOST_QUEUE);
    let mut live: HashMap<String, Weak<AtomicBool>> = HashMap::new();
    native::listen(move |mut v| {
        if v.get("control").is_some() {
            v = tasks::command(&v);
        }

        let repair_owner = v["owner"].as_str().map(str::to_owned);
        let Ok(request) = serde_json::from_value::<host::Request>(v) else {
            return;
        };
        let id = request.id;
        let job = request.params["id"].as_str().unwrap_or_default();
        live.retain(|_, weak| weak.strong_count() > 0);
        let existing = live.get(job).and_then(Weak::upgrade);
        let mut stop = None;
        let mut idle = None;
        match request.method.as_str() {
            "runtime.idle" => {
                let (probe, check) = mpsc::channel();
                idle = Some(probe);
                thread::spawn(move || {
                    reply(
                        &Proxy,
                        "runtime",
                        id,
                        Ok(json!(
                            check.recv_timeout(std::time::Duration::from_millis(800)) == Ok(true)
                        )),
                    )
                });
            }
            "ai.generate" if domain::valid_id(job) => {
                if existing.is_some_and(|f| !f.load(Ordering::Acquire)) {
                    return reply(&Proxy, "runtime", id, Err("该任务已经在运行".into()));
                }
                let flag = Arc::new(AtomicBool::new(false));
                live.insert(job.to_string(), Arc::downgrade(&flag));
                stop = Some(flag);
            }
            "ai.stop" if existing.is_some() => {
                let settled = existing.unwrap().swap(true, Ordering::AcqRel);
                return reply(
                    &Proxy,
                    "runtime",
                    id,
                    Ok(if settled {
                        json!({"settled":true})
                    } else {
                        Value::Null
                    }),
                );
            }
            _ => {}
        }
        if tx
            .try_send(ai::Command {
                idle,
                request,
                stop,
                repair_owner,
            })
            .is_err()
        {
            reply(&Proxy, "runtime", id, Err("服务繁忙".into()))
        }
    });
    ai::serve(root, Arc::new(mcp::Registry), Proxy, rx);
    Ok(())
}
