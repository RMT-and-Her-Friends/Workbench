//! A single approved request, with no ambient proxy, redirect or cookie state.
use rmt_mcp_server::ToolError;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use ureq::{
    Agent,
    http::{HeaderName, HeaderValue, Request},
};
use url::Url;

#[cfg(test)]
mod tests;

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const BODY_LIMIT: usize = 64 * 1024;
const HEADERS_LIMIT: usize = 16 * 1024;
const BAD_URL: &str = "请输入完整的 HTTP 或 HTTPS 地址，不能包含用户名、密码或片段。";
const BAD_HEADERS: &str = "请检查请求头名称和值，不能重复或覆盖主机、代理及传输设置。";
const TIMEOUT: &str = "HTTP 请求超时。";
const CANCELLED: &str = "已取消";

fn main() {
    rmt_mcp_server::serve("rmt-http", env!("CARGO_PKG_VERSION"), vec![spec()], execute)
}

fn spec() -> Value {
    json!({
        "name":"http_request","risk":"openWrite","title":"HTTP 请求",
        "description":"向指定地址发送一次 HTTP 或 HTTPS 请求。不跟随重定向，不使用环境代理或自动携带凭据。请求和响应正文各限 64 KiB UTF-8 文本，非 2xx 仍返回状态码和正文。超时或停止不能撤销已发送的请求。请勿在宏中保存密钥。",
        "parameters":{"type":"object","additionalProperties":false,"required":["url"],"properties":{
            "url":{"type":"string","title":"请求地址","minLength":1,"maxLength":4096},
            "method":{"type":"string","title":"请求方法","enum":METHODS,"default":"GET"},
            "headers":{"type":"object","title":"请求头","description":"JSON 对象，如 {\"Content-Type\":\"application/json\"}，最多 32 项、16 KiB。","additionalProperties":{"type":"string"},"maxProperties":32},
            "body":{"type":"string","title":"请求正文","maxLength":BODY_LIMIT,"description":"仅 POST、PUT、PATCH 可用，按原文发送 UTF-8。"},
            "timeout_ms":{"type":"integer","title":"超时（毫秒）","minimum":100,"maximum":20000,"default":10000}
        }},
        "outputSchema":{"type":"object","additionalProperties":false,"required":["status","ok","body","bytes"],"properties":{
            "status":{"type":"integer","title":"状态码"},"ok":{"type":"boolean","title":"状态码为 2xx"},
            "body":{"type":"string","title":"响应正文"},"bytes":{"type":"integer","title":"响应正文字节数"}
        }}
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    url: String,
    method: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: String,
    timeout_ms: Option<u64>,
}

fn address(raw: &str) -> Result<Url, String> {
    if raw.len() > 4096
        || raw.contains(['\\', '#'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(BAD_URL.into());
    }
    let (_, rest) = raw.split_once("://").ok_or(BAD_URL)?;
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let url = Url::parse(raw).map_err(|_| BAD_URL)?;
    let host = url.host_str().ok_or(BAD_URL)?;
    // Reject alternate numeric IP forms and disguised userinfo in approvals.
    let written_host = match authority.rsplit_once(':') {
        Some((name, port)) if !port.contains(']') && !port.is_empty() => name,
        _ => authority,
    };
    if !matches!(url.scheme(), "http" | "https")
        || !written_host.eq_ignore_ascii_case(host)
        || authority.contains('@')
        || url.port() == Some(0)
    {
        return Err(BAD_URL.into());
    }
    Ok(url)
}

fn prepare(raw: &str) -> Result<(Request<Vec<u8>>, Duration), String> {
    let args: Input = serde_json::from_str(raw).map_err(|_| "请核对 HTTP 请求参数。")?;
    let timeout = args.timeout_ms.unwrap_or(10000);
    if !(100..=20000).contains(&timeout) {
        return Err("超时时间应为 100 到 20000 毫秒。".into());
    }
    let method = args.method.as_deref().unwrap_or("GET");
    if !METHODS.contains(&method) {
        return Err("不支持此 HTTP 方法。".into());
    }
    if !args.body.is_empty() && !matches!(method, "POST" | "PUT" | "PATCH") {
        return Err("仅 POST、PUT、PATCH 支持请求正文。".into());
    }
    if args.body.len() > BODY_LIMIT {
        return Err("HTTP 请求正文超过 64 KiB。".into());
    }
    let url = address(&args.url)?;
    let mut request = Request::builder()
        .method(method)
        .uri(url.as_str())
        .body(args.body.into_bytes())
        .map_err(|_| BAD_URL)?;
    if args.headers.len() > 32 {
        return Err("HTTP 请求头超过 32 项。".into());
    }
    let mut size = 0;
    for (key, value) in args.headers {
        size += key.len() + value.len() + 4;
        if size > HEADERS_LIMIT {
            return Err("HTTP 请求头超过 16 KiB。".into());
        }
        let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| BAD_HEADERS)?;
        if matches!(
            name.as_str(),
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "expect"
                | "upgrade"
                | "te"
                | "trailer"
                | "keep-alive"
                | "accept-encoding"
        ) || name.as_str().starts_with("proxy-")
            || request.headers().contains_key(&name)
        {
            return Err(BAD_HEADERS.into());
        }
        let mut value = HeaderValue::from_str(&value).map_err(|_| BAD_HEADERS)?;
        value.set_sensitive(true);
        request.headers_mut().insert(name, value);
    }
    Ok((request, Duration::from_millis(timeout)))
}

// Never include URLs, private headers, response bytes or raw transport errors in diagnostics.
fn transport_error(error: ureq::Error) -> ToolError {
    match error {
        ureq::Error::Timeout(_) => return ToolError::Timeout(TIMEOUT.into()),
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            return ToolError::Timeout(TIMEOUT.into());
        }
        ureq::Error::Tls(_) => "HTTPS 安全连接失败，请检查证书。",
        ureq::Error::BodyExceedsLimit(_) => "HTTP 响应正文超过 64 KiB。",
        _ => "HTTP 请求失败，请检查地址和网络。",
    }
    .into()
}

fn send(agent: &Agent, request: Request<Vec<u8>>) -> Result<Value, ToolError> {
    let response = agent.run(request).map_err(transport_error)?;
    let status = response.status();
    let bytes = response
        .into_body()
        .into_with_config()
        .limit(BODY_LIMIT as u64)
        .read_to_vec()
        .map_err(transport_error)?;
    let text = String::from_utf8(bytes).map_err(|_| "HTTP 响应正文必须是 UTF-8 文本。")?;
    Ok(json!({"status":status.as_u16(),"ok":status.is_success(),"body":text,"bytes":text.len()}))
}

fn execute(name: &str, raw: &str, cancelled: &AtomicBool) -> Result<Value, ToolError> {
    if name != "http_request" {
        return Err("未找到工具。".into());
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let (request, timeout) = prepare(raw)?;
    let client = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .new_agent();
    // Each worker owns its agent. Stop interrupts blocked header and body reads
    // without closing another macro's connection.
    thread::scope(|scope| {
        let stop = client.clone();
        let (done, wait) = mpsc::channel::<()>();
        thread::Builder::new()
            .spawn_scoped(scope, move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    wait.recv_timeout(Duration::from_millis(40))
                {
                    if cancelled.load(Ordering::Acquire) {
                        stop.shutdown();
                        break;
                    }
                }
            })
            .map_err(|_| "无法启动 HTTP 请求。")?;
        if cancelled.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        let result = send(&client, request);
        drop(done);
        if cancelled.load(Ordering::Acquire) {
            Err(CANCELLED.into())
        } else {
            result
        }
    })
}
