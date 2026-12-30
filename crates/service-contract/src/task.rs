//! A task continuation is a narrower service call. Only the two wire roles
//! below affect the authority of an already registered task. The producer
//! still decides whether the requested business action is currently valid.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskRole<'a> {
    Opens(&'a str),
    Continues { group: &'a str, field: &'a str },
}

pub fn task_role(rule: &Value) -> Option<TaskRole<'_>> {
    let role = rule.get("task")?.as_object()?;
    let id = |key| role.get(key)?.as_str().filter(|s| valid_tool_id(s));
    match role.len() {
        1 => Some(TaskRole::Opens(id("opens")?)),
        2 => Some(TaskRole::Continues {
            group: id("continues")?,
            field: id("field")?,
        }),
        _ => None,
    }
}

pub(super) fn validate(contract: &Value) -> Result<(), String> {
    let Some(operations) = contract["operations"].as_object() else {
        return Ok(());
    };
    let mut starts = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for (name, rule) in operations.iter().filter(|(_, r)| r.get("task").is_some()) {
        let invalid =
            || format!("方法 {name} 的任务关联须声明发起组，或跟进组和必填的字符串任务字段。");
        if !contract["contractId"].is_string()
            || ["picker", "runAuthority", "delegation"]
                .iter()
                .any(|key| rule.get(*key).is_some())
        {
            return Err(invalid());
        }
        match task_role(rule).ok_or_else(invalid)? {
            TaskRole::Opens(group) => {
                starts.insert(group);
            }
            TaskRole::Continues { group, field } => {
                let params = &rule["params"];
                if params["type"] != "object"
                    || params["properties"][field]["type"] != "string"
                    || !params["required"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|k| k == field))
                {
                    return Err(invalid());
                }
                targets.insert(group);
            }
        }
    }
    if let Some(group) = targets.difference(&starts).next() {
        return Err(format!("任务组 {group} 缺少发起方法。"));
    }
    Ok(())
}
