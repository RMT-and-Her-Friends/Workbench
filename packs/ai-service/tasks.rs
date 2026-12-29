use serde_json::{Value, json};
pub fn observe(event: &str, d: &Value) {
    crate::streams::observe(event, d);
    let Some(id) = d["id"].as_str() else { return };
    let mut t = match event {
        "ai.lifecycle" => {
            json!({"start":true,"name":d["title"].as_str().unwrap_or("AI 对话"),"owner":d["owner"],"traceId":id,"kind":"AI 对话","state":"running","stage":"生成回复","canStop":true})
        }
        "ai.tool" => {
            json!({"state":if d["ticket"].is_null(){"running"}else{"approval"},"stage":if d["ticket"].is_null(){"调用工具"}else{"等待工具确认"},"step":d["step"]["seq"]})
        }
        "ai.done" => {
            json!({"state":if d["stopped"]==true{"stopped"}else if d["error"].is_string(){"error"}else{"success"},"result":if d["error"].is_string(){"生成失败，请查看对话日志"}else{""}})
        }
        _ => return,
    };
    t["op"] = "task".into();
    t["source"] = "chat".into();
    t["id"] = id.into();
    crate::native::emit(t);
}
pub fn command(v: &Value) -> Value {
    json!({"epoch":"runtime","id":0,"method":"ai.stop","params":{"id":v["run"]}})
}
