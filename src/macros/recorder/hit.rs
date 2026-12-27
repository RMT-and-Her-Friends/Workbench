//! Match a click against a single, complete list_controls snapshot.
use serde_json::Value;

const STALE: &str = "控件树已变化或数据不完整。";
const OVERLAP: &str = "点击位置有多个控件重叠。";
const DISABLED: &str = "点击的控件已禁用或不可见。";

fn contains(bounds: &Value, x: i64, y: i64) -> Result<bool, String> {
    let edge = |key: &str| bounds[key].as_i64().ok_or(STALE);
    let (left, top, right, bottom) = (edge("left")?, edge("top")?, edge("right")?, edge("bottom")?);
    if left >= right || top >= bottom {
        return Err(STALE.into());
    }
    Ok((left..right).contains(&x) && (top..bottom).contains(&y))
}

fn selector(controls: &[Value], item: &Value) -> Result<Value, String> {
    let mut fields = serde_json::Map::new();
    for key in [
        "automation_id",
        "name",
        "control_type",
        "parent_id",
        "parent_name",
    ] {
        let Some(value) = item.get(key) else { continue };
        let text = value.as_str().ok_or(STALE)?;
        // Accessible names can be entire document excerpts. Never truncate
        // them into a selector: the UIA plugin compares whole strings.
        let limit = if key.ends_with("name") { 80 } else { 512 };
        if !text.trim().is_empty()
            && !text.chars().any(char::is_control)
            && text.chars().count() <= limit
        {
            fields.insert(key.to_owned(), value.clone());
        }
    }
    if !fields.contains_key("automation_id") && !fields.contains_key("name") {
        return Err("控件缺少可用于定位的 ID 或简短名称。".into());
    }
    // invoke_control checks uniqueness before visibility and enabled state.
    // Include offscreen nodes and nodes with no geometry in the same check.
    let matches = controls
        .iter()
        .filter(|c| fields.iter().all(|(key, value)| c.get(key) == Some(value)));
    if matches.count() != 1 {
        return Err("多个控件使用相同的定位条件。".into());
    }
    Ok(Value::Object(fields))
}

