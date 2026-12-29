//! Derive capabilities from executable containers only. Never interpret a
//! literal object in tool arguments as a step or a permission declaration.
use super::{Ledger, Scope, hash};
use crate::domain::Entry;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default)]
pub(super) struct Plan {
    pub scope: Scope,
    pub contracts: BTreeMap<String, String>,
    pub inherited: bool,
    sensitive: bool,
    pub summary: BTreeSet<String>,
    pub owners: BTreeSet<String>,
    pub needs_review: bool,
    pub interactive: BTreeSet<String>,
    pub tools: BTreeMap<String, bool>,
    pub monitors: BTreeSet<String>,
}

impl Plan {
    pub(super) fn compatible_scope(&self) -> Scope {
        self.scope
            .iter()
            .map(|s| self.contracts.get(s).unwrap_or(s).clone())
            .collect()
    }
}

pub(in crate::macros) fn identity(s: &Value) -> String {
    hash(&(
        &s["plugin"],
        &s["server"],
        &s["rawName"],
        &s["definition"],
        &s["macroDefinition"],
        &s["sourceStamp"],
    ))
}

fn dynamic(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(dynamic),
        Value::Object(o) => o.contains_key("$var") || o.values().any(dynamic),
        _ => false,
    }
}

fn label(v: &Value) -> String {
    v.as_str()
        .unwrap_or("?")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(128)
        .collect()
}

fn steps<'a>(nodes: &'a Value, out: &mut Vec<&'a Value>) {
    for n in nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["disabled"] != true)
    {
        out.push(n);
        match n["kind"].as_str() {
            Some("while" | "group" | "inline") => steps(&n["body"], out),
            Some("try") => {
                for k in ["body", "catch", "finally"] {
                    steps(&n[k], out)
                }
            }
            Some("if") => {
                for k in ["then", "else"] {
                    steps(&n[k], out)
                }
            }
            Some("flow") => {
                if n["probe"].is_object() {
                    out.push(&n["probe"])
                }
                for branch in n["branches"]
                    .as_object()
                    .into_iter()
                    .flat_map(|b| b.values())
                {
                    steps(branch, out)
                }
            }
            _ => {}
        }
    }
}

struct Builder<'a> {
    plan: Plan,
    entries: &'a [Entry],
}

