//! Task IDs are ordinary typed outputs. The host owns all handles, timeouts
//! and task operations; the interpreter resolves just the selected ID.
use super::{
    Fault, Node, Run, Step, StepData, Variables, bindings, check_path, debug, lookup,
    valid_variable,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Operation {
    Wait,
    Query,
    Pause,
    Resume,
    Stop,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Action {
    op: Operation,
    pub(super) task_id: Value,
    #[serde(default)]
    timeout_ms: u64,
    #[serde(default)]
    save_as: String,
}

const INVALID: &str = "请填写任务 ID 或绑定异步调用产生的任务 ID。";

impl Action {
    pub(super) fn validate(&mut self, available: &mut HashSet<String>) -> Result<(), String> {
        if !self.task_id.as_str().is_some_and(|s| !s.trim().is_empty())
            && !self
                .task_id
                .as_object()
                .is_some_and(|o| o.len() == 1 && o.contains_key("$var"))
        {
            return Err(INVALID.into());
        }
        bindings(&mut self.task_id, &|path| check_path(available, path))?;
        if self.timeout_ms > 9_007_199_254_740_991 {
            return Err("等待任务的超时时间无效。".into());
        }
        if !valid_variable(&self.save_as) {
            return Err("请检查任务结果的保存名称。".into());
        }
        if !self.save_as.is_empty() {
            available.insert(self.save_as.clone());
        }
        Ok(())
    }

    pub(super) fn execute(
        &self,
        node: &Node,
        vars: &mut Variables,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, super::Fault>,
    ) -> Result<(), super::Fault> {
        let mut id = self.task_id.clone();
        let resolved = bindings(&mut id, &|path| lookup(vars, path).map(|v| Some(v.clone())))
            .and_then(|()| {
                id.as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| INVALID.into())
            });
        let value = dispatch(node, StepData::Task(resolved))?;
        if !self.save_as.is_empty() {
            vars.insert(self.save_as.clone(), Arc::new(value));
        }
        Ok(())
    }

    pub(super) fn run(
        &self,
        run: &mut Run<'_>,
        id: Result<String, String>,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        let (name, label) = match self.op {
            Operation::Wait => ("task-wait", "等待任务"),
            Operation::Query => ("task-query", "查询任务"),
            Operation::Pause => ("task-pause", "暂停任务"),
            Operation::Resume => ("task-resume", "继续任务"),
            Operation::Stop => ("task-stop", "停止任务"),
        };
        run.seq += 1;
        let step = Step::new(run.seq, 1, name, emit);
        step.show("running", label)?;
        let result = id.map_err(Fault::from).and_then(|id| {
            let ctx = run.tasks.ok_or("任务管理器不可用。")?;
            match self.op {
                Operation::Wait => ctx
                    .wait(&id, self.timeout_ms, || run.tools.checked_now())?
                    .ok_or_else(|| {
                        Fault::timeout(format!("等待任务超时（{} 毫秒）。", self.timeout_ms))
                    }),
                Operation::Query => ctx.query(&id).map_err(Into::into),
                Operation::Pause | Operation::Resume => ctx
                    .pause(&id, matches!(self.op, Operation::Pause))
                    .map(Value::Bool)
                    .map_err(Into::into),
                Operation::Stop => ctx.stop(&id).map(Value::Bool).map_err(Into::into),
            }
        });
        report(step, label, result, !self.save_as.is_empty())
    }
}

pub(super) fn report(
    step: Step<'_>,
    label: &str,
    result: Result<Value, Fault>,
    save: bool,
) -> Result<Value, Fault> {
    match result {
        Ok(value) => {
            step.emit("success", label, json!({"result":debug::preview(&value)}))?;
            Ok(if save { value } else { Value::Null })
        }
        Err(message) => {
            step.show("error", &message.message)?;
            Err(message)
        }
    }
}
