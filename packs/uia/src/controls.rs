//! Stable selectors are persisted, never native handles or screen coordinates.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

const BAD_ARGS: &str = "控件参数无效，请检查目标窗口和定位条件。";
pub(super) const MAX_FIELD: usize = 512;

pub(super) fn catalog() -> Vec<Value> {
    let mut specs = vec![rmt_window::list_spec()];
    let mut properties =
        json!({"window_id":{"type":"string","description":"最近一次列出窗口返回的窗口编号"}});
    let mut output = json!({});
    for (key, title, help) in [
        (
            "automation_id",
            "控件 ID",
            "AutomationId 区分大小写，与控件名称至少填写一项",
        ),
        ("name", "控件名称", "完整的控件名称，按原文精确匹配"),
        ("control_type", "控件类型", "例如 Button、Edit、CheckBox"),
        (
            "parent_id",
            "父级 ID",
            "最近有标识的父级控件的 AutomationId",
        ),
        (
            "parent_name",
            "父级名称",
            "与父级 ID 指向同一个父级控件，不包括窗口本身",
        ),
    ] {
        output[key] = json!({"type":"string"});
        properties[key] = json!({"type":"string","title":title,"description":help,"minLength":1,"maxLength":MAX_FIELD});
    }
    output["depth"] = json!({"type":"integer"});
    for key in [
        "enabled",
        "offscreen",
        "can_invoke",
        "can_set_value",
        "checked",
        "selected",
    ] {
        output[key] = json!({"type":"boolean"});
    }
    let mut found = output.clone();
    found["found"] = json!({"type":"boolean"});
    output["bounds"] = json!({
        "type":"object",
        "description":"相对窗口客户区左上角的物理像素，右边和下边不包含在内。无法定位时省略。",
        "properties":{
            "left":{"type":"integer"},"top":{"type":"integer"},
            "right":{"type":"integer"},"bottom":{"type":"integer"}
        },
        "required":["left","top","right","bottom"]
    });
    for (name, title, description, result) in [
        (
            "list_controls",
            "列出控件",
            "读取指定窗口的控件树、名称、ID、类型和状态。跳过密码框，不读取输入框的值。truncated 为真时列表不完整。",
            json!({"controls":{"type":"array","items":{"type":"object","properties":output}},"truncated":{"type":"boolean"}}),
        ),
        (
            "find_control",
            "查找控件",
            "用控件名称或 ID 精确查找唯一控件，返回 found 和状态。重名时请限定类型和父级。",
            found,
        ),
        (
            "invoke_control",
            "调用控件",
            "按名称或 ID 精确定位并调用唯一可见且启用的按钮等控件。仅使用 UIA Invoke，不移动鼠标。",
            json!({"invoked":{"type":"boolean"}}),
        ),
        (
            "set_control_value",
            "填写控件",
            "按名称或 ID 精确定位唯一可写控件，用 UIA Value 替换其完整内容。不支持密码框。",
            json!({"updated":{"type":"boolean"}}),
        ),
    ] {
        let mut fields = if name == "list_controls" {
            json!({"window_id":properties["window_id"]})
        } else {
            properties.clone()
        };
        let mut required = vec!["window_id"];
        if name == "set_control_value" {
            fields["value"] = json!({"type":"string","title":"填写内容","maxLength":16384,"description":"替换现有内容，留空字符串可清空。请勿填写密码。"});
            required.push("value");
        }
        specs.push(json!({"name":name,"title":title,"description":description,
            "parameters":{"type":"object","properties":fields,"required":required,"additionalProperties":false},
            "outputSchema":{"type":"object","properties":result}}));
    }
    specs
}

