//! Privilege increases require a decision outside the replaceable workbench.
//! Only the host retains the request. The confirmation window can reply once
//! and cannot supply a request body, an operation or another window's token.
pub(crate) mod install;
use crate::plugins::{
    Activation,
    service::{Approval, Declaration},
};
use rmt_protocol::Request;
use serde_json::Value;
use std::time::{Duration, Instant};
use tao::window::Window;
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Execution,
    Enable,
    Storage,
    Erase,
    Recovery,
    Termination,
    Policy,
    Import,
    Permission,
    Decision,
    Delegation,
    Binding,
    Handover,
    Skills,
    Prepared,
}

#[derive(Debug)]
pub struct Plan {
    kind: Kind,
    pub text: String,
}
impl Plan {
    pub(crate) fn prepared(text: String) -> Self {
        Self {
            kind: Kind::Prepared,
            text,
        }
    }
    pub(crate) fn execution(plugins: &[&crate::plugins::Plugin]) -> Result<Self, String> {
        let mut lines = vec![
            format!("允许以下 {} 个插件在本机运行？", plugins.len()),
            "每行列出包名、版本、安装指纹前 12 位和申请范围。更新后须重新核对。".into(),
        ];
        for p in plugins {
            let mut grants = Vec::new();
            if !p.launches.is_empty() {
                grants.push("本机工具".to_owned());
            }
            if !p.skills.is_empty() {
                grants.push("技能".to_owned());
            }
            if let Some(module) = &p.frontend {
                grants.push(frontend_scope(&module["manifest"]));
            }
            if let Some(runtime) = &p.runtime {
                for entry in Declaration::all(runtime) {
                    grants.push(format!(
                        "服务 {} v{} · {}",
                        entry.id,
                        entry.version,
                        grant_summary(entry.policy)
                    ));
                }
            }
            let version = label(&p.package_view()["version"]);
            lines.push(format!(
                "{} {} · {} · {}",
                p.name,
                version,
                &p.stamp[..12],
                grants.join("，")
            ));
        }
        lines.push("本机工具和服务以当前系统用户权限运行。具体操作仍须单独核权。".into());
        lines.push("取消后可在插件管理中逐项核对。".into());
        let text = lines.join("\n");
        if plugins.is_empty() || text.chars().count() > 3000 {
            return Err("请在插件管理中分批核对执行范围。".into());
        }
        Ok(Self {
            kind: Kind::Execution,
            text,
        })
    }
    pub(crate) fn recovery(summary: &Value) -> Self {
        let terminating = summary["terminate"] == true;
        let title = if terminating {
            "等待已超时。确认强制结束以下服务进程？"
        } else {
            "确认关闭并重新连接以下服务？"
        };
        let mut lines = vec![format!(
            "{title}\n插件　{}\n内容指纹　{}\n服务　{}\n实例　{}",
            label(&summary["plugin"]),
            label(&summary["stamp"]),
            label(&summary["service"]),
            label(&summary["instance"])
        )];
        if terminating {
            lines.push("将中断同一进程中的全部工作。保持停用等待，不会自动重启。".into());
        } else if summary["force"] == true {
            lines.push("服务持续无响应。终止原进程组会中断其中所有未完成的工作。".into());
        }
        for member in summary["affected"].as_array().into_iter().flatten() {
            let state = if member["rejected"] == true {
                " · 注册未通过"
            } else if member["unresponsive"] == true {
                " · 无响应"
            } else {
                ""
            };
            lines.push(format!(
                "{} v{} · 实例 {} · {} 个请求{}",
                label(&member["service"]),
                member["version"],
                label(&member["instance"]),
                member["calls"],
                state
            ));
            for task in member["tasks"].as_array().into_iter().flatten() {
                lines.push(format!(
                    "　任务 {} · {}",
                    label(&task["id"]),
                    label(&task["name"])
                ));
            }
        }
        lines.push("请先核对未确认的写入。宿主不会自动重发请求。".into());
        Self {
            kind: if terminating {
                Kind::Termination
            } else {
                Kind::Recovery
            },
            text: lines.join("\n"),
        }
    }
    pub(crate) fn storage(text: String) -> Self {
        Self {
            kind: Kind::Storage,
            text,
        }
    }
    pub(crate) fn erase(text: String) -> Self {
        Self {
            kind: Kind::Erase,
            text,
        }
    }
    pub(crate) fn selection(text: &str) -> Self {
        Self {
            kind: Kind::Binding,
            text: text.into(),
        }
    }
    pub(crate) fn handover(text: &str) -> Self {
        Self {
            kind: Kind::Handover,
            text: text.into(),
        }
    }
    pub(crate) fn skills(text: &str) -> Self {
        Self {
            kind: Kind::Skills,
            text: text.into(),
        }
    }
    pub(crate) fn delegation(text: &str) -> Self {
        Self {
            kind: Kind::Delegation,
            text: text.into(),
        }
    }
}
pub(crate) fn label(v: &Value) -> String {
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
struct Preview {
    provider: Activation,
    service: String,
    ticket: String,
    text: String,
    at: Instant,
}
static PREVIEWS: std::sync::Mutex<std::collections::VecDeque<Preview>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
pub fn remember(provider: &Activation, service: &str, data: &Value) {
    let d = data.get("review").unwrap_or(data);
    let Some(ticket) = d["ticket"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
    else {
        return;
    };
    let text = if let Some(rows) = d["summary"].as_array() {
        let mut lines = rows.iter().take(40).map(label).collect::<Vec<_>>();
        if rows.len() > 40 {
            lines.push(format!(
                "另有 {} 条，请在原请求中核对完整范围。",
                rows.len() - 40
            ));
        }
        lines.join("\n")
    } else {
        return;
    };
    let mut entries = PREVIEWS.lock().unwrap();
    if entries.len() >= 128 {
        entries.pop_front();
    }
    entries.push_back(Preview {
        provider: provider.clone(),
        service: service.into(),
        ticket: ticket.into(),
        text,
        at: Instant::now(),
    });
}
fn preview(p: &Value) -> String {
    let Some(stamp) = p["providerStamp"].as_str() else {
        return String::new();
    };
    let key = &p["params"]["ticket"];
    let mut entries = PREVIEWS.lock().unwrap();
    entries.retain(|v| v.at.elapsed() < Duration::from_secs(180));
    entries
        .iter()
        .rev()
        .find(|v| {
            v.provider.stamp == stamp
                && v.provider.id() == p["providerActivation"].as_str().unwrap_or_default()
                && p["service"] == v.service
                && *key == v.ticket
        })
        .map(|v| v.text.clone())
        .unwrap_or_default()
}
// Only the registry can supply this description, bound to the reviewed stamp.
fn enable_message(p: &Value, runtime: &Value) -> String {
    let name = label(&p["name"]);
    let stamp = label(&p["stamp"]);
    let mut entries = Declaration::all(runtime).peekable();
    if entries.peek().is_none() {
        return format!(
            "允许加载此插件代码？\n插件　{name}\n内容指纹　{stamp}\n\n请核对下列来源和申请范围。仅启用你信任的插件。"
        );
    }
    let mut lines = vec![format!("允许在本机运行此服务？\n插件　{name}")];
    if runtime.get("channels").is_some() {
        lines.push("下列能力共享同一进程和内存。各自授权和绑定，无法隔离进程内的数据。重启或崩溃会同时中断运行中的任务。".into());
    }
    for entry in entries {
        let mut heading = format!("提供服务　{} v{}", entry.id, entry.version);
        let c = entry.contract();
        if c["publisher"].is_string() {
            heading.push_str(&format!(
                " · {} / {}",
                label(&c["publisher"]),
                label(&c["contractId"])
            ));
        }
        lines.push(heading);
        lines.push(format!("申请能力　{}", grant_summary(entry.policy)));
    }
    lines.push(format!(
        "\n此程序以当前用户权限运行。仅启用你信任的来源。\n内容指纹　{stamp}"
    ));
    lines.join("\n")
}

fn grant_summary(runtime: &Value) -> String {
    let mut grants = vec![];
    let inputs = format!(
        "读取本次安装专属的输入槽（可能含密钥） {}",
        crate::plugins::service::inputs(runtime)
            .unwrap_or_default()
            .join(", ")
    );
    for perm in runtime["permissions"].as_array().into_iter().flatten() {
        grants.push(match perm.as_str() {
            Some("data.private") => "本安装来源的服务私有资料",
            Some("data.exchange") => "可交给其他工具的文件和导出目录",
            Some("window.session") => "窗口会话",
            Some("journal.write") => "写入日志",
            Some("tools.catalog") => "读取工具目录",
            Some("tools.remember") => "保存工具授权",
            Some("skills.read") => "读取逐次核准的技能与资源",
            Some("skills.manual") => "使用本次手选的技能",
            Some("skills.automatic") => "在本次确认范围内自动选择技能",
            Some("service.inputs") => inputs.as_str(),
            _ => "其他平台权限",
        });
    }
    let c = &runtime["contract"];
    let tools = c
        .get("toolSets")
        .map(crate::tool_grants::ToolGrant::review)
        .unwrap_or_default();
    for (enabled, text) in [
        (
            runtime.get("links").is_some(),
            "在原请求内调用单独绑定的服务",
        ),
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
        (
            "delegation",
            "仅按本次确认的参数执行一次工具委托，每次重新确认",
        ),
        ("approval", "请求授权确认"),
        ("picker", "文件选择"),
    ] {
        if c["operations"]
            .as_object()
            .is_some_and(|ops| ops.values().any(|op| op.get(field).is_some()))
        {
            grants.push(text)
        }
    }
    if grants.is_empty() {
        "无额外平台能力".into()
    } else {
        grants.join("、")
    }
}

fn frontend_scope(frontend: &Value) -> String {
    let mut grants = frontend["permissions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|permission| match permission.as_str().unwrap_or_default() {
            "workspace" => "工作区".into(),
            "storage" => "私有资料".into(),
            "configuration" => "配置".into(),
            "tools.catalog" => "工具目录".into(),
            "tools.manage" => "管理工具".into(),
            "skills.catalog" => "查看技能目录".into(),
            "skills.discover" => "发现可自动匹配的技能".into(),
            "skills.read" => "请求将选定技能与资源交给服务".into(),
            "skills.manual" => "提出本次手选技能".into(),
            "skills.automatic" => "提出本次自动选择范围".into(),
            "clipboard.write" => "写剪贴板".into(),
            "tasks.service" => format!("管理 {} 任务", label(&frontend["taskService"])),
            "tasks.own" => "自身任务".into(),
            "tasks.read" => "任务详情".into(),
            "tasks.summary" => "任务摘要".into(),
            "tasks.control" => "控制任务".into(),
            "tasks.indicator" => "持续提示".into(),
            "tasks.render" => "展示任务交互".into(),
            "tasks.handover" => "申请任务接管".into(),
            "tasks.provide" => "发布任务".into(),
            "windows.overlay" => "悬浮窗口".into(),
            _ => label(permission),
        })
        .collect::<Vec<_>>();
    for (service, permissions) in frontend["servicePermissions"]
        .as_object()
        .into_iter()
        .flatten()
    {
        let scopes = permissions
            .as_array()
            .into_iter()
            .flatten()
            .map(label)
            .collect::<Vec<_>>();
        grants.push(format!("{service}（{}）", scopes.join("、")));
    }
    if grants.is_empty() {
        "界面".into()
    } else {
        grants.join("、")
    }
}

fn describe_enable(params: &Value, approved: &Value) -> String {
    let mut text = enable_message(params, &approved["runtime"]);
    if let Some(context) = approved["execution"].as_str() {
        text.push('\n');
        text.push_str(context);
    }
    let frontend = &approved["frontend"];
    let Some(permissions) = frontend["permissions"].as_array() else {
        return text;
    };
    text.push_str(&format!("\n界面申请　{}", frontend_scope(frontend)));
    let has = |name: &str| permissions.iter().any(|v| v == name);
    let mut lines = Vec::new();
    if has("tasks.service") {
        lines.push(format!(
            "查看和展示所选服务 {} 的任务，管理该来源的任务名称和历史记录",
            label(&frontend["taskService"])
        ));
    }
    for (key, message) in [
        ("tasks.own", "查看本次启用期间由此界面发起的任务"),
        ("tasks.summary", "查看所有来源的任务摘要，包括名称和进度"),
        ("tasks.read", "查看所有来源的任务详情，包括结果和失败记录"),
        ("tasks.control", "控制可见任务的暂停、继续和停止"),
        ("tasks.render", "展示工作区提供的业务操作和确认界面"),
        (
            "tasks.indicator",
            "确认正在持续显示任务状态，可能影响这些任务的启动和停止",
        ),
        ("tasks.provide", "发布本页面执行的任务"),
        (
            "tasks.handover",
            "可申请接管单项任务的业务交互，每次须另行确认",
        ),
    ] {
        if has(key) {
            lines.push(message.to_string());
        }
    }
    if has("tasks.read") && has("tasks.control") {
        lines.push("将任务失败提醒标记为已处理".into());
    }
    if !lines.is_empty() {
        text.push_str("\n\n界面申请的任务权限\n• ");
        text.push_str(&lines.join("\n• "));
    }
    text
}

pub fn plan(req: &Request, contract: &Value) -> Option<Plan> {
    let p = &req.params;
    let (kind, text) = match req.method.as_str() {
        "plugins.setEnabled" if p["enabled"] == true => {
            (Kind::Enable, describe_enable(p, contract))
        }
        "tools.policy"
            if p["keep"].as_array().is_some_and(|keep| !keep.is_empty())
                || (p["source"] != "legacy"
                    && matches!(
                        p["mode"].as_str(),
                        Some("approve" | "writes" | "auto" | "inherit")
                    )) =>
        {
            let source = |v: &Value| {
                serde_json::from_value::<crate::tool_grants::Source>(v.clone())
                    .map(|s| s.review())
                    .unwrap_or_else(|_| "调用来源无效，请取消。".into())
            };
            let scope = match p["source"].as_str() {
                Some("legacy") => p["keep"]
                    .as_array()?
                    .iter()
                    .map(source)
                    .collect::<Vec<_>>()
                    .join("\n"),
                Some("global") => "所有来源".into(),
                _ => source(&p["source"]),
            };
            let mode = match p["mode"].as_str() {
                Some("approve") => "始终允许",
                Some("writes") => "仅写入询问",
                Some("auto") => "自动判断",
                Some("inherit") if p["source"] == "global" => "解除全局禁用，恢复各来源原有策略",
                Some("inherit") => "跟随插件默认授权",
                _ => "无效授权，请取消。",
            };
            let tool = if p["tool"].is_string() {
                label(&p["tool"])
            } else {
                "插件默认授权".into()
            };
            (
                Kind::Policy,
                format!(
                    "保存工具授权？\n工具包　{}\n内容指纹　{}\n工具　{tool}\n策略　{mode}\n调用来源\n{scope}\n\n请核对授权范围，后续调用可能无需再次询问。",
                    label(&p["plugin"]),
                    label(&p["stamp"])
                ),
            )
        }
        "services.call" => {
            let name = p["service"].as_str()?;
            let op = p["operation"].as_str()?;
            let args = &p["params"];
            let spec = &contract["operations"][op];
            let approval = spec.get("approval")?;
            // Installation rejects malformed rules. Should one ever reach this
            // boundary, do not convert failed parsing into silent permission.
            match Approval::parse(approval) {
                // Already checked and consumed by the page admission path.
                Some(Approval::Prepared { .. }) => return None,
                Some(Approval::Import {
                    field,
                    item_kind,
                    item_label,
                    notice,
                }) => {
                    let selected = args[&field]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|item| item["kind"] == item_kind)
                        .collect::<Vec<_>>();
                    let mut names = selected
                        .iter()
                        .take(12)
                        .map(|item| format!("• {}", label(&item["name"])))
                        .collect::<Vec<_>>();
                    if selected.len() > 12 {
                        names.push(format!("另有 {} 个{item_label}", selected.len() - 12));
                    }
                    (
                        Kind::Import,
                        format!(
                            "即将导入 {} 个{item_label}。请仅导入你信任的来源。\n\n{}\n\n{notice}\n\n请求插件　{}\n服务　{name}.{op}",
                            selected.len(),
                            names.join("\n"),
                            label(&p["caller"])
                        ),
                    )
                }
                Some(Approval::Action {
                    field,
                    target,
                    choices,
                    skip,
                    on_ticket,
                }) => {
                    let action = args[&field].as_str();
                    if action.is_some_and(|value| skip.iter().any(|key| key == value)) {
                        return None;
                    }
                    let scope = action.and_then(|value| choices.get(value));
                    // A two-step method first issues a preview and a one-use
                    // ticket. Only the matching commit can change permissions.
                    if on_ticket && scope.is_some() && args.get("ticket").is_none() {
                        return None;
                    }
                    let kind = if on_ticket {
                        Kind::Permission
                    } else {
                        Kind::Decision
                    };
                    (
                        kind,
                        format!(
                            "确认本次授权？\n请求插件　{}\n服务　{name}.{op}\n目标　{}\n范围　{}\n{}\n如果没有主动核对本次请求，请选择取消。",
                            label(&p["caller"]),
                            label(&args[&target]),
                            scope
                                .map(String::as_str)
                                .unwrap_or("未声明的选择，请取消操作。"),
                            preview(p)
                        ),
                    )
                }
                None => (
                    Kind::Decision,
                    format!("服务 {name}.{op} 的确认声明无效，请取消操作。"),
                ),
            }
        }
        _ => return None,
    };
    let text = if req.method == "services.call" && p["providerName"].is_string() {
        let mut source = format!(
            "服务插件　{} · {} v{}\n内容指纹　{}",
            label(&p["providerName"]),
            label(&p["service"]),
            p["version"],
            label(&p["providerStamp"])
        );
        if contract["publisher"].is_string() {
            source.push_str(&format!(
                "\n契约　{} / {}",
                label(&contract["publisher"]),
                label(&contract["contractId"])
            ));
        }
        format!("{text}\n{source}")
    } else {
        text
    };
    Some(Plan { kind, text })
}
// Only a private desktop debug build can use this test transport. The
// normal host never reads decisions from stdin. Pass out the review text,
// never the raw request, and accept just one matching serial per decision.
#[cfg(all(windows, debug_assertions, feature = "architecture-e2e"))]
#[path = "../tests/helpers/architecture_review.rs"]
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
            Kind::Execution => "若梦兔 · 核对本次安装与执行范围",
            Kind::Enable => "若梦兔 · 启用插件",
            Kind::Storage => "若梦兔 · 迁入留存资料",
            Kind::Erase => "若梦兔 · 永久清除一份私有资料",
            Kind::Recovery => "若梦兔 · 恢复服务",
            Kind::Termination => "若梦兔 · 强制结束服务",
            Kind::Policy => "若梦兔 · 保存授权",
            Kind::Import => "若梦兔 · 信任并导入",
            Kind::Permission => "若梦兔 · 确认信任",
            Kind::Decision => "若梦兔 · 确认授权",
            Kind::Delegation => "若梦兔 · 确认一次工具委托",
            Kind::Binding => "若梦兔 · 选择服务提供方",
            Kind::Handover => "若梦兔 · 接管任务交互",
            Kind::Skills => "若梦兔 · 仅本次交付技能",
            Kind::Prepared => "若梦兔 · 核对本次操作",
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
        let contract = json!({"operations":{
            "decide":{"approval":{"kind":"action","field":"choice","target":"id",
                "choices":{"once":"当前文件","folder":"整个目录"},"skip":["reject"]}},
            "permission":{"approval":{"kind":"action","field":"op","target":"reportId",
                "choices":{"publish":"允许自动发布"},"skip":["revoke"],"onTicket":true}},
            "importPackage":{"approval":{"kind":"import","field":"entries","itemKind":"report",
                "itemLabel":"报表","notice":"导入后可以发布到团队目录。"}}
        }});
        super::plan(req, &contract)
    }

    #[test]
    fn policy_review_names_every_confirmed_caller_and_its_revision() {
        let first = format!("interactive/alpha/{}", "1".repeat(64));
        let second = format!("automation/beta/{}", "2".repeat(64));
        let check = |params: Value| {
            plan(&Request {
                epoch: "e".into(),
                id: 1,
                method: "tools.policy".into(),
                params,
            })
        };
        let message = check(json!({"source":"legacy","keep":[first,second],"mode":"approve"}))
            .unwrap()
            .text;
        assert!(
            message.contains("交互工具 · alpha")
                && message.contains("自动化 · beta")
                && message.contains(&"2".repeat(64))
        );
        for mode in ["approve", "writes", "auto", "inherit"] {
            assert!(check(json!({"source":first,"mode":mode})).is_some());
        }
        for mode in ["deny", "prompt"] {
            assert!(check(json!({"source":first,"mode":mode})).is_none());
        }
        assert!(check(json!({"source":"legacy","keep":[],"mode":"approve"})).is_none());
    }

    #[test]
    fn tool_review_uses_executor_summary_and_never_echoes_ticket() {
        let ticket = "test-private-token";
        let a = Activation::sample("first", "provider-a");
        let b = Activation::sample("other", "provider-b");
        remember(
            &a,
            "reports",
            &json!({"review":{"ticket":ticket,"summary":["read-file","sample.txt"]}}),
        );
        remember(
            &a,
            "reports",
            &json!({"ticket":ticket,"step":{"name":"not-review"},"preview":"other event"}),
        );
        remember(
            &b,
            "reports",
            &json!({"ticket":ticket,"summary":["other service"]}),
        );
        assert_eq!(
            preview(
                &json!({"providerStamp":"provider-b","providerActivation":b.id(),"service":"reports","params":{"ticket":ticket}})
            ),
            "other service"
        );
        assert_eq!(
            preview(&json!({"providerStamp":"unknown","params":{"ticket":ticket}})),
            ""
        );
        remember(&a, "print", &json!({"ticket":ticket,"summary":["sibling"]}));
        assert_eq!(
            preview(
                &json!({"providerStamp":"provider-a","providerActivation":a.id(),
            "service":"print","params":{"ticket":ticket}})
            ),
            "sibling"
        );
        let renewed = Activation::sample("first", "provider-a");
        assert_eq!(
            preview(
                &json!({"providerStamp":"provider-a","providerActivation":renewed.id(),
            "service":"reports","params":{"ticket":ticket}})
            ),
            ""
        );
        for decision in ["once", "folder", "reject", "invalid"] {
            let req = Request {
                epoch: "e".into(),
                id: 1,
                method: "services.call".into(),
                params: json!({
                    "providerStamp":"provider-a","providerActivation":a.id(),"service":"reports","operation":"decide","caller":"test","params":{
                        "choice":decision,"ticket":ticket,"preview":"page-provided","summary":["ignore-me"]
                    }
                }),
            };
            if decision == "reject" {
                assert!(plan(&req).is_none());
                continue;
            }
            let message = plan(&req).unwrap().text;
            assert!(message.contains(match decision {
                "once" => "当前文件",
                "folder" => "整个目录",
                _ => "未声明的选择",
            }));
            assert!(message.contains("read-file") && message.contains("sample.txt"));
            assert!(
                !message.contains(ticket)
                    && !message.contains("page-provided")
                    && !message.contains("ignore-me")
            );
        }
    }

    #[test]
    fn service_contract_controls_import_and_ticketed_review() {
        let call = |operation: &str, params: Value| {
            plan(&Request {
                epoch: "page".into(),
                id: 1,
                method: "services.call".into(),
                params: json!({"service":"reports","operation":operation,"params":params}),
            })
        };
        let p = call(
            "importPackage",
            json!({"entries":[{"kind":"report","name":"Example","steps":[{"value":"private"}]}]}),
        )
        .unwrap();
        assert_eq!(p.kind, Kind::Import);
        assert!(p.text.contains("Example") && !p.text.contains("private"));
        assert!(call("run", json!({"review":"old"})).is_none());
        assert!(call("put", json!({"automation":{"ticket":"old"}})).is_none());
        assert!(call("permission", json!({"op":"revoke"})).is_none());
        assert!(call("permission", json!({"op":"publish"})).is_none());
        let approved = call(
            "permission",
            json!({"op":"publish","reportId":"today","ticket":"test"}),
        )
        .unwrap();
        assert!(approved.text.contains("允许自动发布") && approved.text.contains("today"));
        assert!(call("permission", json!({"op":"other"})).is_some());
        assert!(call("permission", json!({"op":"publish","ticket":null})).is_some());
    }

    #[test]
    fn task_grants_are_presented_from_the_resolved_frontend_and_never_the_request() {
        let request = json!({"name":"panel","stamp":"active","permissions":["tasks.read","tasks.render","tasks.control"]});
        let manifest = json!({"frontend":{"permissions":["tasks.service"],"taskService":"sample"}});
        let narrow = describe_enable(&request, &manifest);
        assert!(narrow.contains("所选服务 sample"));
        assert!(
            !narrow.contains("所有来源")
                && !narrow.contains("业务操作")
                && !narrow.contains("已处理")
        );
        let reader = describe_enable(
            &request,
            &json!({"frontend":{"permissions":["tasks.summary","tasks.control"]}}),
        );
        assert!(reader.contains("摘要") && reader.contains("暂停"));
        assert!(!reader.contains("详情") && !reader.contains("已处理"));
        let dashboard = describe_enable(&request, &json!({"frontend":request}));
        assert!(
            dashboard.contains("详情")
                && dashboard.contains("业务操作")
                && dashboard.contains("已处理")
        );
    }

    #[test]
    fn shared_process_enable_names_every_requested_capability() {
        let spec = json!({"provides":{"print":1,"export":2},"channels":{
            "print":{"permissions":["journal.write"],"contract":{"publisher":"test.lab","contractId":"paper"}},
            "export":{"taskSource":"docs","permissions":["tools.catalog"],"contract":{"publisher":"other.lab","contractId":"file"}}
        }});
        let message = enable_message(&json!({"name":"sample","stamp":"grant"}), &spec);
        for expected in [
            "print v1",
            "export v2",
            "共享",
            "内存",
            "test.lab",
            "other.lab",
            "paper",
            "file",
            "写入日志",
            "读取工具目录",
            "上报和控制自身任务",
        ] {
            assert!(
                message.contains(expected),
                "missing {expected} in {message}"
            );
        }
    }

    #[test]
    fn activation_summary_uses_registered_grants_only() {
        let p =
            json!({"name":"test","stamp":"fresh","permissions":["data.root"],"service":"wrong"});
        let spec = json!({"provides":{"test":1},"permissions":["service.inputs"],"inputs":["REGION"],"contract":{"shortcuts":true}});
        let text = enable_message(&p, &spec);
        assert!(text.contains("输入槽") && text.contains("REGION") && text.contains("全局快捷键"));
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
