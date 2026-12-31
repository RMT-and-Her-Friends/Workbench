//! 本机管理入口只接收启动进程提供的标准输入，不启动外壳和业务服务。
use super::{Request, tasks};
use crate::{plugins::Catalog, wake::Owner};
use rmt_workbench::{deployment::Job, session::Session};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

struct Management {
    tasks: tasks::Registry,
    catalog: Catalog,
}

impl Management {
    fn execute(&self, command: Command) -> Result<Value, String> {
        match command.method.as_str() {
            "host.status" => Ok(
                json!({"mode":"headless","version":env!("CARGO_PKG_VERSION"),"warnings":self.catalog.warnings}),
            ),
            "plugins.list" => Ok(Value::Array(
                self.catalog
                    .plugins
                    .iter()
                    .map(|p| json!({"name":p.name,"enabled":p.enabled,"bundled":p.bundled}))
                    .collect(),
            )),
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

pub(crate) fn serve(session: Session, _owner: Owner) -> Result<(), Box<dyn std::error::Error>> {
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    let app = exe.parent().ok_or("找不到安装目录")?;
    if let Some(job) = Job::active(app)? {
        return Err(job.recovery_hint().into());
    }
    let core = Management {
        tasks: tasks::Registry::open(&session.root, || {}),
        catalog: Catalog::load(&session.root, &app.join("plugins"), None)?,
    };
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
