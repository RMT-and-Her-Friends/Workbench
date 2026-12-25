//! Host API v1. Handler code runs away from the protocol reader. Context calls
//! can wait for the host without blocking cancellation or nested replies.
pub mod wire;
pub use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use tokio::{
    io::{stdin, stdout},
    sync::mpsc as channel,
};

pub type Reply = Result<Value, String>;
type Handler = Arc<dyn Fn(Context, Value) -> Reply + Send + Sync>;
type Pending = Arc<Mutex<HashMap<String, mpsc::SyncSender<Reply>>>>;

#[derive(Clone)]
pub struct Context {
    pub init: Arc<Value>,
    flow: Option<String>,
    pub operation: Option<String>,
    tx: channel::Sender<Value>,
    pending: Pending,
    serial: Arc<std::sync::atomic::AtomicU64>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}
impl Context {
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn call(&self, method: &str, mut params: Value) -> Reply {
        if let Some(token) = &self.flow
            && params.is_object()
            && matches!(
                method,
                "command.execute" | "service.call" | "service.subscribe"
            )
        {
            params["_context"] = json!(token)
        }
        if method.starts_with("task.")
            && params.is_object()
            && let Some(op) = &self.operation
        {
            params["operationId"] = json!(op)
        }
        let id = self
            .serial
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .to_string();
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending.lock().unwrap().insert(id.clone(), tx);
        let result = if self.tx.try_send(wire::request(&id, method, params)).is_ok() {
            rx.recv_timeout(Duration::from_millis(
                self.init["timeout"].as_u64().unwrap(),
            ))
            .unwrap_or_else(|_| Err("hostTimeout".into()))
        } else {
            Err("stateBusy".into())
        };
        self.pending.lock().unwrap().remove(&id);
        result
    }
    pub fn get(&self, key: &str) -> Reply {
        self.call("storage.get", json!({"key":key}))
    }
    pub fn set(&self, key: &str, value: Value) -> Reply {
        self.call("storage.set", json!({"key":key,"value":value}))
    }
    pub fn setting(&self, id: &str) -> Reply {
        self.call("settings.get", json!({"id":id}))
    }
    pub fn points(&self, point: &str) -> Reply {
        self.call("points.list", json!({"point":point}))
    }
    pub fn service(&self, service: &str, data: Value) -> Reply {
        self.call("service.call", json!({"service":service,"data":data}))
    }
    pub fn subscribe(&self, service: &str) -> Reply {
        self.call("service.subscribe", json!({"service":service}))
    }
    pub fn publish(&self, service: &str, data: Value) -> Reply {
        self.call("service.publish", json!({"service":service,"data":data}))
    }
    pub fn update(&self, surface: &str, data: Value) -> Reply {
        self.call("surface.update", json!({"surface":surface,"data":data}))
    }
    /// Push `data` to every mounted surface of this extension, optionally only
    /// those mounted for `view`. The host resolves current mounts and windows.
    pub fn broadcast(&self, data: Value, view: Option<&str>) -> Reply {
        let mut p = json!({"data":data});
        if let Some(view) = view {
            p["view"] = json!(view);
        }
        self.call("surface.broadcast", p)
    }
    /// Wait for acknowledgement before starting a long-running side effect.
    pub fn accept_task(&self, task: &str, name: &str, background: bool) -> Reply {
        self.call(
            "task.accept",
            json!({"taskId":task,"name":name,"background":background}),
        )
    }
    pub fn unsubscribe(&self, service: &str) -> Reply {
        self.call("service.unsubscribe", json!({"service":service}))
    }
    pub fn progress(&self, task: &str, data: Value) -> Reply {
        self.call("task.progress", json!({"taskId":task,"data":data}))
    }
    pub fn finish(&self, task: &str, data: Value) -> Reply {
        self.call("task.finish", json!({"taskId":task,"data":data}))
    }
}

