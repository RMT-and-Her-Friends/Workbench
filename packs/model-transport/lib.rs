//! Provider-side model transport. This module has no conversation, tool
//! execution, workspace or macro state.
mod interruptible;
pub mod secrets;
use rmt_service_sdk::{journal, trace};
use rmt_tool_contract::tools;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::{BufRead, BufReader, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use ureq::{
    Agent, Body,
    http::{HeaderValue, Request},
};
use url::Url;

const INVALID_BASE: &str = "请输入有效的模型服务地址，不要包含凭据、查询参数或片段。";
const INVALID_KEY: &str = "API 密钥格式不正确。";
const INVALID_REPLY: &str = "模型服务的响应格式不正确。";
const TOO_LARGE: &str = "模型服务的响应过大。";
const TIMEOUT: &str = "模型服务响应超时，请重试。";
const TLS_FAILURE: &str = "模型服务的安全连接失败，请检查证书。";
const CONNECTION_FAILURE: &str = "无法连接模型服务或连接已中断，请检查地址和网络。";
const ACCESS_DENIED: &str = "模型服务拒绝访问，请检查密钥和模型权限。";
const RATE_LIMIT: &str = "请求过于频繁或额度不足，请稍后重试。";
const NOT_FOUND: &str = "找不到模型或接口，请检查服务地址和模型名称。";
const CANCELLED: &str = "已取消";
const MAX_MODELS_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STREAM_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_CALLS: usize = 8;
#[cfg(test)]
const MAX_ARGUMENTS: usize = 16 * 1024;
const INVALID_CALL: &str = "模型返回的工具调用格式无效或不完整。";
const OUTPUT_LIMIT: &str = "回答已达到模型输出长度上限，内容不完整。请缩小问题范围后重试。";
const CONTENT_FILTER: &str = "模型服务因内容过滤中止了回答。请调整问题后重试。";
const TOOLS_UNSUPPORTED: &str =
    "模型服务拒绝了带工具的请求，请切换到纯聊天或选择支持工具调用的模型。";

#[derive(Debug, Default)]
pub struct Turn {
    pub content: String,
    pub calls: Vec<ToolCall>,
}

#[derive(Debug, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Serialize)]
struct Chat<'a> {
    model: &'a str,
    messages: &'a [Value],
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a [Value]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<Value>,
    stream: bool,
}

impl<'a> Chat<'a> {
    fn new(base: &str, model: &'a str, messages: &'a [Value], tools: &'a [Value]) -> Self {
        let tools = (!tools.is_empty()).then_some(tools);
        // DeepSeek's thinking mode requires replaying every prior reasoning field
        // with tools. Workbench keeps only public text in conversation history.
        let standard_tools = tools.is_some()
            && matches!(
                base.trim_end_matches('/'),
                "https://api.deepseek.com" | "https://api.deepseek.com/v1"
            )
            && matches!(
                model,
                "deepseek-flash" | "deepseek-v4-flash" | "deepseek-v4-pro"
            );
        Self {
            model,
            messages,
            tools,
            stream: true,
            thinking: standard_tools.then(|| json!({"type":"disabled"})),
            // Only opt in at the official endpoint. Compatible servers may
            // reject unknown options and a retry could duplicate a paid call.
            stream_options: (base.trim_end_matches('/') == "https://api.openai.com/v1")
                .then(|| json!({"include_usage":true})),
        }
    }
}

pub fn validate_base(base: &str) -> Result<String, String> {
    let base = base.trim();
    if base.len() > 2048
        || base.contains(['\\', '?', '#'])
        || base.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(INVALID_BASE.into());
    }
    let (_, rest) = base.split_once("://").ok_or(INVALID_BASE)?;
    let authority = rest.split('/').next().unwrap_or_default();
    let url = Url::parse(base).map_err(|_| INVALID_BASE)?;
    if authority.is_empty()
        || authority.contains('@')
        || authority.ends_with(':')
        || url.host().is_none()
        || url.port() == Some(0)
    {
        return Err(INVALID_BASE.into());
    }
    if url.scheme() != "https" {
        // Compare the written host too. URL parsing normalizes integer, octal,
        // abbreviated and percent-encoded hostnames to the same loopback IP.
        let raw = authority.to_ascii_lowercase();
        let host = url.host_str().ok_or(INVALID_BASE)?;
        if url.scheme() != "http"
            || !matches!(host, "localhost" | "127.0.0.1" | "[::1]")
            || !(raw == host || raw.starts_with(&format!("{host}:")))
        {
            return Err("请使用 HTTPS。仅本机模型服务可使用 HTTP。".into());
        }
    }
    let normalized = url.as_str().trim_end_matches('/');
    if normalized.len() > 2048 {
        return Err(INVALID_BASE.into());
    }
    Ok(normalized.to_owned())
}

fn agent(seconds: u64, stop: Arc<AtomicBool>) -> Agent {
    let config = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_resolve(Some(Duration::from_secs(8)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(90)))
        .timeout_global(Some(Duration::from_secs(seconds)))
        .timeout_per_write(Some(Duration::from_secs(15)))
        .build();
    interruptible::client(config, stop)
}

