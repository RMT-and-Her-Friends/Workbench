//! A signed UI is served as a single in-memory snapshot. A package becomes
//! selectable only after its complete file has been published atomically.
pub(crate) mod release;
#[cfg(test)]
mod tests;

use release::{Key, Package, key};
use rmt_workbench::storage;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const HOST: &str = env!("CARGO_PKG_VERSION");
// API 3 binds generation to a reviewed turn and scopes tool grants by caller.
pub(crate) const UI_API: u32 = 3;
const IO: &str = "无法读写界面更新目录，请检查权限或磁盘空间。";
const BROKEN: &str = "保存的界面更新记录无效，可选择恢复内置界面。";

fn version(text: &str) -> Result<Version, String> {
    if text.len() <= 100
        && let Ok(version) = Version::parse(text)
    {
        return Ok(version);
    }
    Err("界面版本号无效。".into())
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: String,
    sha256: String,
}

enum OpenError {
    Unavailable,
    Invalid(String),
}

impl OpenError {
    fn message(self) -> String {
        match self {
            Self::Unavailable => "暂时无法读取已保存的界面包，请检查文件占用和权限。".into(),
            Self::Invalid(reason) => reason,
        }
    }
}

impl Record {
    fn path(&self, home: &Path) -> PathBuf {
        home.join("frontend").join(format!("{}.rmtui", self.sha256))
    }

    fn open(&self, home: &Path, key: Key) -> Result<Package, OpenError> {
        let bytes = storage::read(&self.path(home), release::MAX_UI).map_err(|e| match e.code {
            "notFound" | "invalid" | "stateTooLarge" => {
                OpenError::Invalid("已保存的界面包缺失或无效。".into())
            }
            _ => OpenError::Unavailable,
        })?;
        let package = release::parse(key, &bytes).map_err(OpenError::Invalid)?;
        if self != &package.record {
            return Err(OpenError::Invalid("界面包与安装记录不一致。".into()));
        }
        Ok(package)
    }
}

#[derive(Default, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    #[default]
    Ready,
    Pending,
    Booting,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    installed: Option<Record>,
    previous: Option<Record>,
    phase: Phase,
}

fn directory(home: &Path, create: bool) -> Result<PathBuf, String> {
    let dir = home.join("frontend");
    if create {
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(IO.into()),
        }
    }
    match fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() && dunce::canonicalize(&dir).as_ref().ok() == Some(&dir) => {
            Ok(dir)
        }
        Err(e) if !create && e.kind() == ErrorKind::NotFound => Ok(dir),
        _ => Err(IO.into()),
    }
}

impl State {
    fn read(home: &Path) -> Result<Self, String> {
        let path = directory(home, false)?.join("state.json");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Ok(meta) if meta.is_file() => {}
            _ => return Err(IO.into()),
        }
        let bytes = storage::read(&path, 4096).map_err(|_| IO)?;
        let state: Self = serde_json::from_slice(&bytes).map_err(|_| BROKEN)?;
        for item in state.installed.iter().chain(&state.previous) {
            if item.sha256.len() != 64 || !item.sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(BROKEN.into());
            }
            version(&item.version)?;
        }
        if state.installed.is_none() && (state.previous.is_some() || state.phase != Phase::Ready) {
            return Err(BROKEN.into());
        }
        Ok(state)
    }

    fn save(&self, home: &Path) -> Result<(), String> {
        let path = directory(home, true)?.join("state.json");
        storage::write(&path, &serde_json::to_vec(self).map_err(|_| BROKEN)?).map_err(|_| IO.into())
    }

    // Only discard files from our prior record after publishing the new one.
    fn replace(&self, home: &Path, next: &Self) -> Result<Value, String> {
        next.save(home)?;
        for old in self.installed.iter().chain(&self.previous) {
            if !next
                .installed
                .iter()
                .chain(&next.previous)
                .any(|r| r.sha256 == old.sha256)
            {
                let _ = fs::remove_file(old.path(home));
            }
        }
        Ok(next.status())
    }

    fn status(&self) -> Value {
        json!({
            "installedVersion":self.installed.as_ref().map(|r| &r.version),
            "previousVersion":self.previous.as_ref().map(|r| &r.version),
            "pending":self.phase != Phase::Ready,
            "builtinVersion":HOST
        })
    }
}

