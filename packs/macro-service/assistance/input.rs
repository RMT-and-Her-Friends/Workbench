//! Verify the projection the user inspected. Never forward a larger envelope
//! and never repair a malformed projection by silently dropping fields.
use super::*;
use base64::prelude::*;
use std::sync::atomic::AtomicBool;

pub(super) fn safe_data(value: &Value, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    match value {
        Value::Array(a) => a.iter().all(|v| safe_data(v, depth + 1)),
        Value::Object(o) => o
            .iter()
            .all(|(key, v)| safe_key(key) && safe_data(v, depth + 1)),
        Value::Number(n) => n.as_f64().is_some_and(|n| {
            n.is_finite() && (n.fract() != 0.0 || n.abs() <= 9_007_199_254_740_991.0)
        }),
        _ => true,
    }
}

pub(super) fn safe_key(s: &str) -> bool {
    !matches!(s, "constructor" | "prototype" | "__proto__")
}

fn array<'a>(v: &'a Value, key: &str) -> Result<&'a [Value], String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|v| v.as_slice())
        .ok_or_else(|| INVALID.into())
}
fn opt(v: &Value, k: &str, test: fn(&Value) -> bool) -> bool {
    v.get(k).is_none_or(test)
}
fn strings(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
}

// Re-encode visible samples. A valid PNG signature alone would allow an
// attachment to carry unreviewed file metadata or transparent pixels.
fn clean_png(value: &mut Value, stop: &AtomicBool) -> Result<(), String> {
    const PREFIX: &str = "data:image/png;base64,";
    let png = value
        .as_str()
        .and_then(|s| s.strip_prefix(PREFIX))
        .filter(|s| s.len() <= 4 * 1024 * 1024)
        .and_then(|s| BASE64_STANDARD.decode(s).ok())
        .filter(|png| png.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82"))
        .ok_or(INVALID)?;
    let pixels = rmt_image::decode_png(&png, stop)?;
    let clean = pixels.clean_png(stop)?;
    *value = Value::String(format!("{PREFIX}{}", BASE64_STANDARD.encode(clean)));
    Ok(())
}

impl Review {
    #[cfg(test)]
    pub(super) fn new(
        purpose: Purpose,
        context: Value,
        images: Vec<Value>,
    ) -> Result<Self, String> {
        Self::read(purpose, context, images, &AtomicBool::new(false))
    }

    pub(super) fn read(
        purpose: Purpose,
        context: Value,
        images: Vec<Value>,
        stop: &AtomicBool,
    ) -> Result<Self, String> {
        let limit = match purpose {
            Purpose::Edit => 192,
            Purpose::Repair => 256,
            Purpose::Organize => 6144,
        };
        require(
            context.to_string().len() <= limit * 1024 && safe_data(&context, 0),
            INVALID,
        )?;
        let mut review = Self {
            purpose,
            context,
            images,
            ranges: BTreeMap::new(),
            events: Vec::new(),
        };
        match purpose {
            Purpose::Edit => review.editor()?,
            Purpose::Organize => review.recording(stop)?,
            Purpose::Repair => review.locator(stop)?,
        }
        Ok(review)
    }

    fn recording(&mut self, stop: &AtomicBool) -> Result<(), String> {
        let ctx = &self.context;
        let events = array(ctx, "events")?;
        require(
            fields(ctx, &["events", "candidates"]) && !events.is_empty(),
            INVALID,
        )?;
        let mut last = 0;
        let mut present = HashSet::new();
        for event in events {
            let index = event["index"].as_u64().ok_or(INVALID)?;
            require(
                index > last
                    && fields(
                        event,
                        &[
                            "index", "action", "source", "gapMs", "window", "detail", "control",
                        ],
                    )
                    && nonempty(&event["action"], 512)
                    && nonempty(&event["source"], 128)
                    && event["gapMs"].is_u64()
                    && ["window", "detail", "control"]
                        .iter()
                        .all(|k| opt(event, k, Value::is_string)),
                INVALID,
            )?;
            last = index;
            present.insert(index);
            self.events.push(index);
        }
        for item in array(ctx, "candidates")? {
            let id = item["id"].as_str().ok_or(INVALID)?;
            let start = item["start"].as_u64().ok_or(INVALID)?;
            let end = item["end"].as_u64().ok_or(INVALID)?;
            require(
                fields(item, &["id", "kind", "title", "start", "end"])
                    && nonempty(&item["id"], 256)
                    && nonempty(&item["kind"], 128)
                    && nonempty(&item["title"], 1024)
                    && start <= end
                    && self.events.binary_search(&start).is_ok_and(|position| {
                        // A rewrite may never bridge an event omitted by the user.
                        usize::try_from(end - start)
                            .ok()
                            .and_then(|n| position.checked_add(n))
                            .and_then(|last| self.events.get(last))
                            == Some(&end)
                    })
                    && self.ranges.insert(id.into(), (start, end)).is_none(),
                INVALID,
            )?;
        }
        let mut size = 0;
        let mut normalized = 0;
        for frame in &mut self.images {
            size += frame["image"].as_str().ok_or(INVALID)?.len();
            require(
                size <= 3 * 1024 * 1024
                    && fields(frame, &["index", "image"])
                    && present.remove(&frame["index"].as_u64().ok_or(INVALID)?),
                INVALID,
            )?;
            clean_png(&mut frame["image"], stop)?;
            normalized += frame["image"].as_str().ok_or(INVALID)?.len();
            require(normalized <= 3 * 1024 * 1024, INVALID)?;
        }
        Ok(())
    }

    fn locator(&mut self, stop: &AtomicBool) -> Result<(), String> {
        let ctx = &self.context;
        let methods = array(ctx, "methods")?;
        require(
            fields(ctx, &["scope", "error", "methods", "candidates"])
                && matches!(
                    ctx["scope"].as_str(),
                    Some("desktop" | "window" | "foreground")
                )
                && nonempty(&ctx["error"], 256 * 1024)
                && !methods.is_empty()
                && methods.iter().all(|m| {
                    fields(m, &["type", "label"])
                        && nonempty(&m["type"], 128)
                        && opt(m, "label", Value::is_string)
                })
                && self.images.len() <= 1,
            INVALID,
        )?;
        if let Some(image) = self.images.first_mut() {
            clean_png(image, stop)?;
        }
        for item in array(ctx, "candidates")? {
            let id = item["id"].as_str().ok_or(INVALID)?;
            require(
                fields(item, &["id", "title"])
                    && nonempty(&item["id"], 256)
                    && nonempty(&item["title"], 4096)
                    && self.ranges.insert(id.into(), (0, 0)).is_none(),
                INVALID,
            )?;
        }
        Ok(())
    }

    fn editor(&self) -> Result<(), String> {
        let ctx = &self.context;
        let steps = array(ctx, "steps")?;
        let catalog = array(ctx, "catalog")?;
        let mode = ctx["mode"].as_str().ok_or(INVALID)?;
        let instruction = ctx["instruction"].as_str().ok_or(INVALID)?;
        require(
            fields(
                ctx,
                &[
                    "mode",
                    "instruction",
                    "steps",
                    "catalog",
                    "relations",
                    "failure",
                ],
            ) && self.images.is_empty()
                && steps.len() <= 512
                && catalog.len() <= 512
                && instruction.chars().count() <= 4000
                && (mode == "inspect") == ctx.get("relations").is_some()
                && (mode == "diagnose") == ctx.get("failure").is_some(),
            INVALID,
        )?;
        match mode {
            "draft" => require(steps.is_empty() && !instruction.trim().is_empty(), INVALID)?,
            "edit" => require(
                (1..=64).contains(&steps.len()) && !instruction.trim().is_empty(),
                INVALID,
            )?,
            "diagnose" => require(catalog.is_empty() && ctx["failure"].is_string(), INVALID)?,
            "inspect" => {
                require(catalog.is_empty(), INVALID)?;
                relations(&ctx["relations"])?;
            }
            _ => return Err(INVALID.into()),
        }
        let mut actions = HashSet::new();
        for spec in catalog {
            let action = spec["action"].as_str().ok_or(INVALID)?;
            require(
                fields(
                    spec,
                    &[
                        "action", "title", "fields", "required", "results", "branches", "itemAs",
                    ],
                ) && action.split('/').count() == 3
                    && action.split('/').all(|s| !s.is_empty())
                    && actions.insert(action)
                    && opt(spec, "title", Value::is_string)
                    && strings(&spec["results"])
                    && opt(spec, "required", strings)
                    && opt(spec, "branches", strings)
                    && opt(spec, "itemAs", Value::is_string)
                    && spec["fields"].as_object().is_some_and(|args| {
                        args.values().all(|def| {
                            fields(
                                def,
                                &["type", "title", "enum", "minimum", "maximum", "const"],
                            ) && opt(def, "title", Value::is_string)
                                && opt(def, "enum", Value::is_array)
                                && opt(def, "type", |v| v.is_string() || strings(v))
                                && opt(def, "minimum", Value::is_number)
                                && opt(def, "maximum", Value::is_number)
                        })
                    }),
                INVALID,
            )?;
        }
        for (i, step) in steps.iter().enumerate() {
            let action = step["action"].as_str().ok_or(INVALID)?;
            require(
                fields(
                    step,
                    &[
                        "index", "order", "action", "disabled", "op", "saveAs", "args", "value",
                    ],
                ) && step["index"] == i + 1
                    && step["order"].is_string()
                    && !action.is_empty()
                    && opt(step, "disabled", Value::is_boolean)
                    && opt(step, "op", Value::is_string)
                    && opt(step, "saveAs", Value::is_string)
                    && opt(step, "args", Value::is_object)
                    && (mode != "inspect"
                        || (step.get("args").is_none() && step.get("value").is_none()))
                    && (mode == "inspect" || step.get("saveAs").is_none())
                    && (action == "variable" || step.get("op").is_none())
                    && (action.contains('/') || step.get("args").is_none())
                    && (matches!(action, "variable" | "return") || step.get("value").is_none()),
                INVALID,
            )?;
            if mode == "edit" {
                require(
                    actions.contains(action)
                        || action == "return"
                        || action == "variable"
                            && step["op"]
                                .as_str()
                                .is_some_and(|op| !matches!(op, "delete" | "read")),
                    INVALID,
                )?;
            }
        }
        if mode == "edit" {
            require(
                actions
                    .iter()
                    .all(|a| steps.iter().any(|s| s["action"] == *a)),
                INVALID,
            )?;
        }
        Ok(())
    }
}

fn relations(data: &Value) -> Result<(), String> {
    require(fields(data, &["variables", "calls", "callers"]), INVALID)?;
    for var in array(data, "variables")? {
        require(
            fields(var, &["path", "branch", "ambiguous", "uses"])
                && var["path"].is_string()
                && opt(var, "branch", Value::is_string)
                && opt(var, "ambiguous", Value::is_boolean),
            INVALID,
        )?;
        for item in array(var, "uses")? {
            require(
                fields(item, &["order", "kinds", "disabled"])
                    && item["order"].is_string()
                    && strings(&item["kinds"])
                    && opt(item, "disabled", Value::is_boolean),
                INVALID,
            )?;
        }
    }
    for item in array(data, "calls")? {
        require(
            fields(item, &["order", "disabled", "mode", "target"])
                && item["order"].is_string()
                && opt(item, "disabled", Value::is_boolean)
                && item["mode"].is_string()
                && (item["target"].is_null() || item["target"].is_string()),
            INVALID,
        )?;
    }
    for item in array(data, "callers")? {
        require(
            fields(item, &["name", "order", "disabled"])
                && item["name"].is_string()
                && item["order"].is_string()
                && opt(item, "disabled", Value::is_boolean),
            INVALID,
        )?;
    }
    Ok(())
}
