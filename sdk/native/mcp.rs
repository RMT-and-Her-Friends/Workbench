use super::*;
use crate::{
    domain::{CallError, Entry},
    plugins,
};
use rmcp::model::ToolAnnotations;
use std::sync::Arc;
#[path = "../../src/mcp/definition.rs"]
mod definition;
#[allow(unused_imports)]
pub(crate) use definition::current_definition;
pub struct Registry;
struct Lease(u64);
impl Drop for Lease {
    fn drop(&mut self) {
        emit(json!({"op":"release","batch":self.0}));
    }
}
pub struct Monitor(Lease);
impl Default for Monitor {
    fn default() -> Self {
        Self(Lease(next()))
    }
}
impl Registry {
    pub fn snapshot(&self) -> Value {
        rpc(json!({"op":"snapshot"}), None).unwrap_or(Value::Null)
    }
    pub fn expand_skill(&self, messages: &mut [Value]) -> Result<(), String> {
        let value = rpc(json!({"op":"expand","messages":messages}), None)?;
        let list = value
            .as_array()
            .filter(|a| a.len() == messages.len())
            .ok_or("技能响应无效")?;
        messages.clone_from_slice(list);
        Ok(())
    }
    pub fn entries(&self) -> Vec<Entry> {
        self.collect("chat", None)
    }
    pub fn macro_entries(&self) -> Vec<Entry> {
        self.collect("macro", None)
    }
    pub fn recording_entries(&self) -> Vec<Entry> {
        self.collect("recording", None)
    }
    pub fn monitor_entries(&self, node: &Value, monitor: &mut Monitor) -> Vec<Entry> {
        self.collect("monitor", Some((node, monitor.0.0)))
    }
    fn collect(&self, mode: &str, monitor: Option<(&Value, u64)>) -> Vec<Entry> {
        let lease = Arc::new(Lease(next()));
        let Ok(Value::Array(list)) = rpc(
            json!({"op":"entries","batch":lease.0,"mode":mode,"monitor":monitor}),
            None,
        ) else {
            return vec![];
        };
        list.into_iter().enumerate().map(|(index,mut item)|{
 let a=lease.clone();let b=lease.clone();
 Entry{spec:item["spec"].take(),invoke:Arc::new(move|args,d|{
 if d.cancelled.load(Ordering::Acquire){return Err(CallError::Cancelled)}
 let v=rpc(json!({"op":"invoke","batch":a.0,"index":index,"args":args,"selector":d.selector,"check":d.before_click.is_some()}),Some(&d))?;
 serde_json::from_value(v).map_err(|_|CallError::Changed)?
 }),remember: if item["remember"]==true{Some(Arc::new(move||rpc(json!({"op":"remember","batch":b.0,"index":index}),None).map(|_|())))}else{None}}
 }).collect()
    }
}
