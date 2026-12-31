//! Only the workbench UI can submit an update. Nothing here is an MCP tool.
//! A single worker owns a bounded upload and the exact bytes reviewed by the user.
pub(crate) mod candidate;
mod online;
pub(crate) mod trial;
use crate::{
    extensions::Extensions,
    frontend::{self, Frontend},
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
    use rmt_workbench::platform::{SHELL_AVAILABLE, SHELL_REQUIRED};
    if method != "updates.handshake" || api != frontend::UI_API || params["api"] != api {
        return Err("界面和宿主的接口版本不一致，请恢复默认工作台。".into());
    }
    let required = params["requires"].as_array().ok_or(INVALID)?;
    if !SHELL_REQUIRED
        .iter()
        .all(|name| required.iter().any(|s| s == name))
        || required
            .iter()
            .any(|name| !name.as_str().is_some_and(|s| SHELL_AVAILABLE.contains(&s)))
    {
        return Err("当前宿主不支持界面所需的操作，请升级工作台。".into());
    }
    Ok(())
}

struct Handover {
    previous: Frontend,
    source: String,
    workspaces: serde_json::Map<String, Value>,
    destination: Option<String>,
}

pub(crate) struct Interface {
    handover: Option<Handover>,
    page: Frontend,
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
            confirmed,
            handover: None,
        }
    }
    fn switch(
        &mut self,
        home: &Path,
        epoch: &str,
        digest: &str,
        workspaces: &Value,
    ) -> Result<Value, String> {
        if !self.confirmed || self.handover.is_some() {
            return Err("当前工作台还未就绪。".into());
        }
        let workspaces = workspaces.as_object().ok_or(INVALID)?.clone();
        let next = Frontend::pending(home, digest)?;
        self.handover = Some(Handover {
            previous: std::mem::replace(&mut self.page, next),
            source: epoch.to_owned(),
            workspaces,
            destination: None,
        });
        self.confirmed = false;
        Ok(json!({"switching":true}))
    }
    fn handshake(&mut self, home: &Path, epoch: &str) -> Result<Value, String> {
        if let Some(change) = self.handover.as_mut() {
            if epoch.is_empty()
                || epoch == change.source
                || change.destination.as_deref().is_some_and(|id| id != epoch)
            {
                return Err(EXPIRED.into());
            }
            change.destination = Some(epoch.to_owned());
            let mut info = self.status();
            info["switching"] = true.into();
            return Ok(info);
        }
        self.ready(home)
    }
    fn mounted(&mut self, home: &Path, epoch: &str, workspaces: &Value) -> Result<Value, String> {
        let change = self
            .handover
            .as_ref()
            .filter(|h| h.destination.as_deref() == Some(epoch))
            .ok_or(EXPIRED)?;
        let mounted = workspaces.as_object().ok_or(INVALID)?;
        if change
            .workspaces
            .iter()
            .any(|(name, identity)| mounted.get(name) != Some(identity))
        {
            return Err("新外壳未接回原工作区。".into());
        }
        let result = self.ready(home)?;
        self.handover = None;
        Ok(result)
    }
    pub(crate) fn fallback(&mut self, root: &Path) {
        if self.confirmed {
            return;
        }
        let _ = self.page.failed(root);
        if let Some(change) = self.handover.take() {
            self.page = change.previous;
        } else {
            self.page.rescue();
        }
        self.confirmed = true;
    }
    pub(crate) fn asset(&self, path: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
        if path.starts_with("/sdk/") {
            return rmt_workbench::shell::asset(path).map(std::borrow::Cow::Borrowed);
        }
        self.page.asset(path)
    }
    pub(crate) fn in_recovery(&self) -> bool {
        self.confirmed && self.page.recovery()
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
    extensions: Arc<Extensions>,
    upload: Option<Upload>,
    switchable: Option<String>,
    online: online::Online,
}
impl Service {
    pub(crate) fn new(
        home: PathBuf,
        ui: Arc<Mutex<Interface>>,
        extensions: Arc<Extensions>,
    ) -> Self {
        Self {
            home,
            ui,
            extensions,
            upload: None,
            switchable: None,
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
        if self.ui.lock().unwrap().handover.is_some()
            && !matches!(
                method,
                "updates.handshake" | "updates.status" | "updates.mounted"
            )
        {
            return Err("正在切换工作台，请稍后重试。".into());
        }
        match method {
            "updates.switchUI" => {
                let digest = self
                    .switchable
                    .as_deref()
                    .filter(|value| p["sha256"] == *value)
                    .ok_or(EXPIRED)?;
                let reply =
                    self.ui
                        .lock()
                        .unwrap()
                        .switch(&self.home, epoch, digest, &p["workspaces"])?;
                self.switchable = None;
                return Ok(reply);
            }
            "updates.mounted" => {
                return self
                    .ui
                    .lock()
                    .unwrap()
                    .mounted(&self.home, epoch, &p["workspaces"]);
            }
            "updates.ready" | "updates.handshake" => {
                let mut ui = self.ui.lock().unwrap();
                check_handshake(ui.page.api(), method, p)?;
                return ui.handshake(&self.home, epoch);
            }
            "updates.settings" => return self.settings(p),
            "updates.check" => return self.check(p),
            "updates.download" => return self.download(epoch, p),
            "updates.progress" => return self.progress(epoch, p),
            "updates.prepare" => return self.prepare(epoch, p),
            "updates.uninstall" => {
                return self.extensions.uninstall(
                    p["name"].as_str().ok_or(INVALID)?,
                    p["stamp"].as_str().ok_or(INVALID)?,
                );
            }
            "updates.status" => {
                let ui = self.ui.lock().unwrap().status();
                return Ok(json!({"ui":ui,
                "switchable":self.switchable,"frontend":frontend::status(&self.home),"plugins":self.extensions.package_list()}));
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
                return self.extensions.change_package(name, stamp, None);
            }
            "updates.rollbackUI" | "updates.resetUI" => {
                let reply = if method == "updates.rollbackUI" {
                    frontend::rollback(&self.home)
                } else {
                    frontend::reset(&self.home)
                }?;
                self.switchable = None;
                return Ok(reply);
            }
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
                        self.extensions.inspect_plugin(bytes, signed)?
                    }
                };
                if let Some(item) = &upload.online {
                    if info["version"] != item.version
                        || (info["kind"] == "frontend") != (item.kind == "frontend")
                        || (item.kind == "frontend"
                            && (info["signed"] != true
                                || info["name"]
                                    .as_str()
                                    .is_some_and(|name| name != frontend::DEFAULT_NAME)))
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
                    }
                    item.validate_package(&info["requires"])?;
                }
                upload.preview = Some(info.clone());
                upload.touched = Instant::now();
                Ok(info)
            }
            "updates.install" => {
                let upload = self.upload.take().ok_or(EXPIRED)?;
                let info = upload.preview.as_ref().ok_or(EXPIRED)?;
                if info["kind"] == "frontend" {
                    candidate::check(&upload.bytes)
                        .map_err(|_| "候选工作台试运行未通过，已保留原工作台。")?;
                    let installed = frontend::install(&self.home, &upload.bytes, info)?;
                    self.switchable = Some(crate::plugins::digest(&upload.bytes));
                    return Ok(installed);
                }
                let (bytes, signed) = upload.plugin()?;
                let name = info["name"].as_str().ok_or(INVALID)?;
                if upload.online.is_some() && !signed {
                    return self.extensions.community(name, bytes, info);
                }
                self.extensions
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
        let with_callers = json!({"api":3,"requires":["sdk.workbench.v1","tools.sourcePolicy","tools.callerPolicy.v1"]});
        assert!(check_handshake(3, handshake, &with_callers).is_ok());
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
