//! Static disclosures only. Never load JavaScript or start a provider here.
use super::{Value, service::Declaration};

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
pub(crate) fn grant_summary(runtime: &Value) -> String {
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
            if super::service::delegation::scoped(c) {
                "仅按宿主核对的参数执行工具委托。启用不授予调用权，符合条件时可由用户记住精确范围"
            } else {
                "仅按本次确认的参数执行一次工具委托，每次重新确认"
            },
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

pub(crate) fn frontend_scope(frontend: &Value) -> String {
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
    if frontend["toolDelegations"]
        .as_object()
        .is_some_and(|services| {
            services.values().any(|methods| {
                methods
                    .as_object()
                    .is_some_and(|ops| ops.values().any(|op| op["remember"] == "exact"))
            })
        })
    {
        grants.push("可申请按精确范围记住交互委托，启用不会保存授权".into());
    }
    if grants.is_empty() {
        "界面".into()
    } else {
        grants.join("、")
    }
}

fn add(lines: &mut Vec<String>, title: &str, value: &Value) {
    if value.is_null()
        || value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(serde_json::Map::is_empty)
    {
        return;
    }
    let text = match value {
        Value::Array(items) => items
            .iter()
            .map(|item| label(item.get("id").unwrap_or(item)))
            .collect::<Vec<_>>()
            .join("、"),
        Value::String(_) => label(value),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| {
                let key = label(&Value::String(key.clone()));
                match value {
                    Value::Number(version) => format!("{key} v{version}"),
                    Value::Array(items) => format!(
                        "{key}（{}）",
                        items.iter().map(label).collect::<Vec<_>>().join("、")
                    ),
                    _ => format!("{key} {}", label(value)),
                }
            })
            .collect::<Vec<_>>()
            .join("、"),
        _ => value.to_string(),
    };
    lines.push(format!("{title}　{text}"));
}

fn dependencies(lines: &mut Vec<String>, client: &Value) {
    add(lines, "必需服务", &client["requiresServices"]);
    add(lines, "可选服务", &client["uses"]);
    add(lines, "服务权限", &client["servicePermissions"]);
    add(lines, "必需方法", &client["requiredOperations"]);
    for (name, contract) in client["serviceContracts"].as_object().into_iter().flatten() {
        lines.push(format!(
            "服务契约　{} · {} / {}",
            label(&Value::String(name.clone())),
            label(&contract["publisher"]),
            label(&contract["contractId"])
        ));
    }
}

// Also used in the trusted prompt. The selected service grants are rendered
// separately from the host's projected runtime, never from the whole package.
pub(crate) fn execution(ext: &Value, mcp: bool) -> Vec<String> {
    let mut lines = vec![];
    let ui = &ext["frontend"];
    if ui.is_object() {
        lines.push(
            "界面在隔离页面运行，使用独立通信通道，启用后可随工作台加载，通过 SDK 访问平台。"
                .into(),
        );
        dependencies(&mut lines, ui);
    }
    let runtime = &ext["runtimeService"];
    if runtime.is_object() {
        let entry = runtime.get("script").unwrap_or(&runtime["executable"]);
        let when = if runtime["background"] == true {
            "允许后台启动"
        } else {
            "按需启动"
        };
        lines.push(format!(
            "本机服务　{} · {when} · 宿主进程外运行",
            label(entry)
        ));
    }
    if runtime.get("channels").is_some() {
        let ids = Declaration::all(runtime)
            .map(|d| d.id)
            .collect::<Vec<_>>()
            .join("、");
        lines.push(format!(
            "共享进程　{ids}。进程退出或重启将同时中断其中已启用的服务。"
        ));
    }
    if mcp {
        lines.push(
            "本机 MCP 程序（mcp.json）在宿主进程外运行，可在启用后启动并在后台运行。实际工具和权限待运行时核对。"
                .into(),
        );
    }
    if mcp || runtime.is_object() {
        lines.push(
            "本机程序以当前账户权限运行，可直接访问文件、网络和桌面。独立进程不限制系统权限。"
                .into(),
        );
    }
    let req = &ext["requires"];
    add(&mut lines, "宿主版本", &req["host"]);
    add(&mut lines, "必需平台能力", &req["capabilities"]);
    add(&mut lines, "运行环境", &req["runtime"]);
    add(&mut lines, "平台要求", &req["platform"]);
    lines
}