impl Builder<'_> {
    fn tool(
        &mut self,
        owner: &str,
        node: &Value,
        builtin: Option<(&str, &str)>,
        monitor: bool,
    ) -> Result<(), String> {
        let raw = builtin
            .map(|(_, name)| name)
            .unwrap_or_else(|| node["rawName"].as_str().unwrap_or("?"));
        let spec = &self
            .entries
            .iter()
            .find(|e| {
                let s = &e.spec;
                match builtin {
                    Some((group, name)) => s["group"] == group && s["rawName"] == name,
                    None => ["plugin", "server", "rawName"]
                        .iter()
                        .all(|k| s[*k] == node[*k]),
                }
            })
            .ok_or_else(|| {
                format!("动作「{raw}」不可用或已禁止，请在安全与权限中检查插件和工具。")
            })?
            .spec;
        let p = &mut self.plan;
        let id = identity(spec);
        let group = spec["group"].as_str().unwrap_or("");
        let args = &node["args"];
        let sensitive = match group {
            "basic" | "data" | "input" | "vision" | "ocr" | "uia" | "interaction" => false,
            "desktop" => matches!(
                raw,
                "close_window" | "export_screenshot" | "clear_clipboard"
            ),
            "files" => spec["readOnly"] != true,
            "external" | "terminal" | "http" => true,
            _ => spec["readOnly"] != true || spec["localOnly"] != true,
        };
        let variable = dynamic(args);
        let strict = spec["strict"] == true;
        if strict {
            p.interactive.insert(raw.to_owned());
        }
        if monitor {
            if spec["readOnly"] != true {
                return Err("监测只能使用只读工具。".into());
            }
            p.monitors.insert(id.clone());
        } else {
            p.tools
                .entry(id.clone())
                .and_modify(|v| *v |= strict)
                .or_insert(strict);
        }
        // Ordinary text, coordinates and timing edits do not broaden access.
        // Pin selectors, file boundaries, destinations and sensitive arguments.
        let boundary = if sensitive {
            args.clone()
        } else {
            let mut boundary = json!({});
            for k in [
                "window_id",
                "desktop",
                "path",
                "template_path",
                "mode",
                "backend",
            ] {
                if let Some(value) = args.get(k) {
                    boundary[k] = value.clone();
                }
            }
            for k in ["scope", "windowTitle"] {
                if let Some(value) = node.get(k) {
                    boundary[k] = value.clone();
                }
            }
            boundary
        };
        p.sensitive |= sensitive && !strict;
        let exact = hash(&(owner, id, monitor, &boundary));
        // The host computes the macro contract from schema, execution hints
        // and risk. Running instances and new reviews still pin the full source.
        if let Some(contract) = spec["macroDefinition"]
            .as_str()
            .filter(|v| v.starts_with("v2:"))
        {
            let stable = hash(&(
                "macro-v2",
                owner,
                &spec["plugin"],
                &spec["server"],
                &spec["rawName"],
                contract,
                monitor,
                &boundary,
            ));
            p.contracts.insert(exact.clone(), stable);
        }
        p.scope.insert(exact);
        let mut line = format!(
            "{} / {} · {}",
            label(&spec["plugin"]),
            raw,
            label(&spec["title"])
        );
        if sensitive {
            line.push_str(match group {
                "http" => " · 发送网络请求",
                "terminal" => " · 执行本机命令",
                "external" => " · 交给第三方插件",
                _ => " · 修改本机内容",
            });
        }
        if variable && (sensitive || dynamic(&boundary)) {
            line.push_str(" · 动态参数可随输入和变量改变，包含此表达式产生的所有值");
        }
        if strict {
            line.push_str(" · 运行时逐次核对")
        }
        if monitor {
            line.push_str(" · 后台监测")
        }
        if sensitive || boundary.as_object().is_some_and(|a| !a.is_empty()) {
            let text = if let Some(path) = boundary["path"].as_str().filter(|_| !sensitive) {
                path.to_owned()
            } else {
                boundary.to_string()
            };
            line.push_str(&format!(
                "\n  {}{}",
                text.chars().take(512).collect::<String>(),
                if text.chars().count() > 512 {
                    "…（完整参数请在编辑器查看）"
                } else {
                    ""
                }
            ));
        }
        p.summary.insert(line);
        if builtin.is_none() && args["window_id"].get("$window").is_some() {
            self.tool(
                owner,
                &Value::Null,
                Some(("desktop", "list_windows")),
                monitor,
            )?;
        }
        Ok(())
    }

    fn target(&mut self, owner: &str, n: &Value) -> Result<(), String> {
        if n["scope"] == "window" {
            self.tool(owner, n, Some(("desktop", "list_windows")), false)?;
        }
        for l in n["locators"].as_array().into_iter().flatten() {
            let detector = match l["type"].as_str() {
                Some("plugin") => {
                    self.tool(owner, l, None, false)?;
                    None
                }
                Some("control") => Some(("uia", "find_control")),
                Some("image") => Some((
                    "vision",
                    if l["args"].get("scales").is_some() {
                        "find_scaled_image"
                    } else {
                        "find_image"
                    },
                )),
                Some("color") => Some(("vision", "find_color_pattern")),
                Some("text") => Some(("ocr", "find_text")),
                _ => None,
            };
            if detector.is_some() {
                self.tool(owner, l, detector, false)?;
            }
            let click = if l["type"] == "control" {
                ("uia", "invoke_control")
            } else if n["scope"] == "desktop" {
                ("input", "screen_mouse")
            } else {
                ("input", "click_window")
            };
            self.tool(owner, n, Some(click), false)?;
        }
        Ok(())
    }
}

