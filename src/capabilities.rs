//! The caller's identity comes from the live mount, never from the request.
use crate::{
    Result,
    config::{EXT_STORAGE_LIMIT, MESSAGE_LIMIT, PERMISSIONS},
    storage,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

pub(crate) fn declared(manifest: &Value) -> Result<Vec<String>> {
    let Some(value) = manifest.get("permissions") else {
        return Ok(vec![]);
    };
    let list: Vec<String> =
        serde_json::from_value(value.clone()).map_err(|_| "permissionInvalid")?;
    if list
        .iter()
        .enumerate()
        .any(|(i, k)| !PERMISSIONS.contains(&k.as_str()) || list[..i].contains(k))
    {
        return Err("permissionInvalid".into());
    }
    Ok(list)
}

pub(crate) fn validate(manifest: &Value, grants: &[String]) -> Result<()> {
    let allowed = declared(manifest)?;
    if grants
        .iter()
        .enumerate()
        .any(|(i, k)| !allowed.contains(k) || grants[..i].contains(k))
    {
        return Err("permissionDenied".into());
    }
    Ok(())
}

// The supervisor serializes this package’s storage on its own blocking lane.
pub(crate) fn invoke(root: &Path, id: &str, grants: &[String], request: Value) -> Result<Value> {
    let op = request["op"].as_str().ok_or("invalid")?;
    let permission = match op {
        "platform.info" => "platform.info",
        "storage.get" | "storage.set" | "storage.remove" => "storage.private",
        _ => return Err("permissionDenied".into()),
    };
    if !grants.iter().any(|g| g == permission) {
        return Err("permissionDenied".into());
    }
    if op == "platform.info" {
        return Ok(json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH}));
    }
    let key = request["key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .ok_or("invalid")?;
    let dir = root.join("extension-data");
    if !dir.try_exists()? {
        fs::create_dir(&dir)?
    }
    if !fs::symlink_metadata(&dir)?.is_dir() || dunce::canonicalize(&dir)? != dir {
        return Err("denied".into());
    }
    let path = dir.join(format!("{}.json", storage::revision(id.as_bytes())));
    let mut values: BTreeMap<String, Value> = if path.try_exists()? {
        serde_json::from_slice(&storage::read(&path, EXT_STORAGE_LIMIT)?)
            .map_err(|_| "invalidState")?
    } else {
        BTreeMap::new()
    };
    match op {
        "storage.get" => return Ok(values.remove(key).unwrap_or(Value::Null)),
        "storage.set" => {
            let value = request.get("value").ok_or("invalid")?;
            if serde_json::to_vec(&json!({"value":value}))
                .map_err(|_| "invalid")?
                .len()
                > MESSAGE_LIMIT
            {
                return Err("stateTooLarge".into());
            }
            values.insert(key.to_owned(), value.clone());
        }
        _ => {
            if values.remove(key).is_none() {
                return Ok(Value::Null);
            }
        }
    }
    let bytes = serde_json::to_vec(&values).map_err(|_| "invalid")?;
    if bytes.len() > EXT_STORAGE_LIMIT {
        return Err("stateTooLarge".into());
    }
    storage::write(&path, &bytes)?;
    Ok(Value::Null)
}
