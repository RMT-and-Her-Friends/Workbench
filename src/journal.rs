//! A single writer owns the files and cache. Producers never wait for disk or
//! queue capacity. Queries share the queue so they see all preceding records.
mod files;
mod redact;
#[cfg(test)]
mod tests;

use files::Archive;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};

const SOURCES: [&str; 3] = ["app", "plugin", "mcp"];
const LEVELS: [&str; 5] = ["off", "error", "warn", "info", "debug"];
const RECENT: usize = 512;
const UNAVAILABLE: &str = "日志服务未启动。";
type Reply = Result<Value, String>;

#[derive(Clone, Copy, PartialEq)]
enum Warning {
    Storage,
    Settings,
    History,
}

impl Warning {
    fn message(self) -> &'static str {
        match self {
            Self::Storage => {
                "日志文件读写失败，暂时只在内存保留近期记录。请检查磁盘空间与目录权限后重新保存设置。"
            }
            Self::Settings => "无法读取日志设置，记录已暂停，请重新保存设置。",
            Self::History => "部分历史日志已损坏或无法读取，已跳过。",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    level: String,
    sources: BTreeMap<String, String>,
    days: u64,
    #[serde(rename = "maxMB")]
    max_mb: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            level: "info".into(),
            sources: BTreeMap::new(),
            days: 7,
            max_mb: 20,
        }
    }
}

impl Settings {
    fn update(&self, patch: &Value) -> Result<Self, String> {
        let mut next = json!(self);
        for (k, v) in patch.as_object().ok_or("日志设置格式错误。")? {
            next[k] = v.clone();
        }
        let next: Self = serde_json::from_value(next).map_err(|_| "日志设置格式错误。")?;
        if !(1..=365).contains(&next.days) || !(1..=512).contains(&next.max_mb) {
            return Err("保留天数应为 1–365，容量应为 1–512 MB。".into());
        }
        if !LEVELS.contains(&next.level.as_str())
            || next.sources.iter().any(|(source, level)| {
                !crate::domain::valid_tool_id(source) || !LEVELS.contains(&level.as_str())
            })
        {
            return Err("未知的日志来源或级别。".into());
        }
        Ok(next)
    }

    fn threshold(&self, source: &str) -> u8 {
        let level = self.sources.get(source).unwrap_or(&self.level);
        LEVELS.iter().position(|item| item == level).unwrap_or(0) as u8
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    id: u64,
    time: u64,
    source: String,
    level: String,
    trace: String,
    message: String,
    detail: Value,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

enum Command {
    Write(Entry),
    Request(String, Value, mpsc::Sender<Reply>),
}

#[derive(Default)]
struct State {
    thresholds: RwLock<(u8, BTreeMap<String, u8>)>,
    dropped: AtomicU64,
    status: Mutex<(u64, u64)>,
}

impl State {
    fn update(&self, settings: &Settings) {
        let sources = settings
            .sources
            .keys()
            .map(|source| (source.clone(), settings.threshold(source)))
            .collect();
        *self.thresholds.write().unwrap() = (settings.threshold(""), sources);
    }

    fn changed(&self, error: bool) {
        let mut status = self.status.lock().unwrap();
        status.0 += 1;
        status.1 += u64::from(error);
    }
}

struct Client {
    tx: SyncSender<Command>,
    state: Arc<State>,
}

static CLIENT: RwLock<Option<Client>> = RwLock::new(None);

pub struct Guard(Option<JoinHandle<()>>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            CLIENT.write().unwrap().take();
            let _ = thread.join();
        }
    }
}

pub fn start(root: &Path) -> Guard {
    let mut slot = CLIENT.write().unwrap();
    if slot.is_some() {
        return Guard(None);
    }
    let (tx, rx) = mpsc::sync_channel(1024);
    let state = Arc::new(State::default());
    let mut store = Store::open(root, state.clone());
    let thread = thread::Builder::new()
        .name("journal".into())
        .spawn(move || {
            for command in rx {
                match command {
                    Command::Write(entry) => store.write(entry),
                    Command::Request(method, params, reply) => {
                        let _ = reply.send(store.handle(&method, &params));
                    }
                }
            }
        });
    if thread.is_ok() {
        *slot = Some(Client { tx, state });
    }
    Guard(thread.ok())
}

pub fn revision() -> (u64, u64) {
    let slot = CLIENT.read().unwrap();
    slot.as_ref()
        .map_or((0, 0), |client| *client.state.status.lock().unwrap())
}

fn accepts(state: &State, source: &str, level: &str) -> bool {
    let Ok(thresholds) = state.thresholds.try_read() else {
        return false;
    };
    let Some(rank) = LEVELS.iter().position(|v| *v == level) else {
        return false;
    };
    rank > 0 && rank <= *thresholds.1.get(source).unwrap_or(&thresholds.0) as usize
}

