//! The provider cannot choose an execution target or a write. A projection is
//! checked at preview and again against the explicit selection at adoption.
use super::*;

fn name(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.encode_utf16().count() <= 128
        && input::safe_key(s)
        && !s.contains('.')
        && !s.contains(char::is_control)
}
fn path(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.split('.').all(name))
}
fn bindings(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().all(bindings),
        Value::Object(o) if o.contains_key("$var") => o.len() == 1 && path(&v["$var"]),
        Value::Object(o) => o.values().all(bindings),
        _ => true,
    }
}
fn args_for(spec: &Value, args: &Value) -> bool {
    args.as_object()
        .is_some_and(|params| params.keys().all(|k| spec["fields"].get(k).is_some()))
}
fn draft(
    list: &Value,
    actions: &BTreeMap<&str, &Value>,
    depth: usize,
    count: &mut usize,
) -> Result<(), String> {
    require(depth <= 8, REJECTED)?;
    for node in list.as_array().ok_or(REJECTED)? {
        *count += 1;
        require(*count <= 64, REJECTED)?;
        match node["action"].as_str().ok_or(REJECTED)? {
            "set" => require(
                fields(node, &["action", "name", "value"])
                    && node["name"].as_str().is_some_and(name)
                    && node.get("value").is_some(),
                REJECTED,
            )?,
            "return" => require(
                fields(node, &["action", "value"]) && node.get("value").is_some(),
                REJECTED,
            )?,
            "if" => {
                require(
                    fields(node, &["action", "left", "op", "right", "then", "else"])
                        && path(&node["left"])
                        && node.get("right").is_some()
                        && matches!(
                            node["op"].as_str(),
                            Some(
                                "eq" | "ne"
                                    | "lt"
                                    | "le"
                                    | "gt"
                                    | "ge"
                                    | "contains"
                                    | "matches"
                                    | "exists"
                                    | "missing"
                            )
                        ),
                    REJECTED,
                )?;
                for key in ["then", "else"] {
                    draft(&node[key], actions, depth + 1, count)?;
                }
            }
            action => {
                let spec = actions.get(action).ok_or(REJECTED)?;
                require(
                    fields(node, &["action", "args", "saveAs", "branches"])
                        && args_for(spec, &node["args"])
                        && node
                            .get("saveAs")
                            .is_none_or(|v| v.as_str().is_some_and(name)),
                    REJECTED,
                )?;
                if let Some(keys) = spec["branches"].as_array() {
                    let branches = node["branches"].as_object().ok_or(REJECTED)?;
                    require(keys.len() == branches.len(), REJECTED)?;
                    for key in keys {
                        let part = branches
                            .get(key.as_str().ok_or(REJECTED)?)
                            .ok_or(REJECTED)?;
                        draft(part, actions, depth + 1, count)?;
                    }
                } else {
                    require(node.get("branches").is_none(), REJECTED)?;
                }
            }
        }
    }
    Ok(())
}

impl Review {
    pub(super) fn check(&self, answer: &Value) -> Result<(), String> {
        require(
            answer.to_string().len() <= 96 * 1024 && input::safe_data(answer, 0),
            REJECTED,
        )?;
        if self.purpose == Purpose::Edit {
            return self.check_edit(answer);
        }
        require(
            fields(answer, &["summary", "suggestions"]) && nonempty(&answer["summary"], 300),
            REJECTED,
        )?;
        let mut ids = HashSet::new();
        let mut texts = HashSet::new();
        for item in answer["suggestions"].as_array().ok_or(REJECTED)? {
            require(nonempty(&item["reason"], 120), REJECTED)?;
            if let Some(id) = item["id"].as_str() {
                require(
                    fields(item, &["id", "reason"])
                        && self.ranges.contains_key(id)
                        && ids.insert(id),
                    REJECTED,
                )?;
            } else {
                let text = item["text"].as_str().ok_or(REJECTED)?;
                require(
                    self.purpose == Purpose::Repair
                        && fields(item, &["text", "reason"])
                        && nonempty(&item["text"], 256)
                        && !text.contains(char::is_control)
                        && texts.insert(text.trim()),
                    REJECTED,
                )?;
            }
        }
        Ok(())
    }

