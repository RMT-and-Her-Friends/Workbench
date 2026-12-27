//! Deterministic, local execution of a saved macro snapshot. A run owns its
//! variables, window list and temporary permissions. It never enters the chat loop.
use crate::{
    ai_tools,
    mcp::Entry,
    tool_executor::{Approval, Grants, Origin, Step, ToolSession},
};
mod calls;
mod debug;
mod failure;
mod flow;
mod marker;
mod repair;
mod target;
mod tasks;
mod variables;
pub mod worker;
pub use debug::Debugger;
use failure::{Fault, Policy};
use flow::Flow;
pub use repair::Repair;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicBool},
};
pub use variables::Shared;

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
        left: String,
        op: Comparison,
        right: Value,
        #[serde(default)]
        then: Vec<Node>,
        #[serde(default, rename = "else")]
        otherwise: Vec<Node>,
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

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Comparison {
    fn test(&self, left: &Value, right: &Value) -> Result<bool, String> {
        let order = match (left.as_i64(), right.as_i64(), left.as_u64(), right.as_u64()) {
            (Some(a), Some(b), _, _) => Some(a.cmp(&b)),
            (_, _, Some(a), Some(b)) => Some(a.cmp(&b)),
            _ => left
                .as_f64()
                .zip(right.as_f64())
                .and_then(|(a, b)| a.partial_cmp(&b)),
        };
        let equal = order.map_or(left == right, |o| o.is_eq());
        match self {
            Self::Eq => Ok(equal),
            Self::Ne => Ok(!equal),
            _ => {
                let order = order.ok_or("大小比较只支持数值，请检查两侧的数据类型。")?;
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
    pub tasks: Option<crate::macros::tasks::Context>,
    parameters: Option<Value>,
    nodes: Vec<Node>,
    children: calls::Children,
    entries: Arc<[Entry]>,
    list: Option<usize>,
    repair: Option<Arc<Repair>>,
}

impl Engine {
    pub fn new(steps: &Value, entries: Vec<Entry>) -> Result<Self, String> {
        Self::with_parameters(steps, entries, None, "")
    }
    fn with_parameters(
        steps: &Value,
        entries: Vec<Entry>,
        parameters: Option<Value>,
        output: &str,
    ) -> Result<Self, String> {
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
            tools: ToolSession::new(&self.approval, stop, grants, Origin::Macro),
            report,
            entries: &self.entries,
            list: self.list,
            seq: 0,
            windows: None,
            debugging: false,
            repair: self.repair.as_deref(),
            replacements: HashMap::new(),
            children: &self.children,
            tasks: self.tasks.as_ref(),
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
) -> Result<Vec<Node>, String> {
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

// A monitor is exactly one explicitly offered read-only tool. Use the same
// typed arguments, window resolution, permission checks and cancellation as a
// normal step, but never open an approval prompt from the sampling loop.
pub struct Detector {
    engine: Engine,
    condition: Condition,
    pub source: String,
}

impl Detector {
    pub fn new(node: &Value, entries: Vec<Entry>) -> Result<Self, String> {
        if node["kind"] != "tool"
            || !node["failure"].is_null()
            || node["definition"].as_str().is_none_or(str::is_empty)
        {
            return Err("请重新选择检测动作。".into());
        }
        let mut step = node.clone();
        step["saveAs"] = json!("sample");
        let engine = Engine::new(&json!([step]), entries)?;
        let Action::Tool(Call { slot, args, .. }) = &engine.nodes[0].action else {
            return Err("检测动作无效。".into());
        };
        let spec = &engine.entries[*slot].spec;
        let condition = Condition::from_spec(spec)?;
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
        Ok(Self {
            condition,
            source,
            engine,
        })
    }

    pub fn sample(mut self, cancelled: Arc<AtomicBool>) -> Result<bool, String> {
        self.engine.cancelled = cancelled;
        let (vars, _) = self.engine.execute(|_| true)?;
        self.condition.matches(lookup(&vars, "sample")?)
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
) -> Result<Option<&'a str>, String> {
    let Some(selector) = window_selector(args) else {
        return Ok(None);
    };
    if !matches!(
        spec["group"].as_str(),
        Some("input" | "desktop" | "vision" | "ocr" | "uia")
    ) || spec["parameters"]["properties"]["window_id"].is_null()
        || selector.as_str().is_none_or(|s| s.trim().is_empty())
    {
        let name = spec["rawName"].as_str().unwrap_or_default();
        return Err(format!("请检查动作 {name} 的窗口标题。"));
    }
    if list.is_none() {
        return Err("列出窗口工具不可用，请检查插件和工具授权。".into());
    }
    Ok(selector.as_str())
}

// A bound mode is checked again after variable substitution. Only the built-in
// input actions can use the active window in place of an explicit selector.
fn use_foreground(spec: &Value, args: &Map<String, Value>) -> Result<bool, String> {
    if spec["group"] != "input"
        || spec["plugin"] != "rmt-input"
        || spec["rawName"] == "screen_mouse"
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

// Type-check bound fields again after substitution. The service still owns
// full JSON Schema validation and any domain-specific constraints.
fn check_values(schema: &Value, args: &Map<String, Value>, unbound: bool) -> Result<(), String> {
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
            Some("integer") => value.is_i64() || value.is_u64(),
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
) -> Result<bool, String> {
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
            Action::If {
                left,
                right,
                then,
                otherwise,
                ..
            } => {
                check(left)?;
                bindings(right, &check)?;
                let mut primary = variables.clone();
                let mut alternate = variables.clone();
                let then_reaches = preflight(then, entries, list, ids, &mut primary, block)?;
                let else_reaches = preflight(otherwise, entries, list, ids, &mut alternate, block)?;
                // Only paths that reach the next step need to supply its inputs.
                match (then_reaches, else_reaches) {
                    (true, true) => primary.retain(|key| alternate.contains(key)),
                    (false, true) => primary = alternate,
                    (true, false) => {}
                    (false, false) => {
                        falls_through = false;
                        continue;
                    }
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
    ) -> Result<(), String> {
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
        let (index, entry) = candidates
            .next()
            .ok_or_else(|| format!("动作 {plugin} / {raw_name} 不可用，请检查插件和工具授权。"))?;
        let spec = &entry.spec;
        if candidates.next().is_some()
            || (is_flow && definition.as_deref().is_none_or(str::is_empty))
            || definition.as_ref().is_some_and(|d| {
                spec["definition"] != *d
                    && (args.contains_key("desktop") || spec["previousDefinition"] != *d)
            })
        {
            return Err(format!(
                "动作 {raw_name} 的定义已变化，请检查参数并重新选择。"
            ));
        }
        if !valid_variable(save_as) {
            return Err(format!(
                "动作 {raw_name} 的变量名不能包含点号、控制字符或首尾空格。"
            ));
        }
        let implicit = if is_flow {
            if args.contains_key("_flow") {
                return Err("请移除流程参数中的保留字段 _flow。".into());
            }
            Some("_flow")
        } else {
            use_foreground(spec, args)?.then_some("window_id")
        };
        ai_tools::check_fields(&spec["parameters"], args, implicit)
            .map_err(|_| format!("请检查动作 {raw_name} 的必填参数和参数名称。"))?;
        check_values(&spec["parameters"], args, true)
            .map_err(|message| format!("动作 {raw_name} 的{message}"))?;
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

fn select_window(list: &Value, title: &str) -> Result<Value, String> {
    if list["truncated"] == true {
        return Err("窗口列表已截断，无法确认标题唯一。请减少打开的窗口后重试。".into());
    }
    let mut matches = list["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["title"] == title);
    let window = matches
        .next()
        .ok_or_else(|| format!("找不到标题完全匹配「{title}」的窗口。"))?;
    if matches.next().is_some() {
        return Err(format!("存在多个标题为「{title}」的窗口，已停止操作。"));
    }
    Ok(window["window_id"].clone())
}

struct Run<'a> {
    tasks: Option<&'a crate::macros::tasks::Context>,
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
            Action::If {
                left,
                op,
                right,
                then,
                otherwise,
            } => {
                let mut value = right.clone();
                let mut arguments = None;
                let result = bindings(&mut value, &resolve).and_then(|()| {
                    let lhs = lookup(variables, left)?;
                    if debug.is_some() {
                        arguments = Some(debug::preview(&(lhs, op, &value)));
                    }
                    op.test(lhs, &value)
                });
                let matched = result == Ok(true);
                dispatch(node, StepData::Branch(result, arguments))?;
                node.clear_shared(variables);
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
                let value = dispatch(node, StepData::Tool(call.resolve(variables)))?;
                if !call.save_as.is_empty() {
                    variables.insert(call.save_as.clone(), Arc::new(value));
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
            .map(|frame| crate::trace::enter_macro(&frame.macro_id));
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
            return Ok(self.invoke_child(node, call, data)?);
        }
        let report = self.report;
        let stack = calls::stack_value(&self.stack);
        let arguments = if self.debugging {
            match (&node.action, &data) {
                (_, StepData::Spawn(Ok(args))) => Some(debug::preview(args)),
                (_, StepData::Task(Ok(id))) => Some(debug::preview(id)),
                (Action::If { .. }, StepData::Branch(_, args))
                | (Action::Variable(_), StepData::Variable(_, args)) => args.clone(),
                (Action::Flow(_), StepData::Tool(Ok(args))) => {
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
                let result = args.and_then(|args| {
                    tasks.spawn(
                        &call.macro_id,
                        args,
                        &call.save_as,
                        call.detached,
                        self.stop,
                    )
                });
                Ok(tasks::report(step, name, result, !call.save_as.is_empty())?)
            }
            (Action::Task(task), StepData::Task(id)) => Ok(task.run(self, id, &emit)?),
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
                Ok(action.report(self, data, &emit)?)
            }
            (Action::If { .. }, StepData::Branch(result, _)) => {
                self.seq += 1;
                let step = Step::new(self.seq, 1, "if", &emit);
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
            (Action::Flow(flow), StepData::Tool(args)) => flow.invoke(self, args, &emit),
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
        timeout_ms: u64,
        condition: Option<&Condition>,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        // A bound selector must pass exactly the same host checks as a
        // literal, before we even enumerate the available windows.
        let spec = &self.entries[call.slot].spec;
        let title = match &actual {
            Ok(args) => match checked_window(spec, args, self.list) {
                Ok(title) => title.map(str::to_owned),
                Err(error) => {
                    return self.call(call.slot, Err(error), None, timeout_ms, condition, emit);
                }
            },
            Err(_) => None,
        };
        // A recorded application switch may target a window opened by a
        // preceding action. Refresh before focusing, never retry an input.
        let switching = spec["group"] == "desktop" && spec["rawName"] == "focus_window";
        if title.is_some() && (self.windows.is_none() || switching) {
            self.call(
                self.list.ok_or("无法列出窗口。")?,
                Ok(Map::new()),
                None,
                timeout_ms,
                None,
                &|mut event| {
                    // Implicit resolution should not expose unrelated window names.
                    if let Some(object) = event.as_object_mut() {
                        object.remove("windows");
                        object.remove("result");
                    }
                    emit(event)
                },
            )?;
        }

        self.call(
            call.slot,
            actual,
            title.as_deref(),
            timeout_ms,
            condition,
            emit,
        )
    }

    fn arguments(
        &self,
        entry: &Entry,
        mut actual: Map<String, Value>,
        title: Option<&str>,
    ) -> Result<String, String> {
        if let Some(title) = title {
            let list = self.windows.as_ref().ok_or("无法读取窗口列表。")?;
            actual.insert("window_id".into(), select_window(list, title)?);
        } else if use_foreground(&entry.spec, &actual)? {
            actual.insert("window_id".into(), json!(self.tools.foreground_window()?));
        }
        check_values(&entry.spec["parameters"], &actual, false)?;
        serde_json::to_string(&actual).map_err(|_| "工具参数无效。".into())
    }

    fn call(
        &mut self,
        index: usize,
        args: Result<Map<String, Value>, String>,
        title: Option<&str>,
        timeout_ms: u64,
        condition: Option<&Condition>,
        report: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        self.seq += 1;
        let entry = &self.entries[index];
        let name = entry.spec["name"].as_str().ok_or("无效的工具。")?;
        let arguments = match args.and_then(|args| self.arguments(entry, args, title)) {
            Ok(value) => value,
            Err(message) => {
                Step::new(self.seq, 1, name, report).show("error", &message)?;
                return Err(message.into());
            }
        };
        let emit = |mut event: Value| {
            if self.debugging && entry.spec.get("flow").is_none() {
                event["step"]["arguments"] = json!(debug::clip(&arguments));
            }
            report(event)
        };
        let step = Step::new(self.seq, 1, name, &emit);
        let mut reply = self
            .tools
            .execute_checked(entry, &arguments, step, timeout_ms, |value| {
                if let Some(condition) = condition
                    && !condition.matches(value)?
                {
                    return Err("未命中匹配条件。".into());
                }
                Ok(())
            })
            .map_err(Fault::fatal)?;
        if reply["ok"] != true {
            // A repair cannot rebind a retired or revoked catalog entry.
            if self.repair.is_some() && reply["error"] == crate::mcp::CHANGED {
                return Err(Fault::fatal(crate::mcp::CHANGED));
            }
            return Err(Fault::tool(&reply));
        }
        let value = reply["result"].take();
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
            "definition":"version1","args":args})
    }

    fn entry(name: &str, f: impl Fn(Map<String, Value>) -> Value + Send + Sync + 'static) -> Entry {
        Entry {
            spec: json!({"name":name,"plugin":"demo","server":"demo","rawName":name,
                "definition":"version1","group":"external","approval":false,
                "parameters":{"type":"object"}}),
            invoke: Arc::new(move |args, _| Ok(f(args))),
            remember: None,
        }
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
            Err(crate::mcp::CHANGED.into())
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
        assert_eq!(error, crate::mcp::CHANGED);
    }

    #[test]
    fn tool_misses_are_values_unless_retry_is_requested() {
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let mut find = entry(
            "find",
            move |_| json!({"found":calls.fetch_add(1, Ordering::SeqCst)==2}),
        );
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
    fn condition_flows_require_a_valid_probe_and_never_treat_errors_as_misses() {
        let node = probing_flow(json!([]));
        for (key, value) in [
            ("readOnly", json!(false)),
            ("blocked", json!(true)),
            ("macro", json!({"macro":true})),
            ("definition", json!("changed")),
        ] {
            let mut entry = probe_entry(Value::Null);
            entry.spec[key] = value;
            assert!(Engine::new(&json!([node]), vec![probing_controller(), entry]).is_err());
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
        let detector = |value: Value| {
            let mut e = entry("detect", move |_| value.clone());
            e.spec["readOnly"] = json!(true);
            e.spec["macro"] = json!({"macro":true,"trigger":{"mode":"poll"},"condition":{"field":"found","equals":true}});
            e
        };
        let run = |value| {
            Detector::new(&node, vec![detector(value)])
                .unwrap()
                .sample(Arc::default())
        };
        assert_eq!(run(json!({"found":true})), Ok(true));
        assert_eq!(run(json!({"found":false})), Ok(false));
        assert!(run(json!({"found":"false"})).is_err());
        assert!(run(json!({})).is_err());
        for (field, value) in [
            ("readOnly", json!(false)),
            ("approval", json!(true)),
            ("macro", json!({"macro":true})),
            ("blocked", json!(true)),
            ("definition", json!("v2")),
        ] {
            let mut e = detector(json!({}));
            e.spec[field] = value;
            assert!(Detector::new(&node, vec![e]).is_err());
        }
        let mut invalid = node.clone();
        invalid["kind"] = json!("if");
        assert!(Detector::new(&invalid, vec![]).is_err());
        let mut bound = node;
        bound["args"] = json!({"path":{"$var":"earlier"}});
        assert!(Detector::new(&bound, vec![detector(json!({}))]).is_err());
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
        assert!(ai_tools::prepare(&input, &simple.to_string(), &HashMap::new()).is_err());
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
                .contains("窗口标题")
        );
        assert!(
            start(vec![read("uia"), listing(true, false)])
                .unwrap_err()
                .contains("授权")
        );
    }

    #[test]
    fn window_titles_reuse_the_list_between_switches_and_must_be_unique() {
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
        pixel.spec["parameters"]["properties"] = json!({"window_id":{"type":"string"}});
        let mut control = entry("find_control", |args| {
            assert_eq!(args["window_id"], "id-1");
            assert_eq!(args["automation_id"], "save");
            json!({"found":true,"name":"保存"})
        });
        control.spec["group"] = json!("uia");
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
            assert!(select_window(&windows, "测试窗口").is_err());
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
        for mode in ["chat", "deny", "stop"] {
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
            assert_eq!(result.is_ok(), mode == "chat");
            assert_eq!(executed.load(Ordering::SeqCst), 30);
        }
    }
}
