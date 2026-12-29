use super::{
    Call, Condition, Control, Entry, HashSet, Map, Node, Run, Step, StepData, Value, Variables,
    calls::Children, debug, json, preflight, walk, window_selector,
};
use crate::domain::Effect;
use crate::tool_executor::Cancelled;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

// Set only by the host or the interpreter, never by a plugin's message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    Execution,
    Timeout,
    Permission,
    Cancelled,
    Host,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fault {
    pub(crate) message: String,
    pub(super) node_id: String,
    kind: Kind,
    attempts: u32,
    #[serde(default)]
    pub(super) effect: Effect,
}

impl From<String> for Fault {
    fn from(message: String) -> Self {
        Self {
            kind: Kind::Execution,
            message,
            node_id: String::new(),
            attempts: 1,
            effect: Effect::None,
        }
    }
}

impl From<&str> for Fault {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl From<Cancelled> for Fault {
    fn from(_: Cancelled) -> Self {
        Self {
            kind: Kind::Cancelled,
            ..Self::from(crate::tool_executor::CANCELLED)
        }
    }
}

impl Fault {
    pub(super) fn timeout(message: String) -> Self {
        Self {
            kind: Kind::Timeout,
            ..Self::from(message)
        }
    }

    pub(super) fn fatal(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Host,
            ..Self::from(message.into())
        }
    }

    pub(super) fn permission(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Permission,
            ..Self::from(message.into())
        }
    }

    pub(super) fn is_fatal(&self) -> bool {
        matches!(self.kind, Kind::Permission | Kind::Cancelled | Kind::Host)
    }

    fn binding(&self) -> Value {
        json!({"message":self.message, "nodeId":self.node_id, "attempts":self.attempts,
               "timeout":self.kind == Kind::Timeout, "effect":self.effect})
    }

    pub(super) fn tool(reply: &Value) -> Self {
        let mut error = Self::from(reply["error"].as_str().unwrap_or("工具调用失败。"));
        // This is ToolSession's envelope, never the plugin's raw data.
        error.kind = match reply["code"].as_str() {
            Some("denied" | "permission_error") => Kind::Permission,
            Some("cancelled") => Kind::Cancelled,
            Some("timeout") => Kind::Timeout,
            _ => Kind::Execution,
        };
        if let Some(effect) = reply.get("effect") {
            error.effect = serde_json::from_value(effect.clone()).unwrap_or(Effect::Unknown);
        }
        error
    }
}

