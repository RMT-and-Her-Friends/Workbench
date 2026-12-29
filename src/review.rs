//! Privilege increases require a decision outside the replaceable workbench.
//! Only the host retains the request. The confirmation window can reply once
//! and cannot supply a request body, an operation or another window's token.
use crate::host::{self, Request};
use serde_json::Value;
use std::time::{Duration, Instant};
use tao::{
    dpi::LogicalSize,
    event_loop::EventLoopWindowTarget,
    window::{Window, WindowBuilder},
};
use wry::{NewWindowResponse, WebView};
#[derive(Debug)]
pub struct Plan {
    kind: &'static str,
    pub text: String,
}
fn label(v: &Value) -> String {
    v.as_str()
        .unwrap_or("—")
        .chars()
        .take(180)
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                '?'
            } else {
                c
            }
        })
        .collect()
}
// Only executor output may describe the operation. Never render arbitrary
// HTML, credentials, the ticket itself or a page-provided summary.
type Preview = (String, String, String, Instant);
static PREVIEWS: std::sync::Mutex<std::collections::VecDeque<Preview>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
pub fn remember(stamp: &str, data: &Value) {
    let d = data.get("review").unwrap_or(data);
    let Some(ticket) = d["ticket"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
    else {
        return;
    };
    let text = if let Some(rows) = d["summary"].as_array() {
        let important = |v: &&Value| {
            v.as_str()
                .is_some_and(|s| s.starts_with("将信任") || s.contains("已开启的后台触发器"))
        };
        let mut lines = rows
            .iter()
            .filter(important)
            .chain(rows.iter().filter(|r| !important(r)))
            .take(40)
            .map(label)
            .collect::<Vec<_>>();
        if rows.len() > 40 {
            lines.push(format!(
                "另有 {} 条，请在原请求中核对完整范围。",
                rows.len() - 40
            ));
        }
        lines.join("\n")
    } else if d["step"]["name"].is_string() {
        format!(
            "工具　{}\n请求　{}",
            label(&d["step"]["name"]),
            label(&d["preview"])
        )
    } else {
        return;
    };
    let mut entries = PREVIEWS.lock().unwrap();
    if entries.len() >= 128 {
        entries.pop_front();
    }
    entries.push_back((stamp.to_owned(), ticket.to_owned(), text, Instant::now()));
}
fn preview(p: &Value) -> String {
    let Some(stamp) = p["providerStamp"].as_str() else {
        return String::new();
    };
    let key = &p["params"]["ticket"];
    let mut entries = PREVIEWS.lock().unwrap();
    entries.retain(|v| v.3.elapsed() < Duration::from_secs(180));
    entries
        .iter()
        .rev()
        .find(|v| v.0 == stamp && key.as_str() == Some(v.1.as_str()))
        .map(|v| v.2.clone())
        .unwrap_or_default()
}
// Only the registry can supply this description, bound to the reviewed stamp.
fn enable_message(p: &Value, runtime: &Value) -> String {
    let name = label(&p["name"]);
    let stamp = label(&p["stamp"]);
    let Some(service) = runtime["provides"]
        .as_object()
        .and_then(|obj| obj.keys().next())
    else {
        return format!(
            "允许加载此插件代码？\n插件　{name}\n内容指纹　{stamp}\n\n界面插件在独立页面运行，通过授权的 SDK 使用平台功能。服务插件可以在本机运行程序。仅启用你信任的来源。"
        );
    };
    let mut grants = vec![];
    for perm in runtime["permissions"].as_array().into_iter().flatten() {
        grants.push(match perm.as_str() {
            Some("data.root") => "工作台数据目录",
            Some("window.session") => "窗口会话",
            Some("journal.write") => "写入日志",
            Some("tools.catalog") => "读取工具目录",
            Some("tools.remember") => "保存工具授权",
            Some("model.environment") => "读取环境变量中的模型配置和 API 密钥",
            _ => "其他平台权限",
        });
    }
    let c = &runtime["contract"];
    for (enabled, text) in [
        (runtime["background"] == true, "后台启动"),
        (runtime["taskSource"].is_string(), "上报和控制自身任务"),
        (c["shortcuts"] == true, "全局快捷键"),
        (c["toolSets"].is_object(), "调用宿主工具"),
    ] {
        if enabled {
            grants.push(text)
        }
    }
    for (field, text) in [
        ("approval", "请求授权确认"),
        ("picker", "文件选择"),
        ("runAuthority", "查询运行归属"),
    ] {
        if c["operations"]
            .as_object()
            .is_some_and(|ops| ops.values().any(|op| op[field].is_string()))
        {
            grants.push(text)
        }
    }
    let summary = if grants.is_empty() {
        "无额外平台能力".into()
    } else {
        grants.join("、")
    };
    format!(
        "允许在本机运行此服务？\n插件　{name}\n提供服务　{service}\n申请能力　{summary}\n\n此程序以当前用户权限运行。仅启用你信任的来源。\n内容指纹　{stamp}"
    )
}

pub fn plan(req: &Request, contract: &Value) -> Option<Plan> {
    let p = &req.params;
    let (kind, text) = match req.method.as_str() {
        "plugins.setEnabled" if p["enabled"] == true => ("enable", enable_message(p, contract)),
        "tools.policy"
            if p["mode"] == "approve" || p["keep"].as_array().is_some_and(|v| !v.is_empty()) =>
        {
            (
                "policy",
                format!(
                    "保存工具授权？\n插件　{}\n来源　{}\n工具　{}\n内容指纹　{}\n请核对授权范围，后续调用可能无需再次询问。",
                    label(&p["plugin"]),
                    label(&p["source"]),
                    label(&p["tool"]),
                    label(&p["stamp"])
                ),
            )
        }
        "services.call" => {
            let name = p["service"].as_str()?;
            let op = p["operation"].as_str()?;
            let args = &p["params"];
            let spec = &contract["operations"][op];
            let rule = match spec["approval"].as_str()? {
                "import" => "import",
                "permission" => "permission",
                "decision" => "decision",
                _ => return None,
            };
            let item_label = label(&spec["itemLabel"]);
            if rule == "import" {
                let items = args["items"].as_array();
                let selected = items
                    .into_iter()
                    .flatten()
                    .filter(|m| m["kind"] == spec["itemKind"])
                    .collect::<Vec<_>>();
                let mut names = selected
                    .iter()
                    .take(12)
                    .map(|m| format!("• {}", label(&m["name"])))
                    .collect::<Vec<_>>();
                if selected.len() > 12 {
                    names.push(format!("另有 {} 个{item_label}", selected.len() - 12));
                }
                return Some(Plan {
                    kind: rule,
                    text: format!(
                        "即将导入 {} 个{item_label}。请仅导入你信任的来源。\n\n{}\n\n导入不会立即执行，触发器默认关闭。以后运行时可操作桌面、文件或执行命令，不会再次询问信任。\n\n请求插件　{}",
                        selected.len(),
                        names.join("\n"),
                        label(&p["caller"])
                    ),
                });
            }
            if rule == "permission" && args["op"] == "trust" && args["ticket"].is_string() {
                let summary = preview(p);
                return Some(Plan {
                    kind: rule,
                    text: format!(
                        "信任后，以下{item_label}可按已设置的触发器自动运行，之后不再重复询问。\n\n{summary}\n\n请求插件　{}\n{item_label} ID　{}",
                        label(&p["caller"]),
                        label(&args[spec["target"].as_str()?])
                    ),
                });
            }
            let (title, target) = match rule {
                "decision"
                    if matches!(
                        args["decision"].as_str(),
                        Some("once" | "chat" | "chat-plugin" | "always")
                    ) =>
                {
                    ("确认本次工具授权？", &args["id"])
                }
                _ => return None,
            };
            (
                rule,
                format!(
                    "{title}\n请求插件　{}\n服务　{name}.{op}\n目标　{}\n范围　{}\n{}\n如果没有主动核对本次请求，请选择取消。",
                    label(&p["caller"]),
                    label(target),
                    match args["decision"].as_str() {
                        Some("always") => "始终允许",
                        Some("once") => "仅此一次",
                        Some("chat") => "当前运行或对话",
                        Some("chat-plugin") => "本次对话内的插件工具",

                        _ => "当前执行范围",
                    },
                    preview(p)
                ),
            )
        }
        _ => return None,
    };
    Some(Plan { kind, text })
}
pub struct Pending {
    _view: WebView,
    pub window: Window,
    pub raw: String,
    pub id: u64,
    pub deadline: Instant,
}
impl Pending {
    pub fn open(
        target: &EventLoopWindowTarget<host::Event>,
        proxy: &host::Proxy,
        id: u64,
        plan: Plan,
        context: &mut wry::WebContext,
    ) -> Option<Self> {
        let window = WindowBuilder::new()
            .with_title("若梦兔 · 宿主授权")
            .with_inner_size(LogicalSize::new(465., 360.))
            .with_resizable(false)
            .with_always_on_top(true)
            .build(target)
            .ok()?;
        let text = plan
            .text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let html = include_str!("review.html")
            .replace("KIND", plan.kind)
            .replace("CONTENT", &text);
        let tx = proxy.clone();
        let view=crate::window::webview(context)
            .with_custom_protocol("review".into(),move|_,_|wry::http::Response::builder()
                .header("Content-Type","text/html; charset=utf-8")
                .header("Content-Security-Policy","default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'none'; base-uri 'none'")
                .body(std::borrow::Cow::Owned(html.clone().into_bytes())).unwrap())
            .with_navigation_handler(|url|matches!(url.as_str(),"review://localhost/index.html"|"http://review.localhost/index.html"))
            .with_new_window_req_handler(|_,_|NewWindowResponse::Deny)
            .with_url("review://localhost/index.html")
            .with_ipc_handler(move|req|{
                let _=tx.send_event(host::Event::Reviewed(id,req.body()=="approve"));
            }).build(&window).ok()?;
        Some(Self {
            _view: view,
            window,
            raw: String::new(),
            id,
            deadline: Instant::now() + Duration::from_secs(75),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(req: &Request) -> Option<Plan> {
        let source = match req.params["service"].as_str()? {
            "macro" => include_str!("../packs/macro-service/plugin.json"),
            "ai" => include_str!("../packs/ai-service/plugin.json"),
            _ => return None,
        };
        let v: Value = serde_json::from_str(source).unwrap();
        super::plan(
            req,
            &v["extensions"]["local.rmt.workbench"]["runtimeService"]["contract"],
        )
    }

    #[test]
    fn tool_review_uses_executor_summary_and_never_echoes_ticket() {
        let ticket = "test-private-token";
        remember(
            "provider-a",
            &json!({"ticket":ticket, "step":{"name":"read-file"},"preview":"sample.txt"}),
        );
        remember(
            "provider-b",
            &json!({"ticket":ticket,"summary":["other service"]}),
        );
        assert_eq!(
            preview(&json!({"providerStamp":"provider-b","params":{"ticket":ticket}})),
            "other service"
        );
        assert_eq!(
            preview(&json!({"providerStamp":"unknown","params":{"ticket":ticket}})),
            ""
        );
        for decision in ["once", "chat", "chat-plugin", "always", "deny", "invalid"] {
            let req = Request {
                epoch: "e".into(),
                id: 1,
                method: "services.call".into(),
                params: json!({
                    "providerStamp":"provider-a","service":"ai","operation":"decide","caller":"test","params":{
                        "decision":decision,"ticket":ticket,"preview":"page-provided","summary":["ignore-me"]
                    }
                }),
            };
            if matches!(decision, "deny" | "invalid") {
                assert!(plan(&req).is_none());
                continue;
            }
            let message = plan(&req).unwrap().text;
            assert!(message.contains("read-file") && message.contains("sample.txt"));
            assert!(
                !message.contains(ticket)
                    && !message.contains("page-provided")
                    && !message.contains("ignore-me")
            );
        }
    }

    #[test]
    fn only_import_or_explicit_trust_can_grant_macro_trust() {
        let call = |operation: &str, params: Value| {
            plan(&Request {
                epoch: "page".into(),
                id: 1,
                method: "services.call".into(),
                params: json!({"service":"macro","operation":operation,"params":params}),
            })
        };
        let p = call(
            "importPackage",
            json!({"items":[{"kind":"macro","name":"Example","steps":[{"value":"private"}]}]}),
        )
        .unwrap();
        assert_eq!(p.kind, "import");
        assert!(p.text.contains("Example") && !p.text.contains("private"));
        assert!(call("run", json!({"review":"old"})).is_none());
        assert!(call("put", json!({"automation":{"ticket":"old"}})).is_none());
        assert!(call("permission", json!({"op":"revoke"})).is_none());
        assert!(call("permission", json!({"op":"trust","ticket":"test"})).is_some());
    }

    #[test]
    fn activation_summary_uses_registered_grants_only() {
        let p =
            json!({"name":"test","stamp":"fresh","permissions":["data.root"],"service":"wrong"});
        let spec = json!({"provides":{"test":1},"permissions":["model.environment"],"contract":{"shortcuts":true}});
        let text = enable_message(&p, &spec);
        assert!(text.contains("模型配置和 API 密钥") && text.contains("全局快捷键"));
        assert!(!text.contains("数据目录") && !text.contains("wrong"));
    }
}
