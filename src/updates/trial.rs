//! 更新器作出提交决定前，不启动正常服务、不激活插件、不加载独立外壳。
//! 宿主中断后可继续完成同一次决定。
use super::{Interface, check_handshake, frontend, program};
use crate::plugins::{frontend::Defaults, install::defaults::Batch};
use rmt_protocol::Request;
use rmt_workbench::{
    deployment::{BAD, Decision, Job, PLAN},
    distribution::HOST,
    storage,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) struct Probe {
    pub ui: Interface,
    pub context: std::path::PathBuf,
    catalog: Value,
    epoch: Option<String>,
    phase: Phase,
}
#[derive(PartialEq, Debug)]
enum Phase {
    Opening,
    Linked,
    Listed,
    Inspected,
    Usable,
    Rejected,
}

impl Probe {
    pub fn usable(&self) -> bool {
        self.phase == Phase::Usable
    }
    pub fn finished(&self) -> bool {
        matches!(self.phase, Phase::Usable | Phase::Rejected)
    }

    pub fn handle(&mut self, request: &Request) -> std::result::Result<Value, String> {
        let reply = self.step(request);
        if reply.is_err() {
            self.phase = Phase::Rejected;
        }
        reply
    }

    fn step(&mut self, request: &Request) -> std::result::Result<Value, String> {
        let Request {
            epoch,
            method,
            params,
            ..
        } = request;
        if self
            .epoch
            .as_ref()
            .is_some_and(|expected| expected != epoch)
        {
            return Err(BAD.into());
        }
        match (&self.phase, method.as_str()) {
            (Phase::Opening, "updates.handshake") => {
                check_handshake(self.ui.page.api(), method, params)?;
                self.epoch = Some(epoch.clone());
                self.phase = Phase::Linked;
                Ok(json!({"trial":true}))
            }
            (Phase::Linked, "tools.catalog") => {
                interrupt("handshake", self.context.parent().ok_or(BAD)?);
                self.phase = Phase::Listed;
                Ok(self.catalog.clone())
            }
            (Phase::Listed, "updates.status") => {
                self.phase = Phase::Inspected;
                let recovery = ["/ui/index.html", "/ui/recovery.js"]
                    .iter()
                    .all(|path| rmt_workbench::shell::asset(path).is_some_and(|b| !b.is_empty()));
                Ok(json!({"recovery":recovery,"frontend":self.ui.status()}))
            }
            (Phase::Inspected, "updates.usable")
                if params["revision"] == self.catalog["revision"] =>
            {
                self.phase = Phase::Usable;
                Ok(Value::Null)
            }
            _ => Err("试运行仅允许检查工作台和插件兼容性。".into()),
        }
    }
}

// 候选使用空目录。没有真实插件、任务、授权或工作区资料。
pub(crate) fn candidate(bytes: &[u8], context: std::path::PathBuf) -> Result<Probe> {
    let page = frontend::Frontend::candidate(bytes)?;
    Ok(Probe {
        ui: Interface {
            handover: None,
            page,
            confirmed: false,
        },
        context,
        catalog: json!({"revision":1,"plugins":[],"tools":[],"warnings":[]}),
        epoch: None,
        phase: Phase::Opening,
    })
}

// 试运行和重启收尾都核对目标发行的外壳选择，不从版本标记写入程序文件。
fn check_distribution(root: &Path) -> Result<()> {
    let raw = storage::read(&root.join("rmt-version.json"), 24 * 1024 * 1024).map_err(|_| BAD)?;
    let meta: Value = serde_json::from_slice(&raw)?;
    let distribution = meta.get("distribution").ok_or(BAD)?;
    let expected = if cfg!(minimal_host) {
        Value::Null
    } else {
        Value::String(frontend::DEFAULT_NAME.into())
    };
    if meta["version"] != HOST
        || distribution["schema"] != 1
        || distribution.get("shell") != Some(&expected)
        || !distribution["files"].is_array()
        || meta.get("workbenchZip").is_some()
        || (!cfg!(minimal_host) && frontend::DEFAULT_NAME.is_empty())
    {
        return Err(BAD.into());
    }
    Ok(())
}

