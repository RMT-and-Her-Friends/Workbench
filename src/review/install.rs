//! Static disclosures only. Never load JavaScript or start a provider here.
use super::{Declaration, Value, grant_summary, label};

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
}

// Also used in the trusted prompt. The selected service grants are rendered
// separately from the host's projected runtime, never from the whole package.
pub(crate) fn execution(ext: &Value, mcp: bool) -> Vec<String> {
    let mut lines = vec![];
    let ui = &ext["frontend"];
    if ui.is_object() {
        lines.push("界面在隔离页面运行，启用后可随工作台加载，通过 SDK 访问平台。".into());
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
        lines.push(format!("本机服务　{} · {when}", label(entry)));
    }
    if mcp {
        lines.push(
            "本机 MCP 程序（mcp.json）可在启用后启动并在后台运行。实际工具和权限待运行时核对。"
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
            lines.push(format!("访问范围　{}", super::frontend_scope(ui)));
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
        add(&mut lines, "服务申请", &entry.policy["permissions"]);
        dependencies(&mut lines, entry.policy);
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