// Neither transport errors nor remote error bodies are suitable for display.
fn transport_error(error: ureq::Error) -> String {
    use ureq::Error;
    match error {
        Error::Timeout(_) => TIMEOUT,
        Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => TIMEOUT,
        Error::BodyExceedsLimit(_) => TOO_LARGE,
        Error::Tls(_) => TLS_FAILURE,
        _ => CONNECTION_FAILURE,
    }
    .to_owned()
}

// A task can also fail in a plugin or a tool. Never interpolate its error,
// even for debugging. Only known transport failures have a public category.
pub fn error_kind(error: &str) -> Option<&'static str> {
    Some(match error {
        TIMEOUT => "timeout",
        TLS_FAILURE => "tls",
        CONNECTION_FAILURE => "connection",
        INVALID_KEY | ACCESS_DENIED => "accessDenied",
        RATE_LIMIT => "rateLimit",
        NOT_FOUND => "notFound",
        INVALID_BASE => "invalidBase",
        INVALID_REPLY => "invalidReply",
        INVALID_CALL => "invalidToolCall",
        OUTPUT_LIMIT => "outputLimit",
        CONTENT_FILTER => "contentFilter",
        TOO_LARGE => "responseTooLarge",
        TOOLS_UNSUPPORTED => "toolsUnsupported",
        _ => return None,
    })
}

fn request(
    agent: &Agent,
    base: &str,
    key: &str,
    chat: Option<(&Chat<'_>, &AtomicBool)>,
) -> Result<Body, String> {
    let base = validate_base(base)?;
    let mut builder = if chat.is_some() {
        Request::post(format!("{base}/chat/completions"))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream, application/json")
    } else {
        Request::get(format!("{base}/models")).header("Accept", "application/json")
    };
    let key = key.trim();
    if !key.is_empty() {
        if key.len() > 16 * 1024 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(INVALID_KEY.into());
        }
        let mut auth = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| INVALID_KEY)?;
        auth.set_sensitive(true);
        builder = builder.header("Authorization", auth);
    }
    let response = match chat {
        Some((payload, cancelled)) => {
            let body = serde_json::to_vec(payload).map_err(|_| "无法生成模型请求。")?;
            // Encoding tool replies (especially images) can outlast a settings change.
            if cancelled.load(Ordering::Acquire) {
                return Err(CANCELLED.into());
            }
            agent.run(builder.body(body).map_err(|_| INVALID_BASE)?)
        }
        None => agent.run(builder.body(()).map_err(|_| INVALID_BASE)?),
    }
    .map_err(transport_error)?;
    let status = response.status().as_u16();
    crate::journal::record(
        "ai",
        "debug",
        &crate::trace::current(),
        "模型服务响应状态",
        json!({"operation":if chat.is_some() { "completion" } else { "models" },
            "httpStatus":status}),
    );
    match status {
        200..=299 => Ok(response.into_body()),
        300..=399 => Err("模型服务要求重定向，请直接配置最终地址。".into()),
        400 | 422 | 501 if chat.is_some_and(|(c, _)| c.tools.is_some()) => {
            Err(TOOLS_UNSUPPORTED.into())
        }
        401 | 403 => Err(ACCESS_DENIED.into()),
        404 => Err(NOT_FOUND.into()),
        408 | 504 => Err(TIMEOUT.into()),
        429 => Err(RATE_LIMIT.into()),
        code => Err(format!("模型服务请求失败（HTTP {code}）。")),
    }
}

fn with_cancellation<T>(
    seconds: u64,
    cancelled: &Arc<AtomicBool>,
    run: impl FnOnce(&Agent) -> Result<T, String>,
) -> Result<T, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    // A private agent lets Stop interrupt a blocked header or body read
    // without waiting for another delta or affecting another conversation.
    let client = agent(seconds, cancelled.clone());
    let stop = client.clone();
    let flag = cancelled.clone();
    let (done, wait) = mpsc::channel::<()>();
    let watcher = thread::Builder::new()
        .spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                wait.recv_timeout(Duration::from_millis(75))
            {
                if flag.load(Ordering::Acquire) {
                    stop.shutdown();
                    break;
                }
            }
        })
        .map_err(|_| "无法启动模型请求。")?;
    let result = run(&client);
    drop(done);
    let _ = watcher.join();
    if cancelled.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else {
        result
    }
}

