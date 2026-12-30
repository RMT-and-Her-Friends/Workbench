//! The plugin selects a named pipeline, never executable paths, arguments or
//! shell text. Grants are local, tied to the exact installed plugin stamp.
mod task;
use super::*;
use serde::Deserialize;
use std::{fs, io::Seek, path::Path};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    stamp: String,
    projects: HashMap<String, Project>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    cwd: PathBuf,
    stages: Vec<Stage>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    name: String,
    exe: PathBuf,
    args: Vec<String>,
    #[serde(default)]
    artifacts: Vec<PathBuf>,
}
#[derive(Default)]
pub(super) struct Pool {
    jobs: HashMap<String, Job>,
}
struct Job {
    activation: Activation,
    stop: Sender,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.stop.try_send(json!({"control":"stop"}));
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}
impl Pool {
    pub fn sweep(&mut self, catalog: &Publication) {
        self.jobs.retain(|_, job| {
            job.worker.as_ref().is_some_and(|t| !t.is_finished()) && catalog.active(&job.activation)
        })
    }
    pub fn idle(&self, name: Option<&str>) -> bool {
        self.jobs.values().all(|job| {
            name.is_some_and(|n| job.activation.name != n)
                || job.worker.as_ref().is_none_or(|t| t.is_finished())
        })
    }
    pub fn handle(
        &mut self,
        directory: &Arc<Directory>,
        delivery: &Output,
        root: &Path,
        req: &Request,
    ) -> Result<Value, String> {
        let catalog = directory.snapshot();
        let p = &req.params;
        let plugin = p["caller"].as_str().ok_or("未指定插件")?;
        let stamp = p["stamp"].as_str().ok_or("未指定版本")?;
        let activation = catalog.caller(p).ok_or("调用方已停用或发生变化。")?;
        if !catalog
            .with_frontend(plugin, stamp, |frontend| {
                frontend["permissions"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|p| p == "process.run"))
            })
            .unwrap_or(false)
        {
            return Err("未声明进程权限".into());
        }
        let bytes = rmt_workbench::storage::read(&root.join("process-grants.json"), 1024 * 1024)
            .map_err(|_| "尚未授权构建项目")?;
        let mut grants: HashMap<String, Grant> =
            serde_json::from_slice(&bytes).map_err(|_| "进程授权文件无效")?;
        let grant = grants
            .remove(plugin)
            .filter(|g| g.stamp == stamp)
            .ok_or("插件版本未获得项目授权")?;
        if req.method == "process.projects" {
            return Ok(json!(grant.projects.keys().collect::<Vec<_>>()));
        }
        if req.method == "process.output" {
            let id = p["id"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() < 96
                        && s.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
                })
                .ok_or("运行编号无效")?;
            let step = p["step"]
                .as_u64()
                .filter(|n| (1..=24).contains(n))
                .ok_or("阶段编号无效")?;
            let dir = root.join("builds").join(id);
            let path = dir.join(format!("{step}.log"));
            if dunce::canonicalize(&path).as_ref().ok() != Some(&path)
                || rmt_workbench::storage::read(&dir.join("owner"), 256)
                    .ok()
                    .as_deref()
                    != Some(format!("{plugin}:{stamp}").as_bytes())
            {
                return Err("无权读取此构建输出".into());
            }
            let mut file = fs::File::open(&path).map_err(|_| "日志不可读")?;
            let offset = p["offset"].as_u64().unwrap_or_default();
            file.seek(std::io::SeekFrom::Start(offset))
                .map_err(|_| "日志位置无效")?;
            let mut data = vec![];
            file.take(16384)
                .read_to_end(&mut data)
                .map_err(|_| "日志不可读")?;
            use base64::Engine;
            return Ok(
                json!({"offset":offset+data.len() as u64,"data":base64::engine::general_purpose::STANDARD.encode(data)}),
            );
        }
        let name = p["project"].as_str().ok_or("未指定项目")?.to_owned();
        let project = grant
            .projects
            .into_iter()
            .find(|(id, _)| *id == name)
            .map(|(_, p)| p)
            .ok_or("项目未授权")?;
        validate(&project)?;
        self.sweep(&catalog);
        let path = project.cwd.to_string_lossy().to_lowercase();
        if self.jobs.contains_key(&path) || self.jobs.len() >= 4 {
            return Err("项目已在执行或运行队列已满".into());
        }
        let run = task::Run::admit(delivery, activation, &name)?;
        if run.stopped(Duration::ZERO) || !directory.snapshot().active(activation) {
            run.report(json!({"state":"stopped","result":"任务已停止或原调用方已停用"}));
            return Err("任务已停止或原调用方已停用，项目未启动。".into());
        }
        let response = json!({"id":run.id,"taskId":run.task_id});
        let dir = root.join("builds").join(&run.id);
        if let Err(detail) = prepare_output(&dir, plugin, stamp) {
            run.report(json!({"state":"error","result":detail}));
            return Err(detail);
        }
        let stop = run.control.clone();
        let owner = activation.clone();
        let directory = directory.clone();
        let worker = thread::Builder::new()
            .name("project-pipeline".into())
            .spawn(move || run_project(run, owner, directory, project, dir))
            .map_err(|_| "无法启动项目执行器")?;
        self.jobs.insert(
            path,
            Job {
                activation: activation.clone(),
                stop,
                worker: Some(worker),
            },
        );
        Ok(response)
    }
}
fn prepare_output(dir: &Path, plugin: &str, stamp: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| "无法准备独立输出目录")?;
    if dunce::canonicalize(dir).ok().as_deref() != Some(dir) {
        return Err("输出目录必须是普通本地目录".into());
    }
    rmt_workbench::storage::write(&dir.join("owner"), format!("{plugin}:{stamp}").as_bytes())
        .map_err(|_| "无法记录构建归属".into())
}

