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
        &["say", "admitted", "inspectTask"],
        &["drain"],
    )?;
    if ctx.root.is_some() || ctx.window.is_some() || !ctx.permissions.is_empty() {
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
                if ctx.task_continuation == Some(1) {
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