pub fn models(base: &str, key: &str, cancelled: &Arc<AtomicBool>) -> Result<Vec<String>, String> {
    let bytes = with_cancellation(30, cancelled, |client| {
        request(client, base, key, None)?
            .into_with_config()
            .limit(MAX_MODELS_BYTES)
            .read_to_vec()
            .map_err(transport_error)
    })?;
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID_REPLY)?;
    let data = result["data"].as_array().ok_or(INVALID_REPLY)?;
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for entry in data {
        let Some(id) = entry["id"].as_str().map(str::trim) else {
            continue;
        };
        if !id.is_empty()
            && id.len() <= 1024
            && !id.chars().any(char::is_control)
            && seen.insert(id)
        {
            if ids.len() >= 4096 {
                return Err(TOO_LARGE.into());
            }
            ids.push(id.to_owned());
        }
    }
    if ids.is_empty() && !data.is_empty() {
        return Err(INVALID_REPLY.into());
    }
    Ok(ids)
}

fn part(value: &Value) -> Result<&str, &'static str> {
    match value {
        Value::Null => Ok(""),
        Value::String(s) => Ok(s),
        _ => Err(INVALID_CALL),
    }
}

impl ToolCall {
    fn append(&mut self, piece: &Value) -> Result<(), &'static str> {
        let function = &piece["function"];
        if !piece.is_object()
            || (!piece["type"].is_null() && piece["type"] != "function")
            || (!function.is_null() && !function.is_object())
        {
            return Err(INVALID_CALL);
        }
        let id = part(&piece["id"])?;
        let name = part(&function["name"])?;
        let arguments = part(&function["arguments"])?;
        if self.id.len() + id.len() > 128 || self.name.len() + name.len() > 64 {
            return Err(INVALID_CALL);
        }
        if self.arguments.len() + arguments.len() > crate::tools::MAX_WIRE_ARGUMENTS {
            return Err("模型返回的工具参数过长。");
        }
        self.id.push_str(id);
        self.name.push_str(name);
        // The dispatcher owns JSON validation and schema errors. Retain the
        // exact argument string for the assistant's follow-up message.
        self.arguments.push_str(arguments);
        Ok(())
    }
}

impl Turn {
    fn append_calls(&mut self, value: &Value, stream: bool) -> Result<(), &'static str> {
        let mut seen = [false; MAX_CALLS];
        for (position, chunk) in value.as_array().ok_or(INVALID_CALL)?.iter().enumerate() {
            // A non-streamed tool_calls array is already in execution order.
            // For SSE, never infer identity from a delta's position in a batch.
            let index = match chunk.get("index") {
                None if !stream => position,
                Some(i) => {
                    usize::try_from(i.as_u64().ok_or(INVALID_CALL)?).map_err(|_| INVALID_CALL)?
                }
                None => return Err(INVALID_CALL),
            };
            if index >= MAX_CALLS {
                return Err("单轮工具调用最多 8 次。");
            }
            if seen[index] {
                return Err(INVALID_CALL);
            }
            seen[index] = true;
            if index >= self.calls.len() {
                self.calls.resize_with(index + 1, ToolCall::default);
            }
            self.calls[index].append(chunk)?;
        }
        Ok(())
    }

    fn validate_calls(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        for call in &self.calls {
            crate::tools::check_argument_size(&call.name, &call.arguments)?;
            if call.id.is_empty()
                || !call
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
                || !ids.insert(&call.id)
                || call.name.is_empty()
                || !call
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                || call.arguments.trim().is_empty()
            {
                return Err(INVALID_CALL.into());
            }
        }
        Ok(())
    }
}

// Some services repeat cumulative totals on several chunks. Keep the latest
// reported count per field and never infer missing values or copy raw usage.
fn collect_usage(detail: &mut Value, usage: &Value) {
    if !usage.is_object() {
        return;
    }
    for (field, count) in [
        (
            "inputTokens",
            usage["prompt_tokens"]
                .as_u64()
                .or_else(|| usage["input_tokens"].as_u64()),
        ),
        (
            "outputTokens",
            usage["completion_tokens"]
                .as_u64()
                .or_else(|| usage["output_tokens"].as_u64()),
        ),
        ("totalTokens", usage["total_tokens"].as_u64()),
    ] {
        if let Some(value) = count {
            detail[field] = Value::from(value);
        }
    }
}