// Only omitted constraints are wildcards. A variable resolving to an empty
// string must never silently broaden a write to a different control.
fn constraint<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let s = String::deserialize(input)?;
    if s.trim().is_empty() || s.contains('\0') || s.chars().count() > MAX_FIELD {
        return Err(serde::de::Error::custom(BAD_ARGS));
    }
    Ok(s)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Args {
    window_id: String,
    #[serde(default, deserialize_with = "constraint")]
    automation_id: String,
    #[serde(default, deserialize_with = "constraint")]
    name: String,
    #[serde(default, deserialize_with = "constraint")]
    control_type: String,
    #[serde(default, deserialize_with = "constraint")]
    parent_id: String,
    #[serde(default, deserialize_with = "constraint")]
    parent_name: String,
    pub value: Option<String>,
}

#[derive(Default, Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct Identity {
    pub automation_id: String,
    pub name: String,
    pub control_type: String,
    pub parent_id: String,
    pub parent_name: String,
}

impl Args {
    fn parse(tool: &str, raw: &str) -> Result<Self, String> {
        if raw.len() > 128 * 1024 || !raw.trim_start().starts_with('{') {
            return Err(BAD_ARGS.into());
        }
        let args: Self = serde_json::from_str(raw).map_err(|_| BAD_ARGS)?;
        if args.window_id.is_empty()
            || args.value.is_some() != (tool == "set_control_value")
            || args
                .value
                .as_ref()
                .is_some_and(|s| s.contains('\0') || s.chars().count() > 16384)
        {
            return Err(BAD_ARGS.into());
        }
        let fields = [
            &args.automation_id,
            &args.name,
            &args.control_type,
            &args.parent_id,
            &args.parent_name,
        ];
        if tool == "list_controls" {
            if fields.iter().any(|s| !s.is_empty()) {
                return Err(BAD_ARGS.into());
            }
        } else if args.name.trim().is_empty() && args.automation_id.trim().is_empty() {
            return Err("请填写控件 ID 或控件名称。".into());
        }
        Ok(args)
    }

    pub fn matches(&self, item: &Identity) -> bool {
        [
            (&self.name, &item.name),
            (&self.automation_id, &item.automation_id),
            (&self.control_type, &item.control_type),
            (&self.parent_id, &item.parent_id),
            (&self.parent_name, &item.parent_name),
        ]
        .iter()
        .all(|(expected, actual)| expected.is_empty() || expected == actual)
    }
}

pub(super) fn execute(tool: &str, raw: &str, stop: &AtomicBool) -> Result<Value, String> {
    if tool == "list_windows" {
        return rmt_window::list_windows(raw, stop);
    }
    let args = Args::parse(tool, raw)?;
    rmt_window::with_target(&args.window_id, stop, |target| {
        super::native::run(target, &args, tool, stop)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_require_an_identity_and_match_every_constraint() {
        let args = Args::parse(
            "invoke_control",
            r#"{"window_id":"x","name":"保存","control_type":"Button","parent_id":"A"}"#,
        )
        .unwrap();
        let mut button = Identity {
            name: "保存".into(),
            control_type: "Button".into(),
            parent_id: "A".into(),
            ..Default::default()
        };
        assert!(args.matches(&button));
        button.parent_id = "a".into();
        assert!(!args.matches(&button));
        button.parent_id = "A".into();
        button.name = "另存为".into();
        assert!(!args.matches(&button));
        for raw in [
            r#"{"window_id":"x","control_type":"Button"}"#,
            r#"{"window_id":"x","name":" "}"#,
            r#"{"window_id":"x","name":"保存","x":5}"#,
        ] {
            assert!(Args::parse("invoke_control", raw).is_err());
        }
    }

    #[test]
    fn only_explicit_writes_accept_a_value() {
        assert!(
            Args::parse(
                "invoke_control",
                r#"{"window_id":"x","name":"保存","parent_id":""}"#
            )
            .is_err()
        );
        let raw = r#"{"window_id":"x","automation_id":"field","value":""}"#;
        assert!(Args::parse("set_control_value", raw).is_ok());
        assert!(Args::parse("find_control", raw).is_err());
        assert!(
            Args::parse(
                "set_control_value",
                r#"{"window_id":"x","automation_id":"field"}"#
            )
            .is_err()
        );
    }
}
