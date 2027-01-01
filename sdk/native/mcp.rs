use super::{
    domain::{CallError, DISPATCH_EVIDENCE_VERSION, Entry, OperationAttempt, OperationReceipt},
    *,
};
use std::sync::Arc;

/// One delegated action from a live host request. Take it from the outer
/// frame before decoding the business parameters. No alternate target or
/// argument can be supplied here. Never run this on the stdin reader.
pub struct Delegation {
    request: u64,
    token: String,
}
impl Delegation {
    pub fn take(frame: &mut Value) -> Result<Option<Self>, String> {
        let Some(token) = frame
            .as_object_mut()
            .and_then(|object| object.remove("delegation"))
        else {
            return Ok(None);
        };
        let Value::String(token) = token else {
            return Err("工具委托无效。".into());
        };
        let request = frame["id"].as_u64().ok_or("工具委托缺少请求编号。")?;
        Ok(Some(Self { request, token }))
    }

    pub fn execute(self) -> Result<(), String> {
        let result = send_rpc(
            json!({"op":"delegate","request":self.request,"token":self.token}),
            None,
        )?;
        if !result.is_null() {
            return Err("工具委托确认无效。".into());
        }
        Ok(())
    }
}

/// Created once per user intent. The caller decides whether another attempt
/// is appropriate. The host independently verifies each request.
#[derive(Default)]
pub struct Operation {
    current: Option<OperationAttempt>,
}

impl Operation {
    pub fn next_attempt(&mut self) -> Result<OperationAttempt, String> {
        let next = match &self.current {
            None => OperationAttempt {
                id: rmt_runtime::token().map_err(|_| "无法生成工具操作编号。")?,
                number: 1,
            },
            Some(previous) => OperationAttempt {
                id: previous.id.clone(),
                number: previous
                    .number
                    .checked_add(1)
                    .ok_or("工具尝试次数超出限制。")?,
            },
        };
        self.current = Some(next.clone());
        Ok(next)
    }
}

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
    /// Read the host's transport observations. No original arguments or
    /// result payload are sent, and no tool can be invoked by this query.
    pub fn operation_status(&self, mode: &str, id: &str) -> Result<OperationReceipt, String> {
        if !OperationAttempt::valid_id(id) {
            return Err("工具操作编号无效".into());
        }
        let value = rpc(
            json!({"op":"toolStatus","mode":mode,"operationId":id}),
            None,
        )?;
        let receipt: OperationReceipt =
            serde_json::from_value(value).map_err(|_| "工具操作记录无效")?;
        if receipt.id != id || !receipt.well_formed() {
            return Err("工具操作记录不匹配".into());
        }
        Ok(receipt)
    }

    /// Inspect a saved write using its original tool identity and argument
    /// digest. This returns no tool output and never dispatches the write.
    pub fn operation_evidence(
        &self,
        mode: &str,
        id: &str,
        binding: &Value,
    ) -> Result<Value, String> {
        if !OperationAttempt::valid_id(id) {
            return Err("工具操作编号无效".into());
        }
        let value = rpc(
            json!({"op":"toolEvidence","mode":mode,"operationId":id,"binding":binding}),
            None,
        )?;
        let receipt: OperationReceipt =
            serde_json::from_value(value["receipt"].clone()).map_err(|_| "工具操作记录无效")?;
        if receipt.id != id
            || !receipt.well_formed()
            || !(value["verified"].is_null()
                || matches!(value["verified"].as_str(), Some("applied" | "partial")))
        {
            return Err("工具操作记录不匹配".into());
        }
        Ok(value)
    }

    pub fn snapshot(&self) -> Value {
        rpc(json!({"op":"snapshot"}), None).unwrap_or(Value::Null)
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
                            return Err(CallError::Cancelled.before_dispatch());
                        }
                        let v = rpc(
                            json!({
                                "op":"invoke","batch":call.0,"index":index,"args":args,
                                "evidenceVersion":DISPATCH_EVIDENCE_VERSION,
                                "operation":d.operation,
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

#[cfg(test)]
mod delegation_tests {
    use super::*;
    #[test]
    fn only_the_host_envelope_supplies_a_one_shot_delegation() {
        let mut frame = json!({"id":12,"params":{"delegation":"untrusted","text":"hello"}});
        assert!(Delegation::take(&mut frame).unwrap().is_none());
        frame["delegation"] = json!("opaque-host-reference");
        let permit = Delegation::take(&mut frame).unwrap().unwrap();
        assert_eq!(permit.request, 12);
        assert_eq!(permit.token, "opaque-host-reference");
        assert!(Delegation::take(&mut frame).unwrap().is_none());
        assert_eq!(frame["params"]["delegation"], "untrusted");
        assert!(Delegation::take(&mut json!({"delegation":"x"})).is_err());
    }
}
