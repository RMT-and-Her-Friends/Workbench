//! Standard stdio entry point for the preinstalled MCP servers.
use base64::prelude::*;
use rmcp::{
    ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
        Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
        Tool, ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub fn token() -> Result<String, String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| "无法生成随机标识。")?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

type Execute = fn(&str, &str, &AtomicBool) -> Result<Value, String>;
struct Package {
    info: Implementation,
    tools: Vec<Tool>,
    execute: Execute,
}

// A dropped request must also stop the blocking worker (e.g. a shell job).
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl ServerHandler for Package {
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
        let work = tokio::task::spawn_blocking(move || execute(&request.name, &args, &cancelled));
        let result = tokio::select! {
            biased;
            _=context.ct.cancelled()=>Err("已取消".into()),
            done=work=>done.unwrap_or_else(|_|Err("工具执行失败。".into())),
        };
        let mut value = match result {
            Err(message) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into());
            }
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

pub fn serve(name: &'static str, version: &'static str, specs: Vec<Value>, execute: Execute) {
    let tools = specs
        .into_iter()
        .map(|mut spec| {
            let id = spec["name"].as_str().expect("tool name").to_owned();
            let read_only = !matches!(
                id.as_str(),
                "write_file"
                    | "edit_file"
                    | "run_command"
                    | "focus_window"
                    | "invoke_control"
                    | "set_control_value"
                    | "click_window"
                    | "screen_mouse"
                    | "press_key"
                    | "key_chord"
                    | "move_mouse"
                    | "drag_mouse"
                    | "scroll_mouse"
                    | "type_text"
                    | "input_sequence"
            );
            let schema = spec["parameters"]
                .take()
                .as_object()
                .expect("input schema")
                .clone();
            let annotations = ToolAnnotations::new()
                .read_only(read_only)
                .destructive(!read_only && id != "write_file")
                .open_world(id == "run_command");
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
    let package = Package {
        info: Implementation::new(name, version),
        tools,
        execute,
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(8)
        .build()
        .expect("MCP runtime");
    rt.block_on(async {
        match package.serve(rmcp::transport::stdio()).await {
            Ok(server) => {
                let _ = server.waiting().await;
            }
            Err(_) => eprintln!("MCP handshake failed"),
        }
    });
    rt.shutdown_timeout(std::time::Duration::from_secs(1));
}