pub(crate) fn status(home: &Path) -> Value {
    State::read(home)
        .map(|s| s.status())
        .unwrap_or_else(|error| {
            let mut status = State::default().status();
            status["stateWarning"] = error.into();
            status
        })
}

fn default_workbench() -> Option<std::collections::BTreeMap<String, Vec<u8>>> {
    let expected: std::collections::BTreeMap<String, String> =
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/workbench.json"))).ok()?;
    if expected.len() != 3 {
        return None;
    }
    let dir = std::env::current_exe()
        .ok()?
        .with_file_name("plugins")
        .join("rmt-workbench-ui");
    let mut files = std::collections::BTreeMap::new();
    for (file, hash) in expected {
        let bytes = storage::read(&dir.join(&file), 2 * 1024 * 1024).ok()?;
        if crate::plugins::digest(&bytes) != hash {
            return None;
        }
        if file != "plugin.json" {
            files.insert(format!("/ui/{file}"), bytes);
        }
    }
    Some(files)
}
pub(crate) struct Frontend {
    default: Option<std::collections::BTreeMap<String, Vec<u8>>>,
    package: Option<Package>,
    trust: bool,
    warning: Option<String>,
}

impl Frontend {
    pub(crate) fn api(&self) -> u32 {
        self.package.as_ref().map_or(UI_API, |p| p.api)
    }

    pub(crate) fn asset(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        match &self.package {
            Some(package) => package
                .files
                .get(path.strip_prefix("/ui/")?)
                .map(|text| Cow::Owned(text.as_bytes().to_vec()))
                .or_else(|| match path {
                    "/ui/dom.js"
                    | "/ui/contributions.js"
                    | "/ui/tool-definition.js"
                    | "/ui/tool-dependencies.js"
                    | "/ui/workbench-state.js" => {
                        rmt_workbench::shell::asset(path).map(Cow::Borrowed)
                    }
                    _ => None,
                }),
            None => self
                .default
                .as_ref()
                .and_then(|files| files.get(path))
                .map(|bytes| Cow::Owned(bytes.clone()))
                .or_else(|| rmt_workbench::shell::asset(path).map(Cow::Borrowed)),
        }
    }

    pub(crate) fn status(&self) -> Value {
        json!({
            "activeVersion":self.package.as_ref().map_or(HOST, |p| p.record.version.as_str()),
            "builtin":self.package.is_none(),
            "api":self.api(),
            "trust":self.trust,
            "warning":self.warning
        })
    }

    pub(crate) fn ready(&self, home: &Path) -> Result<(), String> {
        let Some(package) = &self.package else {
            return Ok(());
        };
        let mut state = State::read(home)?;
        if state.phase == Phase::Booting && state.installed.as_ref() == Some(&package.record) {
            state.phase = Phase::Ready;
            state.save(home)?;
        }
        Ok(())
    }

    // Even a previously working page can stop booting. Never retire a newer
    // update queued while this page was open. Startup verifies the backup.
    pub(crate) fn failed(&self, home: &Path) -> Result<(), String> {
        let Some(package) = &self.package else {
            return Ok(());
        };
        let state = State::read(home)?;
        if state.installed.as_ref() == Some(&package.record) {
            let next = State {
                installed: state.previous.clone().filter(|r| *r != package.record),
                ..State::default()
            };
            state.replace(home, &next)?;
        }
        Ok(())
    }
}

pub(crate) fn load(home: &Path, builtin: bool) -> Frontend {
    load_with(home, builtin, key())
}

fn load_with(home: &Path, builtin: bool, key: Result<Key, &'static str>) -> Frontend {
    let mut ui = Frontend {
        default: default_workbench(),
        package: None,
        trust: key.is_ok(),
        warning: None,
    };
    if !builtin && let Err(error) = startup(home, key, &mut ui) {
        ui.warning = Some(error);
    }
    ui
}

