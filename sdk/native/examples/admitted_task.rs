//! Minimal independent service. No root directory or window session required.
use rmt_service_sdk::{connect_service, emit, listen_cancellable, tasks::Outcome};
use serde_json::json;
use std::{
    sync::{atomic::Ordering, mpsc},
    time::Duration,
};

fn main() -> Result<(), String> {
    let ctx = connect_service("echo", 1)?;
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
        let result = match frame["method"].as_str() {
            Some("runtime.idle") => Ok(json!(job.is_none())),
            Some("echo.say") => Ok(frame["params"]["text"].clone()),
            Some("echo.admitted") if job.is_none() => ctx
                .admit_task("1", "登记测试", &cancel, Duration::from_secs(2))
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
