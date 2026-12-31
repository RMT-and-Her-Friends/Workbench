//! Workbench plugins share the normal ZIP reader and RMTPLUGIN1 envelope.
//! Only a byte-for-byte match of all shipped files may omit the signature.
use crate::plugins::install::Package as Archive;
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, env, sync::OnceLock};

use super::{HOST, Record, version};
use semver::VersionReq;

pub(super) type Key = [u8; 32];
pub(crate) const MAX_UI: usize = 16 * 1024 * 1024;
pub(super) const UI: &[u8] = b"RMTUI1\n";
pub(crate) const PLUGIN: &[u8] = b"RMTPLUGIN1\n";
const INVALID_KEY: &str =
    "请在可信的工作台程序目录预置有效的官方发布公钥 rmt-release.pub，或使用内置公钥的工作台。";
const FORMAT: &str = "界面包格式无效，请重新获取完整的官方界面包。";
const UNTRUSTED: &str =
    "工作台插件必须使用已签名的 .rmtplugin 包，或与当前程序配套的默认工作台 ZIP。";
const MAX_FILE: usize = 2 * 1024 * 1024;

fn read_key() -> Result<Key, &'static str> {
    let exe = env::current_exe().map_err(|_| INVALID_KEY)?;
    rmt_workbench::distribution::public_key(exe.parent().ok_or(INVALID_KEY)?)
}

pub(crate) fn key() -> Result<Key, &'static str> {
    static KEY: OnceLock<Result<Key, &'static str>> = OnceLock::new();
    *KEY.get_or_init(read_key)
}

pub(super) fn verify<'a>(key: Key, bytes: &'a [u8], marker: &[u8]) -> Result<&'a [u8], String> {
    let limit = if marker == UI {
        MAX_UI
    } else {
        128 * 1024 * 1024
    };
    if bytes.len() > limit || bytes.len() <= marker.len() + 64 || !bytes.starts_with(marker) {
        return Err("官方更新包类型、格式或大小无效。".into());
    }
    let (message, signature) = bytes.split_at(bytes.len() - 64);
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, signature)
        .map_err(|_| "官方更新包签名验证失败。")?;
    Ok(&message[marker.len()..])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    host: String,
    api: u32,
    files: Vec<File>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: String,
    text: String,
}

