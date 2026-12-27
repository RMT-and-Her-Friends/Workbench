use crate::{
    document::{self, Document, Link},
    web_url,
};
use rmt_mcp_server::ToolError;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use ureq::Agent;
use url::Url;

const MAX_BODY: u64 = 1024 * 1024;
const CANCELLED: &str = "已取消";

fn failure(error: ureq::Error) -> ToolError {
    match error {
        ureq::Error::Timeout(_) => ToolError::Timeout("网页访问超时。".into()),
        ureq::Error::BodyExceedsLimit(_) => "页面超过 1 MiB。".into(),
        _ => "网页请求失败，请核对地址和网络。".into(),
    }
}

fn get(agent: &Agent, url: &Url) -> Result<(u16, Document), ToolError> {
    let mut target = url.clone();
    target.set_fragment(None);
    let response = agent
        .get(target.as_str())
        .header(
            "Accept",
            "text/html,application/xhtml+xml,text/plain,text/markdown",
        )
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(failure)?;
    let status = response.status().as_u16();
    // Navigation must name the actual destination in a fresh tool call.
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        let destination = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| url.join(s).ok())
            .and_then(|u| web_url(u.as_str()).ok())
            .ok_or("重定向目标不可用。")?;
        return Ok((
            status,
            Document {
                title: "重定向".into(),
                text: "页面要求跳转。请先核对链接 [1]，再决定是否打开。".into(),
                links: vec![Link {
                    label: "重定向目标".into(),
                    url: destination.to_string(),
                }],
                truncated: false,
            },
        ));
    }
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let html = match kind.as_str() {
        "text/html" | "application/xhtml+xml" => true,
        "text/plain" | "text/markdown" => false,
        _ => return Err("仅支持 HTML、Markdown 或纯文本页面。".into()),
    };
    let body = response
        .into_body()
        .into_with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(failure)?;
    let source = std::str::from_utf8(&body).map_err(|_| "页面不是 UTF-8 文本。")?;
    let doc = if html {
        document::parse_html(url, source)
    } else {
        let text: String = source.chars().take(65536).collect();
        Document {
            truncated: text.len() < source.len(),
            title: String::new(),
            text,
            links: vec![],
        }
    };
    Ok((status, doc))
}

pub fn load(url: &Url, cancelled: &AtomicBool) -> Result<(u16, Document), ToolError> {
    let agent = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .new_agent();
    thread::scope(|scope| {
        let stop = agent.clone();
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
            .map_err(|_| "无法启动网页请求。")?;
        if cancelled.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        let result = get(&agent, url);
        drop(done);
        if cancelled.load(Ordering::Acquire) {
            Err(CANCELLED.into())
        } else {
            result
        }
    })
}
