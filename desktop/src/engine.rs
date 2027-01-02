mod calls;
mod input;
mod settings;
mod system;
use crate::expression::{Numbers, defer_number, number};
use crate::variables::Values;
use crate::{storage::Library, variables::Vars};
use calls::Call;
pub use calls::{Host, Plan, macro_item};
use serde_json::{Value, json};
pub use settings::resolved;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct Program {
    continuous: bool,
    expressions: Value,
    nodes: Vec<Node>,
    variables: Vars,
    pub needs_window: bool,
}
impl Program {
    pub fn repeat_for_trigger(&mut self, count: Option<u32>) {
        self.continuous = count.is_none();
        if let Some(n) = count {
            self.expressions["times"] = json!(n.to_string())
        }
    }
}
#[derive(Debug)]
struct Node {
    id: String,
    breakpoint: bool,
    action: Action,
}
#[derive(Debug)]
enum Action {
    System(Value),
    Vision(Value),
    Input(Value),
    Call(Call),
    Stop(String),
    Return,
    Wait(String),
    Press(String),
    Repeat(Loop, Vec<Node>),
    Choose(Vec<Branch>),
    Assign(String, String),
    Jump(Flow),
    Group(String, Vec<Node>),
}
#[derive(Debug)]
struct Branch {
    test: Option<Value>,
    invert: bool,
    body: Vec<Node>,
}
#[derive(Debug)]
enum Loop {
    Times(String),
    Forever,
    While(Value),
    Until(Value),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Return,
    Next,
    Break,
    Continue,
}

fn branches(
    s: &Value,
    vars: &Vars,
    depth: usize,
    needs_window: &mut bool,
) -> Result<Vec<Branch>, String> {
    let mut result = Vec::new();
    let mut ended = false;
    for part in std::iter::once(s).chain(s["alternates"].as_array().into_iter().flatten()) {
        if ended {
            return Err("否则必须是最后一个分支".into());
        }
        ended = part["kind"] == "else";
        let test = if ended {
            None
        } else {
            Some(crate::conditions::step(part, vars)?)
        };
        let body = nodes(&part["children"], vars, depth + 1, needs_window)?;
        result.push(Branch {
            test,
            invert: part["invert"] == true,
            body,
        })
    }
    Ok(result)
}

