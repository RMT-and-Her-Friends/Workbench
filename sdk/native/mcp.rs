use super::{
    domain::{CallError, Entry},
    *,
};
use std::sync::Arc;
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
    /// Fetch the body of a manual skill. Callers own their input format.
    pub fn skill(&self, command: &str) -> Result<String, String> {
        let value = rpc(json!({"op":"skill","command":command}), None)?;
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "技能响应无效".into())
    }
    /// The mode is an alias in this service's contract.toolSets.
    pub fn tools(&self, mode: &str) -> Vec<Entry> {
        self.collect(mode, None)
    }
    pub fn monitored_tools(&self, mode: &str, node: &Value, monitor: &mut Monitor) -> Vec<Entry> {
        self.collect(mode, Some((node, monitor.0.0)))
    }
    fn collect(&self, mode: &str, monitor: Option<(&Value, u64)>) -> Vec<Entry> {
        let lease = Arc::new(Lease(next()));
        let Ok(Value::Array(list)) = rpc(
            json!({"op":"entries","batch":lease.0,"mode":mode,"monitor":monitor}),
            None,
        ) else {
            return vec![];
        };
        list.into_iter()
            .enumerate()
            .map(|(index, mut item)| {
                let call = lease.clone();
                let grant = lease.clone();
                Entry {
                    spec: item["spec"].take(),
                    invoke: Arc::new(move |args, d| {
                        if d.cancelled.load(Ordering::Acquire) {
                            return Err(CallError::Cancelled);
                        }
                        let v = rpc(
                            json!({
                                "op":"invoke","batch":call.0,"index":index,"args":args,
                                "selector":d.selector,"check":d.before_click.is_some()
                            }),
                            Some(&d),
                        )?;
                        serde_json::from_value(v).map_err(|_| CallError::Changed)?
                    }),
                    remember: if item["remember"] == true {
                        Some(Arc::new(move || {
                            rpc(json!({"op":"remember","batch":grant.0,"index":index}), None)
                                .map(|_| ())
                        }))
                    } else {
                        None
                    },
                }
            })
            .collect()
    }
}