pub(crate) fn preview(ext: &Value, mcp: bool) -> Vec<String> {
    let mut lines = execution(ext, mcp);
    let ui = &ext["frontend"];
    if ui.is_object() {
        let permissions = &ui["permissions"];
        add(&mut lines, "界面权限", permissions);
        if permissions
            .as_array()
            .is_some_and(|items| !items.is_empty())
        {
            lines.push(format!("访问范围　{}", frontend_scope(ui)));
        }
        if let Some(items) = permissions.as_array() {
            if items.is_empty() {
                lines.push("界面未申请额外平台权限。".into());
            }
            if items.iter().any(|p| p == "tasks.summary") {
                lines.push("tasks.summary 可读取跨来源任务的名称、进度和控制摘要，即使只显示数量也能读取这些内容。".into());
                if !items.iter().any(|p| p == "tasks.control") {
                    lines.push(
                        "界面未申请 tasks.control，不能用任务控制接口暂停、继续或停止任务。".into(),
                    );
                }
            }
        }
        add(&mut lines, "界面挂载位置", &ui["views"]);
        add(&mut lines, "工作区", &ui["workspace"]["title"]);
        add(&mut lines, "命令", &ui["commands"]);
        add(&mut lines, "菜单", &ui["menus"]);
        add(&mut lines, "可调用命令", &ui["calls"]);
        add(&mut lines, "界面提供服务", &ui["provides"]);
    }
    let runtime = &ext["runtimeService"];
    if runtime.get("channels").is_some() {
        lines.push("以下服务共享进程和内存，启用时逐项选择。".into());
    }
    for entry in Declaration::all(runtime) {
        lines.push(format!(
            "本机服务 {} v{} · {}",
            entry.id,
            entry.version,
            grant_summary(entry.policy)
        ));
        let contract = entry.contract();
        if contract["publisher"].is_string() {
            lines.push(format!(
                "{} 提供契约　{} / {}",
                entry.id,
                label(&contract["publisher"]),
                label(&contract["contractId"])
            ));
        }
        add(
            &mut lines,
            &format!("{} 服务申请", entry.id),
            &entry.policy["permissions"],
        );
        dependencies(&mut lines, entry.policy);
        for (name, link) in entry.policy["links"].as_object().into_iter().flatten() {
            let title = format!("{} 调用 {}", entry.id, label(&Value::String(name.clone())));
            lines.push(format!(
                "{} v{} · {} / {}",
                title,
                link["version"].as_u64().unwrap_or_default(),
                label(&link["publisher"]),
                label(&link["contractId"])
            ));
            add(&mut lines, &format!("{title} 权限"), &link["permissions"]);
            add(&mut lines, &format!("{title} 方法"), &link["operations"]);
        }
    }
    for (field, title) in [("views", "页面"), ("editors", "编辑器")] {
        if let Some(map) = ext[field].as_object() {
            add(
                &mut lines,
                title,
                &Value::Array(map.keys().cloned().map(Value::String).collect()),
            );
        }
    }
    if let Some(tools) = ext["contributes"]["tools"].as_array() {
        add(
            &mut lines,
            "清单声明工具",
            &Value::Array(tools.iter().map(|t| t["name"].clone()).collect()),
        );
    }
    if let Some(actions) = ext["toolMetadata"]["local.rmt.actions.v1"].as_object() {
        let names = actions
            .iter()
            .filter(|(_, v)| v["macro"] == true)
            .map(|(k, _)| Value::String(k.clone()))
            .collect();
        add(&mut lines, "宏动作", &Value::Array(names));
    }
    if ext.get("requires").is_none() {
        lines.push("未声明额外平台要求。".into());
    }
    lines
}