pub fn service_source(id: &str) -> &str {
    if crate::domain::valid_tool_id(id) && !SOURCES.contains(&id) {
        id
    } else {
        "plugin"
    }
}

#[cfg(test)]
pub fn enabled(source: &str, level: &str) -> bool {
    CLIENT.try_read().is_ok_and(|slot| {
        slot.as_ref()
            .is_some_and(|client| accepts(&client.state, source, level))
    })
}

pub fn record(source: &str, level: &str, trace: &str, message: &str, mut detail: Value) {
    let Ok(slot) = CLIENT.try_read() else { return };
    let Some(client) = slot.as_ref() else { return };
    if !trace.is_empty() && detail.is_object() && item_id(&detail).is_null() {
        let scope = crate::trace::scope();
        if !scope.is_empty() {
            detail["itemId"] = Value::String(scope);
        }
    }
    client.record(source, level, trace, message, detail);
}

impl Client {
    fn record(&self, source: &str, level: &str, trace: &str, message: &str, detail: Value) {
        if !accepts(&self.state, source, level) {
            return;
        }
        let entry = Entry {
            id: 0,
            time: now(),
            source: source.into(),
            level: level.into(),
            trace: redact::text(trace, 192),
            message: redact::text(message, 1024),
            detail: redact::detail(&detail),
        };
        if self.tx.try_send(Command::Write(entry)).is_err() {
            self.state.dropped.fetch_add(1, Relaxed);
        }
    }
}

pub fn handle(method: &str, params: &Value) -> Reply {
    let tx = CLIENT
        .read()
        .unwrap()
        .as_ref()
        .ok_or(UNAVAILABLE)?
        .tx
        .clone();
    let (reply, rx) = mpsc::channel();
    tx.send(Command::Request(method.into(), params.clone(), reply))
        .map_err(|_| UNAVAILABLE)?;
    rx.recv().map_err(|_| UNAVAILABLE)?
}

struct Store {
    archive: Archive,
    settings: Settings,
    recent: VecDeque<Entry>,
    state: Arc<State>,
    warning: Option<Warning>,
    last_id: u64,
}

impl Store {
    fn open(root: &Path, state: Arc<State>) -> Self {
        let mut archive = Archive::new(root);
        let mut warning = None;
        let settings = archive.settings().unwrap_or_else(|_| {
            warning = Some(Warning::Settings);
            Settings {
                level: "off".into(),
                ..Settings::default()
            }
        });
        state.update(&settings);
        let last_id = archive
            .load(warning.is_none().then_some(&settings))
            .unwrap_or_else(|_| {
                warning = Some(Warning::Storage);
                0
            });
        Self {
            archive,
            settings,
            recent: VecDeque::new(),
            state,
            warning,
            last_id,
        }
    }

    fn write(&mut self, mut entry: Entry) {
        if !accepts(&self.state, &entry.source, &entry.level) {
            return;
        }
        // Monotonic even during bursts and clock adjustments, within JS safe integers.
        self.last_id = (entry.time * 1024).max(self.last_id + 1);
        entry.id = self.last_id;
        let error = entry.level == "error";
        // A full disk must not create an empty file for every subsequent event.
        if self.warning != Some(Warning::Storage)
            && self.archive.append(&entry, &self.settings).is_err()
        {
            self.warning = Some(Warning::Storage);
        }
        self.recent.push_front(entry);
        self.recent.truncate(RECENT);
        self.trim_cache();
        self.state.changed(error);
    }

    fn trim_cache(&mut self) {
        while self
            .recent
            .back()
            .is_some_and(|e| e.id <= self.archive.removed_through || e.time < self.archive.cutoff)
        {
            self.recent.pop_back();
        }
    }

    fn handle(&mut self, method: &str, params: &Value) -> Reply {
        match method {
            "journal.settings" => Ok(json!(self.settings)),
            "journal.configure" => {
                let settings = self.settings.update(params)?;
                self.archive
                    .save(&settings)
                    .map_err(|_| "无法保存日志设置。")?;
                self.state.update(&settings);
                self.settings = settings;
                self.warning = self
                    .archive
                    .prune(&self.settings)
                    .err()
                    .map(|_| Warning::Storage);
                self.trim_cache();
                self.state.changed(false);
                Ok(json!(self.settings))
            }
            "journal.clear" => {
                self.archive
                    .clear()
                    .map_err(|_| "日志文件清理失败，请检查目录权限。")?;
                self.recent.clear();
                if self.warning == Some(Warning::History) {
                    self.warning = None;
                }
                self.state.dropped.store(0, Relaxed);
                let mut status = self.state.status.lock().unwrap();
                status.0 += 1;
                status.1 = 0;
                Ok(json!({"ok":true}))
            }
            "journal.list" | "journal.export" => self.query(params, method == "journal.export"),
            _ => Err("未知的日志操作。".into()),
        }
    }

