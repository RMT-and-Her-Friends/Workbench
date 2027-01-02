use crate::expression::{Numbers, condition, number};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub id: String,
    pub kind: String,
    pub initial: Value,
    pub persistent: bool,
    pub parameter: bool,
    pub output: bool,
}

pub type Values = BTreeMap<String, Value>;
#[derive(Debug, Clone, Default)]
pub struct Vars {
    pub defs: BTreeMap<String, Definition>,
    pub values: Values,
    pub numbers: Numbers,
}

fn literal(kind: &str, raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    match kind {
        "number" => trimmed
            .parse::<i64>()
            .map(|v| json!(v))
            .map_err(|_| "应为整数".into()),
        "text" => Ok(json!(raw)),
        "boolean" => match trimmed {
            "true" | "真" => Ok(json!(true)),
            "false" | "假" => Ok(json!(false)),
            _ => Err("应为 true 或 false".into()),
        },
        "point" | "region" => {
            let coords = trimmed
                .split([',', '，'])
                .map(|n| n.trim().parse::<i32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "坐标应为逗号分隔的整数")?;
            match (kind, coords.as_slice()) {
                ("point", [x, y]) => Ok(json!({"x":x,"y":y})),
                ("region", [x, y, w, h]) if *w > 0 && *h > 0 => {
                    Ok(json!({"x":x,"y":y,"width":w,"height":h}))
                }
                _ => Err("坐标需要 x,y，区域需要 x,y,宽,高，宽高必须为正数".into()),
            }
        }
        "color"
            if trimmed.len() == 7
                && trimmed.starts_with('#')
                && trimmed[1..].bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok(json!(trimmed.to_ascii_uppercase()))
        }
        "color" => Err("颜色应为 #RRGGBB".into()),
        "image" if trimmed.is_empty() => Ok(Value::Null),
        "image"
            if trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) =>
        {
            Ok(json!(trimmed))
        }
        "image" => Err("需要图片资源标识".into()),
        _ => Err(format!("不支持的变量类型 {kind}")),
    }
}

impl Vars {
    pub fn from_item(item: &Value, globals: &Value) -> Result<Self, String> {
        let mut vars = Self::default();
        for (global, rows) in [(false, &item["variables"]), (true, globals)] {
            let mut ids = HashSet::new();
            for row in rows.as_array().into_iter().flatten() {
                let plain = row["name"].as_str().unwrap_or_default();
                let name = if global {
                    format!("全局.{plain}")
                } else {
                    plain.to_string()
                };
                if plain.is_empty()
                    || matches!(plain, "当前轮次" | "全局")
                    || !plain.chars().all(|c| c.is_alphanumeric() || c == '_')
                    || vars.defs.contains_key(&name)
                {
                    return Err(format!("变量名无效或重复 {name}"));
                }
                let kind = row["type"].as_str().unwrap_or("number");
                let id = row["id"].as_str().unwrap_or(plain);
                if id.is_empty() || !ids.insert(id) {
                    return Err(format!("变量标识为空或重复 {name}"));
                }
                let initial = literal(kind, row["value"].as_str().unwrap_or_default())
                    .map_err(|e| format!("{name} · {e}"))?;
                vars.defs.insert(
                    name.clone(),
                    Definition {
                        id: id.into(),
                        kind: kind.into(),
                        initial: initial.clone(),
                        persistent: global && row["persistent"] == true,
                        parameter: !global && row["parameter"] == true,
                        output: !global && row["output"] == true,
                    },
                );
                vars.set(&name, initial);
            }
        }
        Ok(vars)
    }
    pub fn set(&mut self, name: &str, value: Value) {
        if let Some(n) = value.as_i64() {
            self.numbers.insert(name.into(), n);
        }
        if let Some(b) = value.as_bool() {
            self.numbers.insert(name.into(), i64::from(b));
        }
        if let Some(fields) = value.as_object() {
            for (k, v) in fields {
                if let Some(n) = v.as_i64() {
                    self.numbers.insert(format!("{name}.{k}"), n);
                }
            }
        }
        self.values.insert(name.into(), value);
    }
    pub fn current_round(&mut self, n: Option<i64>) {
        if let Some(n) = n {
            self.set("当前轮次", json!(n))
        } else {
            self.numbers.remove("当前轮次");
            self.values.remove("当前轮次");
        }
    }
    pub fn definition(&self, name: &str) -> Result<&Definition, String> {
        self.defs
            .get(name)
            .ok_or_else(|| format!("缺少变量 {name}"))
    }
    pub fn validate_source(&self, kind: &str, source: &str) -> Result<(), String> {
        if source.trim_start().starts_with('=') {
            match kind {
                "number" if crate::expression::defer_number(source, &self.numbers)? => {
                    return Ok(());
                }
                "boolean" if source.starts_with('=') => {
                    return crate::expression::validate_condition(source, &self.numbers);
                }
                _ => {}
            }
        }
        self.resolve(kind, source).map(drop)
    }
    pub fn resolve(&self, kind: &str, source: &str) -> Result<Value, String> {
        if let Some(name) = source.strip_prefix('$') {
            if let Some(def) = self.defs.get(name) {
                if def.kind != kind {
                    return Err(format!("变量 {name} 的类型与参数不相容"));
                }
                return Ok(self.values[name].clone());
            }
            if kind != "number" || !self.numbers.contains_key(name) {
                return Err(format!("找不到变量 {name}"));
            }
        }
        match kind {
            "number" => number(source, &self.numbers).map(|v| json!(v)),
            "boolean" if source.starts_with('=') => {
                condition(source, &self.numbers).map(|v| json!(v))
            }
            "text" if source.starts_with("\\$") => Ok(json!(&source[1..])),
            _ => literal(kind, source),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kinds_are_not_interchangeable() {
        let vars = Vars::from_item(
            &json!({"variables":[
                {"name":"描述","type":"text","value":"42"},
                {"name":"通过","type":"boolean","value":"真"},
                {"name":"位置","type":"point","value":"-20,5"},
                {"name":"范围","type":"region","value":"0,0,30,40"},
                {"name":"颜色","type":"color","value":"#0aBCde"},
                {"name":"图","type":"image","value":"asset-1"},
                {"name":"次数","value":"2"}
            ]}),
            &Value::Null,
        )
        .unwrap();
        assert_eq!(
            vars.resolve("number", "=$范围.width + $位置.x * $次数")
                .unwrap(),
            -10
        );
        assert_eq!(vars.resolve("boolean", "=$次数 > 1").unwrap(), true);
        assert_eq!(vars.resolve("color", "$颜色").unwrap(), "#0ABCDE");
        assert!(vars.resolve("number", "$描述").is_err());
        assert!(vars.resolve("region", "0,0,0,1").is_err());
        assert!(vars.resolve("image", "$颜色").is_err());
    }
}
