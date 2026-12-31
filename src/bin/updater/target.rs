//! 仅解释已经整包验签的发行清单。清单自身由外层签名覆盖。
use super::{BAD, CORE, Inventory, Result};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Distribution {
    schema: u32,
    shell: serde_json::Value,
    files: Vec<File>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: String,
    owner: String,
    sha256: String,
}

pub(super) fn document(path: &str) -> bool {
    matches!(
        path,
        "README.md"
            | "packs/README.md"
            | "docs/工作台架构.md"
            | "docs/宏设计.md"
            | "docs/插件开发.md"
            | "docs/版本交付.md"
            | "docs/在线分发.md"
    )
}

fn valid_id(id: &str) -> bool {
    let upper = id.to_ascii_uppercase();
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(upper.len() == 4
            && upper.as_bytes()[3].is_ascii_digit()
            && (upper.starts_with("COM") || upper.starts_with("LPT")))
}

pub(super) fn declared(value: serde_json::Value) -> Result<Inventory> {
    let doc: Distribution = serde_json::from_value(value)?;
    if doc.schema != 1 || doc.files.len() > 255 {
        return Err(BAD.into());
    }
    let mut files = Inventory::new();
    let mut groups = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for File {
        path,
        owner,
        sha256,
    } in doc.files
    {
        let valid = if CORE.contains(&path.as_str()) {
            owner == "host" && path != "rmt-version.json"
        } else if document(&path) {
            owner == "docs"
        } else if let Some(id) = owner.strip_prefix("plugin/").filter(|id| valid_id(id)) {
            groups.insert(id.to_owned());
            path == format!("plugins/{id}.zip")
                || path == format!("plugins/{id}/plugin.json")
                || path == format!("plugins/{id}/mcp.json")
                || path == format!("plugins/{id}/bin/{id}.exe")
        } else {
            false
        };
        if !valid
            || !seen.insert(path.to_ascii_lowercase())
            || sha256.len() != 64
            || !sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(BAD.into());
        }
        files.insert(path, sha256);
    }
    let mut ids = BTreeSet::new();
    for id in groups {
        let base = format!("plugins/{id}");
        let zip = files.contains_key(&format!("{base}.zip"));
        let manifest = files.contains_key(&format!("{base}/plugin.json"));
        let exe = files.contains_key(&format!("{base}/bin/{id}.exe"));
        if !ids.insert(id.to_ascii_lowercase())
            || zip == manifest
            || manifest != exe
            || zip && files.contains_key(&format!("{base}/mcp.json"))
        {
            return Err(BAD.into());
        }
    }
    if !doc.shell.is_null() {
        let shell = doc.shell.as_str().ok_or(BAD)?;
        if !valid_id(shell) || !files.contains_key(&format!("plugins/{shell}.zip")) {
            return Err(BAD.into());
        }
    }
    if CORE
        .iter()
        .any(|&name| name != "rmt-version.json" && !files.contains_key(name))
    {
        return Err(BAD.into());
    }
    Ok(files)
}
