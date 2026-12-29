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

fn text(s: &str, limit: usize) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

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
