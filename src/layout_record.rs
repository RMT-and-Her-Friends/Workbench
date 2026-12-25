//! A record must be restorable before it can replace the last usable backup.
//! Keep the host independent of which optional contributions are loaded.
use crate::config::{BUILTIN_PAGES, BUILTIN_VIEWS, MAX_GROUPS};
use serde_json::Value;
use std::collections::HashSet;

fn id_ok(id: &str, builtins: &[&str]) -> bool {
    builtins.contains(&id)
        || (id.contains('.')
            && id.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && id.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            }))
}

fn page(node: &Value, depth: usize, count: &mut usize, ids: &mut HashSet<String>) -> bool {
    if depth >= MAX_GROUPS {
        return false;
    }
    if let Some(axis) = node.get("axis") {
        return matches!(axis.as_str(), Some("x" | "y"))
            && node.get("ratio").is_none_or(Value::is_number)
            && page(&node["first"], depth + 1, count, ids)
            && page(&node["second"], depth + 1, count, ids);
    }
    *count += 1;
    if *count > MAX_GROUPS
        || node
            .get("id")
            .is_some_and(|v| !v.as_str().is_some_and(|id| ids.insert(id.to_owned())))
    {
        return false;
    }
    let Some(tabs) = node["tabs"].as_array() else {
        return false;
    };
    let mut seen = HashSet::new();
    tabs.iter().all(|t| {
        t["id"]
            .as_str()
            .is_some_and(|id| id_ok(id, BUILTIN_PAGES) && seen.insert(id))
            && t.get("pinned").is_none_or(Value::is_boolean)
    }) && (node["active"].is_null() || node["active"].as_str().is_some_and(|id| seen.contains(id)))
}

fn layout(state: &Value) -> bool {
    if !state.is_object()
        || state
            .get("dock")
            .is_some_and(|v| !matches!(v.as_str(), Some("bottom" | "left" | "right")))
        || ["side", "auxWidth", "panelWidth", "height"]
            .iter()
            .any(|key| state.get(key).is_some_and(|v| !v.is_number()))
        || ["hidden", "panel", "aux", "pinned", "rail"]
            .iter()
            .any(|key| state.get(key).is_some_and(|v| !v.is_boolean()))
        || ["activity", "hiddenViews"].iter().any(|key| {
            state.get(key).is_some_and(|v| {
                !v.as_array().is_some_and(|items| {
                    items
                        .iter()
                        .all(|item| item.as_str().is_some_and(|id| id_ok(id, BUILTIN_VIEWS)))
                })
            })
        })
    {
        return false;
    }
    let Some(sections) = state.get("sections") else {
        return true;
    };
    let mut views = HashSet::new();
    let mut containers = HashSet::new();
    for zone in ["main", "aux", "bottom"] {
        let Some(groups) = sections[zone].as_array() else {
            return false;
        };
        for group in groups {
            let Some(tabs) = group["tabs"].as_array() else {
                return false;
            };
            if tabs.is_empty()
                || group.get("id").is_some_and(|v| {
                    !v.as_str()
                        .is_some_and(|id| !id.is_empty() && containers.insert(id))
                })
                || group.get("height").is_some_and(|v| !v.is_number())
                || group.get("active").is_some_and(|v| !tabs.contains(v))
                || !tabs.iter().all(|v| {
                    v.as_str()
                        .is_some_and(|id| id_ok(id, BUILTIN_VIEWS) && views.insert(id))
                })
            {
                return false;
            }
        }
    }
    BUILTIN_VIEWS.iter().all(|id| views.contains(id))
}

pub fn valid(record: &Value) -> bool {
    if record.get("pages").is_none() && record.get("layout").is_none() {
        return false;
    }
    ["pages", "savedPages"].iter().all(|key| {
        record.get(key).is_none_or(|pages| {
            let mut count = 0;
            page(&pages["root"], 0, &mut count, &mut HashSet::new())
        })
    }) && record
        .get("layout")
        .is_none_or(|v| layout(v) && (v["saved"].is_null() || layout(&v["saved"])))
}