fn read_chat(
    reader: impl Read,
    allow_tools: bool,
    detail: &mut Value,
    mut emit: impl FnMut(&str) -> bool,
) -> Result<Turn, String> {
    let mut input = BufReader::new(reader);
    let mut line = String::new();
    let mut data = String::new();
    let mut started = false;
    let mut finished = false;
    let mut turn = Turn::default();
    let read_error = |e: std::io::Error| transport_error(e.into());
    loop {
        line.clear();
        let eof = input.read_line(&mut line).map_err(read_error)? == 0;
        let field = line
            .trim_start_matches('\u{feff}')
            .trim_end_matches(['\r', '\n']);
        // Some compatible servers ignore stream:true or omit Content-Type.
        let json = !started && field.trim_start().starts_with('{');
        started |= !field.trim().is_empty();
        if json {
            data.push_str(field);
            input.read_to_string(&mut data).map_err(read_error)?;
        } else if !field.is_empty() {
            if let Some(part) = field.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(part.strip_prefix(' ').unwrap_or(part));
            }
            continue;
        }
        // An SSE event ends at an empty line, even when UTF-8 bytes, lines
        // and JSON tokens span multiple HTTP reads.
        if data.trim() == "[DONE]" {
            // A stream terminator alone does not confirm a complete tool call.
            if !turn.calls.is_empty() && !finished {
                return Err(INVALID_CALL.into());
            }
            finished = true;
            break;
        }
        if !data.trim().is_empty() {
            let value: Value = serde_json::from_str(&data).map_err(|_| INVALID_REPLY)?;
            collect_usage(detail, &value["usage"]);
            if !value["error"].is_null() {
                return Err("模型服务未能完成回答。".into());
            }
            let choices = value["choices"].as_array().ok_or(INVALID_REPLY)?;
            if let Some(choice) = choices.first() {
                if finished
                    || choices.len() != 1
                    || choice.get("index").is_some_and(|v| v.as_u64() != Some(0))
                {
                    return Err(INVALID_REPLY.into());
                }
                let message = &choice[if json { "message" } else { "delta" }];
                if !message["role"].is_null() && message["role"] != "assistant" {
                    return Err(INVALID_REPLY.into());
                }
                let content = &message["content"];
                if let Some(text) = content.as_str().filter(|text| !text.is_empty()) {
                    if turn.content.len() + text.len() > MAX_TEXT_BYTES {
                        return Err(TOO_LARGE.into());
                    }
                    if !emit(text) {
                        return Err(CANCELLED.into());
                    }
                    turn.content.push_str(text);
                }
                if !message["tool_calls"].is_null() {
                    turn.append_calls(&message["tool_calls"], !json)?;
                    if !allow_tools && !turn.calls.is_empty() {
                        return Err("纯聊天模式不允许调用工具。".into());
                    }
                }
                let reason = &choice["finish_reason"];
                if !reason.is_null() {
                    match reason.as_str().ok_or(INVALID_REPLY)? {
                        "stop" => {}
                        "tool_calls" if !turn.calls.is_empty() => {}
                        "tool_calls" => return Err(INVALID_CALL.into()),
                        "length" => return Err(OUTPUT_LIMIT.into()),
                        "content_filter" => return Err(CONTENT_FILTER.into()),
                        _ => return Err(INVALID_REPLY.into()),
                    }
                }
                finished = json || !reason.is_null();
            }
        }
        data.clear();
        if eof || json {
            break;
        }
    }
    if turn.content.is_empty() && turn.calls.is_empty() {
        return Err("模型没有返回文本回答。".into());
    }
    if !finished {
        return Err("模型服务连接中断，回答可能不完整。".into());
    }
    turn.validate_calls()?;
    Ok(turn)
}

