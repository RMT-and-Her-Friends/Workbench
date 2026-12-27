//! Standard stdio entry point for the preinstalled MCP servers.
use base64::prelude::*;
use rmcp::{
    ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
        Implementation, ListToolsResult, MetaObject, PaginatedRequestParams, ServerCapabilities,
        ServerConfig, Tool, ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
};
use serde_json::Value;
use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, ReadBuf},
    sync::{Semaphore, watch},
};

pub fn token() -> Result<String, String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| "无法生成随机标识。")?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

/// A tool may report the effect of a failed operation when it knows the
/// publication boundary. Only `None` permits retrying a write automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    Applied,
    Unknown,
}

/// Plain errors leave the effect unspecified.
#[derive(Debug, PartialEq)]
pub enum ToolError {
    Failure(String),
    Timeout(String),
    /// External hosts can show the manifest label without exposing raw text.
    Hint {
        message: String,
        key: &'static str,
    },
    WithEffect {
        error: Box<Self>,
        effect: Effect,
    },
}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self::Failure(message)
    }
}

impl From<&str> for ToolError {
    fn from(message: &str) -> Self {
        Self::Failure(message.into())
    }
}

impl ToolError {
    pub fn with_effect(self, effect: Effect) -> Self {
        Self::WithEffect {
            error: Box::new(self),
            effect,
        }
    }

    fn response(self) -> CallToolResult {
        let mut meta = MetaObject::new();
        let (text, code) = match self {
            Self::Failure(message) => (message, "execution_error"),
            Self::Timeout(message) => (message, "timeout"),
            Self::Hint { message, key } => {
                meta.0.insert("local.rmt/errorHint".into(), key.into());
                (message, "execution_error")
            }
            Self::WithEffect { error, effect } => {
                let mut result = error.response();
                let value = match effect {
                    Effect::None => "none",
                    Effect::Applied => "applied",
                    Effect::Unknown => "unknown",
                };
                result
                    .meta
                    .get_or_insert_with(MetaObject::new)
                    .0
                    .insert("local.rmt/effect".into(), value.into());
                return result;
            }
        };
        let mut result = CallToolResult::error(vec![ContentBlock::text(text)]);
        meta.0.insert("local.rmt/errorCode".into(), code.into());
        result.meta = Some(meta);
        result
    }
}

// Fail catalog construction before serving *any* tool with an ambiguous risk.
fn annotations(spec: &Value) -> Result<ToolAnnotations, &'static str> {
    let (read_only, destructive, open_world) = match spec["risk"].as_str() {
        Some("localRead") => (true, false, false),
        Some("localCreate") => (false, false, false),
        Some("localWrite") => (false, true, false),
        Some("openWrite") => (false, true, true),
        _ => return Err("missing or invalid tool risk"),
    };
    Ok(ToolAnnotations::new()
        .read_only(read_only)
        .destructive(destructive)
        .open_world(open_world))
}

struct Package<F> {
    info: Implementation,
    tools: Vec<Tool>,
    execute: F,
    connection: Option<(watch::Receiver<bool>, Arc<Semaphore>)>,
}

// rmcp normally allows outstanding requests to finish after EOF. Services
// whose side effects require a live caller must stop before that drain.
struct Reader {
    stdin: tokio::io::Stdin,
    closed: Option<watch::Sender<bool>>,
}

impl AsyncRead for Reader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let reader = self.get_mut();
        let remaining = buf.remaining();
        let result = Pin::new(&mut reader.stdin).poll_read(cx, buf);
        if let Poll::Ready(ref read) = result
            && (read.is_err() || (remaining > 0 && remaining == buf.remaining()))
            && let Some(closed) = reader.closed.take()
        {
            closed.send_replace(true);
        }
        result
    }
}

