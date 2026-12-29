//! Validate only when preparing a run. A half-edited action can still be
//! saved and reopened, and does not block unrelated macros.
use crate::macro_engine::valid_variable;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::collections::HashSet;

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Text,
    Number,
    Boolean,
    Choice,
    File,
    Window,
    Json,
}

// A JSON default of null is distinct from no default at all.
fn literal<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Deserialize)]
struct Input {
    name: String,
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(default)]
    required: bool,
    #[serde(default, deserialize_with = "literal")]
    default: Option<Value>,
    #[serde(default)]
    options: Vec<String>,
}

#[derive(Deserialize)]
struct Preset {
    name: String,
    args: Map<String, Value>,
}

#[derive(Deserialize)]
pub(crate) struct Definition {
    // Visibility only affects the action library.
    #[serde(rename = "enabled")]
    _enabled: bool,
    #[serde(default, rename = "description")]
    _description: String,
    inputs: Vec<Input>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    presets: Vec<Preset>,
}

impl Input {
    fn check(&self, value: &Value) -> Result<(), String> {
        let nonempty = |s: &str| !s.trim().is_empty();
        let valid = match self.kind {
            Kind::Text => value
                .as_str()
                .is_some_and(|s| !self.required || nonempty(s)),
            Kind::Number => value.is_number(),
            Kind::Boolean => value.is_boolean(),
            Kind::Choice => self.options.iter().any(|option| value == option),
            Kind::File => value.as_str().is_some_and(nonempty),
            Kind::Window => {
                value.as_object().is_some_and(|obj| obj.len() == 1)
                    && super::window::validate(&value["$window"]).is_ok()
            }
            Kind::Json => true,
        };
        if !valid {
            return Err(format!("动作参数「{}」的值或类型无效。", self.name));
        }
        Ok(())
    }

    fn supplied<'a>(&self, args: &'a Map<String, Value>) -> Option<&'a Value> {
        args.get(&self.name)
            .filter(|v| self.kind == Kind::Json || !v.is_null())
    }
}

impl Definition {
    pub fn parse(item: &Value) -> Result<Option<Self>, String> {
        let Some(raw) = item.get("action") else {
            return Ok(None);
        };
        let mut def: Self = serde_json::from_value(raw.clone())
            .map_err(|_| "动作定义无效，请检查参数类型和预设。")?;
        if !def.output.is_empty()
            && def
                .output
                .split('.')
                .any(|key| key.is_empty() || !valid_variable(key))
        {
            return Err("动作返回值的变量路径无效。".into());
        }
        let mut names = HashSet::new();
        for input in &def.inputs {
            let name = &input.name;
            if name.is_empty() || !valid_variable(name) || !names.insert(name) {
                return Err(format!("动作参数名「{name}」无效或重复。"));
            }
            if input.kind == Kind::Choice {
                let mut seen = HashSet::new();
                if input.options.is_empty()
                    || input
                        .options
                        .iter()
                        .any(|s| s.trim().is_empty() || !seen.insert(s))
                {
                    return Err(format!("动作参数「{name}」的选项为空或重复。"));
                }
            }
            if let Some(value) = &input.default {
                input.check(value).map_err(|e| format!("默认值错误。{e}"))?;
            }
        }
        // Presets may be partial. They are never consulted to resolve a
        // live call, which owns an independent snapshot of its arguments.
        let mut presets = HashSet::new();
        for preset in std::mem::take(&mut def.presets) {
            if preset.name.trim().is_empty() || !presets.insert(preset.name.clone()) {
                return Err("动作预设名称为空或重复。".into());
            }
            for input in &def.inputs {
                if let Some(value) = input.supplied(&preset.args) {
                    input
                        .check(value)
                        .map_err(|e| format!("预设「{}」错误。{e}", preset.name))?;
                }
            }
        }
        Ok(Some(def))
    }

    // At preflight a variable can stand for a typed literal. Check it again
    // after the worker has resolved it, before entering the child scope.
    pub fn check(&self, args: &Map<String, Value>, unbound: bool) -> Result<(), String> {
        for input in &self.inputs {
            if let Some(value) = input.supplied(args) {
                if unbound
                    && value
                        .as_object()
                        .is_some_and(|v| v.len() == 1 && v.contains_key("$var"))
                {
                    continue;
                }
                input.check(value)?;
            } else if input.required && input.default.is_none() {
                return Err(format!("请填写必填动作参数「{}」。", input.name));
            }
        }
        Ok(())
    }

    pub fn bind(&self, mut args: Map<String, Value>) -> Result<Map<String, Value>, String> {
        self.check(&args, false)?;
        for input in &self.inputs {
            if input.supplied(&args).is_none() {
                args.insert(
                    input.name.clone(),
                    input.default.clone().unwrap_or(Value::Null),
                );
            }
        }
        Ok(args)
    }
}