pub fn chat_cancellable(
    base: &str,
    key: &str,
    model: &str,
    messages: &[Value],
    tools: &[Value],
    cancelled: Arc<AtomicBool>,
    mut emit: impl FnMut(&str) -> bool,
) -> Result<Turn, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let payload = Chat::new(base, model, messages, tools);
    let trace = crate::trace::current();
    let started = Instant::now();
    crate::journal::record(
        "ai",
        "debug",
        &trace,
        "发送模型请求",
        json!({"operation":"completion","status":"started",
            "messageCount":messages.len(),"toolCount":tools.len()}),
    );
    let mut detail = json!({"operation":"completion"});
    let result = with_cancellation(600, &cancelled, |client| {
        request(client, base, key, Some((&payload, &cancelled))).and_then(|body| {
            let reader = body.into_with_config().limit(MAX_STREAM_BYTES).reader();
            read_chat(reader, !tools.is_empty(), &mut detail, |text| {
                !cancelled.load(Ordering::Acquire) && emit(text)
            })
        })
    });
    let (level, status, message) = match &result {
        Ok(_) => ("info", "completed", "模型请求完成"),
        Err(e) if e == CANCELLED => ("warn", "cancelled", "模型请求已取消"),
        Err(_) => ("error", "failed", "模型请求失败"),
    };
    detail["status"] = Value::from(status);
    detail["elapsedMs"] = json!(started.elapsed().as_millis());
    crate::journal::record("ai", level, &trace, message, detail);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn normalize_and_revalidate_only_https_and_explicit_local_http() {
        for (raw, expected) in [
            (
                " HTTPS://Example.COM:443/gateway/v1/// ",
                "https://example.com/gateway/v1",
            ),
            ("http://localhost:11434/v1/", "http://localhost:11434/v1"),
            ("http://127.0.0.1:8000", "http://127.0.0.1:8000"),
            ("http://[::1]:11434/v1", "http://[::1]:11434/v1"),
            (
                "https://test.example/模型",
                "https://test.example/%E6%A8%A1%E5%9E%8B",
            ),
        ] {
            assert_eq!(validate_base(raw).unwrap(), expected);
            assert_eq!(validate_base(expected).unwrap(), expected);
        }
        for bad in [
            "https:///v1",
            "http://localhost.example",
            "http://localhost@remote.example",
            "https://user:pass@api.example",
            "https://api.example?key=secret",
            "https://api.example/#x",
            "http://127.1",
            "http://2130706433",
            "http://[::2]",
            "http://localhost:0",
            "https://example.com\\v1",
            "http://10.0.0.1",
            "file://localhost/v1",
            "localhost:8080",
        ] {
            assert!(validate_base(bad).is_err());
        }
        assert!(validate_base(&format!("https://example.com/{}", "文".repeat(300))).is_err());
    }

    #[test]
    fn deepseek_tool_mode_is_endpoint_and_model_specific() {
        let tools = [serde_json::json!({"type":"function"})];
        let payload = |base: &str, model: &str, tools: &[Value]| {
            serde_json::to_value(Chat::new(base, model, &[], tools)).unwrap()
        };
        for root in ["https://api.deepseek.com", "https://api.deepseek.com/v1/"] {
            let request = payload(root, "deepseek-flash", &tools);
            assert_eq!(request["thinking"]["type"], "disabled");
            assert_eq!(request["tools"][0], tools[0]);
            assert!(
                payload(root, "deepseek-flash", &[])
                    .get("thinking")
                    .is_none()
            );
            assert!(payload(root, "other", &tools).get("thinking").is_none());
        }
        for root in [
            "https://api.deepseek.com.example",
            "http://127.0.0.1:8080/v1",
        ] {
            assert!(
                payload(root, "deepseek-flash", &tools)
                    .get("thinking")
                    .is_none()
            );
        }
    }

    #[test]
    fn error_categories_never_copy_arbitrary_details() {
        assert_eq!(error_kind(TIMEOUT), Some("timeout"));
        assert_eq!(error_kind(ACCESS_DENIED), Some("accessDenied"));
        assert_eq!(error_kind(&format!("{TIMEOUT} private")), None);
        assert_eq!(error_kind("private plugin error"), None);
    }

    #[test]
    fn usage_option_is_limited_to_the_official_openai_endpoint() {
        for (base, supported) in [
            ("https://api.openai.com/v1/", true),
            ("https://api.openai.com.example/v1", false),
            ("https://api.deepseek.com/v1", false),
            ("http://127.0.0.1:11434/v1", false),
        ] {
            let request = serde_json::to_value(Chat::new(base, "model", &[], &[])).unwrap();
            assert_eq!(
                request.get("stream_options").cloned(),
                supported.then(|| json!({"include_usage":true})),
            );
        }
    }

    #[test]
    fn stream_uses_reported_token_counts_once_without_copying_other_fields() {
        let raw = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"private\"}}],\"usage\":null}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],",
            "\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":1}}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2,",
            "\"total_tokens\":12,\"extra\":\"private\"}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut detail = json!({"operation":"completion"});
        let turn = read_chat(raw.as_bytes(), false, &mut detail, |_| true).unwrap();
        assert_eq!(turn.content, "private");
        assert_eq!(
            detail,
            json!({
                "operation":"completion","inputTokens":10,"outputTokens":2,"totalTokens":12
            })
        );
    }

    #[test]
    fn json_usage_keeps_zero_and_partial_counts_without_estimation() {
        for (usage, expected) in [
            (Value::Null, json!({})),
            (
                json!({"input_tokens":0,"output_tokens":8}),
                json!({"inputTokens":0,"outputTokens":8}),
            ),
            (
                json!({"prompt_tokens":"private","completion_tokens":-1,"total_tokens":1.2}),
                json!({}),
            ),
            (
                json!({"total_tokens":42,"details":{"secret":100}}),
                json!({"totalTokens":42}),
            ),
        ] {
            let raw =
                json!({"choices":[{"message":{"content":"private"}}],"usage":usage}).to_string();
            let mut detail = json!({});
            read_chat(raw.as_bytes(), false, &mut detail, |_| true).unwrap();
            assert_eq!(detail, expected);
        }
    }

    #[test]
    fn stream_accepts_fragmented_utf8_multiline_events_and_metadata() {
        struct Bytes<'a>(&'a [u8]);
        impl Read for Bytes<'_> {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                let n = b.len().min(1);
                self.0.read(&mut b[..n])
            }
        }
        let input = concat!(
            "\u{feff}: keepalive\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
            "event: message\r\ndata: {\"choices\":\r\ndata: [{\"delta\":{\"content\":\"你好\"}}]}\r\n\r\n",
            "data:{\"choices\":[{\"delta\":{\"content\":\" 🌙\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{}}\n\ndata: [DONE]\n\n"
        );
        let mut chunks = vec![];
        let turn = read_chat(Bytes(input.as_bytes()), false, &mut Value::Null, |part| {
            chunks.push(part.to_owned());
            true
        })
        .unwrap();
        assert_eq!(chunks, ["你好", " 🌙"]);
        assert_eq!(turn.content, "你好 🌙");
        assert!(turn.calls.is_empty());
        assert_eq!(
            read_chat(input.as_bytes(), false, &mut Value::Null, |_| false).unwrap_err(),
            CANCELLED
        );
    }

    #[test]
    fn rejects_empty_truncated_malformed_and_oversize_responses_safely() {
        for input in [
            "data: [DONE]\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"secret\"}}]}\n\n",
            "data: {\"error\":{\"message\":\"secret\"}}\n\n",
            "{bad json secret}",
        ] {
            let error = read_chat(input.as_bytes(), false, &mut Value::Null, |_| true).unwrap_err();
            assert!(!error.contains("secret"));
        }
        let oversized = json!({"choices":[{"message":{"content":"x".repeat(MAX_TEXT_BYTES + 1)}}]});
        assert_eq!(
            read_chat(
                oversized.to_string().as_bytes(),
                false,
                &mut Value::Null,
                |_| panic!()
            )
            .unwrap_err(),
            TOO_LARGE
        );
    }

    fn event(delta: Value, finish: Option<&str>) -> String {
        let response = json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
        format!("data: {response}\n\n")
    }

    #[test]
    fn incomplete_text_remains_visible_but_never_completes_a_turn() {
        for (reason, expected, kind) in [
            ("length", OUTPUT_LIMIT, "outputLimit"),
            ("content_filter", CONTENT_FILTER, "contentFilter"),
            ("private-provider-reason", INVALID_REPLY, "invalidReply"),
        ] {
            let message = json!({"content":"半句"});
            let stream =
                event(message.clone(), None) + &event(json!({}), Some(reason)) + "data: [DONE]\n\n";
            let full = json!({"choices":[{"message":message,"finish_reason":reason}]}).to_string();
            for response in [stream, full] {
                let mut visible = String::new();
                let error = read_chat(response.as_bytes(), false, &mut Value::Null, |part| {
                    visible.push_str(part);
                    true
                })
                .unwrap_err();
                assert_eq!(visible, "半句");
                assert_eq!(error, expected);
                assert_eq!(error_kind(&error), Some(kind));
            }
        }
    }

    fn call(id: &str, args: &str) -> Value {
        json!({"id":id,"type":"function","function":{"name":"time_now","arguments":args}})
    }

    fn completion(calls: Value) -> String {
        json!({"choices":[{"message":{"role":"assistant","content":null,"tool_calls":calls},
            "finish_reason":"tool_calls"}]})
        .to_string()
    }

    #[test]
    fn interleaved_deltas_are_joined_by_index_without_emitting_tool_data() {
        let mut raw = event(
            json!({"role":"assistant","content":"查","tool_calls":[
                {"index":1,"id":"c_","type":"function","function":{"name":"time_","arguments":"{\"tz\":"}}
            ]}),
            None,
        );
        raw += &event(
            json!({"content":"询","tool_calls":[
                {"index":0,"id":"c_0","type":"function","function":{"name":"time_now","arguments":"{"}},
                {"index":1,"id":"1","function":{"name":"now","arguments":"\"上海\"}"}}
            ]}),
            None,
        );
        raw += &event(
            json!({"tool_calls":[{"index":0,"function":{"arguments":"}"}}]}),
            Some("tool_calls"),
        );
        raw += "data: {\"choices\":[],\"usage\":{}}\n\ndata: [DONE]\n\n";
        let mut chunks = vec![];
        let turn = read_chat(raw.as_bytes(), true, &mut Value::Null, |text| {
            chunks.push(text.to_owned());
            true
        })
        .unwrap();
        assert_eq!(chunks, ["查", "询"]);
        assert_eq!(turn.content, "查询");
        assert_eq!(turn.calls.len(), 2);
        assert_eq!(turn.calls[0].id, "c_0");
        assert_eq!(turn.calls[0].arguments, "{}");
        assert_eq!(turn.calls[1].id, "c_1");
        assert_eq!(turn.calls[1].name, "time_now");
        assert_eq!(turn.calls[1].arguments, r#"{"tz":"上海"}"#);
        assert_eq!(
            read_chat(raw.as_bytes(), true, &mut Value::Null, |_| false).unwrap_err(),
            CANCELLED
        );
    }

    #[test]
    fn incomplete_or_ambiguous_calls_never_reach_dispatch() {
        let mut first = call("private_id", "{}");
        first["index"] = json!(0);
        let start = event(json!({"tool_calls":[first]}), None);
        let mut sparse = first.clone();
        sparse["index"] = json!(1);
        let mut oversized = first.clone();
        oversized["index"] = json!(MAX_CALLS);
        for bad in [
            start.clone(),
            format!("{start}data: [DONE]\n\n"),
            format!("{start}{}", event(json!({}), Some("length"))),
            format!("{start}{}", event(json!({}), Some("content_filter"))),
            event(json!({}), Some("tool_calls")),
            event(json!({"tool_calls":[sparse]}), Some("tool_calls")),
            event(json!({"tool_calls":[oversized]}), Some("tool_calls")),
            event(json!({"tool_calls":[first,first]}), Some("tool_calls")),
            event(
                json!({"tool_calls":[call("private_id","{}")]}),
                Some("tool_calls"),
            ),
            completion(json!([call("private_id", "{}"), call("private_id", "{}")])),
            completion(json!([call("private_id", "")])),
            completion(json!([call("private_id", &"x".repeat(MAX_ARGUMENTS + 1))])),
            completion(json!([call("private_id\ninjected", "{}")])),
            completion(
                json!([{"id":"private_id","function":{"name":"bad name","arguments":"{}"}}]),
            ),
            completion(json!([{"id":"private_id","function":{"name":"ok","arguments":{}}}])),
            completion(
                json!([{"id":"private_id","type":"other","function":{"name":"ok","arguments":"{}"}}]),
            ),
        ] {
            let error =
                read_chat(bad.as_bytes(), true, &mut Value::Null, |_| panic!()).unwrap_err();
            assert!(!error.contains("private_id"));
        }
        let unsolicited = completion(json!([call("private_id", "{}")]));
        assert!(
            read_chat(
                unsolicited.as_bytes(),
                false,
                &mut Value::Null,
                |_| panic!()
            )
            .is_err()
        );
    }

    #[test]
    fn json_escaped_file_edits_can_exceed_the_ordinary_wire_limit() {
        let body = json!({"path":"D:/readme.txt","old_text":"x".repeat(16384),"new_text":"\n".repeat(16384)}).to_string();
        for name in ["edit_file", "write_file", "run_command", "read_file"] {
            let mut item = call("input", &body);
            item["function"]["name"] = json!(name);
            let raw = completion(json!([item]));
            let result = read_chat(raw.as_bytes(), true, &mut Value::Null, |_| panic!());
            assert_eq!(result.is_ok(), matches!(name, "edit_file" | "write_file"));
        }
    }

    #[test]
    fn limits_are_per_call_and_aggregate_across_fragments() {
        let args = "x".repeat(MAX_ARGUMENTS);
        let mut calls: Vec<_> = (0..MAX_CALLS)
            .map(|i| call(&format!("id_{i}"), &args))
            .collect();
        let raw = completion(json!(calls));
        let turn = read_chat(raw.as_bytes(), true, &mut Value::Null, |_| panic!()).unwrap();
        assert_eq!(turn.calls.len(), MAX_CALLS);
        assert_eq!(turn.calls[0].arguments, args);
        calls.push(call("extra", "{}"));
        assert!(
            read_chat(
                completion(json!(calls)).as_bytes(),
                true,
                &mut Value::Null,
                |_| panic!()
            )
            .is_err()
        );
        let mut first = call("c", &args);
        first["index"] = json!(0);
        let mut raw = event(json!({"tool_calls":[first]}), None);
        raw += &event(
            json!({"tool_calls":[{"index":0,"function":{"arguments":"x"}}]}),
            Some("tool_calls"),
        );
        assert!(read_chat(raw.as_bytes(), true, &mut Value::Null, |_| panic!()).is_err());
    }

    // Real HTTP requests stay on a one-use ephemeral loopback listener.
    fn serve(
        reply: impl FnOnce(TcpStream, String, Vec<u8>) + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://{}/v1", server.local_addr().unwrap());
        server.set_nonblocking(true).unwrap();
        let worker = thread::spawn(move || {
            let start = std::time::Instant::now();
            let socket = loop {
                match server.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if start.elapsed() > Duration::from_secs(4) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("test listener failed: {e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut request = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(request.read_line(&mut headers).unwrap() > 0);
            }
            let headers = headers.to_ascii_lowercase();
            let length = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .map(|s| s.parse().unwrap())
                .unwrap_or(0);
            let mut body = vec![0; length];
            request.read_exact(&mut body).unwrap();
            reply(socket, headers, body);
        });
        (base, worker)
    }

    #[test]
    fn list_models_uses_bearer_token_and_deduplicates_ids() {
        assert_eq!(
            models(
                "http://localhost/v1",
                "fixture\r\nInjected: header",
                &Arc::default()
            )
            .unwrap_err(),
            INVALID_KEY
        );
        let (base, server) = serve(|mut socket, headers, _| {
            assert!(headers.starts_with("get /v1/models "));
            assert!(headers.contains("authorization: bearer fixture\r\n"));
            let list = r#"{"data":[{"id":"qwen:7b"},{"id":"mini"},{"id":"mini"},{"id":null}]}"#;
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{list}",
                list.len()
            )
            .unwrap();
        });
        let result = models(&base, "fixture", &Arc::default());
        server.join().unwrap();
        assert_eq!(result.unwrap(), ["qwen:7b", "mini"]);
    }

    #[test]
    fn local_chat_omits_empty_credentials_and_accepts_nonstream_json() {
        let messages = [json!({"role":"user","content":"你好"})];
        let expected = messages.clone();
        let (base, server) = serve(move |mut socket, headers, body| {
            assert!(headers.starts_with("post /v1/chat/completions "));
            assert!(!headers.contains("authorization:"));
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"model":"local","stream":true,"messages":expected})
            );
            let text = "{\n\"choices\":[{\"message\":{\"content\":\"回答\"}}]\n}";
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{text}",
                text.len()
            )
            .unwrap();
        });
        let mut answer = String::new();
        let result = chat_cancellable(&base, "", "local", &messages, &[], Arc::default(), |s| {
            answer.push_str(s);
            true
        });
        server.join().unwrap();
        assert_eq!(result.unwrap().content, answer);
        assert_eq!(answer, "回答");
    }

    #[test]
    fn tools_are_sent_only_when_selected_and_json_calls_preserve_raw_arguments() {
        let tools = [json!({"type":"function","function":{"name":"time_now"}})];
        let expected = tools.clone();
        let (base, server) = serve(move |mut socket, _, body| {
            let payload: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(payload["tools"], json!(expected));
            assert!(payload.get("tool_choice").is_none());
            let text = completion(json!([call("id-1", "{bad json}"), call("id-2", "{}")]));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{text}",
                text.len()
            )
            .unwrap();
        });
        let result = chat_cancellable(
            &base,
            "",
            "local",
            &[],
            &tools,
            Arc::default(),
            |_| panic!(),
        );
        server.join().unwrap();
        let turn = result.unwrap();
        assert!(turn.content.is_empty());
        assert_eq!(turn.calls.len(), 2);
        assert_eq!(turn.calls[0].arguments, "{bad json}");
        assert_eq!(turn.calls[1].id, "id-2");
    }

    #[test]
    fn tool_rejection_suggests_chat_only_without_leaking_server_details() {
        for (status, enabled) in [(400, true), (422, true), (400, false)] {
            let (base, server) = serve(move |mut socket, _, _| {
                write!(
                    socket,
                    "HTTP/1.1 {status} Rejected\r\nContent-Length: 6\r\n\r\nsecret"
                )
                .unwrap();
            });
            let tools = if enabled {
                vec![json!({"type":"function","function":{"name":"time_now"}})]
            } else {
                vec![]
            };
            let error = chat_cancellable(
                &base,
                "",
                "local",
                &[],
                &tools,
                Arc::default(),
                |_| panic!(),
            )
            .unwrap_err();
            server.join().unwrap();
            assert_eq!(error.contains("纯聊天"), enabled);
            assert!(!error.contains("secret"));
        }
    }

    #[test]
    fn redirect_is_never_followed_and_http_errors_hide_remote_data() {
        for (status, expected) in [
            ("307 Temporary Redirect", "重定向"),
            ("401 Unauthorized", "密钥"),
        ] {
            let (base, server) = serve(move |mut socket, _, _| {
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nLocation: /private\r\nContent-Length: 6\r\n\r\nsecret"
                )
                .unwrap();
            });
            let error = models(&base, "fixture", &Arc::default()).unwrap_err();
            server.join().unwrap();
            assert!(error.contains(expected));
            assert!(!error.contains("secret") && !error.contains("fixture"));
        }
    }

    #[test]
    fn a_slow_read_continues_the_same_request_across_multiple_checks() {
        let (base, server) = serve(move |mut socket, _, _| {
            thread::sleep(Duration::from_millis(585));
            let list = r#"{"data":[{"id":"local"}]}"#;
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{list}",
                list.len()
            )
            .unwrap();
        });
        assert_eq!(models(&base, "", &Arc::default()).unwrap(), vec!["local"]);
        server.join().unwrap();
    }
    #[test]
    fn a_plain_loopback_peer_cannot_receive_https_headers_or_body() {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("https://{}/v1", server.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut start = [0; 3];
            socket.read_exact(&mut start).unwrap();
            assert_eq!(&start[..2], &[0x16, 0x03]);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });
        assert!(models(&base, "fixture", &Arc::default()).is_err());
        worker.join().unwrap();
    }
    #[test]
    fn stop_interrupts_waiting_for_headers_or_another_chunk() {
        for after_delta in [false, true] {
            let flag = Arc::new(AtomicBool::new(false));
            let stop = flag.clone();
            let (base, server) = serve(move |mut socket, _, _| {
                if after_delta {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"A\"}}]}\n\n").unwrap();
                } else {
                    stop.store(true, Ordering::Release);
                }
                // No more bytes. A real shutdown must close this socket before
                // the test server's 4 s timeout, well before the agent's 90 s.
                let r = socket.read(&mut [0]);
                assert!(
                    matches!(r, Ok(0))
                        || r.is_err_and(|e| matches!(
                            e.kind(),
                            std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::ConnectionAborted
                        ))
                );
            });
            let mut got_delta = false;
            let result = chat_cancellable(&base, "", "local", &[], &[], flag.clone(), |s| {
                assert_eq!(s, "A");
                got_delta = true;
                flag.store(true, Ordering::Release);
                true
            });
            server.join().unwrap();
            assert_eq!(result.unwrap_err(), CANCELLED);
            assert_eq!(got_delta, after_delta);
        }
    }
}