// A dropped request must also stop the blocking worker (e.g. a shell job).
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl<F, E: Into<ToolError> + 'static> ServerHandler for Package<F>
where
    F: Fn(&str, &str, &Arc<AtomicBool>) -> Result<Value, E> + Copy + Send + Sync + 'static,
{
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(self.info.clone())
    }

    async fn list_tools(
        &self,
        params: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if params.is_some_and(|p| p.cursor.is_some()) {
            return Err(ErrorData::invalid_params("无效的工具分页游标。", None));
        }
        Ok(ListToolsResult::with_all_items(self.tools.clone()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if !self.tools.iter().any(|t| t.name == request.name) {
            return Err(ErrorData::invalid_params("未找到工具。", None));
        }
        let args = Value::Object(request.arguments.unwrap_or_default()).to_string();
        let execute = self.execute;
        let signal = Cancel(Arc::default());
        let cancelled = signal.0.clone();
        let disconnected = async {
            if let Some((mut closed, _)) = self.connection.clone() {
                let _ = closed.wait_for(|value| *value).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let work = async {
            let permit = if let Some((_, slots)) = &self.connection {
                Some(slots.clone().acquire_owned().await.map_err(|_| "已断开")?)
            } else {
                None
            };
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                execute(&request.name, &args, &cancelled).map_err(Into::<ToolError>::into)
            })
            .await
            .unwrap_or_else(|_| Err("工具执行失败。".into()))
        };
        let result = tokio::select! {
            biased;
            _ = disconnected => Err("已断开".into()),
            _ = context.ct.cancelled() => Err("已取消".into()),
            done = work => done,
        };
        let mut value = match result {
            Err(error) => return Ok(error.response().into()),
            Ok(value) => value,
        };
        // Image bytes go into a standard image block once. Structured data
        // remains useful to non-visual clients without duplicating the PNG.
        let image = value.as_object_mut().and_then(|o| o.remove("image"));
        let mut result = CallToolResult::structured(value);
        if let Some(data) = image
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|url| url.strip_prefix("data:image/png;base64,"))
        {
            result.content.push(ContentBlock::image(data, "image/png"));
        }
        Ok(result.into())
    }
}

pub fn serve<E: Into<ToolError> + 'static>(
    name: &'static str,
    version: &'static str,
    specs: Vec<Value>,
    execute: fn(&str, &str, &AtomicBool) -> Result<Value, E>,
) {
    serve_shared(name, version, specs, move |name, args, signal| {
        execute(name, args, signal)
    })
}

/// For APIs whose callbacks must own the cancellation signal, e.g. Windows COM.
pub fn serve_shared<E: Into<ToolError> + 'static>(
    name: &'static str,
    version: &'static str,
    specs: Vec<Value>,
    execute: impl Fn(&str, &str, &Arc<AtomicBool>) -> Result<Value, E> + Copy + Send + Sync + 'static,
) {
    run(name, version, specs, execute, false)
}

/// Stop in-flight work on stdin EOF, including while the MCP transport is
/// draining responses. Use only for tools that require a live connection.
pub fn serve_connected<E: Into<ToolError> + 'static>(
    name: &'static str,
    version: &'static str,
    specs: Vec<Value>,
    execute: fn(&str, &str, &AtomicBool) -> Result<Value, E>,
) {
    run(
        name,
        version,
        specs,
        move |name, args, signal| execute(name, args, signal),
        true,
    )
}

