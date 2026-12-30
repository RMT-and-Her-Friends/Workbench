//! Only current action declarations can supply a saved binding. The reviewer
//! sees the public schema projection, never the saved definition or defaults.
use super::*;
use serde_json::Map;

pub(super) fn key(spec: &Value) -> Result<String, String> {
    let part = |field: &str| {
        spec[field]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.replace('%', "%25").replace('/', "%2F"))
            .ok_or(INVALID)
    };
    Ok(format!(
        "{}/{}/{}",
        part("plugin")?,
        part("server")?,
        part("rawName")?
    ))
}

fn describe(spec: &Value) -> Result<Value, String> {
    let schema = &spec["parameters"];
    let mut fields = Map::new();
    let flow = spec["flow"].is_object();
    for (k, rule) in schema["properties"].as_object().into_iter().flatten() {
        if flow && k == "_flow" {
            continue;
        }
        let mut def = json!({});
        for field in ["type", "title", "enum", "minimum", "maximum", "const"] {
            if let Some(val) = rule.get(field) {
                def[field] = val.clone();
            }
        }
        fields.insert(k.into(), def);
    }
    let keys = |v: &Value| {
        v.as_object()
            .into_iter()
            .flat_map(|o| o.keys().cloned())
            .collect::<Vec<String>>()
    };
    let mut row = json!({"action":key(spec)?,"fields":fields,"results":keys(&spec["outputSchema"]["properties"])});
    if let Some(title) = spec.get("title") {
        row["title"] = title.clone();
    }
    if let Some(required) = schema["required"].as_array() {
        row["required"] = json!(
            required
                .iter()
                .filter(|k| !flow || *k != "_flow")
                .collect::<Vec<_>>()
        );
    }
    if flow {
        row["branches"] = json!(keys(&spec["flow"]["branches"]));
        if spec["flow"]["each"].is_object() || spec["flow"]["each"] == true {
            row["itemAs"] = json!("本轮");
        }
    }
    Ok(row)
}

pub(super) struct Catalog(BTreeMap<String, Value>);
impl Catalog {
    pub fn bind(context: &Value, specs: &[Value]) -> Result<Self, String> {
        let catalog = context["catalog"].as_array().ok_or(INVALID)?;
        let mut selected = BTreeMap::new();
        let mut active = BTreeMap::new();
        for spec in specs {
            if spec["blocked"] == true
                || (!spec["flow"].is_object() && !spec["macro"].is_object())
                || spec["macro"]["trigger"]["mode"] == "event"
                || (context["mode"] == "draft"
                    && !spec["flow"]["probe"].is_null()
                    && spec["flow"]["probe"] != false)
            {
                continue;
            }
            let name = key(spec)?;
            active
                .entry(name)
                .and_modify(|v| *v = None)
                .or_insert(Some(spec));
        }
        for description in catalog {
            let name = description["action"].as_str().ok_or(INVALID)?;
            let spec = active.remove(name).flatten().ok_or(INVALID)?;
            require(
                describe(spec)? == *description && nonempty(&spec["macroDefinition"], 1024),
                INVALID,
            )?;
            selected.insert(name.into(), spec.clone());
        }
        Ok(Self(selected))
    }
    pub fn stamp(&self) -> String {
        crate::plugins::digest(&serde_json::to_vec(&self.0).expect("JSON tool descriptors"))
    }
    pub fn get(&self, key: &str) -> Result<&Value, String> {
        self.0.get(key).ok_or_else(|| INVALID.into())
    }
}

// A hidden conditional field cannot be introduced by a provider changing
// the selector. Keep the same initial choices as a manually added step.
fn visible(spec: &Value, k: &str, args: &Map<String, Value>) -> bool {
    let when = &spec["macro"]["fieldWhen"][k];
    let Some(field) = when["field"].as_str() else {
        return true;
    };
    let selector = &spec["parameters"]["properties"][field];
    let Some(allowed) = selector["enum"].as_array() else {
        return true;
    };
    let Some(values) = when["values"].as_array() else {
        return true;
    };
    if field == k {
        return true;
    }
    let mode = args.get(field).unwrap_or(&selector["default"]);
    allowed.contains(mode) && values.contains(mode)
}
pub(super) fn arguments(
    spec: &Value,
    before: Option<&Value>,
    provided: &Value,
) -> Result<Value, String> {
    let schema = &spec["parameters"];
    let mut initial = Map::new();
    let supplied = provided.as_object().ok_or(REJECTED)?;
    let mut args = if let Some(original) = before {
        original.as_object().ok_or(INVALID)?.clone()
    } else {
        for (k, rule) in schema["properties"].as_object().into_iter().flatten() {
            if (k == "window_id"
                && matches!(
                    spec["group"].as_str(),
                    Some("desktop" | "input" | "vision" | "ocr" | "uia")
                ))
                || (k == "_flow" && spec["flow"].is_object())
            {
                continue;
            }
            if let Some(default) = rule.get("const").or_else(|| rule.get("default")) {
                initial.insert(k.clone(), default.clone());
            }
        }
        initial.clone()
    };
    args.extend(supplied.clone());
    for k in spec["macro"]["fieldWhen"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
    {
        if schema["required"]
            .as_array()
            .is_some_and(|a| a.iter().any(|f| f == k))
        {
            continue;
        }
        let active = visible(spec, k, &args);
        if supplied.contains_key(k) {
            require(active, REJECTED)?;
        } else if before.is_none() && (!active || !visible(spec, k, &initial)) {
            args.remove(k);
        }
    }
    crate::macro_engine::check_action_args(spec, &mut args, spec["flow"].is_object())?;
    for (k, value) in &args {
        if value.get("$var").is_some() {
            continue;
        }
        let rule = &schema["properties"][k];
        require(rule.get("const").is_none_or(|c| c == value), REJECTED)?;
        if let Some(v) = value.as_f64() {
            require(
                rule["minimum"].as_f64().is_none_or(|n| v >= n)
                    && rule["maximum"].as_f64().is_none_or(|n| v <= n),
                REJECTED,
            )?;
        }
    }
    let args = Value::Object(args);
    crate::tools::check_argument_size(spec["name"].as_str().ok_or(INVALID)?, &args.to_string())?;
    Ok(args)
}
