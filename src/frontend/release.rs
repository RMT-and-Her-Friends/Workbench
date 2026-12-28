//! Wire format shared with tools/sign-release.mjs. Verify the whole message
//! (including its type) before interpreting a single byte of the payload.
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::prelude::*;
use rmt_workbench::storage;
use serde::Deserialize;
use std::{collections::HashMap, env, path::PathBuf, sync::OnceLock};

use super::{HOST, Record, version};
use semver::VersionReq;

pub(super) type Key = [u8; 32];
pub(super) const MAX_UI: usize = 16 * 1024 * 1024;
pub(super) const UI: &[u8] = b"RMTUI1\n";
pub(super) const PLUGIN: &[u8] = b"RMTPLUGIN1\n";
const INVALID_KEY: &str =
    "请在可信的工作台程序目录预置有效的官方发布公钥 rmt-release.pub，或使用内置公钥的工作台。";
const FORMAT: &str = "界面包格式无效，请重新获取完整的官方界面包。";

fn read_key() -> Result<Key, &'static str> {
    let sidecar;
    let text = if let Some(text) = option_env!("RMT_RELEASE_PUBLIC_KEY") {
        text
    } else {
        let exe = env::current_exe().map_err(|_| INVALID_KEY)?;
        let dir = dunce::canonicalize(exe.parent().ok_or(INVALID_KEY)?).map_err(|_| INVALID_KEY)?;
        // Never look for an override inside a workbench profile, even if the
        // executable itself has been copied there.
        for home in [
            dirs::home_dir().map(|p| p.join(".rmt")),
            env::var_os("RMT_WORKBENCH_HOME")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        {
            if dunce::canonicalize(home).is_ok_and(|home| dir.starts_with(home)) {
                return Err(INVALID_KEY);
            }
        }
        sidecar = storage::read(&dir.join("rmt-release.pub"), 256).map_err(|_| INVALID_KEY)?;
        std::str::from_utf8(&sidecar).map_err(|_| INVALID_KEY)?
    };
    BASE64_STANDARD
        .decode(text.trim())
        .map_err(|_| INVALID_KEY)?
        .try_into()
        .map_err(|_| INVALID_KEY)
}

pub(super) fn key() -> Result<Key, &'static str> {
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
    pub api: u32,
    pub files: HashMap<String, String>,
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
    if !matches!(manifest.api, 1 | super::UI_API)
        || manifest.host.len() > 128
        || !VersionReq::parse(&manifest.host).is_ok_and(|req| req.matches(&host))
    {
        return Err(format!("界面包不兼容当前工作台 {HOST} 或界面接口。"));
    }
    if !version(&manifest.version)?.cmp_precedence(&host).is_gt() {
        return Err(format!("界面版本必须高于工作台内置版本 {HOST}。"));
    }
    if !(2..=512).contains(&manifest.files.len()) {
        return Err(FORMAT.into());
    }
    let mut files = HashMap::new();
    for File { path, text } in manifest.files {
        if !valid_path(&path)
            || text.len() > 2 * 1024 * 1024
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
        },
        host: manifest.host,
        api: manifest.api,
        files,
    })
}
