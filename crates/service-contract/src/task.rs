//! A task continuation is a narrower service call. Only the wire roles
//! below affect the authority of an already registered task. The producer
//! still decides whether the requested business action is currently valid.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskRole<'a> {
    Opens(&'a str),
    Continues { group: &'a str, field: &'a str },
    TakesOver { group: &'a str, field: &'a str },
}

pub fn task_role(rule: &Value) -> Option<TaskRole<'_>> {
    let role = rule.get("task")?.as_object()?;
    let id = |key| role.get(key)?.as_str().filter(|s| valid_tool_id(s));
    match role.len() {
        1 => Some(TaskRole::Opens(id("opens")?)),
        2 if role.contains_key("takesOver") => Some(TaskRole::TakesOver {
            group: id("takesOver")?,
            field: id("field")?,
        }),
        2 => Some(TaskRole::Continues {
            group: id("continues")?,
            field: id("field")?,
        }),
        _ => None,
    }
}

pub fn supports_handover(contract: &Value) -> bool {
    contract["operations"].as_object().is_some_and(|ops| {
        ops.values()
            .any(|rule| matches!(task_role(rule), Some(TaskRole::TakesOver { .. })))
    })
}

// The request transfers an interaction. It never carries a second
// business action or rides on the service's default permissions.
fn valid_transfer(contract: &Value, rule: &Value) -> bool {
    let base = contract["requires"].as_array();
    let distinct = rule["requires"].as_array().is_some_and(|scopes| {
        scopes.iter().any(|s| {
            s.as_str().is_some_and(|v| !v.is_empty()) && !base.is_some_and(|list| list.contains(s))
        })
    });
    distinct
        && rule["write"] == true
        && rule.get("approval").is_none()
        && rule.get("receipt").is_none()
        && rule["params"]["maxProperties"] == 1
        && rule["params"]["properties"]
            .as_object()
            .is_some_and(|p| p.len() == 1)
        && rule["result"].is_object()
        && rule["result"]["type"] != "null"
}

pub(super) fn validate(contract: &Value) -> Result<(), String> {
    let Some(operations) = contract["operations"].as_object() else {
        return Ok(());
    };
    let mut starts = BTreeSet::new();
    let mut targets = BTreeSet::new();
    let mut transfers = BTreeSet::new();
    for (name, rule) in operations.iter().filter(|(_, r)| r.get("task").is_some()) {
        let invalid = || {
            format!("方法 {name} 的任务关联须声明发起组，或跟进、接管组和必填的字符串任务字段。")
        };
        if !contract["contractId"].is_string()
            || ["picker", "runAuthority", "delegation"]
                .iter()
                .any(|key| rule.get(*key).is_some())
        {
            return Err(invalid());
        }
        let role = task_role(rule).ok_or_else(invalid)?;
        match role {
            TaskRole::Opens(group) => {
                starts.insert(group);
            }
            TaskRole::Continues { group, field } | TaskRole::TakesOver { group, field } => {
                let params = &rule["params"];
                if params["type"] != "object"
                    || params["properties"][field]["type"] != "string"
                    || !params["required"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|k| k == field))
                {
                    return Err(invalid());
                }
                if matches!(role, TaskRole::TakesOver { .. }) {
                    if !valid_transfer(contract, rule) {
                        return Err(format!(
                            "接管方法 {name} 须单独授权，声明写入、仅含任务号的参数与业务凭据结果。"
                        ));
                    }
                    transfers.insert(group);
                } else {
                    targets.insert(group);
                }
            }
        }
    }
    if let Some(group) = transfers.difference(&targets).next() {
        return Err(format!("任务组 {group} 没有可接管的跟进方法。"));
    }
    if let Some(group) = targets.difference(&starts).next() {
        return Err(format!("任务组 {group} 缺少发起方法。"));
    }
    Ok(())
}
