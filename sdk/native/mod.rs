//! Client side of the local runtime service protocol. Only the reader owns stdin.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, BufRead, Read, Write},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
mod cancellation;
pub mod receipts;
pub use cancellation::listen_cancellable;
/// Correlate calls on the same page and receiving channel. Never use this
/// opaque value to authorize a different operation or to identify a user.
pub fn caller_scope(frame: &Value) -> Option<&str> {
    frame
        .get("callerScope")?
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub mod host;
pub mod mcp;
pub mod services;
pub mod shortcuts;
pub mod skills;
pub mod tasks;
pub use rmt_protocol::trace;
pub mod domain {
    pub use rmt_protocol::domain::*;
    pub(super) static SESSION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    pub fn window_session() -> Result<&'static str, String> {
        SESSION
            .get()
            .and_then(|s| s.as_deref())
            .ok_or_else(|| "服务未获窗口会话授权。".into())
    }
}
pub mod journal {
    use super::*;
    pub fn enabled(_: &str, _: &str) -> bool {
        domain::SESSION.get().is_some()
    }
    pub fn record(source: &str, level: &str, trace: &str, message: &str, detail: Value) {
        if !enabled(source, level) {
            return;
        }
        emit(
            json!({"op":"log","source":source,"level":level,"trace":trace,"message":message,"detail":detail,"scope":trace::scope()}),
        );
    }
}
static PENDING: LazyLock<Mutex<HashMap<u64, mpsc::Sender<Value>>>> =
    LazyLock::new(Default::default);