fn activate(job: &Job, home: &Path) -> Result<()> {
    if !job.dir.join(PLAN).is_file() {
        return Err(BAD.into());
    }
    let bundled = job.root.join("plugins");
    if (!cfg!(minimal_host) || bundled.try_exists()?) && dunce::canonicalize(&bundled)? != bundled {
        return Err(BAD.into());
    }
    check_distribution(&job.root)?;
    let expected =
        String::from_utf8(storage::read(&job.dir.join("managed"), 64).map_err(|_| BAD)?)?;
    let defaults = Defaults::new(&bundled);
    let pending = Batch::pending(home, &bundled)?;
    if pending.is_none() && Batch::completed(home, &bundled, &expected)? {
        job.finish()?;
        return Ok(());
    }
    let batch = if let Some(pending) = pending {
        pending
    } else {
        let (batch, warnings) = defaults.prepare(home, job.token.clone())?;
        if !warnings.is_empty() {
            return Err(warnings.join("\n").into());
        }
        batch
    };
    if batch.digest() != expected {
        return Err("试运行之后安装组合已变化，已保留插件和启用状态。".into());
    }
    batch.commit(home, &bundled, |name| defaults.package(name))?;
    job.finish()?;
    Ok(())
}

pub(crate) fn startup(
    home: &Path,
    probe: impl FnOnce(Probe) -> Result<()>,
    management: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let root = program()?;
    let token = std::env::args_os()
        .nth(1)
        .and_then(|arg| arg.to_str()?.strip_prefix("--updated=").map(str::to_owned));
    let Some(token) = token else {
        if let Some(job) = Job::active(&root)? {
            let lease = job.lease()?;
            lease
                .try_lock()
                .map_err(|_| "工作台正在升级，请稍候再试。")?;
            if job.decision(HOST)? != Some(Decision::Commit) {
                return Err(job.recovery_hint().into());
            }
            activate(&job, home)?;
        }
        return Ok(());
    };
    let job = Job::active(&root)?
        .filter(|job| job.token == token)
        .ok_or(BAD)?;
    let lease = job.lease()?;
    if !matches!(lease.try_lock(), Err(fs::TryLockError::WouldBlock)) {
        return Err("试运行缺少更新器。".into());
    }
    if !job.dir.join(PLAN).is_file() {
        return Err(BAD.into());
    }
    let bundled = root.join("plugins");
    let defaults = Defaults::new(&bundled);
    if Batch::pending(home, &bundled)?.is_some() {
        return Err("请先完成先前的插件安装。".into());
    }
    let (batch, warnings) = defaults.prepare(home, token)?;
    if !warnings.is_empty() {
        return Err(warnings.join("\n").into());
    }
    let catalog = batch.preview(home, &job.dir.join("preview"), |name| {
        defaults.package(name)
    })?;
    check_distribution(&root)?;
    storage::write(&job.dir.join("managed"), batch.digest().as_bytes()).map_err(|_| BAD)?;
    interrupt("before-handshake", &job.dir);
    if cfg!(minimal_host) {
        management(&job.dir.join("management"))?;
        interrupt("handshake", &job.dir);
    } else {
        let ui = Interface {
            handover: None,
            page: frontend::Frontend::trial()?,
            confirmed: false,
        };
        probe(Probe {
            ui,
            context: job.dir.join("webview"),
            catalog,
            epoch: None,
            phase: Phase::Opening,
        })?;
    }
    storage::write(
        &job.dir.join("ready"),
        format!("{}:{HOST}", std::process::id()).as_bytes(),
    )
    .map_err(|_| BAD)?;
    interrupt("ready", &job.dir);
    let start = Instant::now();
    loop {
        match lease.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(90) => {
                thread::sleep(Duration::from_millis(80))
            }
            Err(e) => return Err(e.into()),
        }
    }
    if job.decision(HOST)? != Some(Decision::Commit) {
        return Err(job.recovery_hint().into());
    }
    activate(&job, home)
}

fn interrupt(_point: &str, _job: &Path) {
    #[cfg(all(feature = "architecture-e2e", debug_assertions, windows))]
    if std::env::var("RMT_TEST_TRIAL_EXIT").as_deref() == Ok(_point)
        && std::env::var_os("RMT_ARCHITECTURE_DESKTOP").is_some()
        && std::env::current_exe().is_ok_and(|p| p.starts_with(std::env::temp_dir()))
    {
        let _ = fs::write(_job.join("test-exit"), _point);
        std::process::exit(77);
    }
}

#[test]
fn trial_requires_distribution_with_the_expected_shell() {
    let root = std::env::temp_dir().join(format!("trial-marker-{}", storage::unique()));
    fs::create_dir(&root).unwrap();
    for marker in [
        json!({"version":HOST}),
        json!({"version":HOST,"distribution":{"schema":1,"shell":"unrelated-shell","files":[]}}),
    ] {
        fs::write(root.join("rmt-version.json"), marker.to_string()).unwrap();
        assert!(check_distribution(&root).is_err());
    }
    fs::remove_dir_all(&root).unwrap();
}
