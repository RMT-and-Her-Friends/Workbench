use super::{
    Call, Condition, Control, Entry, HashSet, Map, Node, Run, Step, StepData, Value, Variables,
    calls::Children, debug, json, preflight, walk, window_selector,
};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

// Only recoverable failures cross the worker pipe. The host always terminates
// the run on revoked permission, cancellation or loss of the pipe.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Fault {
    pub(super) message: String,
    pub(super) node_id: String,
    timeout: bool,
    attempts: u32,
    #[serde(skip)]
    pub(super) fatal: bool,
}

impl From<String> for Fault {
    fn from(message: String) -> Self {
        Self {
            fatal: message == crate::tool_executor::CANCELLED,
            timeout: message.starts_with("等待任务超时（")
                || message.starts_with("等待共享变量「") && message.ends_with("」超时。")
                || matches!(
                    message.as_str(),
                    "等待旧独占服务退出超时。"
                        | "连接工具包超时。"
                        | "等待独占服务超时。"
                        | "等待服务并发空位超时。"
                        | "等待前台输入超时。"
                        | "工具调用超时，已请求取消。"
                ),
            message,
            node_id: String::new(),
            attempts: 1,
        }
    }
}

impl From<&str> for Fault {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl Fault {
    pub(super) fn fatal(message: impl Into<String>) -> Self {
        Self {
            fatal: true,
            ..Self::from(message.into())
        }
    }

    pub(super) fn tool(reply: &Value) -> Self {
        let mut error = Self::from(reply["error"].as_str().unwrap_or("工具调用失败。"));
        error.fatal |= matches!(reply["code"].as_str(), Some("denied" | "permission_error"));
        error.timeout |= reply["code"] == "timeout";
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
    pub(super) fn validate(&self, spec: &Value) -> Result<(), String> {
        if !self.drafts.is_empty()
            || self.retries > 100
            || self.delay_ms > 86_400_000
            || self.timeout_ms > 86_400_000
        {
            return Err("请检查重试次数、重试间隔和单次超时。".into());
        }
        if self.require_match {
            Condition::from_hint(&spec["macro"])?;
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
        let Some(policy) = policy else {
            return self.tool(call, actual, 0, None, emit);
        };
        let spec = &self.entries[call.slot].spec;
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
                    Err(error) if error.fatal => return Err(error),
                    Err(error) => error,
                };
            self.tools.check()?;
            if last {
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
            let start = Instant::now();
            let delay = Duration::from_millis(policy.delay_ms);
            while start.elapsed() < delay {
                self.tools.check()?;
                thread::sleep(
                    delay
                        .saturating_sub(start.elapsed())
                        .min(Duration::from_millis(15)),
                );
            }
            self.tools.check()?;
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
    ) -> Result<bool, String> {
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
                local.insert("错误".into(), Arc::new(json!(error)));
            }
            let signal = walk(steps, children, &mut local, debug.as_deref_mut(), dispatch);
            merge_macro(variables, local);
            signal
        };
        let mut result = run(Phase::Body, &self.body, None);
        if let Err(error) = &result
            && !error.fatal
            && self.catch.iter().any(|n| !n.disabled)
        {
            result = run(Phase::Catch, &self.catch, Some(error));
        }
        if result.as_ref().is_err_and(|e| e.fatal) || !self.finally.iter().any(|n| !n.disabled) {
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
