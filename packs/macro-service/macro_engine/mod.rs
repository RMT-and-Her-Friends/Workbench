//! Deterministic, local execution of a saved macro snapshot. A run owns its
//! variables, window list and temporary permissions. It never enters the chat loop.
use crate::{
    domain::Entry,
    tool_executor::{Approval, Grants, Options, Step, TargetStep, ToolOutcome, ToolSession},
    tools,
};
mod calls;
mod debug;
mod failure;
mod flow;
mod marker;
mod predicate;
mod repair;
mod target;
pub(crate) use target::target_action;
mod tasks;
mod variables;
pub mod worker;
pub use debug::Debugger;
pub(crate) use failure::Fault;
use failure::{Disposition, Policy};
use flow::Flow;
pub use repair::Repair;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicBool},
};
pub use variables::Shared;

fn execution_options() -> Options<'static> {
    Options {
        source: "macro",
        remember_session: true,
        return_hints: true,
        report: Some(|group, name, value| {
            let text = if matches!(
                (group, name),
                ("files", "view_image")
                    | ("http", "http_request")
                    | ("interaction", "request_input")
                    | ("desktop", "capture_window")
            ) {
                crate::tool_executor::tools::summary(name, value)
            } else {
                let text = value.to_string();
                let mut chars = text.chars();
                let mut part: String = chars.by_ref().take(4096).collect();
                if chars.next().is_some() {
                    part.push('…');
                }
                part
            };
            let mut details = json!({"result":text});
            if name == "list_windows" {
                details["windows"] = value["windows"].clone();
                details["truncated"] = value["truncated"].clone();
            } else if name == "list_controls" && group == "uia" {
                details["controls"] = value["controls"].clone();
                details["truncated"] = value["truncated"].clone();
            }
            details
        }),
        ..Default::default()
    }
}

#[derive(Deserialize, Serialize)]
struct Node {
    id: String,
    // Determined by the host, including handlers around nested branches.
    #[serde(skip)]
    caught: bool,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    breakpoint: bool,
    // Recomputed from the user's bindings at preflight, never trusted from disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shared_inputs: Vec<String>,
    #[serde(default)]
    drafts: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<Policy>,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Action {
    Try(failure::Handler),
    Call(calls::Invocation),
    Task(tasks::Action),
    Break,
    Continue,
    Return {
        #[serde(default)]
        value: Value,
    },
    Tool(Call),
    Target(target::Target),
    Flow(Flow),
    Variable(variables::Variable),
    If {
        #[serde(flatten)]
        predicate: predicate::Predicate,
        #[serde(default)]
        then: Vec<Node>,
        #[serde(default, rename = "else")]
        otherwise: Vec<Node>,
    },
    While {
        #[serde(flatten)]
        predicate: predicate::Predicate,
        max_iterations: u32,
        body: Vec<Node>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Call {
    plugin: String,
    server: String,
    raw_name: String,
    definition: Option<String>,
    #[serde(default)]
    args: Map<String, Value>,
    #[serde(default)]
    save_as: String,
    // Set only from the native catalogue during preflight.
    #[serde(skip)]
    slot: usize,
}

#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
    Matches,
    Exists,
    Missing,
}

impl Comparison {
    fn test(&self, left: &Value, right: &Value) -> Result<bool, String> {
        match self {
            Self::Eq => Ok(rmt_value::equal(left, right)),
            Self::Ne => Ok(!rmt_value::equal(left, right)),
            Self::Contains => match (left, right) {
                (Value::String(text), Value::String(part)) => Ok(text.contains(part)),
                (Value::Array(items), _) => Ok(items.iter().any(|v| rmt_value::equal(v, right))),
                _ => Err("包含判断需要两段文本，或一个数组与要查找的元素。".into()),
            },
            Self::Matches => {
                let text = left.as_str().ok_or("正则匹配需要文本。")?;
                Ok(predicate::pattern(right)?.is_match(text))
            }
            Self::Exists | Self::Missing => Ok(matches!(self, Self::Exists)),
            _ => {
                let order = rmt_value::numeric_order(left, right)
                    .ok_or("大小比较只支持数值，请检查两侧的数据类型。")?;
                Ok(match self {
                    Self::Lt => order.is_lt(),
                    Self::Le => order.is_le(),
                    Self::Gt => order.is_gt(),
                    Self::Ge => order.is_ge(),
                    _ => unreachable!(),
                })
            }
        }
    }
}

pub struct Engine {
    pub approval: Arc<Approval>,
    pub cancelled: Arc<AtomicBool>,
    pub shared: Arc<Shared>,
    pub(crate) tasks: Option<crate::macros::tasks::Context>,
    parameters: Option<Value>,
    nodes: Vec<Node>,
    children: calls::Children,
    pub(crate) entries: Arc<[Entry]>,
    list: Option<usize>,
    repair: Option<Arc<Repair>>,
    #[cfg(test)]
    desktop_fixture: Option<&'static str>,
}

// Expanded calls have run-only IDs. Tool logs and macro navigation belong to
// the persisted macro that contains the expanded node.
pub fn macro_location(id: &str) -> (&str, Option<&str>) {
    id.split_once(':')
        .map_or((id, None), |(owner, node)| (owner, Some(node)))
}

impl Engine {
    pub fn new(steps: &Value, entries: Vec<Entry>) -> Result<Self, String> {
        Self::with_parameters(steps, entries, None, "").map_err(|fault| fault.message)
    }
    fn with_parameters(
        steps: &Value,
        mut entries: Vec<Entry>,
        parameters: Option<Value>,
        output: &str,
    ) -> Result<Self, Fault> {
        // Only Detector can supply an event cursor. Filter here rather than
        // in the registry, which also serves separately declared recorders.
        entries.retain(|e| e.spec["macro"]["trigger"]["mode"] != "event");
        Self::compile(steps, entries, parameters, output)
    }
    fn compile(
        steps: &Value,
        entries: Vec<Entry>,
        parameters: Option<Value>,
        output: &str,
    ) -> Result<Self, Fault> {
        let list = entries.iter().position(|e| {
            e.spec["group"] == "desktop"
                && e.spec["name"] == "list_windows"
                && e.spec["blocked"] != true
        });
        let nodes = checked_steps(steps, &entries, list, parameters.is_some(), output)?;
        Ok(Self::prepared(nodes, entries, list, parameters))
    }
    fn prepared(
        nodes: Vec<Node>,
        entries: Vec<Entry>,
        list: Option<usize>,
        parameters: Option<Value>,
    ) -> Self {
        Self {
            approval: Arc::default(),
            cancelled: Arc::default(),
            shared: Arc::default(),
            tasks: None,
            parameters,
            nodes,
            children: HashMap::new(),
            entries: entries.into(),
            list,
            repair: None,
            #[cfg(test)]
            desktop_fixture: None,
        }
    }
    pub fn run(self, report: impl Fn(Value) -> bool) -> Result<Option<Value>, String> {
        self.execute(report).map(|(_, returned)| returned)
    }

    fn execute(self, report: impl Fn(Value) -> bool) -> Result<(Variables, Option<Value>), String> {
        let grants = Grants::default();
        let mut run = self.session(&report, &grants, &self.cancelled);
        let mut variables = initial_scope(self.parameters.clone());
        let control = walk(
            &self.nodes,
            &self.children,
            &mut variables,
            None,
            &mut |node, step| run.dispatch(node, step),
        )
        .map_err(|error| run.child_error(error.message))?;
        run.tools.check()?;
        Ok((variables, control.returned()))
    }

    fn session<'a>(
        &'a self,
        report: &'a dyn Fn(Value) -> bool,
        grants: &'a Grants,
        stop: &'a AtomicBool,
    ) -> Run<'a> {
        Run {
            tools: ToolSession::new(&self.approval, stop, grants, execution_options()),
            report,
            entries: &self.entries,
            list: self.list,
            seq: 0,
            windows: None,
            debugging: false,
            repair: self.repair.as_deref(),
            #[cfg(test)]
            desktop_fixture: self.desktop_fixture,
            replacements: HashMap::new(),
            children: &self.children,
            tasks: self.tasks.as_ref(),
            history: self.tasks.as_ref().and_then(|tasks| tasks.history()),
            stack: Vec::new(),
            shared: &self.shared,
            stop,
        }
    }
}

fn initial_scope(parameters: Option<Value>) -> Variables {
    let mut scope = Variables::new();
    if let Some(value) = parameters {
        scope.insert("参数".into(), Arc::new(value));
    }
    scope
}

fn checked_steps(
    steps: &Value,
    entries: &[Entry],
    list: Option<usize>,
    child: bool,
    output: &str,
) -> Result<Vec<Node>, Fault> {
    let mut nodes: Vec<Node> =
        serde_json::from_value(steps.clone()).map_err(|e| format!("宏步骤格式无效。{e}"))?;
    if !nodes.iter().any(|n| !n.disabled) {
        return Err("请先添加并启用步骤。".into());
    }
    let mut available = HashSet::new();
    if child {
        available.insert("参数".to_owned());
    }
    let falls_through = preflight(
        &mut nodes,
        entries,
        list,
        &mut HashSet::new(),
        &mut available,
        Block::default(),
    )?;
    // The generated ID cannot be a persisted step ID. Use the ordinary
    // return path, including shared reads, debug previews and typed values.
    if falls_through && !output.is_empty() {
        check_path(&available, output)?;
        let action = Action::Return {
            value: json!({"$var":output}),
        };
        nodes.push(Node {
            id: "$output".into(),
            caught: false,
            disabled: false,
            breakpoint: false,
            shared_inputs: action.shared_inputs(),
            drafts: Map::new(),
            failure: None,
            action,
        });
    }
    Ok(nodes)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Probe {
    Edge { rising: bool },
    Event,
}

#[derive(Debug, PartialEq)]
pub enum Reading {
    Condition(bool),
    Event { cursor: String, fired: bool },
}

// A monitor is exactly one explicitly offered read-only tool. Use the same
// typed arguments, window resolution, permission checks and cancellation as a
// normal step, but never open an approval prompt from the sampling loop.
pub struct Detector {
    engine: Engine,
    condition: Option<Condition>,
    pub source: String,
}

impl Detector {
    pub fn new(
        node: &Value,
        entries: Vec<Entry>,
        probe: Probe,
        baseline: Option<&(String, Reading)>,
    ) -> Result<Self, String> {
        if node["kind"] != "tool"
            || !node["failure"].is_null()
            || node["definition"].as_str().is_none_or(str::is_empty)
        {
            return Err("请重新选择检测动作。".into());
        }
        let mut step = node.clone();
        step["saveAs"] = json!("sample");
        // A monitor has no macro scope, even for shared variable references.
        bindings(&mut step["args"], &|_| {
            Err("监测动作只能使用固定参数。".into())
        })?;
        if probe == Probe::Event {
            if !step["args"].is_object() || step["args"].get("cursor").is_some() {
                return Err("事件游标由工作台管理，请移除 cursor 参数。".into());
            }
            step["args"]["cursor"] = json!("");
        }
        let mut engine =
            Engine::compile(&json!([step]), entries, None, "").map_err(|fault| fault.message)?;
        let Action::Tool(Call { slot, args, .. }) = &mut engine.nodes[0].action else {
            return Err("检测动作无效。".into());
        };
        let spec = &engine.entries[*slot].spec;
        let condition = match probe {
            Probe::Edge { .. } => Some(Condition::from_spec(spec)?),
            Probe::Event => {
                if spec["localOnly"] != true
                    || spec["macro"]["macro"] != true
                    || spec["macro"]["trigger"]["mode"] != "event"
                    || spec["parameters"]["properties"]["cursor"]["type"] != "string"
                {
                    return Err("请选择已声明事件和字符串游标的本机只读工具。".into());
                }
                None
            }
        };
        let mut sources = vec![spec];
        if window_selector(args).is_some() {
            sources.push(&engine.entries[engine.list.ok_or("无法列出窗口。")?].spec);
        }
        let mut source = String::new();
        for item in sources {
            if item["readOnly"] != true
                || item["approval"] != false
                || item["confirm"] == "question"
            {
                let name = item["title"].as_str().unwrap_or("检测工具");
                return Err(format!(
                    "监测需要已授权的只读工具「{name}」，请检查插件授权。"
                ));
            }
            source.push_str(&format!("{}:{};", item["grantId"], item["connection"]));
        }
        // Never pass a cursor across a reconnect or permission change.
        if probe == Probe::Event
            && let Some((previous, Reading::Event { cursor, .. })) = baseline
            && *previous == source
        {
            args.insert("cursor".into(), json!(cursor));
        }
        Ok(Self {
            condition,
            source,
            engine,
        })
    }

    pub fn sample(mut self, cancelled: Arc<AtomicBool>) -> Result<Reading, String> {
        self.engine.cancelled = cancelled;
        let (vars, _) = self.engine.execute(|_| true)?;
        let result = lookup(&vars, "sample")?;
        if let Some(condition) = self.condition {
            return condition.matches(result).map(Reading::Condition);
        }
        // No payload, arguments or commands from the plugin enter the macro.
        let cursor = result["cursor"]
            .as_str()
            .filter(|value| !value.is_empty() && value.len() <= 4096)
            .ok_or("事件工具应返回 1 至 4096 字节的字符串 cursor。")?;
        let fired = result["fired"]
            .as_bool()
            .ok_or("事件工具应返回布尔值 fired。")?;
        Ok(Reading::Event {
            cursor: cursor.into(),
            fired,
        })
    }
}

struct Condition {
    field: String,
    expected: Value,
}
impl Condition {
    fn from_spec(spec: &Value) -> Result<Self, String> {
        let hint = &spec["macro"];
        if spec["readOnly"] != true
            || spec["confirm"] == "question"
            || hint["trigger"]["mode"] != "poll"
            || hint["macro"] != true
        {
            return Err("请选择已声明支持轮询的只读检测动作。".into());
        }
        Self::from_hint(hint)
    }
    fn from_hint(hint: &Value) -> Result<Self, String> {
        let field = hint["condition"]["field"]
            .as_str()
            .filter(|s| s.split('.').all(|p| !p.trim().is_empty()));
        let expected = &hint["condition"]["equals"];
        if !matches!(
            expected,
            Value::Bool(_) | Value::Number(_) | Value::String(_)
        ) {
            return Err("检测工具的条件值无效。".into());
        }
        let field = field.ok_or("检测工具缺少条件字段。")?.to_owned();

        Ok(Self {
            field,
            expected: expected.clone(),
        })
    }
    fn matches(&self, sample: &Value) -> Result<bool, String> {
        let actual = descend(sample, self.field.split('.'))
            .ok_or_else(|| format!("检测结果缺少字段「{}」。", self.field))?;
        if std::mem::discriminant(actual) != std::mem::discriminant(&self.expected) {
            return Err(format!("检测结果「{}」类型不符。", self.field));
        }
        Comparison::Eq.test(actual, &self.expected)
    }
}

fn window_selector(args: &Map<String, Value>) -> Option<&Value> {
    let selector = args.get("window_id")?.as_object()?;
    if selector.len() != 1 {
        return None;
    }
    selector.get("$window")
}

fn checked_window<'a>(
    spec: &Value,
    args: &'a Map<String, Value>,
    list: Option<usize>,
) -> Result<Option<&'a Value>, Fault> {
    let Some(selector) = window_selector(args) else {
        return Ok(None);
    };
    if !matches!(
        spec["group"].as_str(),
        Some("input" | "desktop" | "vision" | "ocr" | "uia")
    ) || spec["parameters"]["properties"]["window_id"].is_null()
    {
        let name = spec["rawName"].as_str().unwrap_or_default();
        return Err(format!("请检查动作 {name} 的窗口条件。").into());
    }
    rmt_window::validate(selector)?;
    if list.is_none() {
        return Err(Fault::permission(
            "列出窗口工具不可用，请检查插件和工具授权。",
        ));
    }
    Ok(Some(selector))
}