    fn query(&mut self, params: &Value, export: bool) -> Reply {
        let filter = Filter::new(params)?;
        if matches!(self.warning, None | Some(Warning::History))
            && self.archive.prune(&self.settings).is_err()
        {
            self.warning = Some(Warning::Storage);
        }
        self.trim_cache();
        let mut before = if export { u64::MAX } else { filter.before };
        let mut items = Vec::new();
        let mut more = false;
        let mut output = if export {
            Some(
                self.archive
                    .export()
                    .map_err(|_| "无法创建日志导出文件。")?,
            )
        } else {
            None
        };
        let mut visit = |entry: &Entry| -> Result<bool, String> {
            if !filter.matches(entry) {
                return Ok(true);
            }
            if let Some(file) = &mut output {
                file.write(entry).map_err(|_| "无法写入日志导出文件。")?;
            } else if items.len() < filter.limit {
                let mut row = json!(entry);
                if let Some(detail) = row["detail"].as_object_mut()
                    && let Some(legacy) = detail.remove("macroId")
                {
                    detail.entry("itemId").or_insert(legacy);
                }
                items.push(row);
            } else {
                more = true;
                return Ok(false);
            }
            Ok(true)
        };
        let mut scan = true;
        for entry in &self.recent {
            if entry.id < before {
                before = entry.id;
                if !visit(entry)? {
                    scan = false;
                    break;
                }
            }
        }
        if scan && !self.archive.history(before, &mut visit)? {
            self.warning.get_or_insert(Warning::History);
            if export {
                return Err("历史日志读取不完整，导出已取消。".into());
            }
        }
        if let Some(file) = output {
            return file.finish().map_err(|_| "无法完成日志导出。".into());
        }
        let mut result =
            json!({"items":items, "more":more, "dropped":self.state.dropped.load(Relaxed)});
        if let Some(warning) = self.warning {
            result["warning"] = json!(warning.message());
        }
        Ok(result)
    }
}

// Logs written before generic workspace indexing used a single resource type.
// Keep old archives readable and leave the original files untouched.
fn item_id(detail: &Value) -> &Value {
    detail.get("itemId").unwrap_or(&detail["macroId"])
}

pub(crate) fn describe_sources(settings: &mut Value, providers: impl Iterator<Item = String>) {
    let mut names = std::collections::BTreeSet::from(SOURCES.map(String::from));
    if let Some(saved) = settings["sources"].as_object() {
        names.extend(saved.keys().cloned());
    }
    names.extend(providers.map(|id| service_source(&id).to_owned()));
    settings["availableSources"] = json!(names);
}

struct Filter<'a> {
    source: &'a str,
    level: &'a str,
    trace: &'a str,
    item_id: String,
    node_id: String,
    q: String,
    from: u64,
    to: u64,
    before: u64,
    limit: usize,
}

impl<'a> Filter<'a> {
    fn new(params: &'a Value) -> Result<Self, String> {
        let text = |key: &str| params[key].as_str().unwrap_or("");
        let id = |key: &str| match &params[key] {
            Value::Null => Ok(String::new()),
            Value::String(s) => Ok(s.clone()),
            Value::Number(v) => Ok(v.to_string()),
            _ => Err("日志标识格式错误。"),
        };
        let number = |key: &str, default| match &params[key] {
            Value::Null => Ok(default),
            Value::String(s) if s.is_empty() => Ok(default),
            value => value.as_u64().ok_or("日志时间或分页参数错误。"),
        };
        Ok(Self {
            source: text("source"),
            level: text("level"),
            trace: text("trace"),
            item_id: id(if params.get("itemId").is_some() {
                "itemId"
            } else {
                "macroId"
            })?,
            node_id: id("nodeId")?,
            q: text("q").trim().to_lowercase(),
            from: number("from", 0)?,
            to: number("to", u64::MAX)?,
            before: number("before", u64::MAX)?,
            limit: number("limit", 100)?.clamp(1, 500) as usize,
        })
    }

    fn matches(&self, entry: &Entry) -> bool {
        let id_matches = |id: &str, value: &Value| {
            id.is_empty()
                || value.as_str() == Some(id)
                || value
                    .as_u64()
                    .is_some_and(|number| id.parse::<u64>() == Ok(number))
        };
        (self.from..=self.to).contains(&entry.time)
            && (self.source.is_empty() || self.source == entry.source)
            && (self.level.is_empty() || self.level == entry.level)
            && (self.trace.is_empty() || self.trace == entry.trace)
            && id_matches(&self.item_id, item_id(&entry.detail))
            && id_matches(&self.node_id, &entry.detail["nodeId"])
            && (self.q.is_empty()
                || entry.message.to_lowercase().contains(&self.q)
                || entry.trace.to_lowercase().contains(&self.q)
                || entry.detail.to_string().to_lowercase().contains(&self.q))
    }
}
