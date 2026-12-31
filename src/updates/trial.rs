//! Application/profile transaction. No normal service, extension activation,
//! profile migration or independently selected UI starts until the updater
//! makes its final decision. A lost host can finish the same decision later.
use super::{Interface, check_handshake, frontend, program};
use crate::plugins::{frontend::Defaults, install::defaults::Batch};
use base64::prelude::*;
use rmt_protocol::Request;
use rmt_workbench::{
    deployment::{BAD, Job, PLAN},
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

// The short-lived 0.9.5/6 format embeds the shell in the version marker.
// Read it without changing either application file before the decision.
fn embedded(root: &Path) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let raw = storage::read(&root.join("rmt-version.json"), 24 * 1024 * 1024).map_err(|_| BAD)?;
    let mut meta: Value = serde_json::from_slice(&raw)?;
    if meta["version"] != HOST {
        return Err(BAD.into());
    }
    if let Some(distribution) = meta.get("distribution") {
        let expected = if cfg!(minimal_host) {
            Value::Null
        } else {
            Value::String(frontend::DEFAULT_NAME.into())
        };
        if distribution["schema"] != 1
            || distribution.get("shell") != Some(&expected)
            || meta.get("workbenchZip").is_some()
            || (!cfg!(minimal_host) && frontend::DEFAULT_NAME.is_empty())
        {
            return Err(BAD.into());
        }
    } else if cfg!(minimal_host) {
        return Err(BAD.into());
    }
    let Some(value) = meta.as_object_mut().and_then(|m| m.remove("workbenchZip")) else {
        return Ok(None);
    };
    let bytes = BASE64_STANDARD.decode(value.as_str().ok_or(BAD)?)?;
    frontend::verify_default(&bytes)?;
    Ok(Some((bytes, serde_json::to_vec(&meta)?)))
}

fn activate(job: &Job, home: &Path) -> Result<()> {
    let bundled = job.root.join("plugins");
    let staged = job.dir.join("stage/plugins");
    if (!cfg!(minimal_host) || bundled.try_exists()?) && dunce::canonicalize(&bundled)? != bundled {
        return Err(BAD.into());
    }
    if let Some((bytes, meta)) = embedded(&job.root)? {
        storage::write(
            &bundled.join(format!("{}.zip", frontend::DEFAULT_NAME)),
            &bytes,
        )
        .map_err(|_| BAD)?;
        storage::write(&job.root.join("rmt-version.json"), &meta).map_err(|_| BAD)?;
    }
    let expected =
        String::from_utf8(storage::read(&job.dir.join("managed"), 64).map_err(|_| BAD)?)?;
    let defaults = Defaults::new(&bundled, Some(&staged));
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
            if !job.committed(HOST)? {
                return Err(job.recovery_hint().into());
            }
            activate(&job, home)?;
        }
        return Ok(());
    };
    let job = Job::at(&root, &token)?;
    let lease = job.lease()?;
    if !matches!(lease.try_lock(), Err(fs::TryLockError::WouldBlock)) {
        return Err("试运行缺少更新器。".into());
    }
    let bundled = root.join("plugins");
    let staged = job.dir.join("stage/plugins");
    let defaults = Defaults::new(&bundled, Some(&staged));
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
    let shell = embedded(&root)?;
    storage::write(&job.dir.join("managed"), batch.digest().as_bytes()).map_err(|_| BAD)?;
    interrupt("before-handshake", &job.dir);
    if cfg!(minimal_host) {
        management(&job.dir.join("management"))?;
        interrupt("handshake", &job.dir);
    } else {
        let ui = Interface {
            handover: None,
            page: frontend::Frontend::trial(shell.as_ref().map(|(bytes, _)| bytes.as_slice()))?,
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
    // A failed old updater cannot clear a new-format locator. A subsequent
    // verified 0.9.7 trial may supersede that exact uncommitted attempt.
    if let Some(prior) = Job::active(&root)?
        && prior.token != job.token
        && !prior.dir.join(PLAN).try_exists()?
    {
        let old = prior.lease()?;
        old.try_lock()?;
        if !prior.committed(HOST)? {
            prior.finish()?;
        }
    }
    job.begin()?;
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
    if !job.committed(HOST)? {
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
fn reject_marker_for_another_shell_before_trial() {
    let root = std::env::temp_dir().join(format!("trial-marker-{}", storage::unique()));
    fs::create_dir(&root).unwrap();
    let marker = serde_json::json!({"version":HOST,"distribution":{"schema":1,"shell":"unrelated-shell","files":[]}});
    fs::write(root.join("rmt-version.json"), marker.to_string()).unwrap();
    let rejected = embedded(&root).is_err();
    fs::remove_dir_all(&root).unwrap();
    assert!(rejected);
}