// A bound mode is checked again after variable substitution. Only the built-in
// input actions can use the active window in place of an explicit selector.
fn use_foreground(spec: &Value, args: &Map<String, Value>) -> Result<bool, String> {
    if spec["group"] != "input"
        || spec["plugin"] != "rmt-input"
        || spec["parameters"]["properties"]["window_id"].is_null()
        || args.contains_key("window_id")
    {
        return Ok(false);
    }
    let mode = args
        .get("mode")
        .unwrap_or(&spec["parameters"]["properties"]["mode"]["default"]);
    if mode == "background" {
        return Err("后台输入需要指定目标窗口。".into());
    }
    Ok(true)
}

// Resolve once per step, before cloning the arguments for automatic retries.
// The input plugin verifies this ID and refuses to redirect a lost focus.
fn bind_foreground(
    spec: &Value,
    mut args: Map<String, Value>,
    current: impl FnOnce() -> Result<String, String>,
) -> Result<Map<String, Value>, String> {
    if use_foreground(spec, &args)? {
        args.insert("window_id".into(), Value::String(current()?));
    }
    Ok(args)
}

// Type-check bound fields again after substitution. The service still owns
// full JSON Schema validation and any domain-specific constraints.
fn check_values(
    schema: &Value,
    args: &mut Map<String, Value>,
    unbound: bool,
) -> Result<(), String> {
    for (key, value) in args {
        if unbound
            && value.as_object().is_some_and(|m| {
                m.len() == 1
                    && (m.contains_key("$var") || (key == "window_id" && m.contains_key("$window")))
            })
        {
            continue;
        }
        let field = &schema["properties"][key];
        let valid = match field["type"].as_str() {
            Some("string") => value.is_string(),
            Some("boolean") => value.is_boolean(),
            Some("number") => value.is_number(),
            Some("integer") => {
                // Calculations can produce 2.0. Integer-only MCP decoders need 2
                // on the wire. Never round fractions or coerce strings.
                if value.is_f64()
                    && let Some(n) = value.as_f64()
                    && n.fract() == 0.0
                    && n.abs() <= 9_007_199_254_740_991.0
                {
                    *value = Value::from(n as i64);
                }
                value.is_i64() || value.is_u64()
            }
            Some("array") => value.is_array(),
            Some("object") => value.is_object(),
            Some("null") => value.is_null(),
            _ => true,
        };
        if !valid
            || field["enum"]
                .as_array()
                .is_some_and(|allowed| !allowed.contains(value))
        {
            return Err(format!("参数「{key}」的类型或选项无效。"));
        }
    }
    Ok(())
}

// Edit proposals and the interpreter must agree on implicit arguments and
// pre-substitution types. This check does not grant an execution binding.
pub(crate) fn check_action_args(
    spec: &Value,
    args: &mut Map<String, Value>,
    is_flow: bool,
) -> Result<(), String> {
    let implicit = if is_flow {
        if args.contains_key("_flow") {
            return Err("请移除流程参数中的保留字段 _flow。".into());
        }
        Some("_flow")
    } else {
        use_foreground(spec, args)?.then_some("window_id")
    };
    let raw_name = spec["rawName"].as_str().unwrap_or_default();
    tools::check_fields(&spec["parameters"], args, implicit)
        .map_err(|_| format!("请检查动作 {raw_name} 的必填参数和参数名称。"))?;
    check_values(&spec["parameters"], args, true)
        .map_err(|message| format!("动作 {raw_name} 的{message}"))
}

#[derive(Clone, Copy, Default)]
struct Block {
    in_loop: bool,
    caught: bool,
}

// Validate both branches before the first operation. Never resolve by title or
// an adapted chat function name, and never copy access flags from saved data.
fn preflight(
    nodes: &mut [Node],
    entries: &[Entry],
    list: Option<usize>,
    ids: &mut HashSet<String>,
    variables: &mut HashSet<String>,
    block: Block,
) -> Result<bool, Fault> {
    let mut falls_through = true;
    for node in nodes.iter_mut().filter(|n| !n.disabled) {
        if node.id.trim().is_empty() || !ids.insert(node.id.clone()) {
            return Err("步骤编号为空或重复，请重新添加该步骤。".into());
        }
        if !node.drafts.is_empty() {
            return Err("请先修正未完成的参数编辑。".into());
        }
        let check = |path: &str| check_path(variables, path);
        node.caught = block.caught;
        node.shared_inputs = node.action.shared_inputs();
        if node.failure.is_some() && !matches!(node.action, Action::Tool(_)) {
            return Err("只有普通工具动作可以设置失败处理。".into());
        }
        match &mut node.action {
            Action::Target(target) => target.validate(entries, list)?,
            Action::Try(handler) => {
                falls_through &= handler.validate(entries, list, ids, variables, block)?;
            }
            Action::Call(call) => call.validate(variables)?,
            Action::Task(task) => task.validate(variables)?,
            Action::Break | Action::Continue => {
                if !block.in_loop {
                    return Err("「跳出循环」和「继续循环」只能放在循环内部。".into());
                }
                falls_through = false;
            }
            Action::Return { value } => {
                bindings(value, &check)?;
                falls_through = false;
            }
            Action::Variable(variable) => variable.validate(variables)?,
            Action::While {
                predicate,
                max_iterations,
                body,
            } => {
                if !(1..=100_000).contains(max_iterations) {
                    return Err("变量条件循环的次数上限应为 1 至 100000。".into());
                }
                predicate.validate(variables)?;
                preflight(
                    body,
                    entries,
                    list,
                    ids,
                    &mut variables.clone(),
                    Block {
                        in_loop: true,
                        ..block
                    },
                )?;
            }
            Action::If {
                predicate,
                then,
                otherwise,
            } => {
                predicate.validate(variables)?;
                let mut primary = variables.clone();
                let mut alternate = variables.clone();
                let then_reaches = preflight(then, entries, list, ids, &mut primary, block)?;
                let else_reaches = preflight(otherwise, entries, list, ids, &mut alternate, block)?;
                // A single continuing branch determines the next step's inputs.
                // When neither continues, check dormant steps against the common
                // outputs, just like the editor, without enabling a fallback return.
                falls_through &= then_reaches || else_reaches;
                match (then_reaches, else_reaches) {
                    (true, true) | (false, false) => primary.retain(|key| alternate.contains(key)),
                    (false, true) => primary = alternate,
                    (true, false) => {}
                }
                variables.extend(primary.into_iter().filter(|key| !key.starts_with("局部.")));
            }
            Action::Tool(call) => {
                call.validate(entries, list, variables, false)?;
                if let Some(policy) = &node.failure {
                    policy.validate(&entries[call.slot].spec)?;
                }
                call.publish(variables);
            }
            Action::Flow(flow) => {
                flow.call.validate(entries, list, variables, true)?;
                flow.validate(
                    &entries[flow.call.slot].spec,
                    entries,
                    list,
                    ids,
                    variables,
                    block,
                )?;
                flow.call.publish(variables);
            }
        }
    }
    Ok(falls_through)
}

impl Call {
    fn resolve(&self, variables: &Variables) -> Result<Map<String, Value>, String> {
        let mut actual = self.args.clone();
        for field in actual.values_mut() {
            bindings(field, &|path| {
                lookup(variables, path).map(|v| Some(v.clone()))
            })?;
        }
        Ok(actual)
    }
    fn publish(&self, variables: &mut HashSet<String>) {
        if !self.save_as.is_empty() {
            variables.insert(self.save_as.clone());
        }
    }

    fn validate(
        &mut self,
        entries: &[Entry],
        list: Option<usize>,
        variables: &HashSet<String>,
        is_flow: bool,
    ) -> Result<(), Fault> {
        let check = |path: &str| check_path(variables, path);
        let Call {
            plugin,
            server,
            raw_name,
            definition,
            args,
            save_as,
            slot,
        } = self;
        let matches = |s: &Value| {
            s["plugin"] == *plugin
                && s["server"] == *server
                && s["rawName"] == *raw_name
                && s.get("flow").is_some() == is_flow
                && s["blocked"] != true
                && !matches!(s["group"].as_str(), Some("skill" | "conversation"))
        };
        let mut candidates = entries.iter().enumerate().filter(|(_, e)| matches(&e.spec));
        let (index, entry) = candidates.next().ok_or_else(|| {
            Fault::permission(format!(
                "动作 {plugin} / {raw_name} 不可用，请检查插件和工具授权。"
            ))
        })?;
        let spec = &entry.spec;
        // Even older steps without a fingerprint must opt into any newly
        // added arguments before the current definition can interpret them.
        let newer_fields = spec["previousFields"].as_array().is_some_and(|fields| {
            args.keys()
                .any(|key| !fields.iter().any(|field| field == key))
        });
        let current = definition
            .as_deref()
            .is_some_and(|d| crate::mcp::current_definition(spec, d));
        if candidates.next().is_some()
            // Only ordinary bundled actions predate stored definitions.
            // A plugin name and argument shape cannot prove its old contract.
            || ((is_flow || spec["group"] == "external")
                && definition.as_deref().is_none_or(str::is_empty))
            || (newer_fields && !current)
            || definition.as_ref().is_some_and(|d| {
                !current
                    && (args.contains_key("desktop")
                        || (spec["previousDefinition"] != *d
                            && !spec["additionalPrevious"]
                                .as_array()
                                .is_some_and(|list| list.iter().any(|old| old == d))))
            })
        {
            return Err(Fault::permission(format!(
                "动作 {raw_name} 的定义已变化，请检查参数并重新选择。"
            )));
        }
        if !valid_variable(save_as) {
            return Err(
                format!("动作 {raw_name} 的变量名不能包含点号、控制字符或首尾空格。").into(),
            );
        }
        check_action_args(spec, args, is_flow)?;
        for value in args.values_mut() {
            bindings(value, &check)?;
        }
        checked_window(spec, args, list)?;
        *slot = index;

        Ok(())
    }
}

pub(crate) fn valid_variable(name: &str) -> bool {
    name.trim() == name && !name.contains('.') && !name.chars().any(char::is_control)
}

fn check_path(variables: &HashSet<String>, path: &str) -> Result<Option<Value>, String> {
    let scoped = variables::scoped(path).is_some_and(|key| {
        (!key.starts_with("局部.") || variables.contains(key))
            && key
                .split_once('.')
                .is_some_and(|(_, name)| valid_variable(name))
    });
    if (!scoped && !variables.contains(path.split('.').next().unwrap_or_default()))
        || path.split('.').any(|part| part.trim().is_empty())
    {
        return Err(format!("找不到变量「{path}」，请先在前序步骤中保存结果。"));
    }
    Ok(None)
}

// Branches get a private scope without copying large tool results each turn.
type Variables = HashMap<String, Arc<Value>>;
fn lookup<'a>(variables: &'a Variables, path: &str) -> Result<&'a Value, String> {
    let mut parts = path.split('.');
    let root = parts.next().unwrap_or_default();
    // Existing output names such as "共享" keep their original field paths.
    let key = if !variables.contains_key(root)
        && let Some(key) = variables::scoped(path)
    {
        parts.next();
        key
    } else {
        root
    };
    let value = variables.get(key).map(Arc::as_ref);
    value
        .and_then(|root| descend(root, parts))
        .ok_or_else(|| format!("变量或字段「{path}」不存在，请检查前序步骤的输出。"))
}

fn descend<'a, 'b>(root: &'a Value, mut parts: impl Iterator<Item = &'b str>) -> Option<&'a Value> {
    parts.try_fold(root, |parent, key| {
        if parent.is_array() {
            parent.get(key.parse::<usize>().ok()?)
        } else {
            parent.get(key)
        }
    })
}

// A reference preserves its JSON type. Its result is data, never another
// expression, even if an external server returned an object named "$var".
fn bindings(
    value: &mut Value,
    resolve: &impl Fn(&str) -> Result<Option<Value>, String>,
) -> Result<(), String> {
    match value {
        Value::Object(fields) if fields.len() == 1 && fields.contains_key("$var") => {
            let path = fields["$var"].as_str().ok_or("请填写变量路径。")?;
            if let Some(data) = resolve(path)? {
                *value = data;
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                bindings(field, resolve)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                bindings(item, resolve)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Default)]
struct CallOptions<'a> {
    timeout_ms: u64,
    operation: Option<&'a mut crate::tool_executor::Operation>,
    condition: Option<&'a Condition>,
    target: TargetStep<'a>,
}

struct Run<'a> {
    tasks: Option<&'a crate::macros::tasks::Context>,
    history: Option<crate::macros::tasks::History>,
    children: &'a calls::Children,
    stack: Vec<calls::Frame>,
    tools: ToolSession<'a>,
    entries: &'a [Entry],
    list: Option<usize>,
    report: &'a dyn Fn(Value) -> bool,
    seq: usize,
    windows: Option<Value>,
    debugging: bool,
    repair: Option<&'a Repair>,
    #[cfg(test)]
    desktop_fixture: Option<&'static str>,
    replacements: HashMap<(Option<String>, String), Arc<target::Target>>,
    shared: &'a Shared,
    stop: &'a AtomicBool,
}

