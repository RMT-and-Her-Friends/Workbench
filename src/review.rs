//! Privilege increases require a decision outside the replaceable workbench.
//! Only the host retains the request. The confirmation window can reply once
//! and cannot supply a request body, an operation or another window's token.
use rmt_protocol::Request;
use serde_json::Value;
use std::time::{Duration, Instant};
use tao::window::Window;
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
    let environment = format!(
        "读取环境变量（可能含 API 密钥） {}",
        crate::plugins::service::environment(runtime)
            .unwrap_or_default()
            .join(", ")
    );
    for perm in runtime["permissions"].as_array().into_iter().flatten() {
        grants.push(match perm.as_str() {
            Some("data.root") => "工作台数据目录",
            Some("window.session") => "窗口会话",
            Some("journal.write") => "写入日志",
            Some("tools.catalog") => "读取工具目录",
            Some("tools.remember") => "保存工具授权",
            Some("model.environment" | "service.environment") => environment.as_str(),
            _ => "其他平台权限",
        });
    }
    let c = &runtime["contract"];
    let tools = c
        .get("toolSets")
        .map(crate::tool_grants::ToolGrant::review)
        .unwrap_or_default();
    for (enabled, text) in [
        (runtime["background"] == true, "后台启动"),
        (runtime["taskSource"].is_string(), "上报和控制自身任务"),
        (c["shortcuts"] == true, "全局快捷键"),
        (!tools.is_empty(), tools.as_str()),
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
        "services.recover" if p["action"] == "confirm" => (
            "recovery",
            format!(
                "确认关闭并重新连接这个服务？\n服务　{}\n实例　{}\n\n仍未响应的进程将被终止。正在执行的任务可能中断。未确认的写入请先核对结果，不会自动重发。",
                label(&p["service"]),
                label(&p["instance"])
            ),
        ),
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
// Only a private desktop debug build can use this test transport. The
// normal host never reads decisions from stdin. Pass out the review text,
// never the raw request, and accept just one matching serial per decision.
#[cfg(all(windows, debug_assertions, feature = "architecture-e2e"))]
#[path = "../conformance/architecture_review.rs"]
mod fixture;

pub struct Pending {
    dismiss: Option<crate::prompt::Dismiss>,
    pub raw: String,
    pub id: u64,
    pub deadline: Instant,
}
impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(dismiss) = self.dismiss.take() {
            dismiss();
        }
    }
}
impl Pending {
    pub fn open(
        window: &Window,
        reply: impl Fn(bool) + Send + 'static,
        id: u64,
        plan: Plan,
        raw: String,
    ) -> Result<Self, String> {
        let title = match plan.kind {
            "enable" => "若梦兔 · 启用插件",
            "recovery" => "若梦兔 · 恢复服务",
            "policy" => "若梦兔 · 保存授权",
            "import" => "若梦兔 · 信任并导入",
            "permission" => "若梦兔 · 确认信任",
            "decision" => "若梦兔 · 工具授权",
            _ => return Err(raw),
        };
        #[cfg(all(windows, debug_assertions, feature = "architecture-e2e"))]
        let review = fixture::review(id, plan.kind, plan.text, reply);
        #[cfg(all(windows, debug_assertions, feature = "architecture-e2e"))]
        let _ = (window, title);
        #[cfg(not(all(windows, debug_assertions, feature = "architecture-e2e")))]
        let review = crate::prompt::review(window, title, plan.text, reply);
        let Some(dismiss) = review else {
            return Err(raw);
        };
        Ok(Self {
            dismiss: Some(dismiss),
            raw,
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
        assert!(text.contains("API 密钥") && text.contains("全局快捷键"));
        let narrow = enable_message(
            &p,
            &json!({"provides":{"test":1},"permissions":["service.environment"],"environment":["RMT_AI_MODEL"]}),
        );
        assert!(narrow.contains("RMT_AI_MODEL") && !narrow.contains("RMT_AI_API_KEY"));
        assert!(!text.contains("数据目录") && !text.contains("wrong"));
    }

    #[test]
    fn enable_dialog_describes_the_effective_union_of_tool_filters() {
        let p = json!({"name":"test","stamp":"fresh","toolSets":{"fake":"recording"}});
        let filter = json!({"set":"interactive","tools":[{"plugin":"calc","server":"local","rawName":"sum"}]});
        let mut spec = json!({"provides":{"test":1},"contract":{"toolSets":{"a":filter,"b":filter,"c":"monitor"}}});
        let narrow = enable_message(&p, &spec);
        assert!(narrow.contains("交互仅 calc/local/sum") && narrow.contains("监控未限定工具清单"));
        assert!(!narrow.contains("录制"));
        spec["contract"]["toolSets"]["a"]["tools"][0]["rawName"] = json!("avg");
        assert!(enable_message(&p, &spec).contains("交互限 2 项"));
        spec["contract"]["toolSets"]["all"] = json!("interactive");
        let broad = enable_message(&p, &spec);
        assert!(broad.contains("交互未限定工具清单") && !broad.contains("交互限 2 项"));
    }
}
