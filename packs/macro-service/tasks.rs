use crate::native::tasks::{Client, Control, Description, Outcome, Progress, State, Task};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
struct Live {
    task: Task,
    last: Instant,
    snapshot: Value,
}
static STEPS: LazyLock<Mutex<HashMap<String, Live>>> = LazyLock::new(Default::default);

pub(crate) fn task_id(run: &str) -> Option<String> {
    let steps = STEPS.lock().unwrap();
    Some(steps.get(run)?.task.task_id().to_owned())
}

pub fn admit(
    client: Client,
    data: &Value,
    cancel: &AtomicBool,
    control: impl Fn(Control) + Send + Sync + 'static,
) -> Result<(), String> {
    let id = data["id"].as_str().ok_or("缺少任务编号。")?;
    let detached = data["detached"] == true;
    let kind = match (data["parentId"].as_str(), data["mode"].as_str()) {
        (Some(_), _) if detached => "独立子任务",
        (Some(_), _) => "跟随父任务",
        (_, Some("debug")) => "调试",
        (_, Some("trigger")) if data["headless"] == true => "无界面脚本",
        (_, Some("trigger")) => "自动触发",
        _ => "手动运行",
    };
    let description = Description {
        name: data["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("宏"),
        kind,
        owner: data["macroId"].as_str(),
        trace_id: Some(id),
        parent_id: data["parentId"].as_str(),
        parent_name: data["parentName"].as_str(),
        detached,
        save_as: data["saveAs"].as_str(),
    };
    let task = client.admit(id, description, cancel, Duration::from_secs(2), control)?;
    let mut steps = STEPS.lock().unwrap();
    if cancel.load(std::sync::atomic::Ordering::Acquire)
        || !task.update(Progress {
            stage: Some("执行宏"),
            can_pause: Some(data["mode"] != "debug"),
            ..Default::default()
        })
    {
        task.finish(Outcome::Stopped, "任务未开始");
        return Err("宏启动前已停止或连接已关闭。".into());
    }
    steps.insert(
        id.to_owned(),
        Live {
            task,
            last: Instant::now(),
            snapshot: json!({"start":data}),
        },
    );
    Ok(())
}

pub fn unstarted(id: &str) {
    if let Some(live) = STEPS.lock().unwrap().remove(id) {
        live.task.finish(Outcome::Stopped, "任务未开始");
    }
}
// Keep pending tickets in this process only. Serialize the snapshot before
// further events so a reconnect cannot miss completion or replay a ticket.
pub fn instances(request: &crate::host::Request) {
    let _lock = crate::host::EVENTS.lock().unwrap();
    let steps = STEPS.lock().unwrap();
    let rows = steps.values().map(|v| v.snapshot.clone()).collect();
    crate::host::reply(
        &crate::host::Proxy,
        &request.epoch,
        request.id,
        Ok(Value::Array(rows)),
    );
}
static NAMES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
pub fn library(data: &Value) {
    if let Some(items) = data["items"].as_array() {
        *NAMES.lock().unwrap() = items
            .iter()
            .filter_map(|item| {
                Some((
                    item["id"].as_str()?.to_owned(),
                    item["name"].as_str()?.to_owned(),
                ))
            })
            .collect();
    }
}
pub fn observe(event: &str, d: &Value) {
    if matches!(event, "macro.skipped" | "macro.triggerError") {
        let owner = d["macroId"].as_str().unwrap_or_default();
        let name = NAMES
            .lock()
            .unwrap()
            .get(owner)
            .cloned()
            .unwrap_or_else(|| owner.to_owned());
        let skipped = event == "macro.skipped";
        crate::native::emit(json!({"op":"task","activity":true,"source":"macro",
            "id":if skipped{&d["triggerId"]}else{&d["id"]},"owner":owner,"name":name,"kind":"自动触发",
            "traceId":d["id"],"state":if skipped{"skipped"}else{"error"},
            "result":if skipped{&d["reason"]}else{&d["error"]}}));
        return;
    }
    let Some(id) = d["id"].as_str() else { return };
    let mut steps = STEPS.lock().unwrap();
    // Only an admitted run can own progress and a terminal result. A
    // preview or a public child event never creates an execution record.
    let Some(live) = steps.get_mut(id) else {
        return;
    };
    let progress = match event {
        "macro.step" => {
            let approval = !d["ticket"].is_null();
            if !approval
                && live.snapshot["approval"].is_null()
                && live.last.elapsed() < Duration::from_millis(250)
            {
                return;
            }
            live.last = Instant::now();
            live.snapshot["approval"] = if approval { d.clone() } else { Value::Null };
            Progress {
                state: if approval {
                    State::Approval
                } else {
                    State::Running
                },
                stage: Some(if approval {
                    "等待工具确认"
                } else {
                    "执行宏"
                }),
                step: d["step"]["seq"].as_u64(),
                ..Default::default()
            }
        }
        "macro.pauseState" => {
            if d["revision"].as_u64() <= live.snapshot["pause"]["revision"].as_u64() {
                return;
            }
            live.snapshot["pause"] = d.clone();
            let state = match d["state"].as_str() {
                Some("paused") => {
                    live.snapshot["approval"] = Value::Null;
                    State::Paused
                }
                Some("pausing") => State::Pausing,
                Some("running") => State::Running,
                _ => return,
            };
            Progress {
                state,
                can_pause: Some(d["state"] == "running"),
                can_resume: Some(d["state"] == "paused"),
                sequence: d["revision"].as_u64(),
                ..Default::default()
            }
        }
        "macro.repair" => Progress {
            state: State::Paused,
            stage: Some("等待定位修复"),
            can_pause: Some(false),
            can_resume: Some(false),
            ..Default::default()
        },
        "macro.debug" => {
            live.snapshot["debug"] = d.clone();
            Progress {
                state: if d["state"] == "paused" {
                    State::Paused
                } else {
                    State::Running
                },
                stage: Some("调试"),
                can_pause: Some(false),
                can_resume: Some(false),
                ..Default::default()
            }
        }
        "macro.done" => {
            let task = steps.remove(id).expect("live task").task;
            drop(steps);
            let pending = d["outcome"]["unresolvedEffects"].as_u64().unwrap_or(0);
            let ignored = d["outcome"]["ignoredFailures"].as_u64().unwrap_or(0);
            let mut lines = Vec::new();
            if let Some(error) = d["error"].as_str() {
                lines.push(error.to_owned());
            }
            if pending > 0 {
                lines.push(format!("{pending} 项操作效果待核对"));
            }
            if ignored > 0 {
                lines.push(format!("已忽略 {ignored} 项普通失败"));
            }
            let outcome = if d["cancelled"] == true {
                Outcome::Stopped
            } else if d["error"].is_string() || pending > 0 {
                Outcome::Error
            } else {
                Outcome::Success
            };
            task.finish_with_timing(
                outcome,
                &lines.join(" · "),
                d["ms"].as_u64(),
                d["timedOut"] == true,
            );
            return;
        }
        _ => return,
    };
    live.task.update(progress);
}