#[derive(Serialize, Deserialize)]
enum StepData {
    Target,
    Spawn(Result<Map<String, Value>, String>),
    Task(Result<String, String>),
    Enter(Result<Map<String, Value>, String>),
    Leave(Result<String, String>),
    Handler(failure::Phase),
    Jump,
    Return(Result<String, String>),
    Inspect(debug::Snapshot, bool),
    Load,
    Variable(Result<variables::Operands, String>, Option<String>),
    Branch(Result<bool, String>, Option<String>),
    Probe(Result<Map<String, Value>, String>),
    Flow(Result<Map<String, Value>, String>, bool),
    Tool(Result<Map<String, Value>, String>),
}

#[derive(Serialize, Deserialize, PartialEq)]
enum Control {
    Next,
    Break,
    Continue,
    Return(Value),
}

impl Control {
    fn returned(self) -> Option<Value> {
        match self {
            Self::Return(value) => Some(value),
            _ => None,
        }
    }
}

pub fn return_preview(value: &Value) -> String {
    debug::preview(value)
}

// The worker owns the control flow and variables. Only the host can resolve
// window identities, grant permissions or call a preflighted tool.
fn walk(
    nodes: &[Node],
    children: &calls::Children,
    variables: &mut Variables,
    mut debug: Option<&mut debug::Clock>,
    dispatch: &mut impl FnMut(&Node, StepData) -> Result<Value, Fault>,
) -> Result<Control, Fault> {
    for node in nodes.iter().filter(|n| !n.disabled) {
        if node.id != "$output"
            && let Some(clock) = debug.as_deref_mut()
        {
            clock.inspect(node, variables, false, dispatch)?;
        }
        node.load_shared(variables, dispatch)?;
        let resolve = |path: &str| lookup(variables, path).map(|v| Some(v.clone()));
        match &node.action {
            Action::Target(_) => {
                dispatch(node, StepData::Target)?;
            }
            Action::Try(handler) => {
                let signal =
                    handler.drive(node, children, variables, debug.as_deref_mut(), dispatch)?;
                if signal != Control::Next {
                    return Ok(signal);
                }
            }
            Action::Task(task) => task.execute(node, variables, dispatch)?,
            Action::Call(call) => {
                call.execute(node, children, variables, debug.as_deref_mut(), dispatch)?
            }
            Action::Break | Action::Continue => {
                dispatch(node, StepData::Jump)?;
                return Ok(if matches!(node.action, Action::Break) {
                    Control::Break
                } else {
                    Control::Continue
                });
            }
            Action::Return { value } => {
                let mut output = value.clone();
                let result = bindings(&mut output, &resolve).map(|()| return_preview(&output));
                node.clear_shared(variables);
                dispatch(node, StepData::Return(result))?;
                return Ok(Control::Return(output));
            }
            Action::Variable(action) => action.execute(node, variables, dispatch)?,
            Action::While {
                predicate, body, ..
            } => {
                let mut completed = 0;
                while predicate.decide(
                    node,
                    variables,
                    debug.as_ref().is_some_and(|clock| clock.debugging),
                    completed,
                    dispatch,
                )? {
                    let mut local = variables.clone();
                    let signal = walk(body, children, &mut local, debug.as_deref_mut(), dispatch);
                    failure::merge_macro(variables, local);
                    match signal? {
                        Control::Next | Control::Continue => {}
                        Control::Break => break,
                        returned @ Control::Return(_) => return Ok(returned),
                    }
                    completed += 1;
                    // Each test is a real step. A paused edit or another task's
                    // shared write must be visible before deciding the next turn.
                    if let Some(clock) = debug.as_deref_mut() {
                        clock.inspect(node, variables, false, dispatch)?;
                    }
                    node.load_shared(variables, dispatch)?;
                }
            }
            Action::If {
                predicate,
                then,
                otherwise,
            } => {
                let matched = predicate.decide(
                    node,
                    variables,
                    debug.as_ref().is_some_and(|clock| clock.debugging),
                    0,
                    dispatch,
                )?;
                let mut branch = variables.clone();
                let control = walk(
                    if matched { then } else { otherwise },
                    children,
                    &mut branch,
                    debug.as_deref_mut(),
                    dispatch,
                );
                // Ordinary action outputs retain their original if semantics.
                variables.retain(|key, _| key.starts_with("局部."));
                variables.extend(
                    branch
                        .into_iter()
                        .filter(|(key, _)| !key.starts_with("局部.")),
                );
                let control = control?;
                if control != Control::Next {
                    return Ok(control);
                }
            }
            Action::Flow(flow) => {
                let control =
                    flow.drive(node, children, variables, debug.as_deref_mut(), dispatch)?;
                if control != Control::Next {
                    return Ok(control);
                }
            }
            Action::Tool(call) => {
                let value = match dispatch(node, StepData::Tool(call.resolve(variables))) {
                    Ok(value) => Some(value),
                    Err(fault) if !fault.is_fatal() => match fault.disposition {
                        Disposition::Propagate => return Err(fault),
                        // Preserve the documented null binding for ordinary failures only.
                        Disposition::Ignore => Some(Value::Null),
                        Disposition::ContinueUnresolved => None,
                    },
                    Err(fault) => return Err(fault),
                };
                if !call.save_as.is_empty() {
                    if let Some(value) = value {
                        variables.insert(call.save_as.clone(), Arc::new(value));
                    } else {
                        variables.remove(&call.save_as);
                    }
                }
            }
        }
        node.clear_shared(variables);
    }
    Ok(Control::Next)
}

