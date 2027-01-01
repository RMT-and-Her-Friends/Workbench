use super::*;
use crate::plugins;
use rmt_workbench::{
    distribution::{self as dist, BAD, HOST, Item, TEST},
    platform::Environment,
    storage,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;

const GITHUB: &str = "https://github.com/RMT-and-Her-Friends/Workbench/releases/download/";
fn default_source() -> String {
    if TEST {
        return super::program()
            .ok()
            .and_then(|p| storage::read(&p.join("rmt-test-source.txt"), 2048).ok())
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_default()
            .trim()
            .into();
    }
    option_env!("RMT_DISTRIBUTION_URL").unwrap_or(GITHUB).into()
}
fn github(base: &Url) -> bool {
    base.path().ends_with("/releases/download/") && (TEST || base.host_str() == Some("github.com"))
}
fn permitted(url: &Url, github_assets: bool) -> bool {
    if !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
        || url.fragment().is_some()
    {
        return false;
    }
    if TEST {
        return url.scheme() == "http" && url.host_str() == Some("127.0.0.1");
    }
    url.scheme() == "https"
        && (!github_assets
            || url
                .host_str()
                .is_some_and(|s| s == "github.com" || s.ends_with(".githubusercontent.com")))
}
const SOURCE: &str = "请先在软件更新中配置可信的 HTTPS 分发源。";
const NETWORK: &str = "无法下载，请检查网络和分发源后重试。";
const WRITE: &str = "无法保存更新，请检查磁盘空间和目录权限。";

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    source: String,
    channel: String,
    auto_check: bool,
    auto_download: bool,
    later: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            source: String::new(),
            channel: "beta".into(),
            auto_check: !dist::LOCAL,
            auto_download: false,
            later: 0,
        }
    }
}
impl Settings {
    fn load(home: &Path) -> Self {
        storage::read(&home.join("distribution.json"), 8192)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    fn base(&self) -> Result<Url, String> {
        let source = if self.source.is_empty() {
            default_source()
        } else {
            self.source.clone()
        };
        let url = Url::parse(&source).map_err(|_| SOURCE)?;
        if self.source.len() > 2048
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.host().is_none()
            || !matches!(self.channel.as_str(), "stable" | "beta")
        {
            return Err(SOURCE.into());
        }
        if TEST {
            if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") {
                return Err("内测构建只允许 http://127.0.0.1 端口地址。".into());
            }
        } else if url.scheme() != "https" {
            return Err(SOURCE.into());
        }
        Url::parse(&format!("{}/", url.as_str().trim_end_matches('/'))).map_err(|_| SOURCE.into())
    }
}