#[derive(Default)]
pub struct Extension {
    handlers: HashMap<String, Handler>,
}
impl Extension {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn on(
        mut self,
        method: &str,
        f: impl Fn(Context, Value) -> Reply + Send + Sync + 'static,
    ) -> Self {
        self.handlers.insert(method.into(), Arc::new(f));
        self
    }
    pub fn command(
        self,
        id: &str,
        f: impl Fn(Context, Value) -> Reply + Send + Sync + 'static,
    ) -> Self {
        self.on(&format!("command.execute/{id}"), f)
    }
    pub fn service(
        self,
        id: &str,
        f: impl Fn(Context, Value) -> Reply + Send + Sync + 'static,
    ) -> Self {
        self.on(&format!("service.call/{id}"), f)
    }
    pub fn run(self) -> io::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let result = runtime.block_on(self.serve());
        runtime.shutdown_background();
        result
    }
    async fn serve(self) -> io::Result<()> {
        let mut input = stdin();
        let mut output = stdout();
        let first = wire::read(&mut input, INITIAL_LIMIT).await?;
        let init = &first["params"];
        let cap = init["queue"]
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or(io::ErrorKind::InvalidData)? as usize;
        let limit = init["messageLimit"]
            .as_u64()
            .ok_or(io::ErrorKind::InvalidData)? as usize;
        if first["method"] != "initialize"
            || init["protocol"] != PROTOCOL
            || init["timeout"].as_u64().is_none()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        wire::write(
            &mut output,
            &wire::result(
                first["id"].as_str().ok_or(io::ErrorKind::InvalidData)?,
                json!({"id":init["id"],"protocol":PROTOCOL}),
            ),
            limit,
        )
        .await?;
        let (tx, mut rx) = channel::channel::<Value>(cap);
        let context = Context {
            init: Arc::new(init.clone()),
            flow: None,
            operation: None,
            tx: tx.clone(),
            pending: Default::default(),
            serial: Default::default(),
            cancelled: Default::default(),
        };
        let jobs: Arc<Mutex<HashMap<String, Context>>> = Default::default();
        let mut writer = tokio::spawn(async move {
            while let Some(v) = rx.recv().await {
                wire::write(&mut output, &v, limit).await?;
            }
            Ok::<_, io::Error>(())
        });
        // A separate FIFO keeps notifications ordered even while request slots are busy.
        let (events, mut notifications) = channel::channel::<(Handler, Context, Value)>(cap);
        let mut pump = tokio::spawn(async move {
            while let Some((f, ctx, p)) = notifications.recv().await {
                if !matches!(
                    tokio::task::spawn_blocking(move || f(ctx, p)).await,
                    Ok(Ok(_))
                ) {
                    break;
                }
            }
        });
        let slots = Arc::new(tokio::sync::Semaphore::new(cap));
        loop {
            let v = tokio::select! {
                result = &mut writer => return result?,
                _=&mut pump=>return Err(io::ErrorKind::BrokenPipe.into()),
                msg = wire::read(&mut input,limit) => match msg {
                    Ok(v) => v,
                    Err(e) if e.kind()==io::ErrorKind::UnexpectedEof => break,
                    Err(e) => return Err(e),
                }
            };
            let id = v["id"].as_str().map(str::to_owned);
            let Some(method) = v["method"].as_str() else {
                if let Some(id) = id
                    && let Some(reply) = context.pending.lock().unwrap().remove(&id)
                {
                    let _ = reply.send(match v["error"]["message"].as_str() {
                        Some(key) => Err(key.into()),
                        None => Ok(v["result"].clone()),
                    });
                }
                continue;
            };
            let p = &v["params"];
            if method == "$/cancelRequest" {
                if let Some(c) = jobs.lock().unwrap().get(p["id"].as_str().unwrap_or("")) {
                    c.cancelled
                        .store(true, std::sync::atomic::Ordering::Release)
                }
                continue;
            }
            let field = match method {
                "command.execute" => "command",
                "service.call" => "service",
                _ => "view",
            };
            let name = format!("{method}/{}", p[field].as_str().unwrap_or(""));
            let f = self
                .handlers
                .get(&name)
                .or_else(|| self.handlers.get(method))
                .cloned();
            let Some(f) = f else {
                if let Some(id) = id {
                    let reply = if matches!(method, "activate" | "deactivate") {
                        wire::result(&id, Value::Null)
                    } else {
                        wire::error(&id, "methodNotFound")
                    };
                    tx.send(reply)
                        .await
                        .map_err(|_| io::ErrorKind::BrokenPipe)?;
                }
                continue;
            };
            if id.is_none() {
                events
                    .try_send((f, context.clone(), p.clone()))
                    .map_err(|_| io::ErrorKind::WouldBlock)?;
                continue;
            }
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                if let Some(id) = id {
                    tx.send(wire::error(&id, "stateBusy"))
                        .await
                        .map_err(|_| io::ErrorKind::BrokenPipe)?;
                }
                continue;
            };
            let ctx = Context {
                flow: p["_context"].as_str().map(str::to_owned),
                operation: p["operationId"].as_str().map(str::to_owned),
                cancelled: Default::default(),
                ..context.clone()
            };
            if let Some(id) = &id {
                jobs.lock().unwrap().insert(id.clone(), ctx.clone());
            }
            let (jobs, tx, p) = (jobs.clone(), tx.clone(), p.clone());
            tokio::spawn(async move {
                let result = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    f(ctx, p)
                })
                .await;
                if let Some(id) = id {
                    jobs.lock().unwrap().remove(&id);
                    let reply = match result {
                        Ok(Ok(v)) => wire::result(&id, v),
                        Ok(Err(key)) => wire::error(&id, &key),
                        Err(_) => wire::error(&id, "extensionError"),
                    };
                    let _ = tx.send(reply).await;
                }
            });
        }
        for ctx in jobs.lock().unwrap().values() {
            ctx.cancelled
                .store(true, std::sync::atomic::Ordering::Release)
        }
        context.pending.lock().unwrap().clear();
        Ok(())
    }
}
const INITIAL_LIMIT: usize = 256 * 1024;
pub const PROTOCOL: u32 = 2;
pub const HOST_API: &str = "1.0.0";