fn key(v: &str) -> Result<String, String> {
    let k = v.to_ascii_uppercase();
    if (k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric())
        || (1..=24).any(|i| k == format!("F{i}"))
    {
        return Ok(k);
    }
    ["Enter", "Space", "Escape", "Tab"]
        .into_iter()
        .find(|s| s.eq_ignore_ascii_case(v))
        .map(str::to_owned)
        .ok_or("按键无效".into())
}
fn validate_millis(v: &str, vars: &Numbers) -> Result<(), String> {
    if !defer_number(v, vars)? {
        millis(v, vars)?;
    }
    Ok(())
}
fn millis(v: &str, vars: &Numbers) -> Result<u64, String> {
    let n = number(v, vars)?;
    if !(0..=86400000).contains(&n) {
        return Err("时间应为 0 至 86400000 毫秒".into());
    }
    Ok(n as u64)
}
fn count(v: &str, vars: &Numbers) -> Result<i64, String> {
    let n = number(v, vars)?;
    if n < 1 {
        return Err("循环次数必须为正整数".into());
    }
    Ok(n)
}
fn nodes(
    list: &Value,
    vars: &Vars,
    depth: usize,
    needs_window: &mut bool,
) -> Result<Vec<Node>, String> {
    if depth > 48 {
        return Err("流程嵌套过深".into());
    }
    let mut result = vec![];
    for (i, s) in list.as_array().ok_or("缺少指令列表")?.iter().enumerate() {
        if s["disabled"] == true {
            continue;
        }
        let v = s["value"].as_str().unwrap_or_default();
        let label = |e: String| format!("第 {} 步 · {e}", i + 1);
        let inherited = s.get("target").is_none();
        if !inherited && !s["target"].is_object() {
            return Err(label("请重新绑定指令窗口或恢复继承".into()));
        }
        let action = match s["kind"].as_str() {
            Some("call" | "trigger") => Action::Call(Call::parse(s).map_err(label)?),
            Some("stop") => Action::Stop(
                s["callee"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| label("请选择停止目标".into()))?
                    .to_string(),
            ),
            Some("return") => Action::Return,
            Some(
                "time" | "keyState" | "windowInfo" | "windowExists" | "focusWindow" | "moveWindow"
                | "resizeWindow" | "readClipboard" | "writeClipboard" | "transform" | "textLength"
                | "openFile" | "launchApp" | "notify" | "waitCondition" | "waitWindow"
                | "waitScreen" | "waitClipboard" | "waitKey",
            ) => {
                *needs_window |= inherited
                    && matches!(
                        system::kind(s),
                        "windowInfo" | "focusWindow" | "moveWindow" | "resizeWindow" | "waitScreen"
                    );
                system::resolve(s, vars).map_err(label)?;
                Action::System(s.clone())
            }
            Some("capture" | "findImage" | "findColor" | "ocr" | "extension") => {
                *needs_window |= inherited && s["source"].as_str().unwrap_or_default().is_empty();
                crate::vision::resolve(s, vars).map_err(label)?;
                Action::Vision(s.clone())
            }
            Some("press")
                if s.get("keyMode").is_none()
                    && inherited
                    && s.get("duration").is_none()
                    && s["foreground"] != true =>
            {
                *needs_window = true;
                Action::Press(key(v).map_err(label)?)
            }
            Some("pad" | "press" | "click" | "move" | "scroll" | "drag" | "text" | "chord") => {
                *needs_window |= inherited;
                input::validate(s, vars).map_err(label)?;
                Action::Input(s.clone())
            }
            Some("wait") => {
                validate_millis(v, &vars.numbers).map_err(label)?;
                Action::Wait(v.into())
            }
            Some("loop") => {
                let mut inner = vars.clone();
                inner.current_round(Some(1));
                let mode = match s["mode"].as_str().unwrap_or("times") {
                    "times" => {
                        if !defer_number(v, &vars.numbers).map_err(label)? {
                            count(v, &vars.numbers).map_err(label)?;
                        }
                        Loop::Times(v.into())
                    }
                    "forever" => Loop::Forever,
                    "while" => Loop::While(crate::conditions::step(s, &inner).map_err(label)?),
                    "until" => Loop::Until(crate::conditions::step(s, &inner).map_err(label)?),
                    _ => return Err(label("循环模式无效".into())),
                };
                Action::Repeat(
                    mode,
                    nodes(&s["children"], &inner, depth + 1, needs_window).map_err(label)?,
                )
            }
            Some("if") => Action::Choose(branches(s, vars, depth, needs_window).map_err(label)?),
            Some("set") => {
                let name = s["variable"].as_str().unwrap_or_default();
                if !vars.defs.contains_key(name) || name == "当前轮次" {
                    return Err(label("请选择可写变量".into()));
                }
                vars.validate_source(&vars.defs[name].kind, v)
                    .map_err(label)?;
                Action::Assign(name.into(), v.into())
            }
            Some("break" | "continue") => {
                if !vars.numbers.contains_key("当前轮次") {
                    return Err(label("只能在循环中使用".into()));
                }
                Action::Jump(if s["kind"] == "break" {
                    Flow::Break
                } else {
                    Flow::Continue
                })
            }
            Some("group") if !v.trim().is_empty() => Action::Group(
                v.into(),
                nodes(&s["children"], vars, depth + 1, needs_window).map_err(label)?,
            ),
            _ => return Err(label("不支持的指令".into())),
        };
        result.push(Node {
            id: s["id"].as_str().ok_or("缺少步骤标识")?.into(),
            breakpoint: s["breakpoint"] == true,
            action,
        })
    }
    if result.is_empty() {
        return Err("请添加并启用指令".into());
    }
    Ok(result)
}
#[tauri::command]
pub fn inspect_macro(
    state: tauri::State<crate::Data>,
    item: Value,
    globals: Option<Value>,
    items: Value,
    defaults: Option<Value>,
) -> Value {
    fn mutable_names(list: &Value, vars: &mut Numbers) {
        for step in list.as_array().into_iter().flatten() {
            if step["disabled"] == true {
                continue;
            }
            if let Some(name) = step["variable"].as_str() {
                vars.remove(name);
            }
            for target in step["outputs"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.values())
                .filter_map(Value::as_str)
            {
                vars.remove(target);
            }
            mutable_names(&step["children"], vars);
            for b in step["alternates"].as_array().into_iter().flatten() {
                mutable_names(&b["children"], vars)
            }
        }
    }
    fn inspect(list: &Value, vars: &Numbers, output: &mut Value) {
        for s in list.as_array().into_iter().flatten() {
            let Some(id) = s["id"].as_str() else { continue };
            let v = s["value"].as_str().unwrap_or_default();
            if v.starts_with(['=', '$'])
                && (s["kind"] == "wait"
                    || s["kind"] == "set"
                    || (s["kind"] == "loop" && s["mode"].as_str().unwrap_or("times") == "times"))
            {
                if let Ok(value) = number(v, vars) {
                    output[id] = json!(value);
                } else if v.contains('$') {
                    output[id] = json!("运行时确定");
                }
            }
            inspect(&s["children"], vars, output);
            for b in s["alternates"].as_array().into_iter().flatten() {
                inspect(&b["children"], vars, output);
            }
        }
    }
    let mut output = json!({});
    let globals = globals.unwrap_or_default();
    if let Ok(initial) = Vars::from_item(&item, &globals) {
        let mut vars = initial.numbers;
        vars.retain(|name, _| {
            !name.starts_with("全局.")
                && !initial
                    .defs
                    .get(name.split('.').next().unwrap_or(name))
                    .is_some_and(|d| d.parameter)
        });
        mutable_names(&item["steps"], &mut vars);
        inspect(&item["steps"], &vars, &mut output)
    }
    let id = item["id"].as_str().unwrap_or_default();
    let mut doc = json!({"items":items,"globals":globals,"defaults":defaults});
    let error = Plan::build(&doc, id).err();
    let recovery = (|| {
        error.as_ref()?;
        let db = state.library().ok()?;
        let mut base = db.draft_base(id).ok()?;
        if base.is_null() {
            let stored = db.load().ok()?;
            Plan::build(&stored.document, id).ok()?;
            base = json!({"item":macro_item(&stored.document,id).ok()?,"revision":stored.revision});
        }
        let steps = &base["item"]["steps"];
        if steps == &item["steps"] {
            return None;
        }
        let row = doc["items"]
            .as_array_mut()?
            .iter_mut()
            .find(|v| v["id"] == id)?;
        row["steps"] = steps.clone();
        Plan::build(&doc, id).ok()?;
        Some(json!({"revision":base["revision"],"steps":steps}))
    })();
    json!({"preview":output,"error":error,"recovery":recovery})
}

