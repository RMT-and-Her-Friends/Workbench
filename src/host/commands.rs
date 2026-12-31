//! 本机管理入口只接收启动进程提供的标准输入，不启动外壳和业务服务。
use super::{Request, tasks};
use crate::permissions::Book;
use crate::plugins::{Catalog, Change};
use rmt_workbench::{deployment::Job, session::Session};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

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

struct Management {
    home: PathBuf,
    bundled: PathBuf,
    tasks: tasks::Registry,
    catalog: Catalog,
}

impl Management {
    fn open(home: &Path, bundled: PathBuf) -> Result<Self, String> {
        Ok(Self {
            home: home.to_owned(),
            tasks: tasks::Registry::open(home, || {}),
            catalog: Catalog::load(home, &bundled, None)?,
            bundled,
        })
    }
    fn execute(&mut self, command: Command) -> Result<Value, String> {
        match command.method.as_str() {
            "host.status" => Ok(
                json!({"mode":"headless","minimal":cfg!(minimal_host),"version":env!("CARGO_PKG_VERSION"),"warnings":self.catalog.warnings}),
            ),
            "tools.approvals" => Book::open(&self.home).approvals().map(Value::Array),
            "tools.revoke" => Book::open(&self.home).revoke(command.params),
            "plugins.list" => Ok(Value::Array(
                self.catalog
                    .plugins
                    .iter()
                    .map(|p| json!({"name":p.name,"enabled":p.enabled,"bundled":p.bundled}))
                    .collect(),
            )),
            "plugins.inspect" => {
                let name = command.params["name"].as_str().ok_or("请指定插件名称。")?;
                self.catalog
                    .plugins
                    .iter()
                    .find(|p| p.name == name)
                    .map(|p| p.package_view())
                    .ok_or_else(|| "找不到此安装。".into())
            }
            "plugins.disable" => {
                let Installation { name, stamp } = serde_json::from_value(command.params)
                    .map_err(|_| "请提供插件名称和安装修订。")?;
                // 当前管理进程独占资料，不运行插件。与桌面共用目录复核、服务解析和停用记录。
                let change = Change::disable(name.clone(), stamp);
                self.catalog = Catalog::load(&self.home, &self.bundled, Some(change))?;
                Ok(json!({"name":name,"enabled":false}))
            }
            "tasks.snapshot" | "tasks.lookup" | "tasks.control" => self.tasks.handle(Request {
                id: command.id,
                epoch: String::new(),
                method: command.method,
                params: command.params,
            }),
            "host.exit" => Ok(json!({"exiting":true})),
            _ => Err("当前无界面管理入口不支持此命令。".into()),
        }
    }
}

// 使用独立空目录执行真实管理命令，不在试运行期间载入用户插件或写入用户任务。
pub(crate) fn trial(root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir(root)?;
    let bundled = root.join("bundled");
    std::fs::create_dir(&bundled)?;
    let mut core = Management::open(root, bundled)?;
    let mut query = |method: &str| {
        core.execute(Command {
            id: 1,
            method: method.into(),
            params: Value::Null,
        })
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

pub(crate) fn serve(session: Session) -> Result<(), Box<dyn std::error::Error>> {
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    let app = exe.parent().ok_or("找不到安装目录")?;
    if let Some(job) = Job::active(app)? {
        return Err(job.recovery_hint().into());
    }
    let mut core = Management::open(&session.root, app.join("plugins"))?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.by_ref().take(65537).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.len() > 65536 {
            return Err("命令超过 64 KiB".into());
        }
        let command: Command = serde_json::from_slice(&line)?;
        let id = command.id;
        let exit = command.method == "host.exit";
        let reply = match core.execute(command) {
            Ok(result) => json!({"id":id,"result":result}),
            Err(error) => json!({"id":id,"error":error}),
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
        if exit {
            break;
        }
    }
    Ok(())
}