pub(super) fn locate(tree: &Value, x: i64, y: i64) -> Result<Option<Value>, String> {
    if tree["truncated"].as_bool().ok_or(STALE)? {
        return Err("控件列表已截断，无法确认点击目标是否唯一。".into());
    }
    let controls = tree["controls"].as_array().ok_or(STALE)?;
    let mut path = Vec::new();
    let mut previous_hit = None;
    let mut seen_invoke = false;
    let mut candidate = None;
    // The plugin emits depth-first order. Rectangles from different branches
    // cannot establish z-order, even if one is nested inside the other.
    for (index, item) in controls.iter().enumerate() {
        let depth = item["depth"].as_u64().ok_or(STALE)?;
        if depth == 0 || depth > 32 || depth > path.len() as u64 + 1 {
            return Err(STALE.into());
        }
        path.truncate(depth as usize - 1);
        path.push(index);
        let Some(bounds) = item.get("bounds") else {
            continue;
        };
        if !contains(bounds, x, y)? {
            continue;
        }
        if previous_hit.is_some_and(|last| !path.contains(&last)) {
            return Err(OVERLAP.into());
        }
        previous_hit = Some(index);
        for &i in &path {
            if controls[i]["enabled"] != true || controls[i]["offscreen"] != false {
                return Err(DISABLED.into());
            }
        }
        let kind = item["control_type"].as_str().ok_or(STALE)?;
        let invoke = item["can_invoke"].as_bool().ok_or(STALE)?;
        if invoke && seen_invoke {
            return Err(OVERLAP.into());
        }
        seen_invoke |= invoke;
        if candidate.is_some() {
            // Labels and icons belong to their button. Never substitute an
            // ancestor for a separate interactive child such as an editor.
            if !matches!(kind, "Text" | "Image") || item["can_set_value"] == true {
                return Err(OVERLAP.into());
            }
        } else if invoke && matches!(kind, "Button" | "Hyperlink" | "MenuItem") {
            candidate = Some(item);
        }
    }
    candidate.map(|item| selector(controls, item)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn button() -> Value {
        json!({
            "name":"保存","automation_id":"save","control_type":"Button","depth":1,
            "parent_name":"","parent_id":"","can_invoke":true,"enabled":true,"offscreen":false,
            "bounds":{"left":-5,"top":10,"right":100,"bottom":60}
        })
    }

    fn tree(items: &[Value]) -> Value {
        json!({"controls":items,"truncated":false})
    }

    #[test]
    fn label_hits_its_button_and_edges_are_half_open() {
        let text = json!({
            "name":"保存", "control_type":"Text","depth":2,"enabled":true,"offscreen":false,
            "can_invoke":false,"bounds":{"left":2,"top":10,"right":90,"bottom":60}
        });
        let snapshot = tree(&[button(), text]);
        let expected = json!({"name":"保存","automation_id":"save","control_type":"Button"});
        for (x, y) in [(-5, 10), (2, 10), (99, 59)] {
            assert_eq!(locate(&snapshot, x, y).unwrap(), Some(expected.clone()));
        }
        for (x, y) in [(-6, 10), (100, 10), (50, 60), (50, 9)] {
            assert_eq!(locate(&snapshot, x, y).unwrap(), None);
        }
    }

    #[test]
    fn unrelated_overlays_and_nested_actions_are_ambiguous() {
        let mut overlay = button();
        overlay["automation_id"] = json!("cancel");
        assert!(locate(&tree(&[button(), overlay.clone()]), 5, 20).is_err());
        overlay["depth"] = json!(2);
        assert!(locate(&tree(&[button(), overlay.clone()]), 5, 20).is_err());
        overlay["can_invoke"] = json!(false);
        overlay["control_type"] = json!("Edit");
        assert!(locate(&tree(&[button(), overlay.clone()]), 5, 20).is_err());
        assert_eq!(locate(&tree(&[overlay]), 5, 20), Err(STALE.into()));
    }

    #[test]
    fn duplicate_selector_counts_hidden_controls_without_bounds() {
        let mut duplicate = button();
        duplicate.as_object_mut().unwrap().remove("bounds");
        duplicate["offscreen"] = json!(true);
        assert!(locate(&tree(&[button(), duplicate.clone()]), 5, 20).is_err());
        let mut target = button();
        let group = json!({
            "name":"目标","automation_id":"second","control_type":"Group","depth":1,
            "enabled":true,"offscreen":false,"can_invoke":false,"bounds":target["bounds"]
        });
        target["depth"] = json!(2);
        target["parent_id"] = json!("second");
        target["parent_name"] = json!("目标");
        let found = locate(&tree(&[group, target, duplicate]), 5, 20)
            .unwrap()
            .unwrap();
        assert_eq!(found["parent_id"], "second");
        assert_eq!(found["parent_name"], "目标");
    }

    #[test]
    fn disabled_offscreen_and_incomplete_trees_do_not_fall_back() {
        for (field, value) in [("enabled", false), ("offscreen", true)] {
            let mut item = button();
            item[field] = json!(value);
            assert_eq!(locate(&tree(&[item]), 5, 20), Err(DISABLED.into()));
        }
        let mut snapshot = tree(&[button()]);
        snapshot["truncated"] = json!(true);
        assert!(locate(&snapshot, 5, 20).is_err());
        assert!(locate(&json!({}), 5, 20).is_err());
    }

    #[test]
    fn no_location_or_no_invoke_does_not_produce_a_selector() {
        let mut item = button();
        item["can_invoke"] = json!(false);
        assert_eq!(
            locate(&tree(std::slice::from_ref(&item)), 5, 20).unwrap(),
            None
        );
        item["can_invoke"] = json!(true);
        item.as_object_mut().unwrap().remove("bounds");
        assert_eq!(locate(&tree(&[item]), 5, 20).unwrap(), None);
    }

    #[test]
    fn long_descriptions_never_become_selectors() {
        let mut item = button();
        item["name"] = json!("描述".repeat(120));
        let found = locate(&tree(std::slice::from_ref(&item)), 5, 20)
            .unwrap()
            .unwrap();
        assert_eq!(
            found,
            json!({"automation_id":"save","control_type":"Button"})
        );
        item["automation_id"] = json!("");
        assert!(locate(&tree(&[item]), 5, 20).is_err());
    }
}
