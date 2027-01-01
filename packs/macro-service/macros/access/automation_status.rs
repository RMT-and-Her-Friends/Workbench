//! Local diagnostics for a scheduled archive. The decision always comes
//! from Ledger::scheduled, including when a provider is no longer present.
use super::*;
use automation::Grant;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ArchiveStep {
    owner: String,
    node: String,
    provider: String,
    arguments: String,
}

impl ArchiveStep {
    pub(super) fn reviewed(owner: &str, node: &Value, spec: &Value) -> Self {
        Self {
            owner: owner.to_owned(),
            node: node["id"].as_str().unwrap_or_default().into(),
            provider: identity(spec),
            arguments: hash(&node["args"]),
        }
    }
}

// Never put URL credentials, payloads or query strings in the notice.
pub(super) fn receiver(node: &Value) -> &str {
    node["args"]["url"]
        .as_str()
        .and_then(|url| {
            url.strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
        })
        .and_then(|url| url.split(['/', '?', '#']).next())
        .filter(|host| {
            !host.is_empty()
                && host.len() <= 255
                && host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c))
        })
        .unwrap_or("无法核实")
}

fn path(value: &Value) -> &str {
    value
        .as_str()
        .filter(|s| {
            Path::new(s).is_absolute()
                && !s.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
        .unwrap_or("非固定目录或无法核实")
}

fn archive(node: &Value) -> bool {
    node["plugin"] == "rmt-files" && node["server"] == "files" && node["rawName"] == "archive_files"
}

fn difference(node: &Value, old: Option<&ArchiveStep>, entries: &[Entry]) -> Option<String> {
    if !archive(node) {
        let plugin = node["plugin"].as_str().unwrap_or("未知");
        let name = node["rawName"].as_str().unwrap_or("未知");
        let receiver = receiver(node);
        return Some(format!(
            "新增工具或更换执行提供方 {plugin} / {name}，外发接收方「{receiver}」。请将额外动作拆为独立任务。"
        ));
    }
    let Some(tool) = entries.iter().find(|e| archive(&e.spec)) else {
        return Some("归档工具已停用或执行提供方不可用，请检查文件管理插件和工具授权。".into());
    };
    let spec = &tool.spec;
    if old.is_some_and(|s| s.provider != identity(spec))
        || node["definition"] != spec["macroDefinition"]
    {
        return Some("文件管理插件的安装指纹或归档工具定义已变化，请先核对执行提供方。".into());
    }
    let args = &node["args"];
    if old.is_none_or(|s| s.arguments != hash(args)) {
        return Some(format!(
            "当前归档范围为从「{}」移至「{}」。",
            path(&args["path"]),
            path(&args["destination"])
        ));
    }
    None
}

// Walk the current call graph even if admission failed before a Plan could
// be built. Only inspect executable nodes, never literal objects in args.
fn location(
    lib: &Value,
    id: &str,
    rows: &Rows,
    grant: Option<&Grant>,
    entries: &[Entry],
    reason: &str,
) -> Option<(String, String, String)> {
    let items: HashMap<_, _> = macros(lib).collect();
    let mut seen = BTreeSet::new();
    let mut pending = vec![id];
    while let Some(owner) = pending.pop() {
        if !seen.insert(owner) {
            continue;
        }
        let Some(item) = items.get(owner) else {
            continue;
        };
        let mut nodes = vec![];
        plan::steps(&item["steps"], &mut nodes);
        for node in nodes {
            let step = node["id"].as_str().unwrap_or_default();
            match node["kind"].as_str() {
                Some("call") => {
                    if let Some(child) = node["macroId"].as_str() {
                        if grant.is_some() && !rows.get(child).is_some_and(Row::trusted) {
                            return Some((owner.into(), step.into(), reason.into()));
                        }
                        pending.push(child);
                    }
                    continue;
                }
                Some("tool" | "flow") if grant.is_some() || archive(node) => {}
                Some("target" | "task") if grant.is_some() => {
                    return Some((owner.into(), step.into(), reason.into()));
                }
                _ => continue,
            }
            let old =
                grant.and_then(|g| g.steps.iter().find(|s| s.owner == owner && s.node == step));
            if let Some(change) = difference(node, old, entries) {
                return Some((owner.into(), step.into(), change));
            }
        }
    }
    // A timer change or a withdrawn grant belongs to the whole task.
    // Never point at an unchanged action just because it was visited first.
    grant.map(|_| (id.into(), String::new(), reason.into()))
}

impl Manager {
    pub(in crate::macros) fn notify_blocked(&self, previous: &serde_json::Map<String, Value>) {
        let (Some(native), Some(lib)) = (&self.native, self.book.current()) else {
            return;
        };
        for (id, item) in macros(lib) {
            let Some(status) = self.triggers.automations.get(id) else {
                continue;
            };
            if status["blocked"] != true
                || status["revoked"] == true
                || previous.get(id).is_some_and(|old| old["blocked"] == true)
            {
                continue;
            }
            if let Some(trigger) = item["triggers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|t| t["enabled"] == true)
            {
                (native.emit)(
                    "macro.triggerError",
                    json!({
                        "id":storage::unique(),"triggerId":trigger["id"],"macroId":id,
                        "revision":self.book.revision(),
                        "error":"自动归档受阻，请在宏编辑器顶部查看范围和受阻步骤。"
                    }),
                );
            }
        }
    }
}

impl Ledger {
    pub(super) fn automation_status(
        &self,
        lib: &Value,
        id: &str,
        entries: &[Entry],
        problem: Option<&String>,
    ) -> Option<Value> {
        let grant = self.rows.get(id).and_then(|row| row.automation.as_ref());
        let revoked = grant.is_some_and(|g| g.revoked);
        let (owner, node, change) = if let Some(reason) = problem {
            location(lib, id, &self.rows, grant, entries, reason)?
        } else {
            grant?;
            (id.to_owned(), String::new(), String::new())
        };
        let original = match grant {
            None => json!([]),
            Some(g) if g.summary.is_empty() => json!(["此前的授权未记录范围明细，请重新核对。"]),
            Some(g) => json!(g.summary),
        };
        let action = if problem.is_none() {
            ""
        } else if revoked {
            "已撤销自动归档授权。需要恢复时，请检查宏信任并重新核对触发器。"
        } else {
            "已阻止自动启动。请检查受阻步骤，在触发器中重新核对范围或改为仅手动运行。"
        };
        Some(json!({
            "grantId":grant.map_or("",|g|g.instance.as_str()),"blocked":problem.is_some(),"revoked":revoked,
            "ownerId":owner,"nodeId":node,"original":original,"change":change,"action":action
        }))
    }
}
