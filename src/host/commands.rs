//! 管理会话默认不执行业务。只有显式启动后才运行已获授权的后台服务。
use super::{Request, tasks};
use crate::extensions::{Extensions, Open};
use crate::permissions::Book;
use crate::plugins::{Catalog, Change};
use crate::services::{Delivery, Hub, Report};
use rmt_workbench::{deployment::Job, session::Session};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, mpsc};

struct Output(tasks::Registry);

impl Delivery for Output {
    // 管理客户端未订阅业务正文，也不持有任何确认凭证。
    fn packet(&self, _: Value) {}
    fn task(&self, report: Report) {
        self.0.native(report);
    }
    fn review(&self, _: &crate::plugins::service::Provider, _: &Value) {}
    #[cfg(windows)]
    fn pick(&self, _: String, _: u64, _: bool) -> Result<(), String> {
        Err("无界面会话无法打开文件选择窗口。".into())
    }
}

struct Running {
    hub: Hub,
    extensions: Arc<Extensions>,
}

impl Running {
    fn start(home: &Path, tasks: &tasks::Registry) -> Self {
        let registry = tasks.clone();
        let extensions = Extensions::open(
            home,
            Open {
                tasks: Some(Arc::new(move |report| registry.plugin(report))),
                defaults: false,
            },
            |_| {},
        );
        let hub = Hub::new(
            home.to_owned(),
            extensions.directory.clone(),
            extensions.tools.clone(),
            Arc::new(Output(tasks.clone())),
            Arc::new(Mutex::new(String::new())),
            true,
        );
        Self { hub, extensions }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.hub.stop_all();
        self.extensions.tools.shutdown();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Installation {
    name: String,
    stamp: String,
}

#[derive(Clone, Copy)]
enum Condition {
    Always,
    Session,
    Running,
    Idle,
}

impl Condition {
    fn check(self, session: bool, running: bool) -> Result<(), String> {
        match self {
            Self::Session if !session => Err("请通过 --headless 标准输入会话调用此命令。".into()),
            Self::Running if !running => Err("请先使用 host.start 启动服务会话。".into()),
            Self::Idle if running => {
                Err("请先停止任务并退出服务会话，再用管理入口停用插件。".into())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy)]
enum Method {
    List,
    Alias,
    Invoke,
    Status,
    Start,
    Exit,
    Services,
    Plugins,
    Inspect,
    Disable,
    Approvals,
    Revoke,
    Snapshot,
    Lookup,
    Result,
    Control,
}

impl Method {
    // 启停会话和管理命令目录使用保留的完整方法名。别名不能改变输入循环的生命周期。
    fn platform(self, name: &str) -> Option<Value> {
        match self {
            Self::List | Self::Invoke | Self::Alias | Self::Start | Self::Exit => None,
            _ => Some(json!({"scope":"platform","operation":name})),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invocation {
    target: Value,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Alias {
    name: String,
    target: Value,
}

fn platform_name(target: &Value) -> Option<&'static str> {
    let operation = target["operation"].as_str()?;
    COMMANDS
        .iter()
        .find_map(|(name, method, _label, _condition)| {
            (*name == operation && method.platform(name).as_ref() == Some(target)).then_some(*name)
        })
}

const COMMANDS: &[(&str, Method, &str, Condition)] = &[
    (
        "commands.list",
        Method::List,
        "列出管理命令",
        Condition::Always,
    ),
    (
        "commands.invoke",
        Method::Invoke,
        "调用平台命令、后台服务查询或已批准的任务",
        Condition::Always,
    ),
    (
        "commands.alias",
        Method::Alias,
        "设置或移除本次会话的命令别名",
        Condition::Session,
    ),
    (
        "host.status",
        Method::Status,
        "查询宿主状态",
        Condition::Always,
    ),
    (
        "host.start",
        Method::Start,
        "启动获授权的后台服务",
        Condition::Session,
    ),
    (
        "host.exit",
        Method::Exit,
        "关闭宿主会话",
        Condition::Session,
    ),
    (
        "services.list",
        Method::Services,
        "查询服务目录",
        Condition::Running,
    ),
    (
        "plugins.list",
        Method::Plugins,
        "列出安装",
        Condition::Always,
    ),
    (
        "plugins.inspect",
        Method::Inspect,
        "按名称查看安装修订",
        Condition::Always,
    ),
    (
        "plugins.disable",
        Method::Disable,
        "按名称和修订停用插件",
        Condition::Idle,
    ),
    (
        "tools.approvals",
        Method::Approvals,
        "查看工具批准",
        Condition::Always,
    ),
    (
        "tools.revoke",
        Method::Revoke,
        "撤回指定的批准记录",
        Condition::Always,
    ),
    (
        "tasks.snapshot",
        Method::Snapshot,
        "查询任务列表",
        Condition::Always,
    ),
    (
        "tasks.lookup",
        Method::Lookup,
        "查询指定任务",
        Condition::Always,
    ),
    (
        "tasks.result",
        Method::Result,
        "按来源和宿主任务号查询状态与退出码",
        Condition::Always,
    ),
    (
        "tasks.control",
        Method::Control,
        "控制指定任务",
        Condition::Always,
    ),
];

struct Management {
    home: PathBuf,
    bundled: PathBuf,
    tasks: tasks::Registry,
    catalog: Catalog,
    running: Option<Running>,
    aliases: BTreeMap<String, Value>,
}

impl Management {
    fn open(home: &Path, bundled: PathBuf) -> Result<Self, String> {
        Ok(Self {
            home: home.to_owned(),
            running: None,
            aliases: BTreeMap::new(),
            tasks: tasks::Registry::open(home, || {}),
            catalog: Catalog::load(home, &bundled, None)?,
            bundled,
        })
    }
    fn alias(&mut self, params: Value) -> Result<Value, String> {
        let Alias { name, target } =
            serde_json::from_value(params).map_err(|_| "请指定别名和完整命令目标。")?;
        if name.is_empty()
            || name.len() > 128
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            return Err("别名只能使用文字、数字、短横线和下划线。".into());
        }
        if target.is_null() {
            return Ok(json!({"removed":self.aliases.remove(&name).is_some()}));
        }
        if self.aliases.len() >= 128 || self.aliases.contains_key(&name) {
            return Err("别名已存在或已达上限，请先解除旧别名。".into());
        }
        if platform_name(&target).is_none()
            && !self.running.as_ref().is_some_and(|runtime| {
                runtime
                    .hub
                    .queries()
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["target"] == target))
            })
        {
            return Err("请从当前目录选择完整的命令目标。".into());
        }
        self.aliases.insert(name.clone(), target.clone());
        Ok(json!({"name":name,"target":target}))
    }
    fn execute(&mut self, mut command: Command, session: bool) -> Result<Value, String> {
        if command.method == "commands.invoke" {
            let Invocation { target, params } =
                serde_json::from_value(command.params).map_err(|_| "请提供命令目标和参数。")?;
            let target = if let Some(alias) = target.as_str() {
                self.aliases
                    .get(alias)
                    .cloned()
                    .ok_or("本次会话没有该别名。")?
            } else {
                target
            };
            if let Some(name) = platform_name(&target) {
                command.method = name.to_owned();
                command.params = params;
            } else {
                // 服务目标沿用原连接的完整身份。调用时由服务中心重新核对。
                command.params = json!({"target":target,"params":params});
            }
        }
        let (_, method, _, condition) = COMMANDS
            .iter()
            .find(|r| r.0 == command.method)
            .ok_or("当前无界面管理入口不支持此命令。")?;
        let running = self.running.is_some();
        condition.check(session, running)?;
        let current = self
            .running
            .as_ref()
            .map(|r| r.extensions.directory.snapshot());
        let catalog: &Catalog = current.as_deref().map_or(&self.catalog, |p| p);
        match method {
            Method::List => {
                let mut rows = Vec::with_capacity(COMMANDS.len());
                for (name, method, description, condition) in COMMANDS {
                    let reason = condition.check(session, running).err();
                    let mut row = json!({"method":name,"description":description,"available":reason.is_none(),"reason":reason});
                    if let Some(target) = method.platform(name) {
                        row["target"] = target;
                    }
                    if matches!(method, Method::Alias) {
                        row["aliases"] = json!(self.aliases);
                    }
                    if matches!(method, Method::Invoke)
                        && let Some(runtime) = &self.running
                    {
                        row["commands"] = runtime.hub.queries();
                    }
                    rows.push(row);
                }
                Ok(Value::Array(rows))
            }
            Method::Alias => self.alias(command.params),
            Method::Invoke => self
                .running
                .as_mut()
                .ok_or("尚未启动服务。")?
                .hub
                .query(command.params),
            Method::Start => {
                self.running
                    .get_or_insert_with(|| Running::start(&self.home, &self.tasks));
                Ok(json!({"running":true}))
            }
            Method::Services => {
                let Some(runtime) = self.running.as_mut() else {
                    return Err("请先使用 host.start 启动服务会话。".into());
                };
                runtime.hub.catalog(&Request {
                    id: command.id,
                    epoch: String::new(),
                    method: command.method,
                    params: Value::Null,
                })
            }
            Method::Status => Ok(
                json!({"mode":"headless","minimal":cfg!(minimal_host),"version":env!("CARGO_PKG_VERSION"),"running":self.running.is_some(),"warnings":catalog.warnings}),
            ),
            Method::Approvals => match &self.running {
                Some(runtime) => runtime.extensions.tools.approvals(),
                None => Book::open(&self.home).approvals().map(Value::Array),
            },
            Method::Revoke => match &self.running {
                Some(runtime) => runtime.extensions.tools.revoke_approval(command.params),
                None => Book::open(&self.home).revoke(command.params),
            },
            Method::Plugins => Ok(Value::Array(
                catalog
                    .plugins
                    .iter()
                    .map(|p| json!({"name":p.name,"enabled":p.enabled,"bundled":p.bundled}))
                    .collect(),
            )),
            Method::Inspect => {
                let name = command.params["name"].as_str().ok_or("请指定插件名称。")?;
                catalog
                    .plugins
                    .iter()
                    .find(|p| p.name == name)
                    .map(|p| p.package_view())
                    .ok_or_else(|| "找不到此安装。".into())
            }
            Method::Disable => {
                let Installation { name, stamp } = serde_json::from_value(command.params)
                    .map_err(|_| "请提供插件名称和安装修订。")?;
                // 当前管理进程独占资料，不运行插件。与桌面共用目录复核、服务解析和停用记录。
                let change = Change::disable(name.clone(), stamp);
                self.catalog = Catalog::load(&self.home, &self.bundled, Some(change))?;
                Ok(json!({"name":name,"enabled":false}))
            }
            Method::Result => {
                let target: TaskTarget = serde_json::from_value(command.params)
                    .map_err(|_| "请明确提供任务来源 source 和宿主任务号 taskId。")?;
                if target.source.trim().is_empty() || target.task_id.trim().is_empty() {
                    return Err("任务来源和宿主任务号不能为空。".into());
                }
                let row = self.tasks.handle(Request {
                    id: command.id,
                    epoch: String::new(),
                    method: "tasks.lookup".into(),
                    params: json!({"source":target.source,"taskId":target.task_id}),
                })?;
                Ok(task_result(target, row))
            }
            Method::Snapshot | Method::Lookup | Method::Control => self.tasks.handle(Request {
                id: command.id,
                epoch: String::new(),
                method: command.method,
                params: command.params,
            }),
            Method::Exit => Ok(json!({"exiting":true})),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskTarget {
    source: String,
    task_id: String,
}

// A successful lookup and a successful task are distinct. No branch here
// makes any claim about external writes, even after a clean stop.
fn task_result(target: TaskTarget, mut row: Value) -> Value {
    let code = match row["state"].as_str() {
        None => {
            row = json!({"taskId":target.task_id,"state":"unknown","terminal":false,
                "result":"没有可核对的任务记录，请查原启动回执和写入证据，不要重发。"});
            6
        }
        Some(_) if row["terminal"] != true => 2,
        Some(_) if row["timedOut"] == true => 5,
        Some("success") => 0,
        Some("stopped") => 4,
        Some(_) => 3,
    };
    row["source"] = json!(target.source);
    row["exitCode"] = json!(code);
    row
}

// 使用独立空目录执行真实管理命令，不在试运行期间载入用户插件或写入用户任务。
pub(crate) fn trial(root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir(root)?;
    let bundled = root.join("bundled");
    std::fs::create_dir(&bundled)?;
    let mut core = Management::open(root, bundled)?;
    let mut query = |method: &str| {
        core.execute(
            Command {
                id: 1,
                method: method.into(),
                params: Value::Null,
            },
            true,
        )
    };
    let status = query("host.status")?;
    if status["version"] != env!("CARGO_PKG_VERSION")
        || status["minimal"] != true
        || status["warnings"] != json!([])
        || query("plugins.list")? != json!([])
        || query("tools.approvals")? != json!([])
        || query("tasks.snapshot")?["active"] != json!([])
        || query("host.exit")?["exiting"] != true
    {
        return Err("最小宿主管理入口试运行失败。".into());
    }
    Ok(())
}

fn single(core: &mut Management, args: &[std::ffi::OsString]) -> Result<Value, String> {
    let (method, params) = match args {
        [method] => (method, Value::Null),
        [method, params] => (
            method,
            serde_json::from_str(params.to_str().ok_or("参数编码无效。")?)
                .map_err(|e| e.to_string())?,
        ),
        _ => return Err("用法为 --headless 方法名 [JSON参数] [--json]".into()),
    };
    core.execute(
        Command {
            id: 1,
            method: method.to_str().ok_or("命令编码无效。")?.into(),
            params,
        },
        false,
    )
}

pub(crate) fn serve(session: Session) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    let app = exe.parent().ok_or("找不到安装目录")?;
    if let Some(job) = Job::active(app)? {
        return Err(job.recovery_hint().into());
    }
    let mut core = Management::open(&session.root, app.join("plugins"))?;
    let mut args: Vec<_> = std::env::args_os().skip(2).collect();
    if !args.is_empty() {
        let structured = args.last().is_some_and(|a| a == "--json");
        if structured {
            args.pop();
        }
        let result = single(&mut core, &args);
        // Single invocations can only reach platform commands. A task
        // result has the same exit code through its full platform target.
        let code = result
            .as_ref()
            .ok()
            .and_then(|r| r["exitCode"].as_u64())
            .and_then(|n| u8::try_from(n).ok())
            .unwrap_or(0);
        let mut out = io::stdout().lock();
        match result {
            Ok(value) if structured => writeln!(out, "{}", json!({"result":value}))?,
            Ok(Value::Array(rows)) if args[0] == "commands.list" => {
                for row in rows {
                    writeln!(
                        out,
                        "{}  {}  {}",
                        row["method"].as_str().unwrap_or_default(),
                        row["description"].as_str().unwrap_or_default(),
                        row["reason"].as_str().unwrap_or("可用")
                    )?;
                }
            }
            Ok(value) => writeln!(out, "{value:#}")?,
            Err(message) => {
                if structured {
                    writeln!(out, "{}", json!({"error":message}))?;
                }
                return Err(message.into());
            }
        }
        return Ok(ExitCode::from(code));
    }
    // 标准输入可能长期空闲。由有界通道读取命令，服务维护及任务控制不依赖下一行输入。
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("management-input".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            let mut line = Vec::new();
            loop {
                line.clear();
                let command = match input.by_ref().take(65537).read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(n) if n > 65536 => Err("命令超过 64 KiB".to_owned()),
                    Ok(_) => serde_json::from_slice::<Command>(&line).map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                let last = match &command {
                    Ok(c) => c.method == "host.exit",
                    Err(_) => true,
                };
                if tx.send(command).is_err() || last {
                    break;
                }
            }
        })?;
    let mut output = io::stdout().lock();
    loop {
        let command = if let Some(runtime) = core.running.as_mut() {
            let _ = runtime.hub.poll();
            match rx.recv_timeout(runtime.hub.wait()) {
                Ok(command) => command?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(command) = rx.recv() else { break };
            command?
        };
        let id = command.id;
        let exit = command.method == "host.exit";
        let reply = match core.execute(command, true) {
            Ok(result) => json!({"id":id,"result":result}),
            Err(error) => json!({"id":id,"error":error}),
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
        if exit {
            break;
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_exit_codes_describe_the_task_not_the_lookup() {
        let code = |row| {
            task_result(
                TaskTarget {
                    source: "macro".into(),
                    task_id: "task".into(),
                },
                row,
            )["exitCode"]
                .clone()
        };
        assert_eq!(code(json!({"state":"success","terminal":true})), 0);
        assert_eq!(code(json!({"state":"stopping","terminal":false})), 2);
        assert_eq!(code(json!({"state":"error","terminal":true})), 3);
        assert_eq!(code(json!({"state":"stopped","terminal":true})), 4);
        assert_eq!(
            code(json!({"state":"error","terminal":true,"timedOut":true})),
            5
        );
        assert_eq!(code(Value::Null), 6);
    }
}