impl Ledger {
    pub(super) fn plan(
        &self,
        lib: &Value,
        id: &str,
        entries: &[Entry],
        triggers: Option<&Value>,
    ) -> Result<Plan, String> {
        let mut b = Builder {
            plan: Plan::default(),
            entries,
        };
        let items: HashMap<_, _> = lib["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["kind"] == "macro")
            .map(|m| (m["id"].as_str().unwrap(), m))
            .collect();
        let mut pending = vec![id];
        while let Some(owner) = pending.pop() {
            if !b.plan.owners.insert(owner.to_owned()) {
                continue;
            }
            let item = items.get(owner).ok_or("找不到依赖的宏，请检查子宏。")?;
            let row = self
                .rows
                .get(owner)
                .ok_or("宏来源已变化，请重新打开宏库。")?;
            if row.blocked {
                return Err(format!(
                    "「{}」已禁止执行，请在安全与权限中解除。",
                    label(&item["name"])
                ));
            }
            if !row.trusted() {
                b.plan.needs_review = true;
                let name = label(&item["name"]);
                b.plan
                    .summary
                    .insert(format!("将信任「{name}」 · {}", row.source));
                if super::enabled(&item["triggers"]) {
                    b.plan.summary.insert(format!(
                        "「{name}」包含已开启的后台触发器，信任后可自动运行。"
                    ));
                }
            }
            b.plan.scope.insert(hash(&(owner, &row.generation)));
            b.plan.summary.insert(format!(
                "{}「{}」 · {}",
                if owner == id { "宏" } else { "子宏" },
                label(&item["name"]),
                row.source
            ));
            let mut list = vec![];
            steps(&item["steps"], &mut list);
            for n in list {
                match n["kind"].as_str() {
                    Some("call") => {
                        let child = n["macroId"].as_str().ok_or("请检查子宏。")?;
                        pending.push(child);
                        b.plan
                            .scope
                            .insert(hash(&(owner, child, &n["mode"], &n["detached"])));
                    }
                    Some("tool" | "flow") => b.tool(owner, n, None, false)?,
                    Some("target") => b.target(owner, n)?,
                    Some("variable") if n["scope"] == "shared" => {
                        b.plan.scope.insert(hash(&(owner, &n["name"], &n["op"])));
                        b.plan
                            .summary
                            .insert(format!("读写共享变量「{}」", label(&n["name"])));
                    }
                    Some("task") => {
                        b.plan.scope.insert(hash(&(owner, &n["op"])));
                        b.plan
                            .summary
                            .insert(format!("异步任务 · {}", label(&n["op"])));
                    }
                    _ => {}
                }
            }
        }
        if let Some(ts) = triggers {
            for t in ts
                .as_array()
                .into_iter()
                .flatten()
                .filter(|t| t["enabled"] == true)
            {
                b.plan.scope.insert(hash(&("trigger", t)));
                let kind = match t["kind"].as_str() {
                    Some("hotkey") => "热键",
                    Some("startup") => "启动",
                    Some("event") => "插件事件",
                    Some("poll") => "条件监测",
                    _ => "定时",
                };
                let mut display = t.clone();
                if let Some(o) = display.as_object_mut() {
                    o.remove("node");
                    o.remove("id");
                }
                b.plan
                    .summary
                    .insert(format!("自动触发 · {kind} · {display}"));
                if matches!(t["kind"].as_str(), Some("event" | "poll")) {
                    b.tool(id, &t["node"], None, true)?;
                }
            }
            if !b.plan.interactive.is_empty() {
                return Err(format!(
                    "{} 已设为逐次询问，无法后台运行。请在安全与权限中检查策略。",
                    b.plan
                        .interactive
                        .into_iter()
                        .collect::<Vec<_>>()
                        .join("、")
                ));
            }
        }
        if b.plan.needs_review
            && let Some(grant) = &self.rows[id].inherited
        {
            let allowed = if triggers.is_some() {
                &grant.automatic
            } else {
                &grant.manual
            };
            let local = triggers.is_none()
                && grant.local_manual
                && !b.plan.sensitive
                && b.plan
                    .owners
                    .iter()
                    .all(|owner| owner == id || self.rows[owner].trusted());
            if local
                || allowed.as_ref().is_some_and(|s| {
                    b.plan.scope.is_subset(s) || b.plan.compatible_scope().is_subset(s)
                })
            {
                b.plan.needs_review = false;
                b.plan.inherited = true;
            }
        }
        Ok(b.plan)
    }
}
