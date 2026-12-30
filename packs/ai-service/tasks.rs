//! A chat job owns its platform receipt. Business events stay in the
//! generation, including its single, ordered terminal decision.
use crate::ai::GenerationEvents;
use crate::native::tasks::{Client, Control, Description, Outcome, Progress, State, Task};
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub fn register(
    client: Client,
    id: &str,
    chat: &str,
    events: &Arc<GenerationEvents>,
    cancel: &AtomicBool,
) -> Result<Task, String> {
    let target = Arc::downgrade(events);
    // Never publish the proposed question as the title before its commit.
    let description = Description {
        owner: Some(chat),
        trace_id: Some(id),
        ..Description::new("AI 对话", "AI 对话")
    };
    let task = client.admit(
        id,
        description,
        cancel,
        Duration::from_secs(2),
        move |control| {
            if control == Control::Stop
                && let Some(events) = target.upgrade()
            {
                events.stop();
            }
        },
    )?;
    if events.cancelled.load(Ordering::Acquire)
        || task.stop_requested()
        || cancel.load(Ordering::Acquire)
    {
        task.finish(Outcome::Stopped, "任务未开始");
        return Err("生成在写入前已取消。".into());
    }
    Ok(task)
}

pub fn started(task: &Task, receipt: &Value) {
    task.update(Progress {
        name: receipt["title"].as_str().filter(|s| !s.trim().is_empty()),
        stage: Some("生成回复"),
        ..Default::default()
    });
}

pub fn tool(task: &Task, data: &Value) {
    let pending = !data["ticket"].is_null();
    task.update(Progress {
        state: if pending {
            State::Approval
        } else {
            State::Running
        },
        stage: Some(if pending {
            "等待工具确认"
        } else {
            "调用工具"
        }),
        step: data["step"]["seq"].as_u64(),
        ..Default::default()
    });
}

pub fn finish(task: Task, data: &Value) {
    let failed = data["error"].is_string();
    let outcome = if data["stopped"] == true {
        Outcome::Stopped
    } else if failed {
        Outcome::Error
    } else {
        Outcome::Success
    };
    task.finish(
        outcome,
        if failed {
            "生成失败，请查看对话日志"
        } else {
            ""
        },
    );
}