fn startup(home: &Path, key: Result<Key, &'static str>, ui: &mut Frontend) -> Result<(), String> {
    let mut state = State::read(home)?;
    let Some(installed) = &state.installed else {
        return Ok(());
    };
    let key = key?;
    let opened = if state.phase == Phase::Booting {
        Err(OpenError::Invalid("上次启动新版界面未完成。".into()))
    } else {
        installed.open(home, key)
    };
    match opened {
        Ok(package) => {
            if state.phase == Phase::Pending {
                state.phase = Phase::Booting;
                state.save(home)?;
            }
            ui.package = Some(package);
        }
        Err(error) => {
            let previous = state
                .previous
                .as_ref()
                .filter(|r| *r != installed)
                .map(|r| r.open(home, key))
                .transpose();
            // A sharing violation proves nothing about either signed package.
            // Keep the entire record, including the trial phase, for a retry.
            let retry = matches!(error, OpenError::Unavailable)
                || matches!(previous, Err(OpenError::Unavailable));
            let previous = previous.unwrap_or_default();
            let target = previous
                .as_ref()
                .map_or("内置界面", |p| p.record.version.as_str());
            let reason = error.message();
            ui.warning = Some(if retry {
                format!("{reason}本次使用{target}，下次启动时重试。")
            } else {
                let next = State {
                    installed: previous.as_ref().map(|p| p.record.clone()),
                    ..State::default()
                };
                state.replace(home, &next)?;
                format!("{reason}已回退到{target}。")
            });
            ui.package = previous;
        }
    }
    Ok(())
}

fn preview(state: &State, bytes: &[u8], key: Key) -> Result<(Record, Value), String> {
    let package = release::parse(key, bytes)?;
    if let Some(old) = &state.installed
        && !version(&package.record.version)?
            .cmp_precedence(&version(&old.version)?)
            .is_gt()
    {
        return Err(format!("请选择高于已安装版本 {} 的界面包。", old.version));
    }
    let info = json!({
        "version":package.record.version,"host":package.host,"api":package.api,
        "files":package.files.len(),"bytes":bytes.len(),"sha256":package.record.sha256,
        "installedVersion":state.installed.as_ref().map(|r| &r.version)
    });
    Ok((package.record, info))
}

pub(crate) fn inspect(home: &Path, bytes: &[u8]) -> Result<Value, String> {
    Ok(preview(&State::read(home)?, bytes, key()?)?.1)
}

pub(crate) fn install(home: &Path, bytes: &[u8], expected: &Value) -> Result<Value, String> {
    install_with(home, bytes, expected, key()?)
}

fn install_with(home: &Path, bytes: &[u8], expected: &Value, key: Key) -> Result<Value, String> {
    let state = State::read(home)?;
    let (record, info) = preview(&state, bytes, key)?;
    if &info != expected {
        return Err("界面包或已安装版本已变化，请重新预览。".into());
    }
    directory(home, true)?;
    storage::write(&record.path(home), bytes).map_err(|_| IO)?;
    // Replacing an untried update must retain the last confirmed version.
    let previous = if state.phase == Phase::Ready {
        &state.installed
    } else {
        &state.previous
    };
    let next = State {
        installed: Some(record),
        previous: previous.clone(),
        phase: Phase::Pending,
    };
    state.replace(home, &next)
}

pub(crate) fn rollback(home: &Path) -> Result<Value, String> {
    rollback_with(home, key())
}

fn rollback_with(home: &Path, key: Result<Key, &'static str>) -> Result<Value, String> {
    let state = State::read(home)?;
    if let Some(previous) = &state.previous {
        previous.open(home, key?).map_err(OpenError::message)?;
    }
    state.replace(
        home,
        &State {
            installed: state.previous.clone(),
            ..State::default()
        },
    )
}

pub(crate) fn reset(home: &Path) -> Result<Value, String> {
    State::read(home)
        .unwrap_or_default()
        .replace(home, &State::default())
}

pub(crate) fn plugin_payload(bytes: &[u8]) -> Result<&[u8], String> {
    release::verify(key()?, bytes, release::PLUGIN)
}
