//! Validation is independent of any window and never executes a package.
use crate::{Result, capabilities, config::*};
use semver::{Version, VersionReq};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub type Files = BTreeMap<String, Vec<u8>>;
pub fn id_ok(id: &str) -> bool {
    id.contains('.')
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && id.split('.').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}
pub fn path_ok(path: &str) -> bool {
    path.split('/').all(|s| {
        let stem = s.split('.').next().unwrap_or("").to_ascii_lowercase();
        !stem.is_empty()
            && !s.ends_with('.')
            && !matches!(stem.as_str(), "aux" | "con" | "nul" | "prn")
            && !(stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.as_bytes()[3].is_ascii_digit())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    })
}
pub fn target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}
pub fn items<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
pub fn string<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "packageInvalid".into())
}
fn ensure(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err("packageInvalid".into())
    }
}
fn version(s: &str) -> Result<Version> {
    let v = Version::parse(s).map_err(|_| "packageInvalid")?;
    ensure(v.pre.is_empty() && v.build.is_empty())?;
    Ok(v)
}
fn range(s: &str) -> Result<VersionReq> {
    version(s.strip_prefix('^').unwrap_or(s))?;
    VersionReq::parse(&if s.starts_with('^') {
        s.into()
    } else {
        format!("={s}")
    })
    .map_err(|_| "packageInvalid".into())
}
pub fn compatible(v: &Value, req: &Value) -> bool {
    let (Some(v), Some(req)) = (v.as_str(), req.as_str()) else {
        return false;
    };
    version(v).is_ok_and(|v| range(req).is_ok_and(|r| r.matches(&v)))
}
fn file_json(files: &Files, path: &str) -> Result<Value> {
    let data = files.get(path).ok_or("packageInvalid")?;
    ensure(data.len() <= MANIFEST_LIMIT)?;
    serde_json::from_slice(data).map_err(|_| "packageInvalid".into())
}
pub fn validate(mut m: Value, files: &Files) -> Result<Value> {
    if m["protocol"] != EXTENSION_PROTOCOL {
        return Err("packageProtocol".into());
    }
    let id = string(&m, "id")?.to_owned();
    ensure(id_ok(&id) && m.get("main").is_none())?;
    version(string(&m, "version")?)?;
    if let Some(v) = m.get("snapshotVersion") {
        ensure(v.as_u64().is_some_and(|n| n > 0 && n <= u32::MAX as u64))?
    }
    range(string(&m, "hostApi")?)?;
    let permissions = capabilities::declared(&m)?;
    let native = m.get("runtime").is_some();
    if native {
        let entries = m["runtime"]["entries"]
            .as_object()
            .ok_or("packageInvalid")?;
        ensure(!entries.is_empty())?;
        for (target, path) in entries {
            let path = path.as_str().ok_or("packageInvalid")?;
            ensure(
                path.starts_with("bin/")
                    && files.get(path).is_some_and(|bytes| !bytes.is_empty())
                    && (!target.starts_with("windows-") || path.ends_with(".exe")),
            )?;
        }
    } else {
        ensure(permissions.is_empty())?
    }
    let mut texts = json!({});
    for lang in ["zh-CN", "en"] {
        let dict = file_json(files, &format!("i18n/{lang}.json"))?;
        for (key, text) in dict.as_object().ok_or("packageInvalid")? {
            ensure(!key.is_empty() && text.as_str().is_some_and(|s| !s.trim().is_empty()))?;
            texts[key][lang] = text.clone();
        }
    }
    ensure(
        texts
            .as_object()
            .unwrap()
            .values()
            .all(|d| d["en"].is_string() && d["zh-CN"].is_string()),
    )?;
    let title = |def: &Value| -> Result<Value> {
        let t = &texts[string(def, "titleKey")?];
        ensure(t.is_object())?;
        Ok(t.clone())
    };
    m["title"] = title(&m)?;
    if let Some(icon) = m.get("icon") {
        ensure(files.contains_key(icon.as_str().ok_or("packageInvalid")?))?
    }
    let mut ids = HashSet::new();
    for kind in [
        "commands",
        "settings",
        "views",
        "pages",
        "provides",
        "extensionPoints",
        "requires",
        "uses",
        "contributes",
    ] {
        let Some(list) = m.get_mut(kind) else {
            continue;
        };
        let mut refs = HashSet::new();
        for def in list.as_array_mut().ok_or("packageInvalid")? {
            if kind == "contributes" {
                ensure(id_ok(string(def, "point")?) && def["items"].is_array())?;
                range(string(def, "range")?)?;
                for item in items(def, "items") {
                    let key = string(item, "id")?;
                    ensure(
                        id_ok(key)
                            && key.starts_with(&format!("{id}."))
                            && ids.insert(key.to_owned()),
                    )?;
                    if item.get("titleKey").is_some() {
                        title(item)?;
                    }
                }
                continue;
            }
            let key = string(def, "id")?.to_owned();
            ensure(id_ok(&key))?;
            if matches!(kind, "requires" | "uses") {
                range(string(def, "range")?)?;
                ensure(refs.insert(key))?;
                continue;
            }
            ensure(key.starts_with(&format!("{id}.")) && ids.insert(key))?;
            if matches!(kind, "extensionPoints" | "provides") {
                version(string(def, "version")?)?;
                if kind == "extensionPoints" {
                    let schema = file_json(files, string(def, "schema")?)?;
                    check_schema(&schema, 0)?;
                    def["contract"] = schema;
                } else {
                    ensure(native)?
                }
                continue;
            }
            def["title"] = title(def)?;
            if kind != "settings" {
                ensure(
                    def.get("actions").is_none_or(Value::is_array)
                    && def.get("key").is_none_or(Value::is_string)
                    && def.get("hidden").is_none_or(Value::is_boolean)
                    && def
                            .get("container")
                            .is_none_or(|v| v.as_str().is_some_and(id_ok))
                        && def.get("menu").is_none_or(|v| {
                            matches!(v.as_str(), Some("view" | "page" | "workbench"))
                        })
                        && def.get("keyScope").is_none_or(|v| {
                            matches!(v.as_str(), Some("main" | "aux" | "bottom" | "page"))
                        }),
                )?;
                if let Some(glyph) = def.get("glyph") {
                    let icons: Value =
                        serde_json::from_str(include_str!("../resources/icons.json"))
                            .map_err(|_| "invalid")?;
                    ensure(icons.get(glyph.as_str().ok_or("packageInvalid")?).is_some())?;
                }
                if kind == "commands" {
                    ensure(
                        !(def["hidden"] == true
                            && def["key"].as_str().is_some_and(|key| !key.is_empty())),
                    )?;
                }
            }
            match kind {
                "commands" => ensure(native)?,
                "settings" => match string(def, "kind")? {
                    "boolean" => ensure(def["default"].is_boolean())?,
                    "integer" => {
                        let num = |k: &str| {
                            def[k]
                                .as_i64()
                                .filter(|n| n.unsigned_abs() < (1 << 53))
                                .ok_or("packageInvalid")
                        };
                        ensure(num("min")? <= num("default")? && num("default")? <= num("max")?)?
                    }
                    "enum" => {
                        let mut labels = json!({});
                        ensure(items(def, "values").contains(&def["default"]))?;
                        for v in items(def, "values") {
                            let key = v.as_str().ok_or("packageInvalid")?;
                            let t = &texts[string(&def["labelKeys"], key)?];
                            ensure(t.is_object() && labels.get(key).is_none())?;
                            labels[key] = t.clone()
                        }
                        def["labels"] = labels;
                    }
                    _ => return Err("packageInvalid".into()),
                },
                _ => {
                    def["zone"] = match def["region"].as_str().unwrap_or("left") {
                        "left" => json!("main"),
                        "right" => json!("aux"),
                        "bottom" => json!("bottom"),
                        _ => return Err("packageInvalid".into()),
                    };
                    ensure(
                        def.get("backend").is_none_or(Value::is_boolean)
                            && (native || def["backend"] != true),
                    )?;
                    if let Some(ui) = def.get("ui") {
                        ensure(def.get("optional").is_none_or(Value::is_boolean))?;
                        let path = ui.as_str().ok_or("packageInvalid")?;
                        ensure(
                            path.starts_with("ui/")
                                && path.ends_with(".html")
                                && files.contains_key(path)
                                && def.get("content").is_none(),
                        )?;
                    } else {
                        ensure(def["content"].is_array())?;
                        for c in items(def, "content") {
                            title(c)?;
                            ensure(matches!(
                                string(c, "kind")?,
                                "text" | "button" | "list" | "field" | "empty"
                            ))?;
                            if c["kind"] == "list" {
                                for key in c["items"].as_array().ok_or("packageInvalid")? {
                                    ensure(
                                        texts[key.as_str().ok_or("packageInvalid")?].is_object(),
                                    )?
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let owns = |kind: &str, v: &Value| items(&m, kind).iter().any(|d| d["id"] == *v);
    for view in items(&m, "pages").iter().chain(items(&m, "views")) {
        for action in items(view, "actions") {
            ensure(owns("commands", action))?
        }
        for c in items(view, "content") {
            if c["kind"] == "button" {
                ensure(owns("commands", &c["command"]))?
            }
            if c["kind"] == "field" {
                ensure(owns("settings", &c["setting"]))?
            }
        }
    }
    for batch in items(&m, "contributes") {
        for item in items(batch, "items") {
            if item.get("command").is_some() {
                ensure(owns("commands", &item["command"]))?
            }
        }
    }
    m["texts"] = texts;
    ensure(serde_json::to_vec(&m).unwrap().len() <= MANIFEST_LIMIT)?;
    Ok(m)
}

// A deliberately bounded, documented subset of JSON Schema. Reject unknown keywords.
fn check_schema(s: &Value, depth: usize) -> Result<()> {
    ensure(
        depth < MAX_DEPTH_LIMIT
            && s.as_object().is_some_and(|o| {
                o.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "type"
                            | "properties"
                            | "required"
                            | "items"
                            | "enum"
                            | "additionalProperties"
                    )
                })
            }),
    )?;
    ensure(matches!(
        string(s, "type")?,
        "object" | "string" | "array" | "number" | "integer" | "boolean" | "null"
    ))?;
    if let Some(props) = s.get("properties") {
        for p in props.as_object().ok_or("packageInvalid")?.values() {
            check_schema(p, depth + 1)?
        }
    }
    if let Some(sub) = s.get("items") {
        check_schema(sub, depth + 1)?
    }
    ensure(
        s.get("required")
            .is_none_or(|v| v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
            && s.get("enum").is_none_or(Value::is_array)
            && s.get("additionalProperties").is_none_or(Value::is_boolean),
    )
}
pub fn conforms(v: &Value, s: &Value) -> bool {
    if s.get("enum").is_some() && !items(s, "enum").contains(v) {
        return false;
    }
    match s["type"].as_str().unwrap_or("") {
        "object" => v.as_object().is_some_and(|o| {
            items(s, "required")
                .iter()
                .all(|k| o.contains_key(k.as_str().unwrap_or("")))
                && o.iter().all(|(k, val)| {
                    s["properties"]
                        .get(k)
                        .map_or(s["additionalProperties"] != false, |p| conforms(val, p))
                })
        }),
        "array" => v.as_array().is_some_and(|a| {
            s.get("items")
                .is_none_or(|sub| a.iter().all(|e| conforms(e, sub)))
        }),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_u64() || v.is_i64(),
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(command: Value) -> Result<Value> {
        let manifest = json!({
            "protocol": 2,
            "hostApi": "^1.0.0",
            "id": "test.sample",
            "version": "1.0.0",
            "titleKey": "title",
            "runtime": {"entries": {"test-x86_64": "bin/run"}},
            "commands": [command]
        });
        let mut files = Files::new();
        files.insert("bin/run".into(), vec![1]);
        files.insert(
            "i18n/zh-CN.json".into(),
            r#"{"title":"测试","run":"运行"}"#.as_bytes().to_vec(),
        );
        files.insert(
            "i18n/en.json".into(),
            r#"{"title":"Test","run":"Run"}"#.as_bytes().to_vec(),
        );
        validate(manifest, &files)
    }

    #[test]
    fn hidden_commands_cannot_declare_shortcuts() {
        let invalid = package(json!({
            "id": "test.sample.hidden",
            "titleKey": "run",
            "hidden": true,
            "key": "Ctrl+Alt+T"
        }));
        assert_eq!(invalid.unwrap_err().code, "packageInvalid");
        let valid = package(json!({
            "id": "test.sample.hidden",
            "titleKey": "run",
            "hidden": true
        }));
        assert!(valid.is_ok());
    }
}