    fn check_edit(&self, answer: &Value) -> Result<(), String> {
        require(
            nonempty(&answer["summary"], 4000) && bindings(answer),
            REJECTED,
        )?;
        let actions: BTreeMap<_, _> = self.context["catalog"]
            .as_array()
            .ok_or(REJECTED)?
            .iter()
            .filter_map(|a| Some((a["action"].as_str()?, a)))
            .collect();
        match self.context["mode"].as_str() {
            Some("draft") => {
                require(fields(answer, &["summary", "steps"]), REJECTED)?;
                if let Some(steps) = answer.get("steps") {
                    draft(steps, &actions, 1, &mut 0)?;
                }
            }
            Some("edit") => {
                require(fields(answer, &["summary", "changes"]), REJECTED)?;
                if let Some(changes) = answer.get("changes") {
                    let steps = self.context["steps"].as_array().ok_or(REJECTED)?;
                    let mut seen = HashSet::new();
                    for change in changes.as_array().ok_or(REJECTED)? {
                        let index = position(&change["index"])?;
                        require(seen.insert(index), REJECTED)?;
                        let action = steps.get(index).ok_or(REJECTED)?["action"]
                            .as_str()
                            .ok_or(REJECTED)?;
                        if matches!(action, "return" | "variable") {
                            require(
                                fields(change, &["index", "value"])
                                    && change.get("value").is_some(),
                                REJECTED,
                            )?;
                        } else {
                            let spec = actions.get(action).ok_or(REJECTED)?;
                            require(
                                fields(change, &["index", "args"])
                                    && args_for(spec, &change["args"]),
                                REJECTED,
                            )?;
                        }
                    }
                }
            }
            _ => require(fields(answer, &["summary"]), REJECTED)?,
        }
        Ok(())
    }

    pub(super) fn adopt(&self, answer: &Value, selection: &Value) -> Result<Value, String> {
        self.check(answer)?;
        let selected = selection
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or(REJECTED)?;
        match self.purpose {
            Purpose::Repair => {
                require(selected.len() == 1, REJECTED)?;
                let item = answer["suggestions"]
                    .get(position(&selected[0])?)
                    .ok_or(REJECTED)?;
                Ok(if let Some(id) = item.get("id") {
                    json!({"id":id})
                } else {
                    json!({"text":item["text"]})
                })
            }
            Purpose::Organize => {
                let offered: HashSet<_> = answer["suggestions"]
                    .as_array()
                    .ok_or(REJECTED)?
                    .iter()
                    .filter_map(|s| s["id"].as_str())
                    .collect();
                let mut starts = BTreeMap::new();
                for key in selected {
                    let key = key.as_str().ok_or(REJECTED)?;
                    require(offered.contains(key), REJECTED)?;
                    let &(start, end) = self.ranges.get(key).ok_or(REJECTED)?;
                    require(starts.insert(start, (key, end)).is_none(), REJECTED)?;
                }
                // Apply to the selected timeline. The editor keeps the actual
                // recorded values and resolves only these local references.
                let mut recording = vec![];
                let mut through = 0;
                for &index in &self.events {
                    if index <= through {
                        continue;
                    }
                    if let Some((id, end)) = starts.remove(&index) {
                        recording.push(json!({"id":id, "start":index,"end":end}));
                        through = end;
                    } else {
                        recording.push(json!({"index":index}));
                    }
                }
                require(starts.is_empty(), REJECTED)?;
                Ok(json!({"recording":recording}))
            }
            Purpose::Edit if self.context["mode"] == "draft" => {
                // A draft is a single proposal. Dropping one of its steps could
                // change later references and the meaning of a whole branch.
                require(
                    selection == &json!([1])
                        && answer["steps"].as_array().is_some_and(|a| !a.is_empty()),
                    REJECTED,
                )?;
                Ok(json!({"steps":answer["steps"]}))
            }
            Purpose::Edit => {
                let changes = answer["changes"].as_array().ok_or(REJECTED)?;
                let mut wanted = HashSet::new();
                for key in selected {
                    let index = position(key)?;
                    require(index < changes.len() && wanted.insert(index), REJECTED)?;
                }
                let chosen: Vec<_> = changes
                    .iter()
                    .enumerate()
                    .filter_map(|(index, change)| wanted.contains(&index).then_some(change))
                    .collect();
                Ok(json!({"changes":chosen}))
            }
        }
    }
}

fn position(value: &Value) -> Result<usize, String> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| n.checked_sub(1))
        .ok_or_else(|| REJECTED.into())
}