fn run_project(
    run: task::Run,
    owner: Activation,
    directory: Arc<Directory>,
    project: Project,
    dir: PathBuf,
) {
    run.report(json!({"state":"running"}));
    let mut artifacts = Vec::new();
    let result = execute(
        project,
        &dir,
        |wait| run.stopped(wait) || !directory.snapshot().active(&owner),
        &mut artifacts,
        |step, label| {
            let data = json!({"plugin":owner.name,"step":step,"stage":label});
            crate::journal::record("app", "info", &run.id, "执行已授权项目阶段", data);
            run.report(
                json!({"step":step,"stage":label,"artifacts":artifacts_for_stage(&dir,step)}),
            );
        },
    );
    let (state, summary) = match result {
        Ok(true) => ("success", "全部阶段通过".to_owned()),
        Ok(false) => ("stopped", "执行已停止".to_owned()),
        Err(e) => ("error", e),
    };
    let level = if state == "error" { "error" } else { "info" };
    let data = json!({"plugin":owner.name,"state":state});
    crate::journal::record("app", level, &run.id, "项目执行结束", data);
    run.report(json!({"state":state,"result":summary,"stage":"结束","artifacts":artifacts}));
}

fn validate(project: &Project) -> Result<(), String> {
    if !project.cwd.is_absolute()
        || dunce::canonicalize(&project.cwd).as_ref().ok() != Some(&project.cwd)
        || !project.cwd.is_dir()
        || project.stages.is_empty()
        || project.stages.len() > 24
    {
        return Err("无效项目目录或阶段".into());
    }
    for s in &project.stages {
        if !s.exe.is_absolute()
            || !s.exe.is_file()
            || dunce::canonicalize(&s.exe).as_ref().ok() != Some(&s.exe)
            || s.artifacts.iter().any(|p| {
                p.components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            })
        {
            return Err("请核对已授权的程序与产物路径".into());
        }
    }
    Ok(())
}
fn artifacts_for_stage(dir: &Path, step: usize) -> Vec<PathBuf> {
    vec![dir.join(format!("{step}.log"))]
}
// Local project grants select the exact commands. They do not grant those
// commands access to service inputs or unrelated ambient credentials.
fn build_environment(cmd: &mut Command) {
    cmd.env_clear();
    for key in [
        "PATH",
        "PATHEXT",
        "SystemRoot",
        "SystemDrive",
        "ComSpec",
        "WINDIR",
        "TEMP",
        "TMP",
        "TMPDIR",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "COMMONPROGRAMFILES",
        "USERPROFILE",
        "HOME",
        "HOMEDRIVE",
        "HOMEPATH",
        "LANG",
        "LC_ALL",
        "USERNAME",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "OS",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "RUSTUP_TOOLCHAIN",
        "VSINSTALLDIR",
        "VCINSTALLDIR",
        "VCToolsInstallDir",
        "VCToolsRedistDir",
        "WindowsSdkDir",
        "WindowsSDKVersion",
        "INCLUDE",
        "LIB",
        "LIBPATH",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
}
fn execute(
    project: Project,
    dir: &Path,
    stopped: impl Fn(Duration) -> bool,
    artifacts: &mut Vec<PathBuf>,
    mut on_step: impl FnMut(usize, &str),
) -> Result<bool, String> {
    for (i, stage) in project.stages.into_iter().enumerate() {
        if stopped(Duration::ZERO) {
            return Ok(false);
        }
        let log = artifacts_for_stage(dir, i + 1).remove(0);
        let file = fs::File::create_new(&log).map_err(|_| "无法创建构建日志")?;
        artifacts.push(log.clone());
        on_step(i + 1, &stage.name);
        let mut cmd = Command::new(stage.exe);
        build_environment(&mut cmd);
        cmd.current_dir(&project.cwd)
            .args(stage.args)
            .env("RMT_BUILD_OUTPUT", dir)
            .env("CARGO_TARGET_DIR", dir.join("target"))
            .stdin(Stdio::null())
            .stderr(file.try_clone().map_err(|_| "无法打开错误输出")?)
            .stdout(file);
        // Progress delivery can take long enough for a stop, disable
        // and even a re-enable of the exact same package to finish.
        if stopped(Duration::ZERO) {
            return Ok(false);
        }
        let mut tree = tree::Tree::spawn(&mut cmd)?;
        let status = loop {
            if let Some(status) = tree.child.try_wait().map_err(|e| e.to_string())? {
                break Some(status);
            }
            if stopped(Duration::from_millis(50)) {
                break None;
            }
        };
        // An artifact can still be changing after the stage leader exits.
        // Close and verify the group before inspection or the next stage.
        if !tree.reap() {
            return Err("无法确认构建阶段的进程组已退出".into());
        }
        let Some(status) = status else {
            return Ok(false);
        };
        if !status.success() {
            let mut tail = Vec::new();
            if let Ok(mut f) = fs::File::open(&log) {
                let offset = f
                    .metadata()
                    .map(|m| m.len().saturating_sub(2048))
                    .unwrap_or_default();
                let _ = f.seek(std::io::SeekFrom::Start(offset));
                let _ = f.take(2048).read_to_end(&mut tail);
            }
            return Err(format!(
                "{} 失败，{status}\n{}",
                stage.name,
                String::from_utf8_lossy(&tail)
            ));
        }
        for path in stage.artifacts {
            let path = dir.join(path);
            if !path.is_file() || dunce::canonicalize(&path).as_ref().ok() != Some(&path) {
                return Err("未生成声明的产物".into());
            }
            artifacts.push(path);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_commands_cannot_inherit_service_bindings() {
        let mut cmd = Command::new("unused");
        cmd.env("RMT_SERVICE_INPUT_example_TOKEN", "sensitive")
            .env("RMT_INPUT_TOKEN", "sensitive")
            .env("UNRELATED_KEY", "sensitive");
        build_environment(&mut cmd);
        assert!(
            cmd.get_envs()
                .all(|(_, v)| v.is_none_or(|v| v != "sensitive"))
        );
    }

    #[test]
    fn stage_completion_and_cancellation_share_the_process_owner() {
        let dir = dunce::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rmt-pipeline-{}", rmt_workbench::storage::unique()));
        fs::create_dir(&dir).unwrap();
        let node = rmt_workbench::platform::installed_program(if cfg!(windows) {
            "node.exe"
        } else {
            "node"
        })
        .expect("Node.js is required for the build fixture");
        let project = Project {
            cwd: dir.clone(),
            stages: [
                (
                    "emit",
                    "require('node:fs').writeFileSync('output.txt','ready')",
                ),
                ("wait", "setTimeout(()=>process.exit(1),10000)"),
                ("unreached", "process.exit(1)"),
            ]
            .into_iter()
            .map(|(name, script)| Stage {
                name: name.to_owned(),
                exe: node.clone(),
                args: vec!["-e".into(), script.into()],
                artifacts: if name == "emit" {
                    vec!["output.txt".into()]
                } else {
                    vec![]
                },
            })
            .collect(),
        };
        validate(&project).unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let mut files = vec![];
        let mut stages = vec![];
        let completed = execute(
            project,
            &dir,
            |wait| rx.recv_timeout(wait).is_ok(),
            &mut files,
            |i, name| {
                stages.push(name.to_owned());
                if i == 2 {
                    tx.send(json!({"control":"stop"})).unwrap();
                }
            },
        )
        .unwrap();
        assert!(!completed);
        assert_eq!(stages, ["emit", "wait"]);
        assert_eq!(
            files,
            ["1.log", "output.txt", "2.log"].map(|name| dir.join(name))
        );
        assert_eq!(fs::read_to_string(&files[1]).unwrap(), "ready");
        fs::remove_dir_all(dir).unwrap();
    }
}
