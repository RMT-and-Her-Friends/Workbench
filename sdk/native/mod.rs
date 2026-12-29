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
pub use cancellation::listen_cancellable;
pub mod host;
pub mod mcp;
pub mod shortcuts;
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
    if domain::SESSION.get().is_none() {
        return Err("尚未连接工作台".into());
    }
    let id = next();
    let (tx, rx) = mpsc::channel();
    data["rpc"] = id.into();
    data["trace"] = trace::current().into();
    data["scope"] = trace::scope().into();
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
                    } else {
                        Ok(v["result"].take())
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
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceContext {
    pub api: u32,
    pub service: String,
    pub version: u64,
    #[serde(default)]
    pub permissions: Vec<String>,
    pub task_source: Option<String>,
    pub root: Option<std::path::PathBuf>,
    pub window: Option<String>,
}

fn handshake(name: &str, version: u64, needs_root: bool) -> Result<ServiceContext, String> {
    if std::env::args().nth(1).as_deref() != Some("--serve") {
        return Err("请通过工作台启动服务".into());
    }
    let Some(msg) = read(&mut io::stdin().lock()) else {
        return Err("握手失败".into());
    };
    let ctx: ServiceContext = serde_json::from_value(msg).map_err(|_| "服务握手无效")?;
    if ctx.api != 1 || ctx.service != name || ctx.version != version {
        return Err("服务版本不匹配".into());
    }
    if needs_root && ctx.root.is_none() {
        return Err("服务需要声明 data.root".into());
    }
    let _ = domain::SESSION.set(ctx.window.clone());
    if !emit(json!({"op":"ready","api":1,"service":name})) {
        return Err("平台已断开".into());
    }
    Ok(ctx)
}

/// Services without data.root or window.session can still serve requests.
pub fn connect_service(name: &str, version: u64) -> Result<ServiceContext, String> {
    handshake(name, version, false)
}

/// Convenience entry for v1 services which require persistent workbench data.
pub fn connect(name: &str) -> Result<std::path::PathBuf, String> {
    handshake(name, 1, true)?
        .root
        .ok_or("未提供数据目录".into())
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
            if let Some(id) = v["rpc"].as_u64() {
                if let Some(tx) = PENDING.lock().unwrap().get(&id) {
                    let _ = tx.send(v);
                }
            } else {
                dispatch(v)
            }
        }
        CLOSED.store(true, Ordering::Release);
        PENDING.lock().unwrap().clear();
    });
}