pub(super) struct Package {
    pub record: Record,
    pub host: String,
    pub requires: Value,
    pub api: u32,
    pub files: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Workbench {
    api: u32,
    entry: String,
    modules: Vec<String>,
}

fn extension<'a>(archive: &'a Archive<'_>) -> Option<&'a Value> {
    archive.doc.get("extensions")?.get("local.rmt.workbench")
}

// Classification is never proof of trust. Only parse_package can return a
// runnable snapshot, and it checks the original envelope again at install.
pub(crate) fn is_workbench(payload: &[u8]) -> Result<bool, String> {
    Ok(extension(&Archive::open(payload)?)
        .and_then(|ext| ext.get("workbench"))
        .is_some())
}

pub(super) fn parse_package(
    key: Result<Key, &'static str>,
    bytes: &[u8],
) -> Result<Package, String> {
    if bytes.len() > MAX_UI {
        return Err("工作台插件不能超过 16 MiB。".into());
    }
    if bytes.starts_with(UI) {
        return parse(key?, bytes);
    }
    if bytes.starts_with(PLUGIN) {
        return workbench(bytes, verify(key?, bytes, PLUGIN)?, None);
    }
    pinned(bytes)
}

pub(super) fn pinned(bytes: &[u8]) -> Result<Package, String> {
    if bytes.len() > MAX_UI {
        return Err(FORMAT.into());
    }
    let expected: HashMap<String, String> =
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/workbench.json")))
            .map_err(|_| UNTRUSTED)?;
    workbench(bytes, bytes, Some(&expected))
}

fn workbench(
    bytes: &[u8],
    payload: &[u8],
    expected: Option<&HashMap<String, String>>,
) -> Result<Package, String> {
    if !payload.starts_with(b"PK\x03\x04") {
        return Err(FORMAT.into());
    }
    let mut archive = Archive::open(payload)?;
    if archive.size > MAX_UI as u64 || !(3..=513).contains(&archive.files) {
        return Err(FORMAT.into());
    }
    if let Some(expected) = expected
        && (archive.files != expected.len()
            || expected.get("plugin.json")
                != Some(&crate::plugins::digest(
                    &archive.read_file("plugin.json", MAX_FILE)?,
                )))
    {
        return Err(UNTRUSTED.into());
    }
    let ext = extension(&archive).ok_or(FORMAT)?;
    if ext.get("frontend").is_some() || ext.get("runtimeService").is_some() {
        return Err("工作台入口不能与普通界面或服务入口混用。".into());
    }
    let workbench: Workbench = serde_json::from_value(
        ext.get("workbench")
            .ok_or("这个插件未声明工作台入口。")?
            .clone(),
    )
    .map_err(|_| FORMAT)?;
    if workbench.api != super::UI_API
        || workbench.entry != "index.html"
        || workbench.modules.len() + 2 != archive.files
    {
        return Err("工作台插件入口、接口版本或文件清单无效。".into());
    }
    let requires = ext
        .get("requires")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    rmt_workbench::platform::Environment::default()
        .assess(&requires)
        .ready()?;
    let host = ext["requires"]["host"].as_str().unwrap_or("*").to_owned();
    let name = archive.doc["name"].as_str().ok_or(FORMAT)?.to_owned();
    if expected.is_some() && name != super::DEFAULT_NAME {
        return Err(UNTRUSTED.into());
    }
    let release = archive
        .doc
        .get("version")
        .and_then(Value::as_str)
        .ok_or(FORMAT)?
        .to_owned();
    version(&release)?;
    let mut files = Vec::with_capacity(archive.files - 1);
    let mut seen = std::collections::HashSet::new();
    for path in std::iter::once(&workbench.entry).chain(&workbench.modules) {
        if !valid_path(path) || !seen.insert(path) {
            return Err(FORMAT.into());
        }
        let raw = archive.read_file(path, MAX_FILE)?;
        if let Some(expected) = expected
            && expected.get(path) != Some(&crate::plugins::digest(&raw))
        {
            return Err(UNTRUSTED.into());
        }
        files.push(File {
            path: path.clone(),
            text: String::from_utf8(raw).map_err(|_| FORMAT)?,
        });
    }
    let mut package = snapshot(
        Manifest {
            version: release,
            host,
            api: workbench.api,
            files,
        },
        bytes,
        Some(name),
        expected.is_some(),
    )?;
    package.requires = requires;
    Ok(package)
}

fn valid_path(path: &str) -> bool {
    path.len() <= 192
        && (path == "index.html"
            || path.ends_with(".js")
            || path.ends_with(".mjs")
            || path.ends_with(".css"))
        && path.split('/').all(|name| {
            !name.is_empty()
                && !name.starts_with('.')
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
        })
}

pub(super) fn parse(key: Key, bytes: &[u8]) -> Result<Package, String> {
    let manifest: Manifest = serde_json::from_slice(verify(key, bytes, UI)?).map_err(|_| FORMAT)?;
    let host = version(HOST)?;
    if manifest.api != super::UI_API
        || manifest.host.len() > 128
        || !VersionReq::parse(&manifest.host).is_ok_and(|req| req.matches(&host))
    {
        return Err(format!("界面包不兼容当前工作台 {HOST} 或界面接口。"));
    }
    version(&manifest.version)?;
    snapshot(manifest, bytes, None, false)
}

fn snapshot(
    manifest: Manifest,
    bytes: &[u8],
    name: Option<String>,
    pinned: bool,
) -> Result<Package, String> {
    if !(2..=512).contains(&manifest.files.len()) {
        return Err(FORMAT.into());
    }
    let mut files = HashMap::new();
    for File { path, text } in manifest.files {
        if !valid_path(&path)
            || text.len() > MAX_FILE
            || text.trim().is_empty()
            || text.contains('\0')
            || files.insert(path, text).is_some()
        {
            return Err(FORMAT.into());
        }
    }
    let index = files.get("index.html").ok_or(FORMAT)?;
    let references =
        regex::Regex::new(r#"(?i)<(script|link)\b[^>]*?\s(?:src|href)\s*=\s*["']([^"']+)["']"#)
            .unwrap();
    let mut script = false;
    for item in references.captures_iter(index) {
        let path = item[2].strip_prefix("./").unwrap_or(&item[2]);
        let js = item[1].eq_ignore_ascii_case("script");
        if !files.contains_key(path)
            || if js {
                !path.ends_with(".js") && !path.ends_with(".mjs")
            } else {
                !path.ends_with(".css")
            }
        {
            return Err("界面入口引用的脚本或样式文件无效。".into());
        }
        script |= js;
    }
    if !script {
        return Err("界面包缺少脚本入口。".into());
    }
    Ok(Package {
        record: Record {
            version: manifest.version,
            sha256: crate::plugins::digest(bytes),
            name,
            pinned,
        },
        requires: serde_json::json!({"host":manifest.host}),
        host: manifest.host,
        api: manifest.api,
        files,
    })
}