impl Run<'_> {
    fn dispatch(&mut self, node: &Node, data: StepData) -> Result<Value, Fault> {
        let _child = self
            .stack
            .last()
            .map(|frame| crate::trace::enter_scope(macro_location(&frame.macro_id).0));
        if let Some(history) = &mut self.history {
            history.node_id.clone_from(&node.id);
        }
        self.dispatch_inner(node, data).map_err(|mut error| {
            error.node_id.clone_from(&node.id);
            error
        })
    }

    fn dispatch_inner(&mut self, node: &Node, data: StepData) -> Result<Value, Fault> {
        self.tools.check()?;
        if matches!(data, StepData::Load) {
            return Ok(self.shared.load(&node.shared_inputs)?);
        }
        if let Action::Call(call) = &node.action
            && !call.asynchronous()
        {
            return self.invoke_child(node, call, data);
        }
        let report = self.report;
        let stack = calls::stack_value(&self.stack);
        let arguments = if self.debugging {
            match (&node.action, &data) {
                (_, StepData::Spawn(Ok(args))) => Some(debug::preview(args)),
                (_, StepData::Task(Ok(id))) => Some(debug::preview(id)),
                (Action::If { .. } | Action::While { .. }, StepData::Branch(_, args))
                | (Action::Variable(_), StepData::Variable(_, args)) => args.clone(),
                (Action::Flow(_), StepData::Flow(Ok(args), _)) => {
                    // A controller's private state isn't a user argument.
                    let visible: std::collections::BTreeMap<_, _> =
                        args.iter().filter(|(k, _)| *k != "_flow").collect();
                    Some(debug::preview(&visible))
                }
                _ => None,
            }
        } else {
            None
        };
        let timer = std::cell::Cell::new(None);
        let debugging = self.debugging;
        let emit = |mut event: Value| {
            event["nodeId"] = json!(node.id);
            if let Some(stack) = &stack {
                event["stack"] = stack.clone();
            }
            if debugging && event.get("step").is_some() {
                // Start after approval. An implicit window lookup and the
                // action itself have separate sequence numbers and timings.
                let step = &mut event["step"];
                let seq = step["seq"].as_u64().unwrap_or_default();
                if step["state"] == "running" && timer.get().is_none_or(|(id, _)| id != seq) {
                    timer.set(Some((seq, std::time::Instant::now())));
                }
                if let Some((id, start)) = timer.get()
                    && id == seq
                {
                    step["elapsedMs"] = json!(start.elapsed().as_millis());
                }
                if let Some(args) = &arguments {
                    step["arguments"] = json!(args);
                }
            }
            report(event)
        };
        match (&node.action, data) {
            (Action::Target(target), StepData::Target) => {
                self.repairable(node, &emit, |run, _| target.execute(run, &emit))
            }
            (Action::Try(_), StepData::Handler(phase)) => {
                self.seq += 1;
                let (name, label) = phase.label();
                Step::new(self.seq, 1, name, &emit).show("success", label)?;
                Ok(Value::Null)
            }
            (Action::Call(call), StepData::Spawn(args)) if call.asynchronous() => {
                self.seq += 1;
                let step = Step::new(self.seq, 1, "spawn", &emit);
                let tasks = self.tasks.ok_or("任务管理器不可用。")?;
                let name = tasks.name(&call.macro_id)?;
                step.show("running", name)?;
                let result = args.map_err(Fault::from).and_then(|args| {
                    tasks.spawn(
                        &call.macro_id,
                        call.linked_preset_id.as_deref(),
                        args,
                        &call.save_as,
                        call.detached,
                        self.stop,
                    )
                });
                tasks::report(step, name, result, !call.save_as.is_empty())
            }
            (Action::Task(task), StepData::Task(id)) => task.run(self, id, &emit),
            (Action::Break | Action::Continue, StepData::Jump) => {
                self.seq += 1;
                let (name, label) = if matches!(node.action, Action::Break) {
                    ("break", "跳出循环")
                } else {
                    ("continue", "继续循环")
                };
                let step = Step::new(self.seq, 1, name, &emit);
                step.show("running", "")?;
                step.show("success", label)?;
                Ok(Value::Null)
            }
            (Action::Return { .. }, StepData::Return(result)) => {
                self.seq += 1;
                let step = Step::new(self.seq, 1, "return", &emit);
                step.show("running", "")?;
                let value = match result {
                    Ok(value) => value,
                    Err(message) => {
                        step.show("error", &message)?;
                        return Err(message.into());
                    }
                };
                step.emit("success", "结束宏", json!({"result":value}))?;
                Ok(Value::Null)
            }
            (Action::Variable(action), StepData::Variable(data, _)) => {
                action.report(self, data, &emit)
            }
            (Action::If { .. } | Action::While { .. }, StepData::Branch(result, _)) => {
                self.seq += 1;
                let name = if matches!(node.action, Action::While { .. }) {
                    "while"
                } else {
                    "if"
                };
                let step = Step::new(self.seq, 1, name, &emit);
                step.show("running", "")?;
                let matched = match result {
                    Ok(ok) => ok,
                    Err(message) => {
                        step.show("error", &message)?;
                        return Err(message.into());
                    }
                };
                step.emit(
                    "success",
                    if matched {
                        "条件成立"
                    } else {
                        "条件不成立"
                    },
                    json!({"result":matched.to_string()}),
                )?;
                Ok(Value::Null)
            }
            (Action::Flow(flow), StepData::Flow(args, has_sample)) => {
                flow.invoke(self, args, has_sample, &emit)
            }
            (Action::Flow(flow), StepData::Probe(args)) => flow.sample(self, args, &emit),
            (Action::Tool(call), StepData::Tool(actual)) => {
                let value = if self.repair.is_some() && actual.is_ok() {
                    self.repairable(node, &emit, |run, retry| {
                        run.attempts(call, actual.clone(), node.failure.as_ref(), retry, &emit)
                    })?
                } else {
                    self.attempts(call, actual, node.failure.as_ref(), false, &emit)?
                };
                Ok(if call.save_as.is_empty() {
                    Value::Null
                } else {
                    value
                })
            }
            _ => Err(Fault::fatal("宏步骤类型不匹配。")),
        }
    }

    fn tool(
        &mut self,
        call: &Call,
        actual: Result<Map<String, Value>, String>,
        options: CallOptions<'_>,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        // A bound selector must pass exactly the same host checks as a
        // literal, before we even enumerate the available windows.
        let spec = &self.entries[call.slot].spec;
        let title = match &actual {
            Ok(args) => match checked_window(spec, args, self.list) {
                Ok(title) => title.cloned(),
                Err(error) => {
                    return self.call(call.slot, Err(error), None, options, emit);
                }
            },
            Err(_) => None,
        };
        // Only a positive, unambiguous exact match for a read may reuse a
        // listing. A previous step (including an external tool) can open a
        // window without having a refreshWindows hint.
        if let Some(selector) = &title {
            let cached = spec["readOnly"] == true
                && selector.is_string()
                && self
                    .windows
                    .as_ref()
                    .is_some_and(|list| rmt_window::unique_id(list, selector).is_ok());
            if !cached {
                self.list_windows(options.timeout_ms, emit)?;
            }
        }

        self.call(
            call.slot,
            actual.map_err(Fault::from),
            title.as_ref(),
            options,
            emit,
        )
    }

    fn list_windows(
        &mut self,
        timeout_ms: u64,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        self.windows = None;
        self.call(
            self.list
                .ok_or_else(|| Fault::permission("无法列出窗口。"))?,
            Ok(Map::new()),
            None,
            CallOptions {
                timeout_ms,
                ..Default::default()
            },
            &|mut event| {
                // Implicit resolution should not expose unrelated window names.
                if let Some(object) = event.as_object_mut() {
                    object.remove("windows");
                    object.remove("result");
                }
                emit(event)
            },
        )
    }

    fn arguments(
        &self,
        entry: &Entry,
        mut actual: Map<String, Value>,
        title: Option<&Value>,
    ) -> Result<String, Fault> {
        // A locator has already bound its ID before searching. Keep that ID
        // through the final click, even if another matching window appeared.
        if let Some(title) = title
            && window_selector(&actual).is_some()
        {
            let list = self.windows.as_ref().ok_or("无法读取窗口列表。")?;
            actual.insert(
                "window_id".into(),
                json!(rmt_window::unique_id(list, title)?),
            );
        }
        check_values(&entry.spec["parameters"], &mut actual, false)?;
        serde_json::to_string(&actual).map_err(|_| "工具参数无效。".into())
    }

    fn call(
        &mut self,
        index: usize,
        args: Result<Map<String, Value>, Fault>,
        title: Option<&Value>,
        options: CallOptions<'_>,
        report: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        self.seq += 1;
        let entry = &self.entries[index];
        let name = entry.spec["name"].as_str().ok_or("无效的工具。")?;
        let arguments = match args.and_then(|args| self.arguments(entry, args, title)) {
            Ok(value) => value,
            Err(fault) => {
                if let Some(history) = &self.history {
                    history.not_sent(&entry.spec).map_err(Fault::fatal)?;
                }
                Step::new(self.seq, 1, name, report).show("error", &fault.message)?;
                return Err(fault);
            }
        };
        // The current call already has its ID. A resize, restore or new
        // application can invalidate that snapshot even on partial failure.
        // Re-resolve the next title normally, without replaying any action.
        if entry.spec["macro"]["refreshWindows"] == true {
            self.windows = None;
        }
        // Capture the final request after variable, window and number binding.
        // The private history never travels in a worker or workspace event.
        let observe = self
            .history
            .as_ref()
            .filter(|_| entry.spec["readOnly"] != true)
            .map(|history| history.observer(&entry.spec, &arguments));
        let failed = std::cell::Cell::new(None);
        let emit = |mut event: Value| {
            if let Some(observe) = &observe
                && let Err(error) = observe(&event)
            {
                failed.set(Some(error));
                return false;
            }
            if self.debugging && entry.spec.get("flow").is_none() && name != "http_request" {
                event["step"]["arguments"] = json!(debug::clip(&arguments));
            }
            report(event)
        };
        let mut step = Step::new(self.seq, 1, name, &emit);
        step.target = options.target;
        step.selector = title;
        step.operation = options.operation;
        let reply = self
            .tools
            .execute_checked(entry, &arguments, step, options.timeout_ms, |value| {
                if let Some(condition) = options.condition
                    && !condition.matches(value)?
                {
                    return Err("未命中匹配条件。".into());
                }
                Ok(())
            })
            .map_err(|error| Fault::fatal(failed.get().map_or(error, String::from)))?;
        let value = match reply {
            ToolOutcome::Success(value) => value,
            ToolOutcome::Failure(error) => {
                if title.is_some() {
                    self.windows = None;
                }
                return Err(Fault::tool(error));
            }
        };
        if self.list == Some(index) {
            self.windows = Some(value.clone());
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        sync::atomic::{AtomicUsize, Ordering},
    };

    fn action(id: &str, raw: &str, args: Value) -> Value {
        json!({"kind":"tool","id":id,"plugin":"demo","server":"demo","rawName":raw,
            "definition":"v2:action","args":args})
    }

    fn entry(name: &str, f: impl Fn(Map<String, Value>) -> Value + Send + Sync + 'static) -> Entry {
        Entry {
            spec: json!({"name":name,"plugin":"demo","server":"demo","rawName":name,
                "definition":"version1","macroDefinition":"v2:action","group":"external","approval":false,
                "parameters":{"type":"object"}}),
            invoke: Arc::new(move |args, _| Ok(f(args))),
            remember: None,
        }
    }

    #[test]
    fn external_actions_require_a_saved_definition_even_with_matching_arguments() {
        let mut tool = entry("write", |_| panic!("preflight must not execute"));
        let mut step = action("id", "write", json!({}));
        for missing in [None, Some(Value::Null), Some(json!(""))] {
            step.as_object_mut().unwrap().remove("definition");
            if let Some(value) = missing {
                step["definition"] = value;
            }
            assert!(Engine::new(&json!([step]), vec![tool.clone()]).is_err());
        }
        step["definition"] = tool.spec["definition"].clone();
        assert!(Engine::new(&json!([step]), vec![tool.clone()]).is_ok());
        step.as_object_mut().unwrap().remove("definition");
        tool.spec["group"] = json!("basic");
        assert!(Engine::new(&json!([step]), vec![tool]).is_ok());
    }

    #[test]
    fn migrated_steps_keep_current_runtime_identity_and_reject_changed_contracts() {
        let mut tool = entry("test", |_| panic!("compile only"));
        tool.spec["macroDefinition"] = json!("v2:stable");
        let mut step = action("id", "test", json!({}));
        step["definition"] = tool.spec["definition"].clone();
        let compile = |step: &Value, tool: &Entry| Engine::new(&json!([step]), vec![tool.clone()]);
        assert!(compile(&step, &tool).is_ok());
        step["definition"] = json!("v2:stable");
        tool.spec["definition"] = json!("updated");
        let engine = compile(&step, &tool).unwrap();
        assert_eq!(engine.entries[0].spec["definition"], "updated");
        tool.spec["macroDefinition"] = json!("v2:new");
        assert!(compile(&step, &tool).is_err());
    }

    #[test]
    fn previous_window_definition_only_accepts_original_title_argument() {
        let pair = &crate::mcp::definition::SAVED["desktop/window_exists"];
        let mut probe = entry("window_exists", |_| panic!("compile only"));
        probe.spec["definition"] = json!(pair.current);
        probe.spec["previousDefinition"] = json!(pair.previous);
        probe.spec["previousFields"] = json!(pair.previous_fields);
        let compile = |definition: &str, args: Value| {
            let mut step = action("id", "window_exists", args);
            step["definition"] = json!(definition);
            Engine::new(&json!([step]), vec![probe.clone()])
        };
        assert!(compile(&pair.previous, json!({"title":"旧标题"})).is_ok());
        let combined = json!({"title":"旧标题","process":"editor.exe"});
        assert!(compile(&pair.previous, combined.clone()).is_err());
        let mut unsigned = action("id", "window_exists", combined.clone());
        unsigned.as_object_mut().unwrap().remove("definition");
        assert!(Engine::new(&json!([unsigned]), vec![probe.clone()]).is_err());
        assert!(compile(&pair.current, combined).is_ok());
    }

    #[test]
    fn every_older_control_definition_requires_review_before_matching_a_path() {
        let pair = &crate::mcp::definition::SAVED["uia/find_control"];
        let mut probe = entry("find_control", |_| panic!("compile only"));
        probe.spec["group"] = json!("uia");
        probe.spec["definition"] = json!(pair.current);
        probe.spec["previousDefinition"] = json!(pair.previous);
        probe.spec["additionalPrevious"] = json!(pair.additional_previous);
        probe.spec["previousFields"] = json!(pair.previous_fields);
        let compile = |definition: Option<&str>, path: bool| {
            let mut step = action("id", "find_control", json!({"name":"保存"}));
            if let Some(value) = definition {
                step["definition"] = json!(value);
            } else {
                step.as_object_mut().unwrap().remove("definition");
            }
            if path {
                step["args"]["ancestors"] = json!([{"automation_id":"bar"}]);
            }
            Engine::new(&json!([step]), vec![probe.clone()])
        };
        for previous in [None, Some(pair.previous.as_str())]
            .into_iter()
            .chain(pair.additional_previous.iter().map(|v| Some(v.as_str())))
        {
            assert!(compile(previous, false).is_ok());
            assert!(compile(previous, true).is_err());
        }
        assert!(compile(Some(&pair.current), true).is_ok());
        assert!(compile(Some("unknown"), false).is_err());
    }

    #[test]
    fn saved_macro_alias_keeps_current_parameters_and_grants() {
        let pair = &crate::mcp::definition::SAVED["files/write_file"];
        let mut writer = entry("write_file", |_| panic!("compile only"));
        writer.spec = json!({"name":"write_file","plugin":"rmt-files","server":"files","group":"files",
            "rawName":"write_file","definition":pair.current,"previousDefinition":pair.previous,
            "approval":true,"parameters":{"type":"object","required":["path","content"],
                "properties":{"path":{"type":"string"},"content":{"type":"string","default":""}},
                "additionalProperties":false}});
        let step = json!({"kind":"tool","id":"write","plugin":"rmt-files","server":"files",
            "rawName":"write_file","definition":pair.previous,"args":{"path":"example.txt","content":""}});
        let compile =
            |step: &Value, writer: &Entry| Engine::new(&json!([step]), vec![writer.clone()]);
        let engine = compile(&step, &writer).unwrap();
        assert_eq!(engine.entries[0].spec["definition"], pair.current);
        assert_eq!(engine.entries[0].spec["approval"], true);
        let mut unknown = step.clone();
        unknown["definition"] = json!("unknown");
        assert!(compile(&unknown, &writer).is_err());
        let mut missing = step.clone();
        missing["args"].as_object_mut().unwrap().remove("content");
        assert!(compile(&missing, &writer).is_err());
        writer.spec["blocked"] = json!(true);
        assert!(compile(&step, &writer).is_err());
    }

    fn controller(f: impl Fn(Value) -> Value + Send + Sync + 'static) -> Entry {
        let mut e = entry("decide", move |mut args| {
            assert_eq!(args.len(), 1);
            f(args.remove("_flow").unwrap())
        });
        e.spec["parameters"] = json!({"type":"object","properties":{"_flow":{"type":"object"}},
            "required":["_flow"],"additionalProperties":false});
        e.spec["flow"] = json!({"branches":{"body":"执行"}});
        e
    }

    fn flow_node(id: &str, body: Value) -> Value {
        let mut node = action(id, "decide", json!({}));
        node["kind"] = json!("flow");
        node["branches"] = json!({"body":body});
        node
    }

    fn each_controller(f: impl Fn(Value) -> Value + Send + Sync + 'static) -> Entry {
        let mut driver = controller(f);
        driver.spec["flow"]["loop"] = json!(true);
        driver.spec["flow"]["each"] = json!(true);
        driver
    }

    #[test]
    fn integral_calculations_can_bind_integer_inputs_without_truncation() {
        let mut source = action("calc", "calc", json!({}));
        source["saveAs"] = json!("result");
        let target = action("read", "read", json!({"index":{"$var":"result.value"}}));
        for value in [
            json!(2.0),
            json!(2.5),
            json!("2"),
            json!(9007199254740992.0),
        ] {
            let accepted = value == json!(2.0);
            let calc = entry("calc", move |_| json!({"value":value}));
            let mut read = entry("read", move |args| {
                assert!(accepted);
                assert_eq!(args["index"].as_u64(), Some(2));
                Value::Null
            });
            read.spec["parameters"]["properties"]["index"] = json!({"type":"integer"});
            let result = Engine::new(&json!([source, target]), vec![calc, read])
                .unwrap()
                .run(|_| true);
            assert_eq!(result.is_ok(), accepted);
        }
    }

    #[test]
    fn each_calls_once_and_keeps_local_items_and_macro_writes_separate() {
        let calls = Arc::new(AtomicUsize::default());
        let seen = calls.clone();
        let driver = each_controller(move |ctx| {
            assert_eq!(ctx, json!({"state":null,"previous":null,"result":null}));
            assert_eq!(seen.fetch_add(1, Ordering::SeqCst), 0);
            json!({"op":"each","branch":"body","items":[1,2,3]})
        });
        let mut node = flow_node(
            "each",
            json!([
                {"id":"skip","kind":"if","left":"本轮.index","op":"eq","right":2,
                    "then":[{"id":"next","kind":"continue"}],"else":[]},
                {"id":"add","kind":"variable","scope":"macro","name":"sum","op":"add","value":{"$var":"本轮.item"}},
                {"id":"size","kind":"variable","scope":"macro","name":"size","op":"set","value":{"$var":"本轮.count"}}
            ]),
        );
        node["itemAs"] = json!("本轮");
        node["saveAs"] = json!("count");
        let (vars, _) = Engine::new(&json!([node]), vec![driver])
            .unwrap()
            .execute(|_| true)
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(*vars["宏.sum"], 4);
        assert_eq!(*vars["宏.size"], 3);
        assert_eq!(*vars["count"], 3);
        assert!(!vars.contains_key("本轮"));
    }

    #[test]
    fn each_distinguishes_empty_break_and_typed_return() {
        for (items, expected) in [(json!([]), json!(0)), (json!([null, 1]), Value::Null)] {
            let driver =
                each_controller(move |_| json!({"op":"each","branch":"body","items":items}));
            let mut node = flow_node("each", json!([{"id":"exit","kind":"break"}]));
            node["saveAs"] = json!("count");
            let (vars, _) = Engine::new(&json!([node]), vec![driver])
                .unwrap()
                .execute(|_| true)
                .unwrap();
            assert_eq!(*vars["count"], expected);
        }
        let driver =
            each_controller(|_| json!({"op":"each","branch":"body","items":[{"x":[null,true]},2]}));
        let mut node = flow_node(
            "each",
            json!([{"id":"first","kind":"return","value":{"$var":"当前.item"}}]),
        );
        node["itemAs"] = json!("当前");
        let returned = Engine::new(&json!([node]), vec![driver])
            .unwrap()
            .run(|_| true)
            .unwrap();
        assert_eq!(returned, Some(json!({"x":[null,true]})));
    }

    #[test]
    fn each_requires_a_declared_loop_and_a_bounded_array() {
        let mut node = flow_node("each", json!([]));
        let steps = json!([node]);
        let undeclared = controller(|_| json!({"op":"each","branch":"body","items":[]}));
        assert!(
            Engine::new(&steps, vec![undeclared])
                .unwrap()
                .run(|_| true)
                .is_err()
        );
        for reply in [
            json!({"op":"run","branch":"body"}),
            json!({"op":"each","branch":"unknown","items":[]}),
            json!({"op":"each","branch":"body","items":null}),
            json!({"op":"each","branch":"body","items":vec![0;4097]}),
        ] {
            let driver = each_controller(move |_| reply.clone());
            assert!(
                Engine::new(&steps, vec![driver])
                    .unwrap()
                    .run(|_| true)
                    .is_err()
            );
        }
        let mut invalid = each_controller(|_| panic!());
        invalid.spec["flow"]["loop"] = json!(false);
        assert!(Engine::new(&steps, vec![invalid]).is_err());
        node["feedback"] = json!({"body":"宏.x"});
        assert!(Engine::new(&json!([node]), vec![each_controller(|_| panic!())]).is_err());
    }

    #[test]
    fn repair_preserves_loop_turn_branch_arguments_and_child_return() {
        let prefix = Arc::new(AtomicUsize::default());
        let count = prefix.clone();
        let first = entry("first", move |_| {
            json!(count.fetch_add(1, Ordering::SeqCst) + 1)
        });
        let mut before = action("before", "first", json!({}));
        before["saveAs"] = json!("prefix");
        let calls = Arc::new(AtomicUsize::default());
        let count = calls.clone();
        let mut checked = entry("check", move |args| {
            let index = count.fetch_add(1, Ordering::SeqCst);
            assert_eq!(args["n"], if index == 0 { 1 } else { 2 });
            json!({"done":index == 0 || index == 4,"n":args["n"]})
        });
        checked.spec["readOnly"] = json!(true);
        checked.spec["macro"] = json!({"condition":{"field":"done","equals":true}});
        let mut check = action("failed", "check", json!({"n":{"$var":"参数.n"}}));
        check["saveAs"] = json!("saved");
        check["failure"] = json!({"retries":1,"delayMs":0,"requireMatch":true});
        let mut driver = controller(|ctx| {
            let turn = ctx["state"].as_u64().unwrap_or(0);
            assert!(turn < 2);
            json!({"op":"run","branch":"body","state":turn+1,"value":turn+1})
        });
        driver.spec["flow"]["loop"] = json!(true);
        let mut outer = flow_node(
            "loop",
            json!([before,
                {"kind":"if","id":"branch","left":"prefix","op":"eq","right":{"$var":"turn"},
                 "then":[{"kind":"call","id":"invoke","macroId":"child","args":{"n":{"$var":"turn"}},"saveAs":"ret"},
                    {"kind":"variable","id":"add","scope":"macro","name":"sum","op":"add","value":{"$var":"ret"}}],
                 "else":[{"kind":"return","id":"wrong"}]},
                {"kind":"if","id":"last","left":"turn","op":"eq","right":2,"then":[
                    {"id":"return","kind":"return","value":{"$var":"宏.sum"}}],"else":[]}
            ]),
        );
        outer["itemAs"] = json!("turn");
        let lib = json!({"items":[{"id":"main","kind":"macro","steps":[outer]},
            {"id":"child","kind":"macro","name":"子宏","steps":[check,
                {"id":"return","kind":"return","value":{"$var":"saved.n"}}]}]});
        let mut engine = Engine::from_library(&lib, "main", vec![first, checked, driver]).unwrap();
        let repair = engine.enable_repair();
        let pauses = Cell::new(0);
        let result = engine
            .run(|event| {
                if event["repair"] == true {
                    assert_eq!(event["canReplace"], false);
                    assert_eq!(event["stack"][0]["macroId"], "child");
                    assert_eq!(event["nodeId"], "failed");
                    assert_eq!(calls.load(Ordering::SeqCst), 3 + pauses.get());
                    assert!(pauses.get() < 2);
                    pauses.set(pauses.get() + 1);
                    let retry = json!({"ticket":event["ticket"],"action":"retry"});
                    repair.control(&retry).unwrap();
                    assert!(repair.control(&retry).is_err());
                }
                true
            })
            .unwrap();
        assert_eq!(result, Some(json!(3)));
        assert_eq!(pauses.get(), 2);
        assert_eq!(prefix.load(Ordering::SeqCst), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn repair_respects_parent_catch_ignore_and_finally() {
        let mut fail = entry("fail", |_| panic!());
        fail.spec["readOnly"] = json!(true);
        fail.invoke = Arc::new(|_, _| Err("测试失败".into()));
        let mut ignored = action("ignore", "fail", json!({}));
        ignored["failure"] = json!({"ignore":true});
        let lib = json!({"items":[{"id":"main","kind":"macro","steps":[ignored,
            {"id":"guard","kind":"try","body":[{"id":"call","kind":"call","macroId":"child","args":{}}],
             "catch":[{"id":"handled","kind":"variable","op":"set","scope":"macro","name":"id","value":{"$var":"错误.nodeId"}}],
             "finally":[{"kind":"variable","id":"clean","scope":"macro","name":"count","op":"add","value":1}]},
            {"id":"guard2","kind":"try","body":[action("outside","fail",json!({}))],
             "catch":[{"kind":"return","id":"inactive","disabled":true}],
             "finally":[{"kind":"return","id":"cleanup","value":[{"$var":"宏.id"},{"$var":"宏.count"}]}]}]},
            {"id":"child","kind":"macro","name":"子宏","steps":[action("inside","fail",json!({}))]}]});
        let mut engine = Engine::from_library(&lib, "main", vec![fail]).unwrap();
        let repair = engine.enable_repair();
        let order = RefCell::new(vec![]);
        let error = engine
            .run(|event| {
                if event["repair"] == true {
                    assert_eq!(event["nodeId"], "outside");
                    order.borrow_mut().push("pause");
                    repair
                        .control(&json!({"ticket":event["ticket"],"action":"fail"}))
                        .unwrap();
                }
                if event["nodeId"] == "cleanup" && event["step"]["state"] == "success" {
                    assert_eq!(event["result"], r#"["inside",1]"#);
                    order.borrow_mut().push("finally");
                }
                true
            })
            .unwrap_err();
        assert_eq!(error, "测试失败");
        assert_eq!(order.into_inner(), ["pause", "finally"]);
    }

    #[test]
    fn denied_or_cancelled_repairs_never_replay_an_action() {
        let calls = Arc::new(AtomicUsize::default());
        let count = calls.clone();
        let mut fail = entry("fail", |_| panic!());
        fail.invoke = Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Err("无法执行".into())
        });
        let steps = json!([action("a", "fail", json!({}))]);
        let mut engine = Engine::new(&steps, vec![fail.clone()]).unwrap();
        let repair = engine.enable_repair();
        let stop = engine.cancelled.clone();
        let error = engine
            .run(|event| {
                if event["repair"] == true {
                    repair
                        .control(&json!({"ticket":event["ticket"],"action":"retry"}))
                        .unwrap();
                    stop.store(true, Ordering::Release);
                }
                true
            })
            .unwrap_err();
        assert_eq!(error, crate::tool_executor::CANCELLED);
        fail.spec["approval"] = json!(true);
        let mut engine = Engine::new(&steps, vec![fail]).unwrap();
        engine.enable_repair();
        let approval = engine.approval.clone();
        let error = engine
            .run(|event| {
                assert_ne!(event["repair"], true);
                if let Some(ticket) = event["ticket"].as_str() {
                    approval.decide(ticket, "deny").unwrap();
                }
                true
            })
            .unwrap_err();
        assert!(error.contains("拒绝"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn repair_rebinds_a_missing_window_and_aborts_if_access_changed() {
        let polls = Arc::new(AtomicUsize::default());
        let count = polls.clone();
        let mut list = entry("list_windows", move |_| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                json!({"windows":[]})
            } else {
                json!({"windows":[{"title":"表单","window_id":"new"}]})
            }
        });
        list.spec["group"] = json!("desktop");
        let mut control = entry("invoke_control", |_| panic!());
        control.spec["group"] = json!("uia");
        control.spec["parameters"]["properties"] = json!({"window_id":{"type":"string"}});
        control.invoke = Arc::new(|args, _| {
            assert_eq!(args["window_id"], "new");
            Err(crate::domain::CallError::Changed)
        });
        let step = action(
            "a",
            "invoke_control",
            json!({"window_id":{"$window":"表单"},"name":"保存"}),
        );
        let mut engine = Engine::new(&json!([step]), vec![list, control]).unwrap();
        let repair = engine.enable_repair();
        let error = engine
            .run(|event| {
                if event["repair"] == true {
                    assert_eq!(polls.load(Ordering::SeqCst), 1);
                    assert!(event["message"].as_str().unwrap().contains("表单"));
                    repair
                        .control(&json!({"ticket":event["ticket"],"action":"retry"}))
                        .unwrap();
                }
                true
            })
            .unwrap_err();
        assert_eq!(polls.load(Ordering::SeqCst), 2);
        assert_eq!(error, crate::domain::CHANGED);
    }

    #[test]
    fn automatic_retries_keep_the_first_foreground_window_and_explicit_selectors() {
        let input = json!({"group":"input","plugin":"rmt-input",
            "parameters":{"properties":{"window_id":{"type":"string"}}}});
        let args = bind_foreground(&input, Map::new(), || Ok("window-A".into())).unwrap();
        let retry = bind_foreground(&input, args.clone(), || panic!("rebound to B")).unwrap();
        assert_eq!(retry["window_id"], "window-A");
        let mut explicit = args;
        explicit.insert("window_id".into(), json!({"$window":"A"}));
        assert_eq!(
            bind_foreground(&input, explicit.clone(), || panic!()).unwrap(),
            explicit
        );
        let mut background = Map::new();
        background.insert("mode".into(), json!("background"));
        assert!(bind_foreground(&input, background, || panic!()).is_err());
        assert!(bind_foreground(&input, Map::new(), || Err("no focus".into())).is_err());
    }

    #[test]
    fn provider_reports_cannot_authorize_repeating_a_write() {
        use crate::domain::{CallError, Effect};
        for (read_only, effect, attempts, state) in [
            (false, None, 1, "unknown"),
            (false, Some(Effect::None), 1, "unknown"),
            (false, Some(Effect::Unknown), 1, "unknown"),
            (false, Some(Effect::Applied), 1, "applied"),
            (true, None, 3, "none"),
            (true, Some(Effect::Applied), 1, "applied"),
        ] {
            let mut node = action("write", "append", json!({}));
            node["failure"] = json!({"retries":2,"delayMs":0});
            let steps = json!([{"id":"g","kind":"try","body":[node],"finally":[],
                "catch":[{"kind":"return","id":"result","value":[{"$var":"错误.attempts"},{"$var":"错误.effect"}]}]}]);
            let calls = Arc::new(AtomicUsize::default());
            let counter = calls.clone();
            let mut tool = entry("append", |_| unreachable!());
            tool.spec["readOnly"] = json!(read_only);
            tool.invoke = Arc::new(move |_, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                Err(CallError::Reported {
                    message: "失败".into(),
                    hint: None,
                    timeout: false,
                    effect,
                })
            });
            let result = Engine::new(&steps, vec![tool])
                .unwrap()
                .run(|_| true)
                .unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), attempts);
            assert_eq!(result, Some(json!([attempts, state])));
        }
    }

    #[test]
    fn late_plugin_effects_control_retries_without_losing_the_timeout() {
        use crate::domain::{CallError, Effect};
        for (read_only, effect, expected, projected) in [
            (true, Effect::Applied, 1, Effect::Applied),
            (true, Effect::Unknown, 1, Effect::Unknown),
            (false, Effect::Applied, 1, Effect::Applied),
            (false, Effect::None, 1, Effect::Unknown),
            (true, Effect::None, 2, Effect::None),
        ] {
            let mut node = action("step", "slow", json!({}));
            node["failure"] = json!({"retries":1,"delayMs":0,"timeoutMs":1});
            let steps = json!([{"id":"g","kind":"try","body":[node],"finally":[],
                "catch":[{"kind":"return","id":"result","value":[{"$var":"错误.timeout"},{"$var":"错误.effect"}]}]}]);
            let calls = Arc::new(AtomicUsize::default());
            let counter = calls.clone();
            let mut tool = entry("slow", |_| unreachable!());
            tool.spec["readOnly"] = json!(read_only);
            tool.invoke = Arc::new(move |_, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(5));
                Err(CallError::Reported {
                    message: "失败".into(),
                    hint: None,
                    timeout: false,
                    effect: Some(effect),
                })
            });
            let result = Engine::new(&steps, vec![tool])
                .unwrap()
                .run(|_| true)
                .unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), expected);
            assert_eq!(result, Some(json!([true, projected])));
        }
    }

    #[test]
    fn unattended_revocation_cannot_be_retried_ignored_or_caught() {
        let mut node = action("compute", "calc", json!({}));
        node["failure"] = json!({"ignore":true,"retries":2,"delayMs":0});
        let calls = Arc::new(AtomicUsize::default());
        let observed = calls.clone();
        let mut tool = entry("calc", |_| unreachable!());
        tool.invoke = Arc::new(move |_, _| {
            observed.fetch_add(1, Ordering::SeqCst);
            Err(crate::domain::CallError::Changed)
        });
        let steps = json!([{"id":"try","kind":"try","body":[node],
            "catch":[action("caught","calc",json!({}))],"finally":[action("finally","calc",json!({}))]},
            {"kind":"return","id":"next","value":42}]);
        let err = Engine::new(&steps, vec![tool])
            .unwrap()
            .run(|_| true)
            .unwrap_err();
        assert_eq!(err, crate::domain::CHANGED);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn flow_business_errors_cannot_cancel_the_host_or_forge_failure_metadata() {
        for read_only in [true, false] {
            let mut flow = controller(|_| {
                json!({"op":"error","message":"已取消",
                "code":"permission_error","fatal":true,"timeout":true,"effect":"applied"})
            });
            flow.spec["readOnly"] = json!(read_only);
            let steps = json!([{"id":"guard","kind":"try","body":[flow_node("decision", json!([]))],
                "catch":[{"kind":"return","id":"caught","value":{"$var":"错误"}}],
                "finally":[{"kind":"variable","id":"clean","scope":"macro","name":"cleaned","op":"set","value":true}]}]);
            let (vars, failure) = Engine::new(&steps, vec![flow])
                .unwrap()
                .execute(|_| true)
                .unwrap();
            assert_eq!(vars["宏.cleaned"].as_ref(), &json!(true));
            let effect = if read_only { "none" } else { "unknown" };
            assert_eq!(
                failure,
                Some(json!({"message":"已取消","nodeId":"decision","attempts":1,
                "timeout":false,"effect":effect}))
            );
        }
    }

    #[test]
    fn a_disconnected_reporter_aborts_without_entering_handlers() {
        let steps = json!([{"id":"guard","kind":"try","body":[{"kind":"return","id":"first"}],
            "catch":[{"kind":"return","id":"caught"}],"finally":[{"kind":"return","id":"clean"}]}]);
        let result = Engine::new(&steps, vec![]).unwrap().run(|event| {
            assert_ne!(event["nodeId"], "caught");
            assert_ne!(event["nodeId"], "clean");
            event["nodeId"] != "first"
        });
        assert_eq!(result.unwrap_err(), crate::tool_executor::CANCELLED);
    }

    #[test]
    fn macro_timeout_comes_from_the_error_kind_and_not_the_display_text() {
        for timeout in [true, false] {
            let mut tool = entry("calc", |_| unreachable!());
            tool.invoke = Arc::new(move |_, _| {
                Err(if timeout {
                    crate::domain::CallError::Timeout("deadline".into())
                } else {
                    crate::domain::CallError::Execution("等待共享变量「x」超时。".into())
                })
            });
            let steps = json!([{"id":"guard","kind":"try","body":[action("c","calc",json!({}))],
                "catch":[{"kind":"return","id":"ret","value":{"$var":"错误.timeout"}}],"finally":[]}]);
            assert_eq!(
                Engine::new(&steps, vec![tool])
                    .unwrap()
                    .run(|_| true)
                    .unwrap(),
                Some(json!(timeout))
            );
        }
    }

    #[test]
    fn tool_misses_are_values_unless_retry_is_requested() {
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let mut find = entry(
            "find",
            move |_| json!({"found":calls.fetch_add(1, Ordering::SeqCst)==2}),
        );
        find.spec["readOnly"] = json!(true);
        find.spec["macro"] = json!({"condition":{"field":"found","equals":true}});
        let mut plain = action("a", "find", json!({}));
        plain["saveAs"] = json!("first");
        let mut retry = action("b", "find", json!({}));
        retry["saveAs"] = json!("last");
        retry["failure"] = json!({"requireMatch":true,"retries":2,"delayMs":0});
        let states = RefCell::new(vec![]);
        let (vars, _) = Engine::new(&json!([plain, retry]), vec![find])
            .unwrap()
            .execute(|e| {
                if e["step"]["name"] == "find" && e["step"]["state"] != "running" {
                    states.borrow_mut().push(e["step"]["state"].clone());
                }
                true
            })
            .unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert_eq!(vars["first"]["found"], false);
        assert_eq!(vars["last"]["found"], true);
        assert_eq!(states.into_inner(), ["success", "error", "success"]);
    }

    #[test]
    fn cleanup_cannot_hide_an_uncaught_error_and_disabled_catch_is_empty() {
        let steps = json!([{"kind":"try","id":"g","body":[action("bad","fail",json!({}))],
            "catch":[{"id":"skip","kind":"return","disabled":true}],
            "finally":[{"id":"finish","kind":"return","value":42}]}]);
        let mut fail = entry("fail", |_| panic!());
        fail.invoke = Arc::new(|_, _| Err("计算失败".into()));
        let cleaned = Cell::new(false);
        let err = Engine::new(&steps, vec![fail])
            .unwrap()
            .run(|e| {
                if e["nodeId"] == "finish" {
                    cleaned.set(true);
                }
                true
            })
            .unwrap_err();
        assert_eq!(err, "计算失败");
        assert!(cleaned.get());
    }

    #[test]
    fn cleanup_runs_on_loop_jumps_and_keeps_macro_writes() {
        let mut driver = controller(|ctx| {
            let n = ctx["state"].as_u64().unwrap_or_default();
            assert!(n < 2);
            json!({"op":"run","branch":"body","state":n+1})
        });
        driver.spec["flow"]["loop"] = json!(true);
        let body = json!([{"kind":"try","id":"g","body":[
            {"id":"add","kind":"variable","scope":"macro","name":"n","op":"add","value":1},
            {"id":"choose","kind":"if","left":"宏.n","op":"eq","right":1,
            "then":[{"id":"next","kind":"continue"}],"else":[{"id":"exit","kind":"break"}]}],
            "catch":[],"finally":[{"id":"cleanup","kind":"variable","scope":"macro","name":"cleaned","op":"add","value":1}]}]);
        let (vars, _) = Engine::new(&json!([flow_node("loop", body)]), vec![driver])
            .unwrap()
            .execute(|_| true)
            .unwrap();
        assert_eq!(*vars["宏.cleaned"], 2);
        assert_eq!(*vars["宏.n"], 2);
    }

    #[test]
    fn policies_and_catch_bindings_are_checked_before_execution() {
        for policy in [
            json!({"retries":101}),
            json!({"delayMs":86400001}),
            json!({"timeoutMs":-1}),
            json!({"drafts":{"retries":"1.2"}}),
            json!({"requireMatch":true}),
        ] {
            let mut tool = action("test", "edit", json!({}));
            tool["failure"] = policy;
            assert!(Engine::new(&json!([tool]), vec![entry("edit", |_| panic!())]).is_err());
        }
        let read = json!({"id":"read","kind":"return","value":{"$var":"错误.message"}});
        for key in ["body", "catch", "finally"] {
            let mut node = json!({"id":"block","kind":"try","body":[],"catch":[],"finally":[]});
            node[key] = json!([read]);
            assert_eq!(Engine::new(&json!([node]), vec![]).is_ok(), key == "catch");
        }
    }

    #[test]
    fn jump_targets_come_from_the_live_catalog_only() {
        for kind in ["break", "continue"] {
            let jump = json!({"id":"jump","kind":kind});
            let mut forged = flow_node("f", json!([jump]));
            forged["isLoop"] = json!(true);
            for node in [jump, forged] {
                let steps = json!([action("first", "edit", json!({})), node]);
                let err = Engine::new(
                    &steps,
                    vec![entry("edit", |_| panic!()), controller(|_| panic!())],
                )
                .err()
                .unwrap();
                assert!(err.contains("循环内部"), "{err}");
            }
        }
        let returned = Engine::new(
            &json!([{"kind":"break","id":"skip","disabled":true},
            {"kind":"return","id":"done"}]),
            vec![],
        )
        .unwrap()
        .run(|_| true)
        .unwrap();
        assert_eq!(returned, Some(Value::Null));
    }

    #[test]
    fn jumps_cross_ordinary_flows_and_skip_their_feedback() {
        let mut inner = flow_node(
            "nested",
            json!([
                {"id":"inc","kind":"variable","scope":"macro","name":"n","op":"add","value":1},
                {"id":"test","kind":"if","left":"宏.n","op":"eq","right":1,
                    "then":[{"id":"next","kind":"continue"}],"else":[{"id":"exit","kind":"break"}]}
            ]),
        );
        inner["rawName"] = json!("branch");
        inner["feedback"] = json!({"body":"never"});
        let mut branch = controller(|ctx| {
            assert_eq!(ctx["state"], Value::Null);
            json!({"op":"run","branch":"body","state":true})
        });
        branch.spec["rawName"] = json!("branch");
        let mut outer = flow_node("loop", json!([inner, action("skipped", "bad", json!({}))]));
        outer["saveAs"] = json!("output");
        outer["feedback"] = json!({"body":"共享.missing"});
        let mut driver = controller(|ctx| {
            if !ctx["state"].is_null() {
                assert_eq!(ctx, json!({"state":1,"previous":"body","result":null}));
            }
            json!({"op":"run","branch":"body","state":ctx["state"].as_u64().unwrap_or(0)+1})
        });
        driver.spec["flow"]["loop"] = json!(true);
        let (vars, returned) = Engine::new(
            &json!([outer]),
            vec![driver, branch, entry("bad", |_| panic!())],
        )
        .unwrap()
        .execute(|_| true)
        .unwrap();
        assert_eq!(*vars["宏.n"], 2);
        assert!(returned.is_none());
        assert!(vars["output"].is_null());
    }

    #[test]
    fn return_resolves_typed_values_before_leaving_the_branch() {
        let mut read = action("read", "get", json!({}));
        read["saveAs"] = json!("record");
        let node = flow_node(
            "flow",
            json!([
                {"id":"init","kind":"variable","scope":"local","name":"n","op":"set","value":42},
                {"id":"test","kind":"if","left":"局部.n","op":"eq","right":0,
                    "then":[{"id":"empty","kind":"return"}],"else":[read]},
                {"id":"done","kind":"return","value":[{"$var":"局部.n"},{"$var":"record.ok"},{"$var":"共享.data"}]}
            ]),
        );
        let driver = controller(|_| json!({"op":"run","branch":"body"}));
        let engine = Engine::new(
            &json!([node, action("skipped", "bad", json!({}))]),
            vec![
                driver,
                entry("get", |_| json!({"ok":true})),
                entry("bad", |_| panic!()),
            ],
        )
        .unwrap();
        engine
            .shared
            .handle(&json!({"op":"set","name":"data","value":{"a":1}}))
            .unwrap();
        let returned = engine.run(|_| true).unwrap();
        assert_eq!(returned, Some(json!([42,true,{"a":1}])));
    }

    fn probing_flow(body: Value) -> Value {
        let mut node = flow_node("flow", body);
        node["probe"] = action("probe", "detect", json!({}));
        node["itemAs"] = json!("item");
        node["saveAs"] = json!("saved");
        node
    }

    fn probing_controller() -> Entry {
        let mut driver = controller(|ctx| {
            assert_eq!(ctx.as_object().unwrap().len(), 5);
            assert!(ctx["elapsedMs"].is_u64());
            assert!(ctx["state"].is_null() && ctx["result"].is_null());
            if ctx["previous"] == "body" {
                assert!(ctx["matched"].is_null());
                json!({"op":"done","useSample":true})
            } else if ctx["matched"].is_null() {
                json!({"op":"check"})
            } else {
                assert_eq!(ctx["matched"], true);
                json!({"op":"run","branch":"body","useSample":true})
            }
        });
        driver.spec["flow"]["probe"] = json!(true);
        driver
    }

    fn probe_entry(sample: Value) -> Entry {
        let mut e = entry("detect", move |_| sample.clone());
        e.spec["readOnly"] = json!(true);
        e.spec["macro"] = json!({"macro":true,"trigger":{"mode":"poll"},
            "condition":{"field":"matches.0.present","equals":true}});
        e
    }

    #[test]
    fn flow_sees_only_the_condition_and_local_steps_can_read_the_sample() {
        let read = action("read", "read", json!({"x":{"$var":"item.x"}}));
        let steps = json!([probing_flow(json!([read]))]);
        let record = entry("read", |args| {
            assert_eq!(args["x"], 17);
            json!({})
        });
        let sample = json!({"matches":[{"present":true}],"x":17,"private":"local only"});
        let engine = Engine::new(
            &steps,
            vec![record, probing_controller(), probe_entry(sample.clone())],
        )
        .unwrap();
        let (vars, _) = engine.execute(|_| true).unwrap();
        assert_eq!(lookup(&vars, "saved").unwrap(), &sample);
        assert!(!vars.contains_key("item"));
    }

    #[test]
    fn flow_rejects_sample_use_before_check_as_a_controller_failure() {
        let steps = json!([{"id":"guard","kind":"try","body":[probing_flow(json!([]))],
            "catch":[{"kind":"return","id":"caught","value":{"$var":"错误"}}],
            "finally":[{"kind":"variable","id":"clean","scope":"macro","name":"cleaned","op":"set","value":true}]}]);
        for op in ["run", "done"] {
            for read_only in [true, false] {
                let mut driver = controller(move |_| {
                    if op == "run" {
                        json!({"op":"run","branch":"body","useSample":true})
                    } else {
                        json!({"op":"done","useSample":true})
                    }
                });
                driver.spec["flow"]["probe"] = json!(true);
                driver.spec["readOnly"] = json!(read_only);
                let states = RefCell::new(vec![]);
                let (vars, failure) = Engine::new(&steps, vec![driver, probe_entry(Value::Null)])
                    .unwrap()
                    .execute(|event| {
                        if event["nodeId"] == "flow" {
                            states.borrow_mut().push(event["step"]["state"].clone());
                        }
                        true
                    })
                    .unwrap();
                assert_eq!(states.into_inner(), ["running", "error"]);
                assert_eq!(vars["宏.cleaned"].as_ref(), &json!(true));
                let effect = if read_only { "none" } else { "unknown" };
                assert_eq!(
                    failure,
                    Some(json!({"message":"流程尚未取得检测结果。","nodeId":"flow",
                        "attempts":1,"timeout":false,"effect":effect}))
                );
            }
        }
    }

    #[test]
    fn condition_flows_require_a_valid_probe_and_never_treat_errors_as_misses() {
        let node = probing_flow(json!([]));
        for (key, value) in [
            ("readOnly", json!(false)),
            ("blocked", json!(true)),
            ("macro", json!({"macro":true})),
            ("macroDefinition", json!("changed")),
        ] {
            let mut entry = probe_entry(Value::Null);
            entry.spec[key] = value;
            let tools = vec![probing_controller(), entry];
            assert!(
                Engine::with_parameters(&json!([node]), tools, None, "")
                    .is_err_and(|fault| fault.is_fatal())
            );
        }
        for sample in [json!({}), json!({"matches":[{"present":0}]})] {
            let engine = Engine::new(
                &json!([node]),
                vec![probing_controller(), probe_entry(sample)],
            )
            .unwrap();
            assert!(
                engine
                    .run(|_| true)
                    .unwrap_err()
                    .contains("matches.0.present")
            );
        }
        let ordinary = controller(|_| json!({"op":"check"}));
        assert!(
            Engine::new(&json!([flow_node("f", json!([]))]), vec![ordinary])
                .unwrap()
                .run(|_| true)
                .is_err()
        );
        assert!(
            Engine::new(
                &json!([flow_node("f", json!([]))]),
                vec![probing_controller()]
            )
            .is_err()
        );
        assert!(
            Engine::new(
                &json!([node]),
                vec![controller(|_| panic!()), probe_entry(Value::Null)]
            )
            .is_err()
        );
    }

    #[test]
    fn nested_flows_have_private_turns_and_report_only_selected_feedback() {
        let mut record = action(
            "record",
            "record",
            json!({"outer":{"$var":"i"},"inner":{"$var":"j"}}),
        );
        record["saveAs"] = json!("private");
        let mut inner = flow_node("inner", json!([record]));
        inner["itemAs"] = json!("j");
        inner["saveAs"] = json!("inner_result");
        inner["feedback"] = json!({"body":"private.value"});
        let mut outer = flow_node("outer", json!([inner]));
        outer["itemAs"] = json!("i");
        outer["saveAs"] = json!("total");
        let visits = Arc::new(AtomicUsize::new(0));
        let tally = visits.clone();
        let record = entry("record", move |args| {
            let index = tally.fetch_add(1, Ordering::SeqCst);
            assert_eq!(args["outer"], index / 2 + 1);
            assert_eq!(args["inner"], index % 2 + 1);
            json!({"value":42,"other":"local"})
        });
        let decide = controller(|ctx| {
            let n = ctx["state"].as_u64().unwrap_or(0);
            assert!(ctx["result"].is_null() || ctx["result"] == 42);
            if n < 2 {
                json!({"op":"run","branch":"body","value":n+1,"state":n+1})
            } else {
                json!({"op":"done","value":n})
            }
        });
        let (vars, _) = Engine::new(&json!([outer]), vec![record, decide])
            .unwrap()
            .execute(|_| true)
            .unwrap();
        assert_eq!(visits.load(Ordering::SeqCst), 4);
        assert_eq!(vars.len(), 1);
        assert_eq!(lookup(&vars, "total").unwrap(), 2);
    }

    #[test]
    fn flow_preflight_rejects_forged_calls_and_inaccessible_results() {
        let make = || flow_node("f", json!([]));
        for (key, value) in [
            ("kind", json!("tool")),
            ("definition", Value::Null),
            ("definition", json!("old")),
            ("args", json!({"_flow":{"state":1}})),
            ("feedback", json!({"body":"unknown"})),
            ("branches", json!({"body":[],"other":[]})),
            (
                "branches",
                json!({"body":[action("x","missing",json!({}))]}),
            ),
        ] {
            let mut node = make();
            node[key] = value;
            assert!(
                Engine::new(&json!([node]), vec![controller(|_| panic!())]).is_err(),
                "{key}"
            );
        }
        let mut node = make();
        node["itemAs"] = json!("local");
        let read = action("read", "read", json!({"x":{"$var":"local"}}));
        assert!(
            Engine::new(
                &json!([node, read]),
                vec![controller(|_| panic!()), entry("read", |_| panic!())]
            )
            .is_err()
        );
    }

    #[test]
    fn wait_resumes_with_state_and_invalid_commands_stop() {
        let steps = json!([flow_node("f", json!([]))]);
        let decide = controller(|ctx| {
            if ctx["state"].is_null() {
                json!({"op":"wait","milliseconds":1,"state":"ready"})
            } else {
                assert_eq!(ctx, json!({"state":"ready","previous":null,"result":null}));
                json!({"op":"done"})
            }
        });
        Engine::new(&steps, vec![decide])
            .unwrap()
            .run(|_| true)
            .unwrap();
        for reply in [
            json!({"op":"wait","milliseconds":0}),
            json!({"op":"run","branch":"other"}),
            json!({"op":"call","tool":"run_command"}),
        ] {
            let entry = controller(move |_| reply.clone());
            assert!(
                Engine::new(&steps, vec![entry])
                    .unwrap()
                    .run(|_| true)
                    .is_err()
            );
        }
    }

    #[test]
    fn only_declared_read_only_authorized_detectors_are_sampled() {
        let node = action("t", "detect", json!({}));
        let probe = Probe::Edge { rising: true };
        let detector = |value: Value| {
            let mut e = entry("detect", move |_| value.clone());
            e.spec["readOnly"] = json!(true);
            e.spec["macro"] = json!({"macro":true,"trigger":{"mode":"poll"},"condition":{"field":"found","equals":true}});
            e
        };
        let run = |value| {
            Detector::new(&node, vec![detector(value)], probe, None)
                .unwrap()
                .sample(Arc::default())
        };
        assert_eq!(run(json!({"found":true})), Ok(Reading::Condition(true)));
        assert_eq!(run(json!({"found":false})), Ok(Reading::Condition(false)));
        assert!(run(json!({"found":"false"})).is_err());
        assert!(run(json!({})).is_err());
        for (field, value) in [
            ("readOnly", json!(false)),
            ("approval", json!(true)),
            ("macro", json!({"macro":true})),
            ("blocked", json!(true)),
            ("macroDefinition", json!("v2:changed")),
        ] {
            let mut e = detector(json!({}));
            e.spec[field] = value;
            assert!(Detector::new(&node, vec![e], probe, None).is_err());
        }
        let mut invalid = node.clone();
        invalid["kind"] = json!("if");
        assert!(Detector::new(&invalid, vec![], probe, None).is_err());
        let mut bound = node;
        bound["args"] = json!({"path":{"$var":"earlier"}});
        assert!(Detector::new(&bound, vec![detector(json!({}))], probe, None).is_err());
    }

    fn event_tool(expected: &'static str, reply: Value) -> Entry {
        let mut e = entry("events", move |args| {
            assert_eq!(json!(args), json!({"cursor":expected,"topic":"demo"}));
            reply.clone()
        });
        e.spec["macro"] = json!({"macro":true,"macroOnly":true,"trigger":{"mode":"event"}});
        e.spec["readOnly"] = json!(true);
        e.spec["localOnly"] = json!(true);
        e.spec["connection"] = json!(1);
        e.spec["grantId"] = json!("approved");
        e.spec["parameters"] = json!({"type":"object","additionalProperties":false,
            "properties":{"cursor":{"type":"string"},"topic":{"type":"string"}},
            "required":["cursor","topic"]});
        e
    }

    #[test]
    fn event_sources_cannot_be_run_as_steps_with_a_forged_cursor() {
        let forged = action("t", "events", json!({"topic":"demo","cursor":"forged"}));
        let e = event_tool("forged", json!({"cursor":"next","fired":true}));
        assert!(Engine::new(&json!([forged]), vec![e]).is_err());
    }

    #[test]
    fn event_cursor_is_opaque_and_scoped_to_one_connection_and_grant() {
        let node = action("t", "events", json!({"topic":"demo"}));
        let reply = json!({"cursor":"a/1","fired":true,"args":{"topic":"ignored"},"steps":[{}]});
        let detector = Detector::new(
            &node,
            vec![event_tool("", reply.clone())],
            Probe::Event,
            None,
        )
        .unwrap();
        let source = detector.source.clone();
        let first = detector.sample(Arc::default()).unwrap();
        assert_eq!(
            first,
            Reading::Event {
                cursor: "a/1".into(),
                fired: true
            }
        );
        let baseline = (source, first);
        for (field, value, expected) in [
            ("connection", json!(1), "a/1"),
            ("connection", json!(2), ""),
            ("grantId", json!("reapproved"), ""),
        ] {
            let mut e = event_tool(expected, reply.clone());
            e.spec[field] = value;
            let detector = Detector::new(&node, vec![e], Probe::Event, Some(&baseline)).unwrap();
            assert_eq!(detector.sample(Arc::default()).unwrap(), baseline.1);
        }
        assert_eq!(node["args"], json!({"topic":"demo"}));
    }

    #[test]
    fn event_probe_rejects_unsafe_tools_bindings_and_malformed_responses() {
        let node = action("t", "events", json!({"topic":"demo"}));
        let tool = || event_tool("", json!({"cursor":"x","fired":false}));
        for (field, value) in [
            ("readOnly", json!(false)),
            ("localOnly", json!(false)),
            ("approval", json!(true)),
            ("blocked", json!(true)),
            ("confirm", json!("question")),
            ("macroDefinition", json!("changed")),
            ("macro", json!({"macro":true,"trigger":{"mode":"poll"}})),
            ("macro", json!({"trigger":{"mode":"event"}})),
            ("flow", json!({})),
        ] {
            let mut e = tool();
            e.spec[field] = value;
            assert!(
                Detector::new(&node, vec![e], Probe::Event, None).is_err(),
                "{field}"
            );
        }
        let mut e = tool();
        e.spec["parameters"]["properties"]["cursor"]["type"] = json!("integer");
        assert!(Detector::new(&node, vec![e], Probe::Event, None).is_err());
        for args in [
            json!({"topic":"demo","cursor":""}),
            json!({"topic":{"$var":"共享.路径"}}),
            json!({}),
        ] {
            let forged = action("t", "events", args);
            assert!(Detector::new(&forged, vec![tool()], Probe::Event, None).is_err());
        }
        for reply in [
            json!({"text":"{\"cursor\":\"x\",\"fired\":true}"}),
            json!({"cursor":"","fired":true}),
            json!({"cursor":"字".repeat(1366),"fired":true}),
            json!({"cursor":42,"fired":true}),
            json!({"cursor":"x","fired":"true"}),
            json!({"cursor":"x"}),
        ] {
            let detector =
                Detector::new(&node, vec![event_tool("", reply)], Probe::Event, None).unwrap();
            assert!(detector.sample(Arc::default()).is_err());
        }
    }

    #[test]
    fn returned_branches_keep_common_outputs_for_dormant_steps_only() {
        let branch = |id: &str, value: i32| {
            json!([
                {"kind":"variable","id":id,"scope":"local","name":"x","op":"set","value":value,"saveAs":"R"},
                {"kind":"return","id":format!("{id}-end"),"value":value}
            ])
        };
        let mut steps = json!([
            {"kind":"if","id":"fork","left":"宏.flag","op":"missing","right":null,
                "then":branch("a",1),"else":branch("b",2)},
            {"kind":"return","id":"fallback","value":{"$var":"R"}}
        ]);
        let result = Engine::new(&steps, vec![]).unwrap().run(|_| true).unwrap();
        assert_eq!(result, Some(json!(1)));
        steps[1]["value"] = json!({"$var":"局部.x"});
        assert!(Engine::new(&steps, vec![]).is_err());
        steps[1]["value"] = json!({"$var":"R"});
        steps[0]["else"][0]["saveAs"] = json!("S");
        assert!(Engine::new(&steps, vec![]).is_err());
        // A nested fork that always returns cannot supply a reachable sibling.
        steps[0]["else"][0]["saveAs"] = json!("R");
        let fork = Engine::with_parameters(&json!([steps[0]]), vec![], None, "missing").unwrap();
        assert_eq!(fork.nodes.len(), 1);
        let outer = json!([
            {"kind":"if","id":"outer","left":"宏.flag","op":"exists","right":null,
                "then":[steps[0]],"else":[]},
            steps[1]
        ]);
        assert!(Engine::new(&outer, vec![]).is_err());
    }

    #[test]
    fn variables_are_typed_and_only_the_selected_branch_executes() {
        for found in [true, false] {
            let search = entry(
                "find",
                move |_| json!({"found":found,"matches":[{"x":27}],"meta":{"$var":"do.not.evaluate"}}),
            );
            let mut click = entry("click", |args| {
                assert_eq!(args["x"], 27);
                assert_eq!(args["data"][0], json!({"$var":"do.not.evaluate"}));
                json!({"ok":true})
            });
            click.spec["parameters"]["properties"] = json!({"x":{"type":"integer"}});
            let fail = entry("missing", |_| json!({"text":"未命中"}));
            let mut first = action("a", "find", json!({}));
            first["saveAs"] = json!("结果");
            let steps = json!([first,{"id":"b","kind":"if","left":"结果.found","op":"eq","right":true,
                "then":[action("c","click",json!({"x":{"$var":"结果.matches.0.x"},"data":[{"$var":"结果.meta"}]}))],
                "else":[action("d","missing",json!({}))]}]);
            let seen = RefCell::new(vec![]);
            Engine::new(&steps, vec![search, click, fail])
                .unwrap()
                .run(|event| {
                    if event["step"]["state"] == "success" {
                        seen.borrow_mut()
                            .push(event["nodeId"].as_str().unwrap().to_owned());
                    }
                    true
                })
                .unwrap();
            assert_eq!(seen.into_inner(), ["a", "b", if found { "c" } else { "d" }]);
        }
    }

    #[test]
    fn only_foreground_macro_input_can_omit_the_window() {
        let mut input = entry("press_key", |_| panic!("unexpected input"));
        input.spec["plugin"] = json!("rmt-input");
        input.spec["group"] = json!("input");
        input.spec["parameters"] = json!({
            "properties":{"window_id":{"type":"string"},"key":{"type":"string"},
                "mode":{"type":"string","default":"foreground","enum":["foreground","background"]}},
            "required":["key","window_id"],"additionalProperties":false
        });
        let press = |args| {
            let mut node = action("key", "press_key", args);
            node["plugin"] = json!("rmt-input");
            node
        };
        let compile = |args, tool| Engine::new(&json!([press(args)]), vec![tool]);
        let simple = json!({"key":"A"});
        assert!(compile(simple.clone(), input.clone()).is_ok());
        assert!(compile(json!({"key":"A","mode":"foreground"}), input.clone()).is_ok());
        assert!(compile(json!({"key":"A","mode":"background"}), input.clone()).is_err());
        assert!(compile(json!({"mode":"foreground"}), input.clone()).is_err());
        // A named target still requires list_windows. Direct MCP calls still require an ID.
        assert!(
            compile(
                json!({"key":"A","window_id":{"$window":"Title"}}),
                input.clone()
            )
            .is_err()
        );
        assert!(
            crate::tool_executor::tools::prepare(&input, &simple.to_string(), &HashMap::new())
                .is_err()
        );
        let mut other = input.clone();
        other.spec["group"] = json!("external");
        assert!(compile(simple.clone(), other).is_err());
        let mut default_background = input.clone();
        default_background.spec["parameters"]["properties"]["mode"]["default"] =
            json!("background");
        assert!(compile(simple, default_background).is_err());

        let mut seed = action("before", "read", json!({}));
        seed["saveAs"] = json!("data");
        let read = entry("read", |_| json!({"mode":"background"}));
        let steps = json!([seed, press(json!({"key":"A","mode":{"$var":"data.mode"}}))]);
        let result = Engine::new(&steps, vec![read, input])
            .unwrap()
            .run(|_| true);
        assert_eq!(result.unwrap_err(), "后台输入需要指定目标窗口。");
    }

    #[test]
    fn preflight_rejects_stale_or_unauthorized_dependencies_and_invalid_drafts() {
        let valid = action("x", "work", json!({}));
        let tool = entry("work", |_| panic!("must not execute during preflight"));
        for (key, value) in [
            ("plugin", json!("other")),
            ("server", json!("other")),
            ("definition", json!("old")),
            ("drafts", json!({"nested":"{"})),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            let mut seed = action("before", "work", json!({}));
            seed["saveAs"] = json!("x");
            let mut steps = json!([seed,{"id":"cond","kind":"if","left":"x","op":"eq","right":1,"then":[bad],"else":[]}]);
            assert!(Engine::new(&steps, vec![tool.clone()]).is_err());
            steps[1]["then"][0]["disabled"] = json!(true);
            assert!(Engine::new(&steps, vec![tool.clone()]).is_ok());
        }
        for (key, value) in [
            ("group", json!("skill")),
            ("group", json!("conversation")),
            ("blocked", json!(true)),
            ("parameters", json!({"required":["key"]})),
        ] {
            let mut bad = tool.clone();
            bad.spec[key] = value;
            assert!(Engine::new(&json!([valid]), vec![bad]).is_err());
        }
    }

    #[test]
    fn an_invalid_binding_stops_before_invocation() {
        for path in ["data.missing", "data.text"] {
            let first = entry("read", |_| json!({"text":"27"}));
            let mut second = entry("write", |_| panic!("missing or wrongly typed value"));
            second.spec["parameters"]["properties"] = json!({"x":{"type":"integer"}});
            let mut read = action("1", "read", json!({}));
            read["saveAs"] = json!("data");
            let steps = json!([read, action("2", "write", json!({"x":{"$var":path}}))]);
            let error = Cell::new(false);
            assert!(
                Engine::new(&steps, vec![first, second])
                    .unwrap()
                    .run(|event| {
                        if event["step"]["state"] == "error" {
                            assert_eq!(event["nodeId"], "2");
                            error.set(true);
                        }
                        true
                    })
                    .is_err()
            );
            assert!(error.get());
        }
    }

    #[test]
    fn focus_steps_resolve_new_windows_without_replaying_previous_actions() {
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let mut listing = entry("list_windows", move |_| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let title = ["表单", "提交结果", "表单"][n];
            json!({"windows":[{"title":title,"window_id":format!("id-{n}")}],"truncated":false})
        });
        listing.spec["group"] = json!("desktop");
        let seen = Arc::new(AtomicUsize::new(0));
        let hits = seen.clone();
        let mut focus = entry("focus_window", move |args| {
            let n = hits.fetch_add(1, Ordering::SeqCst);
            assert_eq!(args["window_id"], format!("id-{n}"));
            json!({"focused":true})
        });
        focus.spec["group"] = json!("desktop");
        focus.spec["parameters"] =
            json!({"properties":{"window_id":{"type":"string"}},"required":["window_id"]});
        let steps = json!([
            action("1", "focus_window", json!({"window_id":{"$window":"表单"}})),
            action(
                "2",
                "focus_window",
                json!({"window_id":{"$window":"提交结果"}})
            ),
            action("3", "focus_window", json!({"window_id":{"$window":"表单"}}))
        ]);
        Engine::new(&steps, vec![listing, focus])
            .unwrap()
            .run(|_| true)
            .unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert_eq!(seen.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn missing_window_dependency_after_binding_cannot_be_retried_or_ignored() {
        let mut read = entry("list_controls", |_| panic!("missing window dependency"));
        read.spec["group"] = json!("uia");
        read.spec["parameters"] = json!({"properties":{"window_id":{"type":"string"}}});
        let mut step = action(
            "read",
            "list_controls",
            json!({"window_id":{"$var":"宏.窗口"}}),
        );
        step["failure"] = json!({"retries":1,"delayMs":0,"ignore":true});
        let steps = json!([
            {"kind":"variable","id":"bind","scope":"macro","op":"set","name":"窗口","value":{"$window":"目标"}},
            step
        ]);
        let error = Engine::new(&steps, vec![read])
            .unwrap()
            .run(|event| {
                assert!(!matches!(
                    event["step"]["name"].as_str(),
                    Some("retry" | "ignore")
                ));
                true
            })
            .unwrap_err();
        assert!(error.contains("列出窗口"), "{error}");
    }

    #[test]
    fn bound_window_selectors_require_an_allowed_tool_and_window_list() {
        let library = json!({"items":[{"id":"m","kind":"macro",
            "action":{"enabled":true,"inputs":[{"name":"窗口","type":"window","required":true}]},
            "steps":[action("read","list_controls",json!({"window_id":{"$var":"参数.窗口"}}))]
        }]});
        let start = |entries| {
            Engine::from_target(
                &library,
                "m",
                entries,
                Some(json!({"窗口":{"$window":"目标"}})),
            )
            .unwrap()
            .run(|_| true)
        };
        let read = |group: &str| {
            let mut tool = entry("list_controls", |args| {
                assert_eq!(args["window_id"], "id-1");
                json!({})
            });
            tool.spec["group"] = json!(group);
            tool.spec["parameters"] = json!({"properties":{"window_id":{"type":"string"}}});
            tool
        };
        let listing = |blocked: bool, expected: bool| {
            let mut tool = entry("list_windows", move |_| {
                assert!(expected);
                json!({"windows":[{"title":"目标","window_id":"id-1"}]})
            });
            tool.spec["group"] = json!("desktop");
            tool.spec["blocked"] = json!(blocked);
            tool
        };
        start(vec![read("uia"), listing(false, true)]).unwrap();
        assert!(
            start(vec![read("external"), listing(false, false)])
                .unwrap_err()
                .contains("窗口条件")
        );
        assert!(
            start(vec![read("uia"), listing(true, false)])
                .unwrap_err()
                .contains("授权")
        );
    }

    #[test]
    fn combined_window_selectors_refresh_and_abort_before_ambiguous_input() {
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let mut listing = entry("list_windows", move |_| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            let mut rows = vec![
                json!({"title":format!("文档 {n}"),"process":"Editor.exe","class":"Main","window_id":format!("id-{n}")}),
                json!({"title":"文档 0","process":"Other.exe","class":"Main","window_id":"other"}),
            ];
            if n == 2 {
                rows.push(json!({"title":"文档 3","process":"Editor.exe","class":"Main","window_id":"duplicate"}));
            }
            json!({"windows":rows,"truncated":false})
        });
        listing.spec["group"] = json!("desktop");
        let seen = Arc::new(AtomicUsize::new(0));
        let hits = seen.clone();
        let mut tool = entry("get_window_info", move |args| {
            let n = hits.fetch_add(1, Ordering::SeqCst);
            assert_eq!(args["window_id"], format!("id-{n}"));
            json!({})
        });
        tool.spec["group"] = json!("desktop");
        tool.spec["parameters"] = json!({"properties":{"window_id":{"type":"string"}}});
        let args = json!({"window_id":{"$window":{"titleContains":"文档","class":"Main","process":"editor.exe"}}});
        let steps = json!([
            action("a", "get_window_info", args.clone()),
            action("b", "get_window_info", args.clone()),
            action("c", "get_window_info", args)
        ]);
        let message = Engine::new(&steps, vec![listing, tool])
            .unwrap()
            .run(|_| true)
            .unwrap_err();
        assert!(message.contains("多个"), "{message}");
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn exact_titles_refresh_on_a_read_miss_and_before_writes_even_without_hints() {
        let calls = Arc::new(AtomicUsize::new(0));
        let lists = calls.clone();
        let mut listing = entry("list_windows", move |_| {
            let n = lists.fetch_add(1, Ordering::SeqCst);
            let mut rows = vec![json!({"title":"起点","window_id":"initial"})];
            if n >= 1 {
                rows.push(json!({"title":"新窗口","window_id":format!("new-{n}")}));
            }
            if n >= 3 {
                rows.push(json!({"title":"新窗口","window_id":"other"}));
            }
            json!({"windows":rows,"truncated":false})
        });
        listing.spec["group"] = json!("desktop");
        let mut read = entry("get_window_info", |args| {
            assert!(matches!(
                args["window_id"].as_str(),
                Some("initial" | "new-1")
            ));
            json!({})
        });
        read.spec["readOnly"] = json!(true);
        let writes = Arc::new(AtomicUsize::new(0));
        let seen = writes.clone();
        let mut write = entry("maximize_window", |_| unreachable!());
        write.invoke = Arc::new(move |args, dispatch| {
            assert_eq!(args["window_id"], "new-2");
            assert_eq!(dispatch.selector, Some(&json!("新窗口")));
            assert_eq!(args.len(), 1);
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(json!({}))
        });
        for tool in [&mut read, &mut write] {
            tool.spec["group"] = json!("desktop");
            tool.spec["parameters"]["properties"] = json!({"window_id":{"type":"string"}});
        }
        let target = json!({"window_id":{"$window":"新窗口"}});
        let steps = json!([
            action(
                "a",
                "get_window_info",
                json!({"window_id":{"$window":"起点"}})
            ),
            action("b", "get_window_info", target.clone()),
            action("c", "maximize_window", target.clone()),
            action("d", "maximize_window", target)
        ]);
        let error = Engine::new(&steps, vec![listing, read, write])
            .unwrap()
            .run(|_| true)
            .unwrap_err();
        assert!(error.contains("多个"), "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_catalog_hint_expires_the_window_list_only_for_the_next_selection() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let mut listing = entry("list_windows", move |_| {
            let n = count.fetch_add(1, Ordering::SeqCst);
            json!({"windows":[{"title":"表单","window_id":format!("id-{n}")}],"truncated":false})
        });
        listing.spec["group"] = json!("desktop");
        let mut resize = entry("maximize_window", |args| {
            assert_eq!(args["window_id"], "id-0");
            json!({})
        });
        resize.spec["macro"] = json!({"refreshWindows":true});
        let mut read = entry("get_window_info", |args| {
            assert_eq!(args["window_id"], "id-1");
            json!({})
        });
        read.spec["readOnly"] = json!(true);
        for tool in [&mut resize, &mut read] {
            tool.spec["group"] = json!("desktop");
            tool.spec["parameters"]["properties"] = json!({"window_id":{"type":"string"}});
        }
        let args = json!({"window_id":{"$window":"表单"}});
        let steps = json!([
            action("a", "maximize_window", args.clone()),
            action("b", "get_window_info", args.clone()),
            action("c", "get_window_info", args)
        ]);
        Engine::new(&steps, vec![listing, resize, read])
            .unwrap()
            .run(|_| true)
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn read_only_exact_titles_can_reuse_the_list_and_must_be_unique() {
        let mut listing = entry("list_windows", |_| {
            json!({
                "windows":[{"title":"测试窗口","window_id":"id-1"}],"truncated":false
            })
        });
        listing.spec["group"] = json!("desktop");
        let mut pixel = entry("get_pixel_color", |args| {
            assert_eq!(args["window_id"], "id-1");
            json!({"x":1,"y":2,"color":"#012345"})
        });
        pixel.spec["group"] = json!("desktop");
        pixel.spec["readOnly"] = json!(true);
        pixel.spec["parameters"]["properties"] = json!({"window_id":{"type":"string"}});
        let mut control = entry("find_control", |args| {
            assert_eq!(args["window_id"], "id-1");
            assert_eq!(args["automation_id"], "save");
            json!({"found":true,"name":"保存"})
        });
        control.spec["group"] = json!("uia");
        control.spec["readOnly"] = json!(true);
        control.spec["parameters"] = json!({
            "properties":{"window_id":{"type":"string"},"automation_id":{"type":"string"}},
            "required":["window_id"]
        });
        let args = json!({"window_id":{"$window":"测试窗口"},"x":1,"y":2});
        let steps = json!([
            action("1", "get_pixel_color", args.clone()),
            action("2", "get_pixel_color", args),
            action(
                "3",
                "find_control",
                json!({"window_id":{"$window":"测试窗口"},"automation_id":"save"})
            )
        ]);
        let lists = Cell::new(0);
        Engine::new(&steps, vec![listing, pixel, control])
            .unwrap()
            .run(|event| {
                if event["step"]["name"] == "list_windows" && event["step"]["state"] == "success" {
                    assert!(event.get("windows").is_none());
                    assert!(event.get("result").is_none());
                    lists.set(lists.get() + 1);
                }
                true
            })
            .unwrap();
        assert_eq!(lists.get(), 1);
        for windows in [
            json!({"windows":[{"title":"测试窗口 A"}]}),
            json!({"windows":[{"title":"测试窗口"},{"title":"测试窗口"}]}),
            json!({"windows":[{"title":"测试窗口"}],"truncated":true}),
        ] {
            assert!(rmt_window::unique_id(&windows, &json!("测试窗口")).is_err());
        }
    }

    #[test]
    fn grants_are_local_to_a_run_and_no_model_round_limit_applies() {
        let executed = Arc::new(AtomicUsize::new(0));
        let count = executed.clone();
        let mut tool = entry("action", move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            json!({})
        });
        tool.spec["approval"] = json!(true);
        tool.remember = Some(Arc::new(|| panic!("must never grant persistently")));
        let steps = Value::Array(
            (0..30)
                .map(|i| action(&format!("n{i}"), "action", json!({})))
                .collect(),
        );
        for mode in ["session", "deny", "stop"] {
            let engine = Engine::new(&steps, vec![tool.clone()]).unwrap();
            let approval = engine.approval.clone();
            let cancelled = engine.cancelled.clone();
            let asked = Cell::new(0);
            let result = engine.run(|event| {
                if event["step"]["state"] == "approval" {
                    asked.set(asked.get() + 1);
                    let ticket = event["ticket"].as_str().unwrap();
                    assert_eq!(event["canSave"], false);
                    assert!(approval.decide(ticket, "always").is_err());
                    assert!(approval.decide(ticket, "chat-plugin").is_err());
                    if mode == "stop" {
                        cancelled.store(true, Ordering::Release);
                    } else {
                        approval.decide(ticket, mode).unwrap();
                    }
                }
                true
            });
            assert_eq!(asked.get(), 1);
            assert_eq!(result.is_ok(), mode == "session");
            assert_eq!(executed.load(Ordering::SeqCst), 30);
        }
    }
}