static CLOSED: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU64 = AtomicU64::new(1);
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
pub fn emit(data: Value) -> bool {
    if domain::SESSION.get().is_none() || CLOSED.load(Ordering::Acquire) {
        return false;
    }
    let mut out = io::stdout().lock();
    writeln!(out, "{data}").and_then(|_| out.flush()).is_ok()
}
fn rpc(mut data: Value, dispatch: Option<&domain::Dispatch>) -> Result<Value, String> {
    data["trace"] = trace::current().into();
    data["scope"] = trace::scope().into();
    send_rpc(data, dispatch)
}
fn send_rpc(mut data: Value, dispatch: Option<&domain::Dispatch>) -> Result<Value, String> {
    if domain::SESSION.get().is_none() {
        return Err("尚未连接工作台".into());
    }
    let id = next();
    let (tx, rx) = mpsc::channel();
    data["rpc"] = id.into();
    {
        let mut pending = PENDING.lock().unwrap();
        if CLOSED.load(Ordering::Acquire) {
            return Err("平台已断开".into());
        }
        pending.insert(id, tx);
    }
    let mut cancelled = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(1800);
    let result = if emit(data) {
        loop {
            if !cancelled && dispatch.is_some_and(|d| d.cancelled.load(Ordering::Acquire)) {
                emit(json!({"op":"cancel","rpc":id}));
                cancelled = true;
            }
            match rx.recv_timeout(Duration::from_millis(30)) {
                Ok(v) if v["check"] == true => {
                    let r = dispatch
                        .and_then(|d| d.before_click.map(|f| f(d.cancelled)))
                        .unwrap_or(Err(domain::CallError::Changed));
                    emit(json!({"op":"checked","rpc":id,"result":r}));
                }
                Ok(mut v) => {
                    break if let Some(s) = v["error"].as_str() {
                        Err(s.into())
                    } else if let Some(result) = v.get_mut("result") {
                        Ok(result.take())
                    } else {
                        Err("平台未返回调用结果。".into())
                    };
                }
                Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < deadline => {}
                _ => break Err("平台调用超时或已断开".into()),
            }
        }
    } else {
        Err("平台已断开".into())
    };
    PENDING.lock().unwrap().remove(&id);
    result
}
fn read(input: &mut impl BufRead) -> Option<Value> {
    let mut buf = Vec::new();
    input
        .take(96 * 1024 * 1024)
        .read_until(b'\n', &mut buf)
        .ok()?;
    if buf.last() != Some(&b'\n') {
        return None;
    }
    serde_json::from_slice(&buf).ok()
}
/// Opaque service paths. The public exchange, if requested, is separate
/// from private records. Neither location conveys authority to run work.
#[derive(serde::Deserialize, Clone)]
pub struct ServiceStorage {
    pub version: u32,
    pub id: String,
    pub directory: std::path::PathBuf,
    pub exchange: Option<std::path::PathBuf>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceContext {
    pub api: u32,
    pub service: String,
    pub version: u64,
    /// Installation identity from the host, independent of the service name.
    /// Older hosts do not supply a stamp. It is not an authorization token.
    pub provider_stamp: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    pub task_source: Option<String>,
    pub task_identity: Option<u64>,
    pub task_admission: Option<u64>,
    pub task_indicator: Option<u64>,
    pub task_continuation: Option<u64>,
    pub task_handover: Option<u64>,
    pub storage: Option<ServiceStorage>,
    pub window: Option<String>,
}

/// The same declaration generates the registration and the parser used by
/// an exhaustive match in the provider. No second list of claimed handlers.
#[macro_export]
macro_rules! service_methods {
    ($vis:vis enum $ty:ident ($name:literal) { $( $(#[$attr:meta])* $variant:ident => $op:literal ),+ $(,)? }) => {
        $vis enum $ty { $( $(#[$attr])* $variant ),+ }
        impl $ty {
            $vis const METHODS: &'static [&'static str]=&[$( $(#[$attr])* $op ),+];
            $vis fn parse(method:&str) -> Option<Self> {
                match method {
                    $( $(#[$attr])* concat!($name,".",$op)=>Some(Self::$variant), )+
                    _=>None
                }
            }
        }
    };
}

fn validate_storage(ctx: &ServiceContext) -> Result<(), String> {
    let permission = |id: &str| ctx.permissions.iter().any(|item| item == id);
    let valid = match &ctx.storage {
        Some(store) => {
            permission("data.private")
                && store.version == 1
                && store.id.len() == 64
                && store
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                && store.directory.is_absolute()
                && permission("data.exchange") == store.exchange.is_some()
                && store
                    .exchange
                    .as_ref()
                    .is_none_or(|p| p.is_absolute() && p != &store.directory)
        }
        None => !permission("data.private") && !permission("data.exchange"),
    };
    if valid && !permission("data.root") {
        Ok(())
    } else {
        Err("服务存储授权或目录无效。".into())
    }
}

fn handshake(
    name: &str,
    version: u64,
    storage_permissions: &[&str],
    registration: Option<Value>,
) -> Result<ServiceContext, String> {
    if std::env::args().nth(1).as_deref() != Some("--serve") {
        return Err("请通过工作台启动服务".into());
    }
    let Some(msg) = read(&mut io::stdin().lock()) else {
        return Err("握手失败".into());
    };
    if msg.get("root").is_some() {
        return Err("不再支持共享数据根目录。".into());
    }
    let ping = msg["ping"] == true;
    let receipts = msg["emergencyReceipts"] == true
        && registration.as_ref().is_some_and(|r| {
            r["hooks"]
                .as_array()
                .is_some_and(|hooks| hooks.iter().any(|h| h == "emergencyReceipt"))
        });
    let requested = msg["registration"] == 1;
    let ctx: ServiceContext = serde_json::from_value(msg).map_err(|_| "服务握手无效")?;
    if ctx.api != 1 || ctx.service != name || ctx.version != version {
        return Err("服务版本不匹配".into());
    }
    validate_storage(&ctx)?;
    if storage_permissions
        .iter()
        .any(|permission| !ctx.permissions.iter().any(|p| p == permission))
    {
        return Err("缺少服务声明的存储权限。".into());
    }
    let _ = domain::SESSION.set(ctx.window.clone());
    let mut ready = json!({"op":"ready","api":1,"service":name});
    if requested {
        ready["version"] = json!(version);
        ready["registration"] = registration.ok_or("服务尚未声明注册表。")?;
    }
    if receipts {
        ready["emergencyReceipts"] = json!(true);
    }
    if ping {
        ready["ping"] = json!(true);
    }
    if !emit(ready) {
        return Err("平台已断开".into());
    }
    Ok(ctx)
}

/// Services without private storage or a window session can still serve requests.
pub fn connect_service(name: &str, version: u64) -> Result<ServiceContext, String> {
    handshake(name, version, &[], None)
}

/// Read the provider's compiled contract, independently of the installed
/// manifest inspected by the host. Transport negotiation stays on API 1.
pub fn connect_registered(
    name: &str,
    version: u64,
    manifest: &str,
    methods: &[&str],
    hooks: &[&str],
) -> Result<ServiceContext, String> {
    let doc: Value = serde_json::from_str(manifest).map_err(|_| "内置服务清单无效。")?;
    let spec = &doc["extensions"]["local.rmt.workbench"]["runtimeService"];
    if spec["provides"][name] != version {
        return Err("内置服务版本不符。".into());
    }
    let registration = rmt_service_contract::registration(&spec["contract"], methods, hooks)?;
    let storage: Vec<_> = spec["permissions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|p| matches!(*p, "data.private" | "data.exchange"))
        .collect();
    handshake(name, version, &storage, Some(registration))
}

pub fn listen(dispatch: impl FnMut(Value) + Send + 'static) {
    listen_with_cancel(dispatch, |_| {});
}

/// Transport cancellation refers to a request, never to a running task.
/// A task stop arrives separately as {control:"stop",run:...}.
pub fn listen_with_cancel(
    mut dispatch: impl FnMut(Value) + Send + 'static,
    mut cancel: impl FnMut(u64) + Send + 'static,
) {
    listen_frames(move |v| {
        if let Some(id) = v["cancel"].as_u64() {
            cancel(id)
        } else {
            dispatch(v)
        }
    });
}

fn listen_frames(mut dispatch: impl FnMut(Value) + Send + 'static) {
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Some(v) = read(&mut input) {
            if v["shutdown"] == true {
                break;
            }
            if v["method"] == "runtime.ping"
                && let Some(id) = v["id"].as_u64()
            {
                if !emit(json!({"id":id,"value":true})) {
                    break;
                }
                continue;
            }
            if let Some(id) = v["rpc"].as_u64() {
                if let Some(tx) = PENDING.lock().unwrap().get(&id) {
                    let _ = tx.send(v);
                }
            } else if !tasks::receive(&v) {
                dispatch(v)
            }
        }
        CLOSED.store(true, Ordering::Release);
        PENDING.lock().unwrap().clear();
        tasks::disconnect();
    });
}
