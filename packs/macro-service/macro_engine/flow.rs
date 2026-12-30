//! An MCP flow chooses one of the user's branches. Its private state and
//! explicitly selected feedback are the only data carried to the next call.
use super::{
    Action, Call, Condition, Control, Entry, Fault, HashMap, HashSet, Map, Node, Run, Step,
    StepData, Value, Variables, check_path, json, lookup, preflight, valid_variable, walk,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

// A finite list needs just one authorized call. Feed it through the ordinary
// branch path so every child still gets normal scoping, approvals and debugging.
const MAX_EACH: usize = 4096;
struct Batch {
    branch: String,
    items: std::vec::IntoIter<Value>,
    count: usize,
}

impl Batch {
    fn decision(&mut self) -> Value {
        let index = self.count - self.items.len() + 1;
        match self.items.next() {
            Some(item) => {
                let mut next = json!({"op":"run","branch":self.branch,
                    "value":{"index":index,"count":self.count}});
                next["value"]["item"] = item;
                next
            }
            None => json!({"op":"done","value":self.count}),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Flow {
    #[serde(flatten)]
    pub(super) call: Call,
    pub(super) branches: BTreeMap<String, Vec<Node>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) probe: Option<Box<Node>>,
    // Only the host interprets the condition supplied by the live catalog.
    #[serde(skip)]
    condition: Option<Condition>,
    // Recomputed by the host from the live manifest before sending to the worker.
    #[serde(default)]
    is_loop: bool,
    #[serde(default)]
    item_as: String,
    #[serde(default)]
    pub(super) feedback: HashMap<String, String>,
}

impl Flow {
    pub(super) fn validate(
        &mut self,
        spec: &Value,
        entries: &[Entry],
        list: Option<usize>,
        ids: &mut HashSet<String>,
        variables: &HashSet<String>,
        block: super::Block,
    ) -> Result<(), Fault> {
        self.is_loop = spec["flow"]["loop"] == true;
        if spec["flow"]["each"] == true
            && (!self.is_loop
                || self.probe.is_some()
                || self.feedback.values().any(|s| !s.is_empty()))
        {
            return Err("逐项遍历要求循环分支，不支持检测动作或分支回传。".into());
        }
        let labels = spec["flow"]["branches"]
            .as_object()
            .ok_or_else(|| Fault::permission("流程定义不可用。"))?;
        if labels.len() != self.branches.len()
            || self.branches.keys().any(|name| !labels.contains_key(name))
            || self.feedback.keys().any(|name| !labels.contains_key(name))
        {
            return Err(Fault::permission(
                "流程分支与插件声明不一致，请重新选择流程。",
            ));
        }
        if !valid_variable(&self.item_as) {
            return Err("请检查本轮变量名。".into());
        }
        let needs_probe = spec["flow"]["probe"] == true;
        if needs_probe != self.probe.is_some() {
            return Err(Fault::permission("请核对流程的检测动作。"));
        }
        if let Some(probe) = self.probe.as_deref_mut() {
            if probe.disabled
                || probe.failure.is_some()
                || !probe.drafts.is_empty()
                || !ids.insert(probe.id.clone())
                || probe.id.trim().is_empty()
            {
                return Err("请检查检测动作及其参数。".into());
            }
            let Action::Tool(call) = &mut probe.action else {
                return Err("检测动作必须是只读工具。".into());
            };
            if call.definition.as_deref().is_none_or(str::is_empty) {
                return Err("请重新选择检测动作。".into());
            }
            call.validate(entries, list, variables, false)?;
            self.condition =
                Some(Condition::from_spec(&entries[call.slot].spec).map_err(Fault::permission)?);
        }
        for (name, nodes) in &mut self.branches {
            let mut local = variables.clone();
            if !self.item_as.is_empty() {
                local.insert(self.item_as.clone());
            }
            let reaches_end = preflight(
                nodes,
                entries,
                list,
                ids,
                &mut local,
                super::Block {
                    in_loop: block.in_loop || self.is_loop,
                    ..block
                },
            )?;
            if reaches_end && let Some(path) = self.feedback.get(name).filter(|s| !s.is_empty()) {
                check_path(&local, path)?;
            }
        }
        Ok(())
    }

    fn probe_call(&self) -> Result<&Call, String> {
        match self.probe.as_deref().map(|n| &n.action) {
            Some(Action::Tool(call)) => Ok(call),
            _ => Err("当前流程未配置检测动作。".into()),
        }
    }

    // Use the normal tool session, including its window grants, approval
    // prompts and cancellation. The controller never chooses this tool.
    pub(super) fn sample(
        &self,
        run: &mut Run<'_>,
        args: Result<Map<String, Value>, String>,
        report: &dyn Fn(Value) -> bool,
    ) -> Result<Value, super::Fault> {
        let condition = self.condition.as_ref().ok_or("缺少检测条件。")?;
        let call = self.probe_call()?;
        let value = run.attempts(call, args, None, false, report)?;
        let matched = match condition.matches(&value) {
            Ok(matched) => matched,
            Err(message) => {
                Step::new(run.seq, 1, &call.raw_name, report).show("error", &message)?;
                return Err(message.into());
            }
        };
        Ok(json!({"matched":matched,"sample":value}))
    }

    // Executed by the interpreter. A branch gets a fresh scope even when the
    // controller selects the same branch twice in succession.
    pub(super) fn drive(
        &self,
        node: &Node,
        children: &super::calls::Children,
        variables: &mut Variables,
        mut debug: Option<&mut super::debug::Clock>,
        dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, super::Fault>,
    ) -> Result<Control, super::Fault> {
        let args = self.call.resolve(variables);
        node.clear_shared(variables);
        let mut context = json!({"state":null,"previous":null,"result":null});
        let mut prepared = Ok(());
        let mut started: Option<Instant> = None;
        let mut sample = None;
        let mut matched = Value::Null;
        let mut batch: Option<Batch> = None;
        loop {
            if self.probe.is_some() {
                // Start the clock after the first result so the initial
                // approval dialog cannot consume the waiting period.
                let now = debug
                    .as_ref()
                    .map_or_else(Instant::now, |clock| clock.now());
                context["elapsedMs"] =
                    json!(started.map_or(0, |t| now.duration_since(t).as_millis() as u64));
                context["matched"] = matched.take();
            }
            let mut next = if let Some(batch) = &mut batch {
                batch.decision()
            } else {
                let input = prepared.and_then(|()| args.clone()).map(|mut request| {
                    request.insert("_flow".into(), context.take());
                    request
                });
                // The host validates sample use before reporting success. Keep
                // availability separate from the controller's _flow arguments.
                let mut reply = dispatch(node, StepData::Flow(input, sample.is_some()))?;
                if reply["op"] == "each" {
                    let Value::Array(items) = reply["items"].take() else {
                        return Err("遍历数据必须是数组。".into());
                    };
                    batch
                        .insert(Batch {
                            branch: reply["branch"].as_str().ok_or("缺少遍历分支。")?.into(),
                            count: items.len(),
                            items: items.into_iter(),
                        })
                        .decision()
                } else {
                    reply
                }
            };
            context = json!({"state":next["state"].take(),"previous":null,"result":null});
            prepared = Ok(());
            let value = if next["useSample"] == true {
                sample.clone().ok_or("流程尚未取得检测结果。")?
            } else {
                Arc::new(next["value"].take())
            };
            match next["op"].as_str() {
                Some("check") => {
                    let probe = self.probe_call()?;
                    node.load_shared(variables, dispatch)?;
                    let mut response = dispatch(node, StepData::Probe(probe.resolve(variables)))?;
                    node.clear_shared(variables);
                    started.get_or_insert_with(|| {
                        debug
                            .as_ref()
                            .map_or_else(Instant::now, |clock| clock.now())
                    });
                    matched = response["matched"].take();
                    sample = Some(Arc::new(response["sample"].take()));
                }
                Some("run") => {
                    let branch = next["branch"]
                        .as_str()
                        .ok_or("插件没有指定流程分支。")?
                        .to_owned();
                    let body = self
                        .branches
                        .get(&branch)
                        .ok_or("插件指定了未声明的流程分支。")?;
                    let mut local = variables.clone();
                    if !self.item_as.is_empty() {
                        local.insert(self.item_as.clone(), value);
                    }
                    let control = walk(body, children, &mut local, debug.as_deref_mut(), dispatch);
                    if matches!(control, Ok(Control::Next))
                        && let Some(path) = self.feedback.get(&branch).filter(|s| !s.is_empty())
                    {
                        node.load_shared(&mut local, dispatch)?;
                        prepared = lookup(&local, path).map(|v| context["result"] = v.clone());
                    }
                    // Only explicitly macro-scoped writes escape this turn.
                    super::failure::merge_macro(variables, local);
                    match control? {
                        Control::Break if self.is_loop => {
                            if !self.call.save_as.is_empty() {
                                variables.insert(self.call.save_as.clone(), Arc::new(Value::Null));
                            }
                            return Ok(Control::Next);
                        }
                        Control::Continue if self.is_loop => {}
                        Control::Next => {}
                        signal => return Ok(signal),
                    }
                    context["previous"] = Value::String(branch);
                }
                Some("wait") => {}
                Some("done") => {
                    if !self.call.save_as.is_empty() {
                        variables.insert(self.call.save_as.clone(), value);
                    }
                    return Ok(Control::Next);
                }
                _ => return Err("插件返回了无效的流程指令。".into()),
            }
            if let Some(clock) = debug.as_deref_mut() {
                clock.inspect(node, variables, true, dispatch)?;
            }
        }
    }

    // The host checks grants on every decision, including calls after waits.
    // Replace the raw state preview with the actual progress of this node.
    pub(super) fn invoke(
        &self,
        run: &mut Run<'_>,
        args: Result<Map<String, Value>, String>,
        has_sample: bool,
        report: &dyn Fn(Value) -> bool,
    ) -> Result<Value, super::Fault> {
        let slot = self.call.slot;
        let reply = run.call(
            slot,
            args.map_err(Fault::from),
            None,
            Default::default(),
            &|event| event["step"]["state"] == "success" || report(event),
        )?;
        let spec = &run.entries[slot].spec;
        let step = Step::new(
            run.seq,
            1,
            spec["name"].as_str().ok_or("无效的流程工具。")?,
            report,
        );
        let label = match self.decision(&reply, &spec["flow"], has_sample, run, &step) {
            Ok(text) => text,
            Err(mut fault) => {
                if !fault.is_fatal() {
                    // A controller has already run. An op:error is data, not
                    // an MCP error envelope or proof of a side-effect-free call.
                    fault.evidence = crate::domain::DispatchEvidence::Responded { reported: None };
                    fault.read_only = spec["readOnly"] == true;
                    step.emit(
                        "error",
                        &fault.message,
                        json!({"effect":fault.effect(),"evidence":fault.evidence}),
                    )?;
                }
                return Err(fault);
            }
        };
        step.show("success", &label)?;
        Ok(reply)
    }

    fn decision(
        &self,
        reply: &Value,
        flow: &Value,
        has_sample: bool,
        run: &Run<'_>,
        step: &Step<'_>,
    ) -> Result<String, Fault> {
        let op = reply["op"].as_str();
        if reply["useSample"] == true {
            if self.probe.is_none() || !matches!(op, Some("run" | "done")) {
                return Err("该流程指令不能使用检测结果。".into());
            }
            if !has_sample {
                return Err("流程尚未取得检测结果。".into());
            }
        }
        let labels = &flow["branches"];
        if op != Some("error") && (op == Some("each")) != (flow["each"] == true) {
            return Err("流程指令与逐项遍历声明不一致。".into());
        }
        match op {
            Some("check") if self.probe.is_some() => Ok("检测条件".into()),
            Some("run" | "each") => {
                let key = reply["branch"].as_str().ok_or("插件没有指定流程分支。")?;
                let label = labels[key].as_str().ok_or("插件指定了未声明的流程分支。")?;
                if op == Some("each") {
                    let items = reply["items"].as_array().ok_or("遍历数据必须是数组。")?;
                    if items.len() > MAX_EACH {
                        return Err(format!("逐项遍历最多支持 {MAX_EACH} 项。").into());
                    }
                    return Ok(format!("「{label}」共 {} 项", items.len()));
                }
                Ok(format!("执行「{label}」"))
            }
            Some("wait") => {
                let ms = reply["milliseconds"]
                    .as_u64()
                    .filter(|&n| n > 0)
                    .ok_or("流程等待时间应为正整数毫秒。")?;
                let label = format!("等待 {ms} 毫秒");
                step.show("running", &label)?;
                run.tools.delay(Duration::from_millis(ms))?;
                Ok(label)
            }
            Some("done") => Ok("流程完成".into()),
            Some("error") => Err(Fault::from(
                reply["message"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("插件报告流程执行失败。")
                    .chars()
                    .take(500)
                    .collect::<String>(),
            )),
            _ => Err("插件返回了无效的流程指令。".into()),
        }
    }
}