fn fetch(url: &Url, limit: usize, progress: &AtomicUsize) -> Result<Vec<u8>, String> {
    if let Some(tag) = dist::PRIVATE_DRAFT
        && let Some(relative) = url.as_str().strip_prefix(GITHUB)
    {
        let asset = draft_asset(relative).ok_or(BAD)?;
        for attempt in 0..2 {
            progress.store(0, Ordering::Relaxed);
            match download_private(tag, &asset, limit, progress) {
                Err(e) if e == NETWORK && attempt == 0 => thread::sleep(Duration::from_millis(500)),
                Err(e) if e == NETWORK => return Err("无法获取私有草稿附件。请确认 GitHub CLI 已登录、有草稿访问权限，且已选择 beta 渠道。".into()),
                result => return result,
            }
        }
    }
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_resolve(Some(Duration::from_secs(6)))
        .timeout_per_read(Some(Duration::from_secs(12)))
        .timeout_global(Some(Duration::from_secs(if limit == dist::MAX_INDEX {
            18
        } else {
            180
        })))
        .build()
        .new_agent();
    for attempt in 0..2 {
        progress.store(0, Ordering::Relaxed);
        let mut data = Vec::new();
        let mut target = url.clone();
        let github_assets = url.host_str() == Some("github.com");
        for _ in 0..5 {
            if !permitted(&target, github_assets) {
                return Err("已拒绝不可信的下载重定向。".into());
            }
            let Ok(mut response) = agent.get(target.as_str()).call() else {
                break;
            };
            if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let next = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or(NETWORK)?;
                target = target.join(next).map_err(|_| NETWORK)?;
                continue;
            }
            if response.status().as_u16() != 200 {
                break;
            }

            let mut reader = response.body_mut().as_reader();
            let mut buf = [0; 65536];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    return Ok(data);
                }
                if data.len() + n > limit {
                    return Err("下载包大小超过清单限制。".into());
                }
                data.extend_from_slice(&buf[..n]);
                progress.store(data.len(), Ordering::Relaxed);
            }
            break;
        }
        if attempt == 0 {
            thread::sleep(Duration::from_millis(350))
        }
    }
    Err(NETWORK.into())
}
// Draft assets have a flat namespace. Reject globs, subdirectories and flags.
fn draft_asset(relative: &str) -> Option<String> {
    let (folder, file) = relative.split_once('/')?;
    for part in [folder, file] {
        if !part.as_bytes().first()?.is_ascii_alphanumeric()
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        {
            return None;
        }
    }
    if file == "index.json" && folder.starts_with("rmt-") {
        Some(format!("{folder}.json"))
    } else if folder.starts_with("pkg-") {
        Some(file.into())
    } else {
        None
    }
}

