//! Only the workbench UI can submit an update. Nothing here is an MCP tool.
//! A single worker owns a bounded upload and the exact bytes reviewed by the user.
mod online;
use crate::{
    frontend::{self, Frontend},
    mcp::Registry,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const EXPIRED: &str = "预览已过期，请重新选择文件。";
const INVALID: &str = "安装包不完整，请重新选择。";
const MAX_PACKAGE: usize = 128 * 1024 * 1024;
const CHUNK: usize = 384 * 1024;
pub(crate) const IDLE: Duration = Duration::from_secs(10 * 60);

// Check the interface contract, not the availability of user data, providers
// or individual tools. Never confirm an incompatible trial installation.
fn check_handshake(api: u32, method: &str, params: &Value) -> Result<(), String> {
    const AVAILABLE: &[&str] = &[
        "tools.catalog",
        "tasks.v1",
        "sdk.workbench.v1",
        "sdk.lifecycle.v1",
        "sdk.workspace.v1",
        "sdk.workspace.v2",
        "sdk.workspace.v3",
        "tools.sourcePolicy",
    ];
    if method != "updates.handshake" || api != frontend::UI_API || params["api"] != api {
        return Err("界面和宿主的接口版本不一致，请恢复默认工作台。".into());
    }
    let required = params["requires"].as_array().ok_or(INVALID)?;
    if !required.iter().any(|s| s == "tools.sourcePolicy")
        || !required.iter().any(|s| s == "sdk.workbench.v1")
        || required
            .iter()
            .any(|name| !name.as_str().is_some_and(|s| AVAILABLE.contains(&s)))
    {
        return Err("当前宿主不支持界面所需的操作，请升级工作台。".into());
    }
    Ok(())
}

pub(crate) struct Interface {
    page: Frontend,
    pub(crate) modules: std::sync::Weak<crate::mcp::Registry>,
    pub(crate) confirmed: bool,
}
impl Interface {
    pub(crate) fn open(root: &Path, builtin: bool) -> Self {
        let page = frontend::load(root, builtin);
        // Even the shipped workbench is now an independent plugin. Only
        // the embedded recovery page is exempt from the startup handshake.
        let confirmed = page.recovery();
        Self {
            page,
            modules: Default::default(),
            confirmed,
        }
    }
    pub(crate) fn fallback(&mut self, root: &Path) {
        if self.confirmed {
            return;
        }
        let _ = self.page.failed(root);
        self.page.rescue();
        self.confirmed = true;
    }
    pub(crate) fn asset(&self, path: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
        if path.starts_with("/sdk/") {
            return rmt_workbench::shell::asset(path).map(std::borrow::Cow::Borrowed);
        }
        self.page.asset(path)
    }
    fn status(&self) -> Value {
        self.page.status()
    }
    fn ready(&mut self, root: &Path) -> Result<Value, String> {
        if self.page.recovery() {
            return Err("恢复界面无法确认工作台已启动。".into());
        }
        if !self.confirmed {
            self.page.ready(root)?;
            self.confirmed = true;
        }
        Ok(self.status())
    }
}

struct Upload {
    online: Option<rmt_workbench::distribution::Item>,
    ticket: String,
    epoch: String,
    kind: String,
    size: usize,
    bytes: Vec<u8>,
    preview: Option<Value>,
    touched: Instant,
}
impl Upload {
    fn begin(epoch: &str, params: &Value) -> Result<Self, String> {
        let kind = params["kind"].as_str().ok_or(INVALID)?;
        let max = match kind {
            "frontend" => frontend::release::MAX_UI,
            "plugin" => MAX_PACKAGE,
            _ => return Err(INVALID.into()),
        };
        let size = params["size"]
            .as_u64()
            .filter(|v| *v > 0 && *v <= max as u64)
            .ok_or("文件为空或超出安装包大小限制。")?;
        Ok(Self {
            online: None,
            ticket: rmt_workbench::token().map_err(|_| "无法创建预览。")?,
            epoch: epoch.into(),
            kind: kind.into(),
            size: size as usize,
            bytes: Vec::new(),
            preview: None,
            touched: Instant::now(),
        })
    }

    fn append(&mut self, p: &Value) -> Result<Value, String> {
        let data = p["data"].as_str().ok_or(INVALID)?;
        if self.preview.is_some()
            || p["offset"].as_u64() != Some(self.bytes.len() as u64)
            || data.is_empty()
            || data.len() > CHUNK * 4 / 3
        {
            return Err(INVALID.into());
        }
        let part = STANDARD.decode(data).map_err(|_| INVALID)?;
        if self.bytes.len() + part.len() > self.size {
            return Err(INVALID.into());
        }
        self.bytes.extend(part);
        self.touched = Instant::now();
        Ok(json!(self.bytes.len()))
    }

    fn plugin(&self) -> Result<(&[u8], bool), String> {
        if self.bytes.starts_with(frontend::release::PLUGIN) {
            Ok((frontend::plugin_payload(&self.bytes)?, true))
        } else if self.bytes.starts_with(b"PK\x03\x04") {
            Ok((&self.bytes, false))
        } else {
            Err("请选择插件 ZIP 或已签名的 .rmtplugin 包。".into())
        }
    }
}

pub(crate) struct Service {
    home: PathBuf,
    ui: Arc<Mutex<Interface>>,
    registry: Arc<Registry>,
    upload: Option<Upload>,
    online: online::Online,
}
impl Service {
    pub(crate) fn new(home: PathBuf, ui: Arc<Mutex<Interface>>, registry: Arc<Registry>) -> Self {
        Self {
            home,
            ui,
            registry,
            upload: None,
            online: online::Online::default(),
        }
    }
    pub(crate) fn restart_slot(&self) -> Restart {
        self.online.restart.clone()
    }
    pub(crate) fn expire(&mut self) {
        if self
            .upload
            .as_ref()
            .is_some_and(|u| u.touched.elapsed() >= IDLE)
        {
            self.upload = None
        }
    }
    pub(crate) fn handle(&mut self, epoch: &str, method: &str, p: &Value) -> Result<Value, String> {
        self.expire();
        match method {
            "updates.ready" | "updates.handshake" => {
                let mut ui = self.ui.lock().unwrap();
                check_handshake(ui.page.api(), method, p)?;
                let status = ui.ready(&self.home)?;
                acknowledge();
                return Ok(status);
            }
            "updates.settings" => return self.settings(p),
            "updates.check" => return self.check(p),
            "updates.download" => return self.download(epoch, p),
            "updates.progress" => return self.progress(epoch, p),
            "updates.prepare" => return self.prepare(epoch, p),
            "updates.uninstall" => {
                return self.registry.uninstall(
                    p["name"].as_str().ok_or(INVALID)?,
                    p["stamp"].as_str().ok_or(INVALID)?,
                );
            }
            "updates.status" => {
                let ui = self.ui.lock().unwrap().status();
                return Ok(json!({"ui":ui,
                "frontend":frontend::status(&self.home),"plugins":self.registry.package_list()}));
            }
            "updates.begin" => {
                let upload = Upload::begin(epoch, p)?;
                let reply = json!({"ticket":upload.ticket,"chunk":CHUNK});
                self.upload = Some(upload);
                return Ok(reply);
            }
            "updates.rollbackPlugin" => {
                let name = p["name"].as_str().ok_or(INVALID)?;
                let stamp = p["stamp"].as_str().ok_or(INVALID)?;
                return self.registry.change_package(name, stamp, None);
            }
            "updates.rollbackUI" => return frontend::rollback(&self.home),
            "updates.resetUI" => return frontend::reset(&self.home),
            _ => {}
        }
        let upload = self
            .upload
            .as_mut()
            .filter(|u| u.epoch == epoch && p["ticket"] == u.ticket)
            .ok_or(EXPIRED)?;
        match method {
            "updates.cancel" => {
                self.upload = None;
                Ok(Value::Null)
            }
            "updates.append" => upload.append(p),
            "updates.preview" => {
                if upload.bytes.len() != upload.size {
                    return Err(INVALID.into());
                }
                let info = if upload.kind == "frontend" {
                    frontend::inspect(&self.home, &upload.bytes)?
                } else {
                    let (bytes, signed) = upload.plugin()?;
                    if frontend::release::is_workbench(bytes)? {
                        frontend::inspect(&self.home, &upload.bytes)?
                    } else {
                        self.registry.inspect_plugin(bytes, signed)?
                    }
                };
                if let Some(item) = &upload.online {
                    if info["version"] != item.version
                        || (info["kind"] == "frontend") != (item.kind == "frontend")
                        || (item.kind == "frontend"
                            && (info["signed"] != true
                                || info["name"]
                                    .as_str()
                                    .is_some_and(|name| name != "rmt-workbench-ui")))
                    {
                        return Err(INVALID.into());
                    }
                    if upload.kind == "plugin" {
                        if info["name"] != item.name
                            || info["signed"] != (item.origin != "community")
                        {
                            return Err("下载包与签名目录中的插件身份不符。".into());
                        }
                        if let Some(v) = info["installedVersion"].as_str()
                            && !rmt_workbench::distribution::newer(&item.version, v)
                        {
                            return Err("已安装相同或更高版本。".into());
                        }
                        if let Some(runtime) = info["runtimeRequirement"].as_object() {
                            crate::plugins::online_requirements(&json!({"runtime":runtime}))?;
                        }
                    }
                }
                upload.preview = Some(info.clone());
                upload.touched = Instant::now();
                Ok(info)
            }
            "updates.install" => {
                let upload = self.upload.take().ok_or(EXPIRED)?;
                let info = upload.preview.as_ref().ok_or(EXPIRED)?;
                if info["kind"] == "frontend" {
                    return frontend::install(&self.home, &upload.bytes, info);
                }
                let (bytes, signed) = upload.plugin()?;
                let name = info["name"].as_str().ok_or(INVALID)?;
                if upload.online.is_some() && !signed {
                    return self.registry.community(name, bytes, info);
                }
                self.registry
                    .change_package(name, "", Some((bytes, signed, info)))
            }
            _ => Err(INVALID.into()),
        }
    }
}

pub(crate) type Restart = Arc<Mutex<Option<(String, String, String)>>>;
fn program() -> Result<PathBuf, String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| dunce::canonicalize(p.parent()?).ok())
        .ok_or(INVALID.into())
}
fn last_result() -> Option<String> {
    let path = program().ok()?.join(".rmt-update-result");
    String::from_utf8(rmt_workbench::storage::read(&path, 2048).ok()?).ok()
}
// During a trial the previous updater may leave independently updated
// plugin directories untouched and their new files inside this job.
pub(crate) fn trial_directory() -> Option<PathBuf> {
    let arg = std::env::args_os().nth(1)?;
    let token = arg.to_str()?.strip_prefix("--updated=")?;
    if token.len() != 32
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return None;
    }
    let job = program().ok()?.join(format!(".rmt-update-{token}"));
    (dunce::canonicalize(&job).ok()? == job).then_some(job)
}
fn acknowledge() {
    if let Some(job) = trial_directory() {
        let _ = rmt_workbench::storage::write(
            &job.join("ready"),
            format!("{}:{}", std::process::id(), env!("CARGO_PKG_VERSION")).as_bytes(),
        );
    }
}
pub(crate) fn restart(slot: &Restart, epoch: &str, p: &Value) -> Result<(), String> {
    use std::process::{Command, Stdio};
    static LEASE: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
    let mut guard = slot.lock().unwrap();
    let (_, ticket, channel) = guard
        .as_ref()
        .filter(|(e, t, _)| e == epoch && p["ticket"] == *t && p["confirmed"] == true)
        .ok_or(EXPIRED)?;
    let job = program()?.join(format!(".rmt-update-{ticket}"));
    if dunce::canonicalize(&job).as_ref().ok() != Some(&job) {
        return Err(INVALID.into());
    }
    let lock = std::fs::File::create_new(job.join("lease")).map_err(|_| INVALID)?;
    lock.try_lock().map_err(|_| INVALID)?;
    Command::new(job.join("rmt-updater.exe"))
        .arg(channel)
        .current_dir(&job)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动更新程序。")?;
    // Windows releases the lock on process exit, after the tray and host shut down.
    let _ = LEASE.set(lock);
    guard.take();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trial_confirmation_requires_matching_interface_and_available_operations() {
        let handshake = "updates.handshake";
        let required = json!({"api":3,"requires":["tools.catalog","sdk.workspace.v2","sdk.workbench.v1","tools.sourcePolicy"]});
        assert!(check_handshake(1, "updates.ready", &Value::Null).is_err());
        assert!(check_handshake(1, handshake, &required).is_err());
        assert!(check_handshake(2, "updates.ready", &Value::Null).is_err());
        assert!(check_handshake(2, handshake, &required).is_err());
        assert!(check_handshake(3, handshake, &required).is_ok());
        let with_tasks =
            json!({"api":3,"requires":["sdk.workbench.v1","tools.sourcePolicy","tasks.v1"]});
        assert!(check_handshake(3, handshake, &with_tasks).is_ok());
        for bad in [
            json!({"api":1,"requires":["ai.read"]}),
            json!({"api":3}),
            json!({"api":3,"requires":[]}),
            json!({"api":3,"requires":["ai.read"]}),
            json!({"api":3,"requires":["sdk.workbench.v1","tools.sourcePolicy","future"]}),
        ] {
            assert!(check_handshake(3, handshake, &bad).is_err());
        }
    }

    #[test]
    fn uploads_are_bounded_ordered_and_immutable_after_preview() {
        for size in [0, MAX_PACKAGE + 1] {
            assert!(Upload::begin("a", &json!({"kind":"plugin","size":size})).is_err());
        }
        let mut upload = Upload::begin("a", &json!({"kind":"plugin","size":4})).unwrap();
        let first = json!({"offset":0,"data":STANDARD.encode(b"PK")});
        assert!(upload.append(&json!({"offset":1,"data":"abc"})).is_err());
        upload.append(&first).unwrap();
        assert!(upload.append(&first).is_err());
        assert!(
            upload
                .append(&json!({"offset":2,"data":STANDARD.encode(b"abc")}))
                .is_err()
        );
        upload
            .append(&json!({"offset":2,"data":STANDARD.encode([3,4])}))
            .unwrap();
        assert!(!upload.plugin().unwrap().1);
        upload.preview = Some(json!({}));
        assert!(upload.append(&first).is_err());
    }
}