#[cfg(test)]
fn compile(item: &Value) -> Result<Program, String> {
    prepare(item, &Value::Null)
}
pub fn prepare(item: &Value, globals: &Value) -> Result<Program, String> {
    let variables = Vars::from_item(item, globals)?;
    let expressions = settings::expressions(item, &variables.numbers)?;
    let mut needs_window = false;
    let nodes = nodes(&item["steps"], &variables, 0, &mut needs_window)?;
    Ok(Program {
        continuous: false,
        expressions,
        nodes,
        variables,
        needs_window,
    })
}

pub type FocusCheck = Box<dyn Fn() -> Result<bool, String> + Send>;

#[derive(Default)]
struct FramePolicy {
    focus: Option<FocusCheck>,
    stop_on_loss: bool,
    deadline: Option<Instant>,
}
impl FramePolicy {
    fn expired(&self) -> bool {
        self.deadline.is_some_and(|until| Instant::now() >= until)
    }
}

#[derive(Default)]
pub struct Control {
    pub stop: AtomicBool,
    pub cancel_restart: AtomicBool,
    pub manual: AtomicBool,
    pub held_pauses: std::sync::atomic::AtomicUsize,
    pub held_resumes: std::sync::atomic::AtomicUsize,
    pub unfocused: AtomicBool,
    policy: Mutex<FramePolicy>,
    pub debug: Mutex<DebugState>,
}
#[derive(Default)]
pub struct DebugState {
    pub enabled: bool,
    pub last: HashMap<String, Value>,
    pub paused: bool,
    pub single: bool,
    pub current: Value,
}
impl Control {
    // One monitor follows the active synchronous frame, including during blocking device calls.
    fn watch(&self, done: std::sync::mpsc::Receiver<()>) -> Option<&'static str> {
        loop {
            let mut interval = Duration::from_millis(10);
            {
                let policy = self.policy.lock().unwrap();
                if self.stop.load(Ordering::Acquire) {
                    return None;
                }
                let reason = if policy.expired() {
                    Some("已达最长运行时间")
                } else if policy.stop_on_loss
                    && policy
                        .focus
                        .as_ref()
                        .is_some_and(|check| !check().unwrap_or(false))
                {
                    Some("目标窗口失焦")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    return (!self.stop.swap(true, Ordering::AcqRel)).then_some(reason);
                }
                if let Some(deadline) = policy.deadline {
                    interval = interval.min(deadline.saturating_duration_since(Instant::now()));
                }
            }
            if !matches!(
                done.recv_timeout(interval),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                return None;
            }
        }
    }

    fn monitored<T>(&self, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        std::thread::scope(|scope| {
            let (done, receiver) = std::sync::mpsc::channel();
            let monitor = std::thread::Builder::new()
                .name("macro-monitor".into())
                .spawn_scoped(scope, move || self.watch(receiver))
                .map_err(|e| format!("无法启动运行监控：{e}"))?;
            let result = run();
            drop(done);
            if let Some(reason) = monitor.join().map_err(|_| "运行监控异常")? {
                return Err(reason.into());
            }
            result
        })
    }

    fn check(&self) -> Result<(), String> {
        loop {
            {
                let policy = self.policy.lock().unwrap();
                if policy.expired() {
                    self.stop.store(true, Ordering::Release);
                    return Err("已达最长运行时间".into());
                }
                if self.stop.load(Ordering::Acquire) {
                    return Err("已停止".into());
                }
                if let Some(check) = &policy.focus {
                    let lost = !check()?;
                    if lost && policy.stop_on_loss {
                        self.stop.store(true, Ordering::Release);
                        return Err("目标窗口失焦".into());
                    }
                    self.unfocused.store(lost, Ordering::Release);
                }
            }
            if self.held_pauses.load(Ordering::Acquire) == 0
                && !self.manual.load(Ordering::Acquire)
                && !self.unfocused.load(Ordering::Acquire)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(12));
        }
    }
    pub(crate) fn wait(&self, ms: u64) -> Result<(), String> {
        let mut left = Duration::from_millis(ms);
        loop {
            self.check()?;
            if left.is_zero() {
                return Ok(());
            }
            let start = Instant::now();
            std::thread::sleep(left.min(Duration::from_millis(8)));
            left = left.saturating_sub(start.elapsed());
        }
    }
    fn before(&self, entry: &Value, breakpoint: bool) -> Result<(), String> {
        {
            let mut state = self.debug.lock().unwrap();
            state.current = entry.clone();
            state.paused = state.single || breakpoint;
        }
        while self.debug.lock().unwrap().paused {
            self.wait(10)?
        }
        self.check()
    }
}