fn download_private(
    tag: &str,
    asset: &str,
    limit: usize,
    progress: &AtomicUsize,
) -> Result<Vec<u8>, String> {
    use std::process::{Command, Stdio};
    // Never look up an executable in the download directory or plugin PATH.
    let exe = Path::new(r"C:\Program Files\GitHub CLI\gh.exe");
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .current_dir(exe.parent().unwrap())
        .args([
            "release",
            "download",
            tag,
            "--repo",
            "github.com/RMT-and-Her-Friends/Workbench",
            "--pattern",
            asset,
            "--output",
            "-",
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "请先安装 Windows x64 版 GitHub CLI 到默认目录并登录 GitHub。")?;
    let mut stream = child.stdout.take().ok_or(NETWORK)?;
    thread::scope(|scope| {
        let reader = scope.spawn(move || -> Result<Vec<u8>, String> {
            let mut bytes = Vec::new();
            let mut buf = [0; 65536];
            loop {
                let n = stream.read(&mut buf).map_err(|_| NETWORK)?;
                if n == 0 {
                    return Ok(bytes);
                }
                if bytes.len() + n > limit {
                    return Err("下载包大小超过清单限制。".into());
                }
                bytes.extend_from_slice(&buf[..n]);
                progress.store(bytes.len(), Ordering::Relaxed);
            }
        });
        let start = Instant::now();
        let timeout = Duration::from_secs(if limit == dist::MAX_INDEX { 30 } else { 300 });
        while !reader.is_finished() && start.elapsed() < timeout {
            thread::sleep(Duration::from_millis(50));
        }
        if !reader.is_finished() {
            let _ = child.kill();
        }
        let result = reader.join().map_err(|_| NETWORK)?;
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().map_err(|_| NETWORK)?;
        let data = result?;
        if !status.success() || data.is_empty() {
            return Err(NETWORK.into());
        }
        Ok(data)
    })
}
struct Transfer {
    item: Item,
    epoch: String,
    ticket: String,
    progress: Arc<AtomicUsize>,
    worker: thread::JoinHandle<Result<Vec<u8>, String>>,
}
#[derive(Default)]
pub(super) struct Online {
    items: Vec<Item>,
    manifest: Vec<u8>,
    download: Option<Transfer>,
    prepared: Option<(String, String, Item)>,
    pub(super) restart: super::Restart,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Service {
    pub(super) fn settings(&mut self, p: &Value) -> Result<Value, String> {
        let mut settings = Settings::load(&self.home);
        if !p.is_null() {
            if p["defer"] == true {
                settings.later = now() + 86400
            } else {
                let mut next: Settings = serde_json::from_value(p.clone()).map_err(|_| BAD)?;
                next.source = next.source.trim().to_owned();
                if !next.source.is_empty() {
                    next.base()?;
                }
                if !matches!(next.channel.as_str(), "beta" | "stable") {
                    return Err(BAD.into());
                }
                if self
                    .online
                    .download
                    .as_ref()
                    .is_some_and(|d| !d.worker.is_finished())
                {
                    return Err("下载中，请稍后修改设置。".into());
                }
                if settings.source != next.source || settings.channel != next.channel {
                    next.later = 0;
                    self.online.download = None;
                    self.online.items.clear();
                    self.online.prepared = None;
                    self.online.restart.lock().unwrap().take();
                    self.upload = None;
                }
                settings = next;
            }
            storage::write(
                &self.home.join("distribution.json"),
                &serde_json::to_vec(&settings).unwrap(),
            )
            .map_err(|_| WRITE)?;
        }
        Ok(
            json!({"settings":settings,"defaultSource":default_source(),"test":TEST,"privateDraft":dist::PRIVATE_DRAFT,"localPackage":dist::LOCAL,"host":HOST,"deferred":settings.later>now(),
            "trust":frontend::release::key().is_ok(),"result":super::last_result()}),
        )
    }

    pub(super) fn check(&mut self, p: &Value) -> Result<Value, String> {
        let scope = p["scope"].as_str().ok_or(BAD)?;
        let settings = Settings::load(&self.home);
        let base = settings.base()?;
        let file = match scope {
            "workbench" | "frontend" => format!("{scope}/{}.json", settings.channel),
            "plugins" => if settings.channel == "beta" {
                "plugins/beta.json"
            } else {
                "plugins/index.json"
            }
            .to_string(),
            _ => return Err(BAD.into()),
        };
        let file = if github(&base) {
            format!("rmt-{scope}-{}/index.json", settings.channel)
        } else {
            file
        };
        let key = frontend::release::key()?;
        let data = fetch(
            &base.join(&file).map_err(|_| BAD)?,
            dist::MAX_INDEX,
            &AtomicUsize::default(),
        )?;
        let items = dist::verify_index(key, &data, scope, &settings.channel)?;
        let installed = if scope == "plugins" {
            self.extensions.package_list()
        } else {
            json!([])
        };
        let ui = frontend::status(&self.home);
        let mut list = vec![];
        let environment = Environment::default();
        for selection in dist::select(&items, &environment) {
            let item = selection.item;
            let plugin = installed
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == item.name);
            let current = match item.kind.as_str() {
                "workbench" => Some(HOST),
                "frontend" => Some(
                    ui["installedVersion"]
                        .as_str()
                        .unwrap_or(frontend::DEFAULT_VERSION),
                ),
                _ => plugin.and_then(|p| p["version"].as_str()),
            };
            let mut row = json!(item);
            row["platform"] = selection.assessment.view();
            let mut issue = selection.problem.or_else(|| check_origin(item).err());
            if let Some(old) = plugin
                && !same_origin(&old["origin"], &item.origin)
            {
                issue = Some("已安装的同名插件来源不同，请手动核对。".into());
            }
            if scope == "plugins" {
                row["installed"] = json!(plugin.is_some());
            }
            row["problem"] = json!(issue);
            row["available"] = json!(current.is_none_or(|v| dist::newer(&item.version, v)));
            list.push(row)
        }
        self.online.items.retain(|i| {
            if scope == "plugins" {
                i.kind != "plugin"
            } else {
                i.kind != scope
            }
        });
        self.online.items.extend(items);
        if scope == "workbench" {
            self.online.manifest = data
        }
        Ok(json!(list))
    }

    pub(super) fn download(&mut self, epoch: &str, p: &Value) -> Result<Value, String> {
        if self
            .online
            .download
            .as_ref()
            .is_some_and(|d| !d.worker.is_finished())
        {
            return Err("正在下载其他更新，请稍后重试。".into());
        }
        let item = dist::select(&self.online.items, &Environment::default())
            .into_iter()
            .find(|s| p["kind"] == s.item.kind && p["name"] == s.item.name)
            .ok_or(EXPIRED)?
            .require()?;
        if p["sha256"] != item.sha256 {
            return Err(EXPIRED.into());
        }
        check_origin(item)?;
        let item = item.clone();
        if item.kind == "workbench" {
            item.check_host()?
        }
        if item.kind == "plugin"
            && let Some(plugin) = self
                .extensions
                .package_list()
                .as_array()
                .and_then(|p| p.iter().find(|p| p["name"] == item.name))
            && !same_origin(&plugin["origin"], &item.origin)
        {
            return Err("插件来源不同，请核对安装目录。".into());
        }
        let url = Settings::load(&self.home)
            .base()?
            .join(&item.path)
            .map_err(|_| BAD)?;
        let progress = Arc::new(AtomicUsize::new(0));
        let count = progress.clone();
        let spec = item.clone();
        let cache = self.home.join("workbench.download");
        let worker = thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                if spec.kind == "workbench"
                    && let Ok(bytes) = storage::read(&cache, spec.size)
                    && spec.check_bytes(&bytes).is_ok()
                {
                    return Ok(bytes);
                }
                let bytes = fetch(&url, spec.size, &count)?;
                spec.check_bytes(&bytes)?;
                if spec.kind == "workbench" {
                    storage::write(&cache, &bytes).map_err(|_| WRITE)?
                }
                Ok(bytes)
            })
            .map_err(|_| NETWORK)?;
        let ticket = rmt_workbench::token().map_err(|_| NETWORK)?;
        let result = json!({"ticket":ticket});
        self.online.download = Some(Transfer {
            item,
            epoch: epoch.into(),
            ticket,
            progress,
            worker,
        });
        Ok(result)
    }
    pub(super) fn progress(&mut self, epoch: &str, p: &Value) -> Result<Value, String> {
        let d = self
            .online
            .download
            .as_ref()
            .filter(|d| d.epoch == epoch && p["ticket"] == d.ticket)
            .ok_or(EXPIRED)?;
        if !d.worker.is_finished() {
            return Ok(json!({"received":d.progress.load(Ordering::Relaxed)}));
        }
        let Transfer {
            item,
            ticket,
            worker,
            ..
        } = self.online.download.take().unwrap();
        let bytes = worker.join().map_err(|_| NETWORK)??;
        if item.kind == "workbench" {
            self.online.prepared = Some((epoch.into(), ticket, item));
            return Ok(json!({"done":true}));
        }
        let mut upload = Upload::begin(epoch, &json!({"kind":item.kind,"size":item.size}))?;
        upload.bytes = bytes;
        upload.ticket = ticket;
        upload.online = Some(item);
        self.upload = Some(upload);
        let info = self.handle(epoch, "updates.preview", p)?;
        Ok(json!({"done":true,"info":info}))
    }
    pub(super) fn prepare(&mut self, epoch: &str, p: &Value) -> Result<Value, String> {
        let (_, ticket, item) = self
            .online
            .prepared
            .as_ref()
            .filter(|(e, t, _)| e == epoch && p["ticket"] == *t)
            .ok_or(EXPIRED)?;
        let current = dist::select(&self.online.items, &Environment::default())
            .into_iter()
            .find(|s| s.item.kind == "workbench")
            .ok_or(EXPIRED)?
            .require()?;
        if current.sha256 != item.sha256 || current.version != item.version {
            return Err(EXPIRED.into());
        }
        let root = super::program()?;
        let home = dunce::canonicalize(&self.home).map_err(|_| WRITE)?;
        if home.starts_with(&root) || root.starts_with(&home) {
            return Err("整包更新需要分开存放程序和数据目录。".into());
        }
        let bytes =
            storage::read(&home.join("workbench.download"), item.size).map_err(|_| WRITE)?;
        item.check_bytes(&bytes)?;
        let path = root.join(format!(".rmt-update-{ticket}"));
        fs::create_dir(&path).map_err(|_| WRITE)?;
        for file in ["rmt-updater.exe", "vcruntime140.dll", "vcruntime140_1.dll"] {
            fs::copy(root.join(file), path.join(file))
                .map_err(|_| "找不到更新程序或运行库，请重新解压完整安装包。")?;
        }
        storage::write(&path.join("package.zip"), &bytes).map_err(|_| WRITE)?;
        storage::write(&path.join("index.json"), &self.online.manifest).map_err(|_| WRITE)?;
        *self.online.restart.lock().unwrap() =
            Some((epoch.into(), ticket.clone(), Settings::load(&home).channel));
        Ok(Value::Null)
    }
}
// A default copy is seeded from the host package. Its standalone update
// comes from the signed optional channel and still requires signature checks.
fn same_origin(installed: &Value, incoming: &str) -> bool {
    installed == incoming || (installed == "default" && incoming == "optional")
}

