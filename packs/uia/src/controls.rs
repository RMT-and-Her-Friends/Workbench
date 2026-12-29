//! Stable selectors are persisted, never native handles or screen coordinates.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

const BAD_ARGS: &str = "控件参数无效，请检查目标窗口和定位条件。";
const BAD_PATH: &str =
    "控件层级无效，请按从窗口下一级到直属父级的顺序填写，每层至少指定名称、ID 或控件类型。";
pub(super) const DEPTH: usize = 32;
pub(super) const MAX_FIELD: usize = 512;
pub(super) const MAX_TEXT: usize = 16384;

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
    let label = json!({"type":"string","minLength":1,"maxLength":MAX_FIELD});
    properties["ancestors"] = json!({
        "type":"array","title":"完整控件层级","maxItems":DEPTH-1,
        "description":"按顺序填写从窗口下一级到直属父级的每一层，不含窗口和目标控件。每层至少指定名称、ID 或类型。[] 仅匹配窗口直属控件，留空不限制层级。",
        "items":{"type":"object","minProperties":1,"additionalProperties":false,
            "properties":{"automation_id":label,"name":label,"control_type":label}}
    });
    output["depth"] = json!({"type":"integer"});
    for key in [
        "enabled",
        "offscreen",
        "can_invoke",
        "can_set_value",
        "can_toggle",
        "can_select",
        "checked",
        "selected",
    ] {
        output[key] = json!({"type":"boolean"});
    }
    output["toggle_state"] = json!({"type":"string","enum":["on","off","indeterminate"]});
    let mut reading = output.clone();
    reading["text"] = json!({"type":"string","title":"控件内容","maxLength":MAX_TEXT});
    reading["source"] = json!({"type":"string","title":"内容来源","enum":["value","text","name"]});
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
    for (name, risk, title, description, result) in [
        (
            "list_controls",
            "localRead",
            "列出控件",
            "读取指定窗口的控件树、名称、ID、类型和状态。跳过密码框，不读取输入框的值。truncated 为真时列表不完整。",
            json!({"controls":{"type":"array","items":{"type":"object","properties":output}},"truncated":{"type":"boolean"}}),
        ),
        (
            "find_control",
            "localRead",
            "查找控件",
            "用控件名称或 ID 精确查找唯一控件，返回 found 和状态。重名时请限定类型和父级。",
            found,
        ),
        (
            "read_control",
            "localRead",
            "读取控件内容",
            "按名称或 ID 读取唯一控件的 text 和勾选、选中等状态。source 为 value（值）、text（正文）或 name（无前两项时的名称）。最多 16384 字符，跳过密码框。内容可能包含隐私信息。",
            reading,
        ),
        (
            "set_control_state",
            "localWrite",
            "勾选或选择控件",
            "按名称或 ID 定位唯一可见且启用的控件，勾选、取消勾选、切换一次、选中或取消选择。仅使用 UIA，返回 updated 表示是否执行了更改。",
            json!({"updated":{"type":"boolean"},"checked":output["checked"],"selected":output["selected"],"toggle_state":output["toggle_state"]}),
        ),
        (
            "invoke_control",
            "localWrite",
            "调用控件",
            "按名称或 ID 精确定位并调用唯一可见且启用的按钮等控件。仅使用 UIA Invoke，不移动鼠标。",
            json!({"invoked":{"type":"boolean"}}),
        ),
        (
            "set_control_value",
            "localWrite",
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
            fields["value"] = json!({"type":"string","title":"填写内容","maxLength":MAX_TEXT,"description":"替换现有内容，留空字符串可清空。请勿填写密码。"});
            required.push("value");
        }
        if name == "set_control_state" {
            fields["action"] = json!({"type":"string","title":"状态操作",
                "enum":["check","uncheck","toggle","select","deselect"],
                "description":"check 勾选，uncheck 取消勾选，toggle 切换一次，select 选中（可能取消同组其他选择），deselect 取消选择。"});
            required.push("action");
        }
        specs.push(json!({"name":name,"risk":risk,"title":title,"description":description,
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
struct Ancestor {
    #[serde(default, deserialize_with = "constraint")]
    automation_id: String,
    #[serde(default, deserialize_with = "constraint")]
    name: String,
    #[serde(default, deserialize_with = "constraint")]
    control_type: String,
}

// Omitted means unrestricted, [] means a direct child. Reject null and
// positional arrays, which serde can otherwise interpret as struct fields.
fn ancestors<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<Vec<Ancestor>>, D::Error> {
    let invalid = || serde::de::Error::custom(BAD_PATH);
    let levels =
        Vec::<serde_json::Map<String, Value>>::deserialize(input).map_err(|_| invalid())?;
    if levels.len() >= DEPTH || levels.iter().any(|item| item.is_empty()) {
        return Err(invalid());
    }
    levels
        .into_iter()
        .map(|level| serde_json::from_value(Value::Object(level)).map_err(|_| invalid()))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    Check,
    Uncheck,
    Toggle,
    Select,
    Deselect,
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
    #[serde(default, deserialize_with = "ancestors")]
    ancestors: Option<Vec<Ancestor>>,
    pub value: Option<String>,
    pub action: Option<Action>,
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
        let args: Self = serde_json::from_str(raw).map_err(|error| {
            if error.to_string().starts_with(BAD_PATH) {
                BAD_PATH
            } else {
                BAD_ARGS
            }
        })?;
        if args.window_id.is_empty()
            || args.value.is_some() != (tool == "set_control_value")
            || args.action.is_some() != (tool == "set_control_state")
            || args
                .value
                .as_ref()
                .is_some_and(|s| s.contains('\0') || s.chars().count() > MAX_TEXT)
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
            if args.ancestors.is_some() || fields.iter().any(|s| !s.is_empty()) {
                return Err(BAD_ARGS.into());
            }
        } else if args.name.trim().is_empty() && args.automation_id.trim().is_empty() {
            return Err("请填写控件 ID 或控件名称。".into());
        }
        Ok(args)
    }

    pub fn scoped(&self) -> bool {
        self.ancestors.is_some()
    }

    pub fn matches(&self, item: &Identity, path: &[Identity]) -> bool {
        [
            (&self.name, &item.name),
            (&self.automation_id, &item.automation_id),
            (&self.control_type, &item.control_type),
            (&self.parent_id, &item.parent_id),
            (&self.parent_name, &item.parent_name),
        ]
        .iter()
        .all(|(expected, actual)| expected.is_empty() || expected == actual)
            && self.ancestors.as_ref().is_none_or(|levels| {
                levels.len() == path.len()
                    && levels.iter().zip(path).all(|(level, actual)| {
                        (level.name.is_empty() || level.name == actual.name)
                            && (level.automation_id.is_empty()
                                || level.automation_id == actual.automation_id)
                            && (level.control_type.is_empty()
                                || level.control_type == actual.control_type)
                    })
            })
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
        assert!(args.matches(&button, &[]));
        button.parent_id = "a".into();
        assert!(!args.matches(&button, &[]));
        button.parent_id = "A".into();
        button.name = "另存为".into();
        assert!(!args.matches(&button, &[]));
        for raw in [
            r#"{"window_id":"x","control_type":"Button"}"#,
            r#"{"window_id":"x","name":" "}"#,
            r#"{"window_id":"x","name":"保存","x":5}"#,
        ] {
            assert!(Args::parse("invoke_control", raw).is_err());
        }
    }

    #[test]
    fn full_paths_distinguish_grandparents_and_keep_anonymous_levels() {
        let raw = r#"{"window_id":"x","name":"保存","parent_id":"bar","ancestors":[{"name":"订单"},{"control_type":"Pane"},{"automation_id":"bar"}]}"#;
        let flat = Args::parse(
            "invoke_control",
            r#"{"window_id":"x","name":"保存","parent_id":"bar"}"#,
        )
        .unwrap();
        let button = Identity {
            name: "保存".into(),
            parent_id: "bar".into(),
            ..Default::default()
        };
        let mut path = [
            Identity {
                name: "订单".into(),
                ..Default::default()
            },
            Identity {
                control_type: "Pane".into(),
                ..Default::default()
            },
            Identity {
                automation_id: "bar".into(),
                ..Default::default()
            },
        ];
        let scoped = Args::parse("invoke_control", raw).unwrap();
        assert!(scoped.matches(&button, &path));
        assert!(!scoped.matches(&button, &path[1..]));
        path[0].name = "客户".into();
        assert!(!scoped.matches(&button, &path));
        assert!(flat.matches(&button, &path));
        let direct = Args::parse(
            "find_control",
            r#"{"window_id":"x","name":"保存","ancestors":[]}"#,
        )
        .unwrap();
        assert!(direct.matches(&button, &[]));
        assert!(!direct.matches(&button, &path));
    }

    #[test]
    fn invalid_or_empty_constraints_cannot_broaden_a_path() {
        for levels in [
            Value::Null,
            json!({}),
            json!([{}]),
            json!([["id", "name", "type"]]),
            json!([{"name":" "}]),
            json!([{"name":"x","automation_id":null}]),
            json!([{"parent_name":"form"}]),
            json!([{"control_type":"Pane","unexpected":1}]),
            json!([{"name":"x".repeat(MAX_FIELD+1)}]),
            json!(vec![json!({"name":"x"}); DEPTH]),
        ] {
            let raw = json!({"window_id":"x","name":"save","ancestors":levels}).to_string();
            assert_eq!(
                Args::parse("invoke_control", &raw).err().as_deref(),
                Some(BAD_PATH),
                "{raw}"
            );
        }
        assert!(Args::parse("list_controls", r#"{"window_id":"x","ancestors":[]}"#).is_err());
        for spec in catalog() {
            let included = !matches!(
                spec["name"].as_str(),
                Some("list_controls" | "list_windows")
            );
            assert_eq!(
                spec["parameters"]["properties"]["ancestors"]["type"] == "array",
                included
            );
        }
    }

    #[test]
    fn state_and_read_tools_require_selectors_and_separate_permissions() {
        let specs = catalog();
        let macros: Value = serde_json::from_str(include_str!("../workbench.json")).unwrap();
        for name in ["read_control", "set_control_state"] {
            let spec = specs.iter().find(|s| s["name"] == name).unwrap();
            assert_eq!(
                macros["toolMetadata"]["local.rmt.actions.v1"][format!("uia/{name}")]["macro"],
                true
            );
            assert!(Args::parse(name, r#"{"window_id":"x"}"#).is_err());
            assert!(Args::parse(name, r#"{"window_id":"x","name":"a","value":"b"}"#).is_err());
            let raw = r#"{"window_id":"x","name":"a"}"#;
            assert_eq!(Args::parse(name, raw).is_ok(), name == "read_control");
            if name == "set_control_state" {
                for action in spec["parameters"]["properties"]["action"]["enum"]
                    .as_array()
                    .unwrap()
                {
                    let raw = json!({"window_id":"x","name":"a","action":action}).to_string();
                    assert!(Args::parse(name, &raw).is_ok());
                    assert!(Args::parse("read_control", &raw).is_err());
                    assert!(Args::parse("find_control", &raw).is_err());
                }
            }
        }
        assert!(
            Args::parse(
                "set_control_state",
                r#"{"window_id":"x","name":"a","action":"invoke"}"#
            )
            .is_err()
        );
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
