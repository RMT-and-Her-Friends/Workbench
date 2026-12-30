mod inference;
mod jobs;
mod profiles;
mod submissions;
fn error_code(reason: &str) -> &'static str {
    use rmt_service_sdk::receipts;
    match reason {
        jobs::CHANGED => "activityChanged",
        jobs::UNKNOWN => "writeUnknown",
        inference::CANCELLED => "cancelled",
        profiles::STALE => "connectionChanged",
        receipts::USED => "operationUsed",
        receipts::MISMATCH => "operationMismatch",
        receipts::RECHECK => "writeUnknown",
        _ => "model",
    }
}

use jobs::{Jobs, Reply};
use profiles::Store;
use rmt_service_sdk::{self as native, host};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use submissions::Submissions;
native::service_methods! {
    enum Operation("model") {
        Targets=>"targets",
        Generate=>"generate",
        Progress=>"progress",
        Cancel=>"cancelGeneration",
        GenerationStatus=>"generationStatus",
        Connections=>"connections",
        Activity=>"activity",
        Save=>"saveConnection",
        Remove=>"removeConnection",
        WriteStatus=>"writeStatus",
    }
}
struct Call {
    request: host::Request,
    scope: Option<String>,
    stop: Arc<AtomicBool>,
}
fn dispatch(store: &Store, jobs: &mut Jobs, call: Call) -> Option<Result<Value, String>> {
    let Call {
        request,
        scope,
        stop,
    } = call;
    let params = request.params;
    let op = Operation::parse(&request.method);
    if request.method == "runtime.idle" {
        return Some(Ok(json!(jobs.is_empty())));
    }
    if stop.load(Ordering::Acquire) {
        return Some(Err(inference::CANCELLED.into()));
    }
    use Operation::*;
    let Some(op) = op else {
        return Some(Err("未知的模型请求。".into()));
    };
    if matches!(op, Connections | Activity | Save | Remove | WriteStatus) && scope.is_none() {
        return Some(Err("请在已授权的设置页面管理连接。".into()));
    }
    Some(match op {
        Targets => store.targets(),
        Generate => {
            let reply = Reply::new(request.epoch, request.id);
            match jobs.start(store, params, scope, stop, reply) {
                Ok(()) => return None,
                Err(reason) => Err(reason),
            }
        }
        Progress | Cancel => jobs.progress(&params, scope.as_deref(), matches!(op, Cancel)),
        GenerationStatus => Submissions(store).status(&params),
        Connections => store.catalog(),
        Activity => params["id"]
            .as_str()
            .filter(|s| native::domain::valid_id(s))
            .map(|id| jobs.activity(id))
            .ok_or_else(|| profiles::STALE.into()),
        Save => jobs.change(store, "save", params),
        Remove => jobs.change(store, "remove", params),
        WriteStatus => store.status(&params),
    })
}

fn main() -> Result<(), String> {
    host::set_hooks(|_, _| true, error_code);
    let context = native::connect_registered(
        "model",
        1,
        include_str!("plugin.json"),
        Operation::METHODS,
        &[],
    )?;
    let storage = context.storage.ok_or("未提供服务存储。")?;
    let store = Store::new(storage.directory, storage.id);
    let (tx, rx) = mpsc::sync_channel(8);
    native::listen_cancellable(move |frame, stop| {
        if frame.get("control").is_some() {
            return;
        }
        let scope = native::caller_scope(&frame).map(String::from);
        let Ok(request) = serde_json::from_value::<host::Request>(frame) else {
            return;
        };
        if let Err(err) = tx.try_send(Call {
            request,
            scope,
            stop,
        }) {
            let call = match err {
                mpsc::TrySendError::Full(c) | mpsc::TrySendError::Disconnected(c) => c,
            };
            host::reply(
                &host::Proxy,
                &call.request.epoch,
                call.request.id,
                Err("模型服务繁忙。".into()),
            )
        }
    });
    let mut jobs = Jobs::default();
    loop {
        for (reply, result) in jobs.advance(&store) {
            reply.send(result)
        }
        let call = if jobs.is_empty() {
            let Ok(call) = rx.recv() else { break };
            call
        } else {
            match rx.recv_timeout(Duration::from_millis(12)) {
                Ok(call) => call,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        };
        let reply = Reply::new(call.request.epoch.clone(), call.request.id);
        if let Some(result) = dispatch(&store, &mut jobs, call) {
            reply.send(result)
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inference_and_connection_management_are_separate_public_contract_scopes() {
        let manifest: Value = serde_json::from_str(include_str!("plugin.json")).unwrap();
        let spec = &manifest["extensions"]["local.rmt.workbench"]["runtimeService"];
        assert_eq!(
            spec["permissions"],
            json!(["data.private", "journal.write"])
        );
        assert!(spec.get("inputs").is_none());
        let contract = &spec["contract"];
        rmt_service_contract::validate(contract).unwrap();
        rmt_service_contract::registration(contract, Operation::METHODS, &[]).unwrap();
        let store = Store::new(
            std::env::temp_dir().join(rmt_runtime::storage::unique()),
            "test".into(),
        );
        for method in Operation::METHODS {
            let rule = &contract["operations"][method];
            assert!(rule["params"].is_object() && rule["result"].is_object());
            let required = rule.get("requires").unwrap_or(&contract["requires"]);
            if matches!(
                *method,
                "connections" | "activity" | "saveConnection" | "removeConnection" | "writeStatus"
            ) {
                assert_eq!(*required, json!(["model.manage"]));
                let request = host::Request {
                    method: format!("model.{method}"),
                    epoch: "test".into(),
                    id: 1,
                    params: json!({"callerScope":"a".repeat(64)}),
                };
                let call = Call {
                    request,
                    scope: None,
                    stop: Arc::default(),
                };
                assert!(
                    dispatch(&store, &mut Jobs::default(), call)
                        .unwrap()
                        .unwrap_err()
                        .contains("设置页面")
                );
            } else {
                assert_eq!(*required, json!(["model.infer"]));
            }
        }
    }
}