fn check_origin(item: &Item) -> Result<(), String> {
    if item.kind == "plugin"
        && (item.origin == "bundled") != plugins::install::bundled_name(&item.name)
    {
        return Err(BAD.into());
    }
    Ok(())
}

#[cfg(all(test, not(feature = "distribution-test")))]
mod tests {
    use super::*;
    #[test]
    fn default_copies_accept_signed_optional_updates_only() {
        assert!(same_origin(&json!("default"), "optional"));
        assert!(same_origin(&json!("optional"), "optional"));
        assert!(same_origin(&json!("community"), "community"));
        for other in ["community", "bundled", "local"] {
            assert!(!same_origin(&json!("default"), other));
            assert!(!same_origin(&json!(other), "optional"));
        }
    }

    #[test]
    fn only_flat_draft_assets_are_allowed() {
        assert_eq!(
            draft_asset("rmt-plugins-beta/index.json").as_deref(),
            Some("rmt-plugins-beta.json")
        );
        assert_eq!(
            draft_asset("pkg-demo-1/demo.zip").as_deref(),
            Some("demo.zip")
        );
        for file in [
            "pkg-dir/*",
            "pkg-dir/../x",
            "pkg-dir/-x",
            "pkg-dir/x?y",
            "other/file",
        ] {
            assert!(draft_asset(file).is_none());
        }
    }
    #[test]
    fn production_defaults_and_asset_redirects() {
        assert!(github(&Url::parse(GITHUB).unwrap()));
        if option_env!("RMT_DISTRIBUTION_URL").is_none() {
            assert_eq!(Settings::default().base().unwrap().as_str(), GITHUB);
        }
        let custom: Settings =
            serde_json::from_value(json!({"source":"https://mirror.invalid/custom"})).unwrap();
        assert_eq!(
            custom.base().unwrap().as_str(),
            "https://mirror.invalid/custom/"
        );
        assert!(!github(&custom.base().unwrap()));
        for address in [
            "http://127.0.0.1:7777",
            "http://github.com",
            "https://github.com@mirror.invalid",
            "https://mirror.invalid/#a",
            "https://mirror.invalid/?secret",
        ] {
            assert!(
                Settings {
                    source: address.into(),
                    ..Settings::default()
                }
                .base()
                .is_err()
            );
        }
        assert!(permitted(
            &Url::parse("https://release-assets.githubusercontent.com/a?token=1").unwrap(),
            true
        ));
        assert!(!permitted(
            &Url::parse("https://github.com.invalid/release").unwrap(),
            true
        ));
        assert!(!permitted(
            &Url::parse("http://release-assets.githubusercontent.com/a").unwrap(),
            true
        ));
    }
}
