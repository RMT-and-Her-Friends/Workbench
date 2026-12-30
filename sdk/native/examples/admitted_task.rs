//! Minimal independent service. No root directory or window session required.
use rmt_service_sdk::{connect_registered, emit, listen_cancellable, tasks::Outcome};
use serde_json::json;
use std::{
    sync::{atomic::Ordering, mpsc},
    time::Duration,
};

fn main() -> Result<(), String> {
    let ctx = connect_registered(
        "echo",
        1,
        include_str!("admitted-task.json"),
        &["say", "admitted", "inspectTask", "take", "redeem"],
        &["drain"],
    )?;
    if ctx.storage.is_some() || ctx.window.is_some() || !ctx.permissions.is_empty() {
        return Err("任务样本无需额外权限。".into());
    }
    let (tx, rx) = mpsc::sync_channel(8);
    listen_cancellable(move |frame, cancel| {
        let id = frame["id"].clone();
        if tx.try_send((frame, cancel)).is_err() {
            emit(json!({"id":id,"error":{"code":"busy","detail":"服务繁忙。"}}));
        }
    });
    // Keep the reader free to deliver registration receipts and task stops.
    let mut job: Option<rmt_service_sdk::tasks::Task> = None;
    let mut seals = std::collections::HashMap::<String, String>::new();
    // The event loop is the only producer. Keep the pause flag (not the
    // short-lived query flag) until that exact reservation is cancelled.
    let mut pause: Option<(
        serde_json::Value,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    )> = None;
    loop {
        if let Some(current) = &job
            && current.stop_requested()
        {
            job.take().unwrap().finish(Outcome::Stopped, "已停止");
            seals.clear();
        }
        let (frame, cancel) = match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(item) => item,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if cancel.load(Ordering::Acquire) {
            continue;
        }
        let id = &frame["id"];
        if pause
            .as_ref()
            .is_some_and(|(_, hold)| hold.load(Ordering::Acquire))
        {
            pause = None
        }
        if frame["method"] == "echo.take" {
            // This sample has one live task and keeps only provisional
            // credentials. Until the host returns that interaction, the new
            // credential cannot be redeemed on this or any other task.
            let offer = job
                .as_ref()
                .filter(|current| frame["params"]["taskId"] == current.task_id())
                .and_then(|task| task.handover(&frame));
            let answer = offer
                .and_then(|proposal| {
                    let secret = rmt_runtime::token().ok()?;
                    let next = proposal.id().to_owned();
                    let reply = proposal.accept(json!(secret)).ok()?;
                    let prior = job.as_ref()?.interaction(&frame)?;
                    seals.retain(|key, _| key == prior);
                    seals.insert(next, secret);
                    Some(reply)
                })
                .unwrap_or_else(
                    || json!({"id":id,"error":{"code":"unavailable","detail":"无法接管。"}}),
                );
            if !cancel.load(Ordering::Acquire) && !emit(answer) {
                break;
            }
            continue;
        }
        let result = match frame["method"].as_str() {
            Some("runtime.drain") if pause.is_none() => {
                pause = Some((id.clone(), cancel.clone()));
                Ok(json!(true))
            }
            Some("runtime.drained") => Ok(json!(
                job.is_none()
                    && pause
                        .as_ref()
                        .is_some_and(|(key, _)| key == &frame["params"]["reservation"])
            )),
            Some("runtime.idle") => Ok(json!(job.is_none() && pause.is_none())),
            Some("echo.redeem") => job
                .as_ref()
                .filter(|t| frame["params"]["taskId"] == t.task_id())
                .and_then(|t| t.interaction(&frame))
                .map(|turn| {
                    json!(
                        seals
                            .get(turn)
                            .is_some_and(|v| frame["params"]["seal"] == *v)
                    )
                })
                .ok_or_else(|| "没有对应的任务交互。".to_string()),
            Some("echo.inspectTask") => job
                .as_ref()
                .filter(|task| {
                    task.matches_continuation(&frame) && frame["params"]["taskId"] == task.task_id()
                })
                .map(|task| json!(task.run_id()))
                .ok_or_else(|| "原任务无效。".to_string()),
            _ if pause.is_some() => Err("正在等待停用。".into()),
            Some("echo.say") => Ok(frame["params"]["text"].clone()),
            Some("echo.admitted") if job.is_none() => {
                let timeout = Duration::from_secs(2);
                if frame["params"]["indicator"] == true {
                    ctx.task_client()
                        .require_indicator()
                        .and_then(|client| client.for_request(&frame))
                        .and_then(|client| {
                            client.admit(
                                "1",
                                rmt_service_sdk::tasks::Description::new("登记测试", "示例"),
                                &cancel,
                                timeout,
                                |_| {},
                            )
                        })
                } else if ctx.task_continuation == Some(1) {
                    ctx.admit_task_for(&frame, "1", "登记测试", &cancel, timeout)
                } else {
                    ctx.admit_task("1", "登记测试", &cancel, timeout)
                }
            }
            .map(|task| {
                let result = json!({"runId":task.run_id(),"taskId":task.task_id()});
                job = Some(task);
                result
            }),
            _ => Err("无法处理该请求。".into()),
        };
        if !cancel.load(Ordering::Acquire) {
            let reply = match result {
                Ok(value) => json!({"id":id,"value":value}),
                Err(detail) => json!({"id":id,"error":{"code":"unavailable","detail":detail}}),
            };
            if !emit(reply) {
                break;
            }
        }
    }
    Ok(())
}
