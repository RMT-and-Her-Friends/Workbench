//! The package describes the exact choices which require a native review.
//! There is no arbitrary expression language and no page-supplied template.
use super::*;

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Approval {
    Prepared {
        from: String,
        notice: String,
    },
    Action {
        field: String,
        target: String,
        choices: BTreeMap<String, String>,
        #[serde(default)]
        skip: Vec<String>,
        #[serde(default)]
        on_ticket: bool,
    },
    Import {
        field: String,
        item_kind: String,
        item_label: String,
        notice: String,
    },
}

pub(crate) fn text(s: &str, limit: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= limit
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl Approval {
    pub(crate) fn parse(data: &Value) -> Option<Self> {
        let result = Self::deserialize(data).ok()?;
        let field_name = |name: &str| valid_tool_id(name) && name != "ticket";
        let valid = match &result {
            Self::Prepared { from, notice } => valid_tool_id(from) && text(notice, 180),
            Self::Action {
                field,
                target,
                choices,
                skip,
                ..
            } => {
                let mut keys = HashSet::new();
                field_name(field)
                    && field_name(target)
                    && field != target
                    && !choices.is_empty()
                    && choices.len() + skip.len() <= 32
                    && choices
                        .iter()
                        .all(|(k, v)| valid_tool_id(k) && text(v, 180))
                    && skip
                        .iter()
                        .all(|k| valid_tool_id(k) && !choices.contains_key(k) && keys.insert(k))
            }
            Self::Import {
                field,
                item_kind,
                item_label,
                notice,
            } => {
                field_name(field)
                    && valid_tool_id(item_kind)
                    && text(item_label, 64)
                    && text(notice, 180)
            }
        };
        valid.then_some(result)
    }
}

// A prepared action always consumes exactly one checked ticket. Another
// permission decision, delegation, or background path must not stand in for it.
pub(super) fn validate_pairs(contract: &Value, capability: bool) -> Result<(), String> {
    const INVALID: &str =
        "需核对摘要的方法须声明 services.prepared.v1、唯一的准备方法和仅含 ticket 的提交参数。";
    let Some(ops) = contract["operations"].as_object() else {
        return Ok(());
    };
    let mut sources = HashSet::new();
    for (name, rule) in ops {
        let Some(Approval::Prepared { from, .. }) = Approval::parse(&rule["approval"]) else {
            continue;
        };
        let prepare = ops.get(&from).ok_or(INVALID)?;
        if !capability
            || !contract["contractId"].is_string()
            || from == *name
            || !sources.insert(from.clone())
            || !prepare["result"].is_object()
            || !prepare["params"].is_object()
            || prepare.get("approval").is_some()
            || prepare["write"] == true
            || !rule["result"].is_object()
            || rule["params"]
                != serde_json::json!({"type":"object","properties":{"ticket":{"type":"string"}},"required":["ticket"],"maxProperties":1})
            || [(name, rule), (&from, prepare)].iter().any(|(id, op)| {
                [
                    "delegation",
                    "picker",
                    "task",
                    "skills",
                    "receipt",
                    "runAuthority",
                ]
                .iter()
                .any(|k| op.get(k).is_some())
                    || contract["initializer"] == id.as_str()
            })
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prepared_method_is_the_only_consumer_of_its_preview_and_accepts_only_a_ticket() {
        let action = json!({"approval":{"kind":"prepared","from":"draft","notice":"核对本次范围"},
            "params":{"type":"object","properties":{"ticket":{"type":"string"}},"required":["ticket"],"maxProperties":1},
            "result":{"type":"null"}});
        let mut spec = json!({"contractId":"sample/v1","operations":{"draft":{"params":{"type":"object"},"result":{"type":"object"}},"publish":action}});
        assert!(validate_pairs(&spec, true).is_ok());
        assert!(validate_pairs(&spec, false).is_err());
        for name in [
            "delegation",
            "picker",
            "skills",
            "task",
            "receipt",
            "runAuthority",
        ] {
            let mut other = spec.clone();
            other["operations"]["publish"][name] = json!("extra");
            assert!(validate_pairs(&other, true).is_err());
        }
        for source in ["missing", "publish"] {
            let mut other = spec.clone();
            other["operations"]["publish"]["approval"]["from"] = json!(source);
            assert!(validate_pairs(&other, true).is_err());
        }
        spec["operations"]["second"] = action;
        assert!(validate_pairs(&spec, true).is_err());
        spec["operations"].as_object_mut().unwrap().remove("second");
        spec["operations"]["publish"]["params"]["maxProperties"] = json!(2);
        assert!(validate_pairs(&spec, true).is_err());
    }

    #[test]
    fn malformed_rules_never_create_a_silent_exemption() {
        let rule = json!({"kind":"action","field":"mode","target":"job","choices":{"apply":"保存设置"},"skip":["cancel"]});
        assert!(valid_operation(&json!({"approval":rule})));
        for (k, v) in [
            ("kind", json!("other")),
            ("field", json!("ticket")),
            ("target", json!("ticket")),
            ("choices", json!({})),
            ("choices", json!({"apply":"\u{202e}override"})),
            ("skip", json!(["apply"])),
            ("skip", json!(["no", "no"])),
            ("onTicket", json!("true")),
            ("hidden", json!(true)),
        ] {
            let mut bad = rule.clone();
            bad[k] = v;
            assert!(!valid_operation(&json!({"approval":bad})), "{k}");
        }
        assert!(!valid_operation(&json!({"approval":"decision"})));
        assert!(!valid_operation(&json!({"approval":rule,"picker":"file"})));
    }
}