#[derive(Default)]
pub struct Trace {
    pub entries: VecDeque<Value>,
    pub omitted: usize,
    pub unknown: bool,
    pub ignored: bool,
}
impl Trace {
    // Keep long loops bounded without imposing a step limit on execution.
    fn enter(&mut self, entry: Value) -> usize {
        if self.entries.len() == 10_000 {
            self.entries.pop_front();
            self.omitted += 1;
        }
        let sequence = self.omitted + self.entries.len();
        self.entries.push_back(entry);
        sequence
    }
    fn finish(&mut self, sequence: usize, entry: Value) {
        if let Some(index) = sequence.checked_sub(self.omitted) {
            self.entries[index] = entry;
        }
    }
}

struct Execution<'a> {
    settings: settings::Settings,
    vars: Vars,
    id: &'a str,
    plan: &'a Plan,
    trace: &'a mut Trace,
    control: &'a Control,
    debug: bool,
    host: &'a mut dyn Host,
}
impl Execution<'_> {
    fn invoke(&mut self, args: Values, path: &str) -> Result<(), String> {
        for (name, value) in args {
            self.vars.set(&name, value);
        }
        if let Some(db) = self.host.library() {
            db.refresh_globals(&mut self.vars)?
        }
        self.settings = settings::Settings::parse(
            &self.plan.programs[self.id].expressions,
            &self.vars.numbers,
        )?;
        let focus = self.host.focus_target(self.id)?;
        let stop_on_loss = self
            .plan
            .items
            .get(self.id)
            .is_some_and(|item| item["focus"] == "stop");
        let limit = self.settings.limit;
        let previous = {
            let mut policy = self.control.policy.lock().unwrap();
            let mut deadline = policy.deadline;
            if limit > 0 {
                let until = Instant::now() + Duration::from_millis(limit);
                deadline = Some(deadline.map_or(until, |parent| parent.min(until)));
            }
            std::mem::replace(
                &mut *policy,
                FramePolicy {
                    focus,
                    stop_on_loss,
                    deadline,
                },
            )
        };
        let result = self.run_body(path);
        *self.control.policy.lock().unwrap() = previous;
        self.control.unfocused.store(false, Ordering::Release);
        result
    }
    fn invoke_child(&mut self, args: Values, path: &str) -> Result<(), String> {
        let result = self.invoke(args, path);
        // The parent policy is active again. Only the child's final check decides its hook.
        let hook = if result.is_ok() { "onEnd" } else { "onStop" };
        if !self.trace.unknown
            && let Some(other) = self.plan.items[self.id][hook]
                .as_str()
                .filter(|s| !s.is_empty())
            && let Err(error) = self.host.finish_child(self.id, other)
        {
            self.trace
                .enter(json!({"macro":self.id,"hook":hook,"hookError":error}));
        }
        result
    }
    fn run_body(&mut self, path: &str) -> Result<(), String> {
        let program = &self.plan.programs[self.id];
        self.control.wait(self.settings.vary(self.settings.delay))?;
        if let Some(before) = self
            .plan
            .items
            .get(self.id)
            .and_then(|it| it["onStart"].as_str())
            .filter(|v| !v.is_empty())
        {
            let mut child = Execution {
                settings: settings::Settings::default(),
                id: before,
                plan: self.plan,
                vars: self.plan.programs[before].variables.clone(),
                trace: self.trace,
                control: self.control,
                debug: self.debug,
                host: self.host,
            };
            child.invoke_child(Values::new(), &format!("{path}开始 → "))?;
        }
        for round in 1i64.. {
            if !program.continuous && round > self.settings.times {
                break;
            }
            if round > 1 {
                self.control
                    .wait(self.settings.vary(self.settings.interval))?
            }
            let prefix = if !program.continuous && self.settings.times == 1 {
                path.into()
            } else {
                format!("{path}第{round}次 · ")
            };
            if self.visit(&program.nodes, &prefix)? == Flow::Return {
                break;
            }
        }
        self.control.check()?;
        Ok(())
    }
    fn matches_guard(&self, n: &Value) -> Result<bool, String> {
        crate::conditions::Context {
            vars: &self.vars,
            target: self
                .plan
                .items
                .get(self.id)
                .map(|i| &i["target"])
                .unwrap_or(&Value::Null),
            db: self.host.library(),
            stop: &self.control.stop,
        }
        .evaluate(n)
    }
    fn repeat(
        &mut self,
        mode: &Loop,
        body: &[Node],
        path: &str,
        value: &Value,
    ) -> Result<Flow, String> {
        let previous = self.vars.numbers.get("当前轮次").copied();
        let mut n = 1i64;
        loop {
            self.control.check()?;
            self.vars.current_round(Some(n));
            if let Some(db) = self.host.library() {
                db.refresh_globals(&mut self.vars)?;
            }
            if let Loop::While(test) = mode
                && !self.matches_guard(test)?
            {
                break;
            }
            match self.visit(body, &format!("{path}[{n}]."))? {
                Flow::Break => break,
                Flow::Return => return Ok(Flow::Return),
                _ => (),
            }
            match mode {
                Loop::Times(_) if Some(n) == value.as_i64() => break,
                Loop::Until(test) if self.matches_guard(test)? => break,
                _ => (),
            }
            n = n.checked_add(1).ok_or("循环轮次超出范围")?;
        }
        self.vars.current_round(previous);
        Ok(Flow::Next)
    }
    fn visit(&mut self, nodes: &[Node], parent: &str) -> Result<Flow, String> {
        for (index, node) in nodes.iter().enumerate() {
            self.control.check()?;
            if let Some(db) = self.host.library() {
                db.refresh_globals(&mut self.vars)?;
            }
            let path = format!("{parent}{}", index + 1);
            let evaluation = (|| -> Result<Value, String> {
                Ok(match &node.action {
                    Action::Call(c) => self.plan.items[&c.id]["name"].clone(),
                    Action::Stop(id) => json!(id),
                    Action::Return => json!("结束宏"),
                    Action::Press(k) => json!(k),
                    Action::Input(s) => input::resolve(s, &self.vars)?,
                    Action::System(s) => system::resolve(s, &self.vars)?,
                    Action::Vision(s) => crate::vision::resolve(s, &self.vars)?,
                    Action::Wait(v) => json!(self.settings.vary(millis(v, &self.vars.numbers)?)),
                    Action::Repeat(Loop::Times(v), _) => json!(count(v, &self.vars.numbers)?),
                    Action::Repeat(Loop::Forever, _) => json!("无限"),
                    Action::Repeat(Loop::Until(v) | Loop::While(v), _) => json!(v),
                    Action::Jump(flow) => json!(if *flow == Flow::Continue {
                        "跳过本轮"
                    } else {
                        "跳出循环"
                    }),
                    Action::Assign(name, v) => {
                        self.vars.resolve(&self.vars.definition(name)?.kind, v)?
                    }
                    Action::Choose(branches) => {
                        let mut selected = 0usize;
                        for (i, b) in branches.iter().enumerate() {
                            if match &b.test {
                                Some(text) => self.matches_guard(text)? != b.invert,
                                None => true,
                            } {
                                selected = i + 1;
                                break;
                            }
                        }
                        json!(selected)
                    }
                    Action::Group(v, _) => json!(v),
                })
            })();
            let value = match evaluation {
                Ok(v) => v,
                Err(e) => {
                    self.trace.enter(json!({"macroId":self.id,"id":node.id,"variables":self.vars.values,"path":path,"elapsed":0,"error":e}));
                    return Err(format!("第 {path} 步 · {e}"));
                }
            };
            let mut entry = json!({"macroId":self.id,"id":node.id,"value":value,"variables":self.vars.values,"path":path});
            let sequence = self.trace.enter(entry.clone());
            let start = Instant::now();
            let mut dispatched = false;
            let result = (|| {
                self.control.before(&entry, self.debug && node.breakpoint)?;
                dispatched = true;
                match &node.action {
                    Action::Press(k) => self.host.press(self.id, k).map(|_| Flow::Next),
                    Action::Input(_) => self
                        .host
                        .input(self.id, &value, self.settings.spread)
                        .map(|_| Flow::Next),
                    Action::System(s) => self.system(s, &value, &mut entry),
                    Action::Vision(step) => {
                        let name = step["variable"].as_str().ok_or("请选择输出变量")?;
                        let settings = &self.settings;
                        let mut misses = Vec::new();
                        let output = loop {
                            match self.host.vision(self.id, &value) {
                                Ok(output) => break output,
                                Err(e)
                                    if e == "未匹配到目标"
                                        && value["source"].is_null()
                                        && misses.len() < settings.retries as usize =>
                                {
                                    misses.push(
                                        json!({"error":e,"elapsed":start.elapsed().as_millis()}),
                                    );
                                    entry["retries"] = json!(misses);
                                    self.control.wait(settings.retry_delay)?;
                                }
                                Err(e) => return Err(e),
                            }
                        };
                        self.control.check()?;
                        if name.starts_with("全局.") {
                            self.host
                                .library()
                                .ok_or("全局变量存储未就绪")?
                                .write_global(&mut self.vars, name, output.clone())?;
                        } else {
                            self.vars.set(name, output.clone())
                        }
                        entry["output"] = json!({(name):output});
                        Ok(Flow::Next)
                    }
                    Action::Stop(id) => self.host.stop(id).map(|_| Flow::Next),
                    Action::Return => Ok(Flow::Return),
                    Action::Call(call) => {
                        let program = &self.plan.programs[&call.id];
                        let args = call.arguments(&self.vars, &program.variables, false)?;
                        entry["arguments"] = json!(args);
                        if call.independent {
                            self.host.trigger(self.id, &call.id, args)?;
                        } else {
                            let mut child = Execution {
                                settings: settings::Settings::default(),
                                id: &call.id,
                                plan: self.plan,
                                vars: program.variables.clone(),
                                trace: self.trace,
                                control: self.control,
                                debug: self.debug,
                                host: self.host,
                            };
                            child.invoke_child(args, &format!("{path} → "))?;
                            let outputs = call.returns(&self.vars, &child.vars)?;
                            for (name, v) in &outputs {
                                if name.starts_with("全局.") {
                                    self.host
                                        .library()
                                        .ok_or("全局变量存储未就绪")?
                                        .write_global(&mut self.vars, name, v.clone())?;
                                } else {
                                    self.vars.set(name, v.clone());
                                }
                            }
                            entry["output"] = json!(outputs);
                        }
                        Ok(Flow::Next)
                    }
                    Action::Group(_, children) => self.visit(children, &format!("{path}.")),
                    Action::Wait(_) => self
                        .control
                        .wait(value.as_u64().unwrap())
                        .map(|_| Flow::Next),
                    Action::Repeat(mode, body) => self.repeat(mode, body, &path, &value),
                    Action::Jump(flow) => Ok(*flow),
                    Action::Assign(name, source) => {
                        let actual = if name.starts_with("全局.") {
                            self.host
                                .library()
                                .ok_or("全局变量存储未就绪")?
                                .assign_global(&mut self.vars, name, source)?
                        } else {
                            self.vars.set(name, value.clone());
                            value.clone()
                        };
                        entry["output"] = json!({(name):actual});
                        entry["value"] = actual;
                        Ok(Flow::Next)
                    }
                    Action::Choose(branches) => {
                        let chosen = value.as_u64().unwrap() as usize;
                        if chosen == 0 {
                            Ok(Flow::Next)
                        } else {
                            self.visit(&branches[chosen - 1].body, &format!("{path}({chosen})."))
                        }
                    }
                }
            })();
            entry["elapsed"] = json!(start.elapsed().as_millis());
            self.trace.ignored |= entry.get("ignored").is_some();
            if let Err(msg) = &result {
                let external = matches!(&node.action, Action::Input(_) | Action::Press(_))
                    || matches!(&node.action,Action::System(s) if matches!(system::kind(s),"openFile"|"launchApp"|"writeClipboard"|"moveWindow"|"resizeWindow"|"focusWindow"));
                if dispatched && external {
                    self.trace.unknown = true;
                    entry["unknown"] = json!(true);
                }
                entry["error"] = json!(msg)
            }
            if self.debug {
                self.control
                    .debug
                    .lock()
                    .unwrap()
                    .last
                    .insert(node.id.clone(), entry.clone());
            }
            self.trace.finish(sequence, entry);
            let flow = result?;
            if flow != Flow::Next {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }
}
#[cfg(test)]
fn execute(
    program: Program,
    control: &Control,
    debug: bool,
    trace: &mut Trace,
    send: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    struct TestHost<F>(F);
    impl<F: FnMut(&str) -> Result<(), String>> Host for TestHost<F> {
        fn press(&mut self, _id: &str, key: &str) -> Result<(), String> {
            (self.0)(key)
        }
    }
    let mut plan = Plan::default();
    plan.programs.insert("test".into(), program);
    perform(
        &plan,
        "test",
        control,
        debug,
        trace,
        Values::new(),
        &mut TestHost(send),
    )
    .map(|_| ())
}
pub fn perform(
    plan: &Plan,
    id: &str,
    control: &Control,
    debug: bool,
    trace: &mut Trace,
    args: Values,
    host: &mut dyn Host,
) -> Result<Values, String> {
    control.debug.lock().unwrap().enabled = debug;
    let mut frame = Execution {
        settings: settings::Settings::default(),
        id,
        plan,
        vars: plan.programs[id].variables.clone(),
        trace,
        control,
        debug,
        host,
    };
    if plan
        .programs
        .values()
        .any(|p| !matches!(p.expressions["limit"].as_str(), None | Some("0")))
        || plan.items.values().any(|item| item["focus"] == "stop")
    {
        control.monitored(|| frame.invoke(args, ""))?;
    } else {
        frame.invoke(args, "")?;
    }
    Ok(frame
        .vars
        .values
        .into_iter()
        .filter(|(name, _)| frame.vars.defs.get(name).is_some_and(|d| d.output))
        .collect())
}

#[test]
fn three_rounds() {
    let program=compile(&json!({"variables":[{"name":"基础延时","value":"1"}],"steps":[
        {"id":"loop","kind":"loop","value":"3","children":[{"id":"p","kind":"press","value":"F"},{"id":"w","kind":"wait","value":"=$基础延时 * 2"}]}
    ]})).unwrap();
    let mut trace = Trace::default();
    let mut sent = String::new();
    execute(program, &Control::default(), false, &mut trace, |k| {
        sent.push_str(k);
        Ok(())
    })
    .unwrap();
    assert_eq!(sent, "FFF");
    assert_eq!(trace.entries[0]["id"], "loop");
    assert_eq!(trace.entries[6]["path"], "1[3].2");
    assert_eq!(trace.entries[6]["variables"]["当前轮次"], 3);
    assert_eq!(trace.entries[6]["value"], 2);
}

#[cfg(test)]
mod flow_tests {
    use super::*;
    fn run(steps: Value) -> String {
        let item = json!({"variables":[{"name":"次数","value":"0"}],"steps":steps});
        let mut sent = String::new();
        execute(
            compile(&item).unwrap(),
            &Control::default(),
            false,
            &mut Trace::default(),
            |k| {
                sent.push_str(k);
                Ok(())
            },
        )
        .unwrap();
        sent
    }
    #[test]
    fn dynamic_waits_assignments_and_conditions_use_updated_values() {
        let item = json!({"variables":[{"name":"n","value":"0"},{"name":"result","value":"0"},
            {"name":"ready","type":"boolean","value":"false"}],"steps":[
            {"id":"init","kind":"set","variable":"n","value":"2"},
            {"id":"wait","kind":"wait","value":"=6 / $n"},
            {"id":"num","kind":"set","variable":"result","value":"=8 / $n"},
            {"id":"bool","kind":"set","variable":"ready","value":"=8 / $n == 4"},
            {"id":"test","kind":"waitCondition","value":"=8 / $n == $result","timeout":"=10 / $n"},
            {"id":"branch","kind":"if","value":"=$ready == 1 && 4 / $n == 2",
             "children":[{"id":"p","kind":"press","value":"F"}]}
        ]});
        let mut trace = Trace::default();
        execute(
            compile(&item).unwrap(),
            &Control::default(),
            false,
            &mut trace,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(trace.entries[1]["value"], 3);
        assert_eq!(trace.entries[2]["value"], 4);
        assert_eq!(trace.entries[3]["value"], true);
        assert_eq!(trace.entries.back().unwrap()["id"], "p");
    }
    #[test]
    fn wait_rejects_bad_syntax_early_and_bad_values_at_execution() {
        let wait = |value: &str| {
            compile(&json!({"variables":[{"name":"n","value":"0"}],
            "steps":[{"id":"w","kind":"wait","value":value}]}))
        };
        for bad in ["-1", "86400001", "=1/0", "$missing", "=$n +"] {
            assert!(wait(bad).is_err(), "{bad}");
        }
        for bad in ["=1/$n", "=$n - 1", "=$n + 86400001"] {
            let mut trace = Trace::default();
            assert!(
                execute(
                    wait(bad).unwrap(),
                    &Control::default(),
                    false,
                    &mut trace,
                    |_| Ok(())
                )
                .is_err()
            );
            assert!(trace.entries[0]["error"].is_string());
        }
    }
    #[test]
    fn dynamic_loop_count_is_checked_when_reached() {
        let mut step = json!({"id":"l","kind":"loop","value":"$次数","children":[
            {"id":"p","kind":"press","value":"F"}
        ]});
        assert_eq!(
            run(json!([
                {"id":"s","kind":"set","variable":"次数","value":"3"}, step
            ])),
            "FFF"
        );
        let item = |step: &Value| json!({"variables":[{"name":"次数","value":"0"}],"steps":[step]});
        let error = execute(
            compile(&item(&step)).unwrap(),
            &Control::default(),
            false,
            &mut Trace::default(),
            |_| panic!("无效次数不应执行循环体"),
        )
        .unwrap_err();
        assert!(error.contains("循环次数必须为正整数"));
        for invalid in ["0", "-1", "$不存在", "=$次数 +"] {
            step["value"] = json!(invalid);
            assert!(compile(&item(&step)).is_err());
        }
    }
    #[test]
    fn guards_are_shared_by_loops_branches_and_waits() {
        let positive = json!({"kind":"any","children":[{"kind":"expression","value":"=$次数 > 0"},{"kind":"expression","value":"=0 == 1"}]});
        let negative = json!({"kind":"all","not":true,"children":[positive]});
        let out = run(json!([
            {"kind":"loop","mode":"while","id":"l","guard":negative,"children":[
                {"kind":"set","variable":"次数","id":"s","value":"1"}
            ]},
            {"kind":"waitCondition","guard":positive,"timeout":"0","id":"w"},
            {"kind":"if","id":"i","guard":negative,"children":[{"kind":"press","id":"unexpected","value":"Z"}],"alternates":[
                {"kind":"elif","guard":positive,"children":[{"kind":"press","id":"p","value":"X"}]}
            ]},
            {"kind":"loop","mode":"until","id":"u","guard":positive,"children":[{"kind":"press","id":"q","value":"Y"}]}
        ]));
        assert_eq!(out, "XY");
    }
    #[test]
    fn pre_and_post_conditions_observe_assignments() {
        let body = json!([
            {"kind":"set","id":"s","variable":"次数","value":"=$次数 + 1"},
            {"kind":"press","id":"p","value":"X"}
        ]);
        for (mode, test, expected) in [
            ("while", "=$次数 < 0", ""),
            ("until", "=$次数 >= 0", "X"),
            ("while", "=$次数 < 3", "XXX"),
            ("until", "=$次数 == 2", "XX"),
        ] {
            assert_eq!(
                run(json!([{"kind":"loop","mode":mode,"id":"L","value":test,"children":body}])),
                expected
            )
        }
    }
    #[test]
    fn first_matching_branch_and_nearest_loop_only() {
        let out = run(json!([{"id":"outer","kind":"loop","value":"3","children":[
          {"id":"inner","kind":"loop","mode":"forever","children":[
            {"id":"i","kind":"if","value":"=$当前轮次 == 1","children":[{"id":"b","kind":"break"}]}
          ]},
          {"id":"choose","kind":"if","value":"=$当前轮次 != 1","invert":true,
           "children":[{"id":"jump","kind":"continue"}],
           "alternates":[
             {"kind":"elif","value":"=$当前轮次 == 2","children":[{"id":"a","kind":"press","value":"A"}]},
             {"kind":"else","children":[{"id":"b2","kind":"press","value":"B"}]}
           ]},
          {"id":"end","kind":"press","value":"E"}
        ]}]));
        assert_eq!(out, "AEBE");
        assert!(compile(&json!({"steps":[{"kind":"break","id":"outside"}]})).is_err());
    }
    #[test]
    fn strategy_repeat_overrides_only_the_current_run() {
        let item = json!({"times":"7","steps":[{"kind":"press","value":"F","id":"p"}]});
        for (times, expected) in [(Some(3), 3), (None, 5)] {
            let mut p = compile(&item).unwrap();
            p.repeat_for_trigger(times);
            let control = Control::default();
            let mut calls = 0;
            let result = execute(p, &control, false, &mut Trace::default(), |_| {
                calls += 1;
                if calls == 5 {
                    control.stop.store(true, Ordering::Release)
                }
                Ok(())
            });
            assert_eq!(calls, expected);
            assert_eq!(result.is_ok(), times.is_some());
        }
        assert_eq!(compile(&item).unwrap().expressions["times"], "7");
    }
    #[test]
    fn cancel_endless_loop() {
        let program=compile(&json!({"steps":[{"kind":"loop","id":"L","mode":"forever","children":[{"kind":"press","id":"p","value":"A"}]}]})).unwrap();
        let control = Control::default();
        let mut n = 0;
        let outcome = execute(program, &control, false, &mut Trace::default(), |_| {
            n += 1;
            if n == 3 {
                control.stop.store(true, Ordering::Release)
            }
            Ok(())
        });
        assert!(outcome.is_err());
        assert_eq!(n, 3);
    }
}

#[test]
fn tracing_never_overwrites_a_newer_entry_when_a_long_loop_finishes() {
    let mut trace = Trace::default();
    let parent = trace.enter(json!("loop"));
    for n in 0..10_001 {
        trace.enter(json!(n));
    }
    trace.finish(parent, json!("done"));
    assert_eq!(trace.omitted, 2);
    assert_eq!(trace.entries.front(), Some(&json!(1)));
    assert_eq!(trace.entries.back(), Some(&json!(10_000)));
}
#[test]
fn retry_only_visual_misses_and_never_replay_unknown_input() {
    #[derive(Default)]
    struct Probe {
        attempts: usize,
        presses: usize,
    }
    impl Host for Probe {
        fn vision(&mut self, _: &str, _: &Value) -> Result<Value, String> {
            self.attempts += 1;
            if self.attempts < 3 {
                Err("未匹配到目标".into())
            } else {
                Ok(json!({"x":1,"y":2}))
            }
        }
        fn press(&mut self, _: &str, _: &str) -> Result<(), String> {
            self.presses += 1;
            Err("缺少回执".into())
        }
    }
    let mut plan = Plan::default();
    let program=compile(&json!({"retries":"3","retryDelay":"1","variables":[{"type":"point","name":"位置","value":"0,0"}],
        "steps":[{"kind":"findColor","id":"find","variable":"位置","value":"#123456"},{"kind":"press","id":"send","value":"F"}]})).unwrap();
    plan.programs.insert("test".into(), program);
    let mut probe = Probe::default();
    let mut trace = Trace::default();
    assert!(
        perform(
            &plan,
            "test",
            &Control::default(),
            false,
            &mut trace,
            Values::new(),
            &mut probe
        )
        .is_err()
    );
    assert_eq!((probe.attempts, probe.presses), (3, 1));
    assert_eq!(trace.entries[0]["retries"].as_array().unwrap().len(), 2);
    assert!(trace.unknown);
}