fn run<E: Into<ToolError> + 'static>(
    name: &'static str,
    version: &'static str,
    specs: Vec<Value>,
    execute: impl Fn(&str, &str, &Arc<AtomicBool>) -> Result<Value, E> + Copy + Send + Sync + 'static,
    stop_on_eof: bool,
) {
    let tools = specs
        .into_iter()
        .map(|mut spec| {
            let id = spec["name"].as_str().expect("tool name").to_owned();
            let annotations = annotations(&spec).unwrap_or_else(|why| panic!("{id}: {why}"));
            let schema = spec["parameters"]
                .take()
                .as_object()
                .expect("input schema")
                .clone();
            let mut tool = Tool::new(
                id,
                spec["description"].as_str().unwrap_or_default().to_string(),
                schema,
            )
            .with_title(spec["title"].as_str().unwrap_or_default().to_string())
            .with_annotations(annotations);
            tool.output_schema = spec
                .get("outputSchema")
                .and_then(Value::as_object)
                .cloned()
                .map(Arc::new);
            tool
        })
        .collect();
    let (closed, state) = watch::channel(false);
    let package = Package {
        info: Implementation::new(name, version),
        tools,
        execute,
        // Reserve blocking threads for Tokio's stdin and stdout operations.
        connection: stop_on_eof.then(|| (state, Arc::new(Semaphore::new(6)))),
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(8)
        .build()
        .expect("MCP runtime");
    rt.block_on(async {
        let (stdin, stdout) = rmcp::transport::stdio();
        let reader = Reader {
            stdin,
            closed: stop_on_eof.then_some(closed),
        };
        match package.serve((reader, stdout)).await {
            Ok(server) => {
                let _ = server.waiting().await;
            }
            Err(_) => eprintln!("MCP handshake failed"),
        }
    });
    rt.shutdown_timeout(std::time::Duration::from_secs(if stop_on_eof {
        4
    } else {
        1
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_tool_requires_a_known_explicit_risk_regardless_of_name() {
        for spec in [
            json!({"name":"calculate"}),
            json!({"risk":false}),
            json!({"risk":"typo"}),
        ] {
            assert!(annotations(&spec).is_err());
        }
        for (risk, read, destructive, open) in [
            ("localRead", true, false, false),
            ("localCreate", false, false, false),
            ("localWrite", false, true, false),
            ("openWrite", false, true, true),
        ] {
            let hints = annotations(&json!({"name":"future_action","risk":risk})).unwrap();
            assert_eq!(hints.read_only_hint, Some(read));
            assert_eq!(hints.destructive_hint, Some(destructive));
            assert_eq!(hints.open_world_hint, Some(open));
        }
    }

    #[test]
    fn hint_metadata_contains_only_the_declared_key_and_error_code() {
        let reply = ToolError::Hint {
            message: "private path".into(),
            key: "save_failed",
        }
        .response();
        assert_eq!(reply.content[0].as_text().unwrap().text, "private path");
        let meta = reply.meta.unwrap().0;
        assert_eq!(meta.len(), 2);
        assert_eq!(meta["local.rmt/errorHint"], "save_failed");
        assert_eq!(meta["local.rmt/errorCode"], "execution_error");
    }

    #[test]
    fn effects_are_independent_of_hints_and_error_codes() {
        for (effect, value) in [
            (Effect::None, "none"),
            (Effect::Applied, "applied"),
            (Effect::Unknown, "unknown"),
        ] {
            let reply = ToolError::Hint {
                message: "detail".into(),
                key: "save_failed",
            }
            .with_effect(effect)
            .response();
            let meta = reply.meta.unwrap().0;
            assert_eq!(meta["local.rmt/effect"], value);
            assert_eq!(meta["local.rmt/errorHint"], "save_failed");
            assert_eq!(meta["local.rmt/errorCode"], "execution_error");
            assert_eq!(reply.content[0].as_text().unwrap().text, "detail");
        }
        let reply = ToolError::Timeout("late".into())
            .with_effect(Effect::Unknown)
            .response();
        assert_eq!(reply.meta.unwrap().0["local.rmt/errorCode"], "timeout");
    }

    #[test]
    fn typed_error_keeps_standard_mcp_text_and_independent_metadata() {
        for (error, code) in [
            (ToolError::Timeout("deadline".into()), "timeout"),
            ("deadline".into(), "execution_error"),
        ] {
            let reply = error.response();
            assert_eq!(reply.is_error, Some(true));
            let meta = reply.meta.unwrap().0;
            assert_eq!(meta["local.rmt/errorCode"], code);
            assert!(!meta.contains_key("local.rmt/effect"));
            assert_eq!(reply.content[0].as_text().unwrap().text, "deadline");
        }
    }
}
