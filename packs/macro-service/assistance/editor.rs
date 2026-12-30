//! Edits bind selected positions to actual saved nodes. The advisor only sees
//! the opted-in context, and cannot choose the recipient, IDs or definitions.
use super::{
    catalog::{self, Catalog},
    *,
};

pub(super) struct Editor {
    actions: Catalog,
    targets: Vec<Value>,
    draft: bool,
}

fn visit<'a>(
    list: &'a Value,
    prefix: &str,
    disabled: bool,
    out: &mut BTreeMap<&'a str, (String, bool, &'a Value)>,
) -> Result<(), String> {
    for (i, step) in list.as_array().ok_or(INVALID)?.iter().enumerate() {
        let order = format!("{prefix}{}", i + 1);
        let off = disabled || step["disabled"] == true;
        let id = step["id"].as_str().ok_or(INVALID)?;
        require(
            out.insert(id, (order.clone(), off, step)).is_none(),
            INVALID,
        )?;
        let children = match step["kind"].as_str() {
            Some("if") => vec![&step["then"], &step["else"]],
            Some("try") => vec![&step["body"], &step["catch"], &step["finally"]],
            Some("inline" | "group" | "while") => vec![&step["body"]],
            Some("flow") => step["branches"]
                .as_object()
                .ok_or(INVALID)?
                .values()
                .collect(),
            _ => continue,
        };
        for (j, nodes) in children.into_iter().enumerate() {
            let suffix = if j < 26 {
                char::from(b'A' + j as u8).to_string()
            } else {
                format!("{}.", j + 1)
            };
            visit(nodes, &format!("{order}.{suffix}"), off, out)?;
        }
    }
    Ok(())
}

impl Editor {
    pub fn bind(
        context: &Value,
        working: &Value,
        item: &Value,
        specs: &[Value],
    ) -> Result<Self, String> {
        let draft = context["mode"] == "draft";
        require(
            fields(working, &["macroId", "revision", "targets"])
                && working["revision"].is_string()
                && working["macroId"] == item["id"]
                && item["kind"] == "macro"
                && (draft || context["mode"] == "edit"),
            INVALID,
        )?;
        let actions = Catalog::bind(context, specs)?;
        let mut by_id = BTreeMap::new();
        if !draft {
            visit(&item["steps"], "", false, &mut by_id)?;
        }
        let ids = working["targets"].as_array().ok_or(INVALID)?;
        let steps = context["steps"].as_array().ok_or(INVALID)?;
        require(ids.len() == steps.len(), INVALID)?;
        let mut targets = vec![];
        for (id, row) in ids.iter().zip(steps) {
            let (order, disabled, node) =
                by_id.remove(id.as_str().ok_or(INVALID)?).ok_or(INVALID)?;
            require(
                row["order"] == order
                    && (row["disabled"] == true) == disabled
                    && node["drafts"].as_object().is_none_or(|m| m.is_empty()),
                INVALID,
            )?;
            match node["kind"].as_str() {
                Some("tool" | "flow") => {
                    let action = catalog::key(node)?;
                    let spec = actions.get(&action)?;
                    require(
                        row["action"] == action
                            && (node["kind"] == "flow") == spec["flow"].is_object()
                            && crate::mcp::current_definition(
                                spec,
                                node["definition"].as_str().ok_or(INVALID)?,
                            ),
                        INVALID,
                    )?;
                }
                Some("return" | "variable") => require(
                    row["action"] == node["kind"] && row["op"] == node["op"],
                    INVALID,
                )?,
                _ => return Err(INVALID.into()),
            }
            for k in ["args", "value"] {
                require(row.get(k).is_none_or(|v| Some(v) == node.get(k)), INVALID)?;
            }
            // A nested flow's children are not part of the allowed change.
            let mut selected = json!({"kind":node["kind"],"id":node["id"]});
            for k in ["plugin", "server", "rawName", "args", "value"] {
                if let Some(v) = node.get(k) {
                    selected[k] = v.clone();
                }
            }
            targets.push(selected);
        }
        Ok(Self {
            actions,
            targets,
            draft,
        })
    }
    pub fn stamp(&self) -> String {
        self.actions.stamp()
    }

    pub fn apply(&self, chosen: &Value, review: &str) -> Result<Value, String> {
        if self.draft {
            let append = self.build(&chosen["steps"], review, &mut 0)?;
            return Ok(json!({"append":append}));
        }
        let mut replacements = vec![];
        for change in chosen["changes"].as_array().ok_or(REJECTED)? {
            let index = change["index"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(REJECTED)?;
            let target = self
                .targets
                .get(index.checked_sub(1).ok_or(REJECTED)?)
                .ok_or(REJECTED)?;
            let (field, val) = if matches!(target["kind"].as_str(), Some("tool" | "flow")) {
                let spec = self.actions.get(&catalog::key(target)?)?;
                (
                    "args",
                    catalog::arguments(spec, Some(&target["args"]), &change["args"])?,
                )
            } else {
                ("value", change.get("value").ok_or(REJECTED)?.clone())
            };
            if target.get(field) != Some(&val) {
                replacements
                    .push(json!({"index":index,"id":target["id"],"field":field,"value":val}));
            }
        }
        Ok(json!({"replacements":replacements}))
    }

    fn build(&self, list: &Value, review: &str, count: &mut usize) -> Result<Vec<Value>, String> {
        let mut nodes = vec![];
        for raw in list.as_array().ok_or(REJECTED)? {
            *count += 1;
            let mut node = json!({"id":format!("suggest-{review}-{count}")});
            match raw["action"].as_str().ok_or(REJECTED)? {
                "set" => {
                    node["kind"] = json!("variable");
                    node["op"] = json!("set");
                    node["scope"] = json!("macro");
                    node["name"] = raw["name"].clone();
                    node["value"] = raw["value"].clone();
                }
                "return" => {
                    node["kind"] = json!("return");
                    node["value"] = raw["value"].clone();
                }
                "if" => {
                    node["kind"] = json!("if");
                    for key in ["left", "op", "right"] {
                        node[key] = raw[key].clone();
                    }
                    for key in ["then", "else"] {
                        node[key] = json!(self.build(&raw[key], review, count)?);
                    }
                }
                action => {
                    let spec = self.actions.get(action)?;
                    for key in ["plugin", "server", "rawName"] {
                        node[key] = spec[key].clone();
                    }
                    node["title"] = spec["title"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map_or_else(|| spec["rawName"].clone(), |s| json!(s));
                    node["definition"] = spec["macroDefinition"].clone();
                    node["args"] = catalog::arguments(spec, None, &raw["args"])?;
                    if let Some(name) = raw.get("saveAs") {
                        node["saveAs"] = name.clone();
                    }
                    if spec["flow"].is_object() {
                        node["kind"] = json!("flow");
                        node["branches"] = json!({});
                        for key in spec["flow"]["branches"].as_object().ok_or(REJECTED)?.keys() {
                            node["branches"][key] =
                                json!(self.build(&raw["branches"][key], review, count)?);
                        }
                        if spec["flow"]["each"].is_object() || spec["flow"]["each"] == true {
                            node["itemAs"] = json!("本轮");
                        }
                    } else {
                        node["kind"] = json!("tool");
                    }
                }
            }
            nodes.push(node);
        }
        Ok(nodes)
    }
}