fn default_delay() -> u64 {
    500
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Policy {
    #[serde(default)]
    retries: u32,
    #[serde(default = "default_delay")]
    delay_ms: u64,
    #[serde(default)]
    timeout_ms: u64,
    #[serde(default)]
    ignore: bool,
    #[serde(default)]
    require_match: bool,
    #[serde(default)]
    drafts: Map<String, Value>,
}

impl Policy {
    pub(super) fn validate(&self, spec: &Value) -> Result<(), Fault> {
        if !self.drafts.is_empty()
            || self.retries > 100
            || self.delay_ms > 86_400_000
            || self.timeout_ms > 86_400_000
        {
            return Err("请检查重试次数、重试间隔和单次超时。".into());
        }
        if self.require_match {
            Condition::from_hint(&spec["macro"]).map_err(Fault::permission)?;
        }
        Ok(())
    }
}

impl Run<'_> {
    pub(super) fn attempts(
        &mut self,
        call: &Call,
        actual: Result<Map<String, Value>, String>,
        policy: Option<&Policy>,
        manual_retry: bool,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        let spec = &self.entries[call.slot].spec;
        let mut foreground = None;
        let actual = actual.and_then(|args| {
            super::bind_foreground(spec, args, || {
                let window = foreground.insert(self.tools.foreground_window()?);
                Ok(window.id().to_owned())
            })
        });
        let Some(policy) = policy else {
            return self.tool(call, actual, 0, None, emit);
        };
        let condition = policy
            .require_match
            .then(|| Condition::from_hint(&spec["macro"]))
            .transpose()?;
        let mut attempt = 1;
        let mut args = actual;
        loop {
            self.tools.check()?;
            let last = manual_retry || attempt > policy.retries;
            let current = if last {
                std::mem::replace(&mut args, Ok(Map::new()))
            } else {
                args.clone()
            };
            let mut fault =
                match self.tool(call, current, policy.timeout_ms, condition.as_ref(), emit) {
                    Ok(value) => return Ok(value),
                    Err(error) if error.is_fatal() => return Err(error),
                    Err(error) => error,
                };
            self.tools.check()?;
            if last || fault.effect != Effect::None {
                fault.attempts = attempt;
                if !policy.ignore {
                    return Err(fault);
                }
                self.seq += 1;
                Step::new(self.seq, 1, "ignore", emit)
                    .show("success", &format!("已忽略失败。{}", fault.message))?;
                return Ok(Value::Null);
            }
            self.seq += 1;
            let step = Step::new(self.seq, 1, "retry", emit);
            step.show(
                "running",
                &format!("将在 {} ms 后进行第 {attempt} 次重试。", policy.delay_ms),
            )?;
            self.tools.delay(Duration::from_millis(policy.delay_ms))?;
            step.show(
                "success",
                &format!("第 {attempt} 次重试，共 {} 次。", policy.retries),
            )?;
            if args.as_ref().ok().and_then(window_selector).is_some() {
                self.windows = None;
            }
            attempt += 1;
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Handler {
    pub(super) body: Vec<Node>,
    pub(super) catch: Vec<Node>,
    pub(super) finally: Vec<Node>,
}

#[derive(Serialize, Deserialize)]
pub(super) enum Phase {
    Body,
    Catch,
    Finally,
}

impl Phase {
    pub(super) fn label(&self) -> (&'static str, &'static str) {
        match self {
            Self::Body => ("try", "尝试"),
            Self::Catch => ("catch", "捕获异常"),
            Self::Finally => ("finally", "最终执行"),
        }
    }
}

pub(super) fn merge_macro(parent: &mut Variables, branch: Variables) {
    parent.retain(|key, _| !key.starts_with("宏."));
    parent.extend(branch.into_iter().filter(|(key, _)| key.starts_with("宏.")));
}

impl Handler {
    pub(super) fn validate(
        &mut self,
        entries: &[Entry],
        list: Option<usize>,
        ids: &mut HashSet<String>,
        variables: &HashSet<String>,
        block: super::Block,
    ) -> Result<bool, Fault> {
        let body = preflight(
            &mut self.body,
            entries,
            list,
            ids,
            &mut variables.clone(),
            super::Block {
                caught: block.caught || self.catch.iter().any(|n| !n.disabled),
                ..block
            },
        )?;
        let mut caught = variables.clone();
        caught.insert("错误".into());
        let catch = preflight(&mut self.catch, entries, list, ids, &mut caught, block)?;
        let cleanup = preflight(
            &mut self.finally,
            entries,
            list,
            ids,
            &mut variables.clone(),
            block,
        )?;
        Ok(cleanup && (body || catch && self.catch.iter().any(|n| !n.disabled)))
    }

    pub(super) fn drive(
        &self,
        node: &Node,
        children: &Children,
        variables: &mut Variables,
        mut debug: Option<&mut debug::Clock>,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, Fault>,
    ) -> Result<Control, Fault> {
        let mut run = |phase, steps: &[Node], fault: Option<&Fault>| {
            dispatch(node, StepData::Handler(phase))?;
            let mut local = variables.clone();
            if let Some(error) = fault {
                local.insert("错误".into(), Arc::new(error.binding()));
            }
            let signal = walk(steps, children, &mut local, debug.as_deref_mut(), dispatch);
            merge_macro(variables, local);
            signal
        };
        let mut result = run(Phase::Body, &self.body, None);
        if let Err(error) = &result
            && !error.is_fatal()
            && self.catch.iter().any(|n| !n.disabled)
        {
            result = run(Phase::Catch, &self.catch, Some(error));
        }
        if result.as_ref().is_err_and(Fault::is_fatal) || !self.finally.iter().any(|n| !n.disabled)
        {
            return result;
        }
        let cleanup = run(Phase::Finally, &self.finally, None)?;
        // A return or loop jump during cleanup cannot hide an uncaught failure.
        if result.is_ok() && cleanup != Control::Next {
            Ok(cleanup)
        } else {
            result
        }
    }
}
