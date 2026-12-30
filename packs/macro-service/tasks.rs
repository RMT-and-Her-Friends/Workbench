use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
struct Live {
    last: Instant,
    snapshot: Value,
}
static STEPS: LazyLock<Mutex<HashMap<String, Live>>> = LazyLock::new(Default::default);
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
    let mut t = match event {
        "macro.lifecycle" | "macro.task" => {
            steps.insert(
                id.to_owned(),
                Live {
                    last: Instant::now(),
                    snapshot: json!({"start":d}),
                },
            );
            json!({"start":true,"name":d["name"],"owner":d["macroId"],"traceId":id,"parentId":d["parentId"],
 "parentName":d["parentName"],"detached":d["detached"]==true,"saveAs":d["saveAs"],
 "kind":if event=="macro.task" {if d["detached"]==true{"独立子任务"}else{"跟随父任务"}}else{match d["mode"].as_str(){Some("debug")=>"调试",Some("trigger")=>"自动触发",_=>"手动运行"}},
 "state":"running","stage":"执行宏","canPause":d["mode"]!="debug","canStop":true})
        }
        "macro.step" => {
            let Some(live) = steps.get_mut(id) else {
                return;
            };
            let approval = !d["ticket"].is_null();
            if !approval
                && live.snapshot["approval"].is_null()
                && live.last.elapsed() < Duration::from_millis(250)
            {
                return;
            }
            live.last = Instant::now();
            live.snapshot["approval"] = if approval { d.clone() } else { Value::Null };
            json!({"step":d["step"]["seq"],"state":if approval{"approval"}else{"running"},"stage":if approval{"等待工具确认"}else{"执行宏"}})
        }
        "macro.pauseState" => {
            if let Some(live) = steps.get_mut(id) {
                if d["revision"].as_u64() <= live.snapshot["pause"]["revision"].as_u64() {
                    return;
                }
                live.snapshot["pause"] = d.clone();
                if d["state"] == "paused" {
                    live.snapshot["approval"] = Value::Null;
                }
            }
            json!({"state":d["state"],"canPause":d["state"]=="running","canResume":d["state"]=="paused","sequence":d["revision"]})
        }
        "macro.repair" => {
            json!({"state":"paused","stage":"等待定位修复","canPause":false,"canResume":false})
        }
        "macro.debug" => {
            if let Some(live) = steps.get_mut(id) {
                live.snapshot["debug"] = d.clone();
            }
            json!({"state":if d["state"]=="paused"{"paused"}else{"running"},"stage":"调试","canPause":false,"canResume":false})
        }
        "macro.done" => {
            if steps.remove(id).is_none() {
                return;
            }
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
            json!({"state":if d["cancelled"]==true{"stopped"}else if d["error"].is_string()||pending>0{"error"}else{"success"},
                "ms":d["ms"],"timedOut":d["timedOut"]==true,"result":lines.join(" · ")})
        }
        _ => return,
    };
    t["op"] = "task".into();
    t["source"] = "macro".into();
    t["id"] = id.into();
    crate::native::emit(t);
}
pub fn command(v: &Value) -> Value {
    json!({"epoch":"runtime","id":0,"method":if v["control"]=="stop"{"macro.stop"}else{"macro.pause"},"params":{"id":v["run"],"paused":v["control"]=="pause"}})
}
