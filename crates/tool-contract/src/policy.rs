//! Compile-time policy shared by the host and executors. No manifest can extend it.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};
// Reserve every bundled name on all platforms, in host discovery order.
// Only the packaging script filters by platform and applies stageOrder.
pub const BUNDLED_MANIFEST: &str = include_str!("../../../packs/bundled.json");
// Only compiled-in exceptions can change default confirmation or resource
// limits. User plugin manifests cannot supply this policy.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct BundledTool {
    pub auto: bool,
    pub png: bool,
    pub recheck: Option<Recheck>,
    pub confirmation: Option<Confirmation>,
    pub shared_servers: Vec<String>,
    pub monitor_dependency: bool,
    pub timeout_seconds: Option<u64>,
    #[serde(rename = "argumentKiB")]
    pub argument_kib: Option<usize>,
}

// Only the release's audited providers can participate in OS dispatch.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Foreground {
    Present(String),
    Unless { field: String, equals: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TargetBinding {
    Verify(String),
    Inject(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recheck {
    pub field: String,
    pub equals: String,
    pub target: TargetBinding,
    pub minimum_version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundledPlugin {
    #[serde(default)]
    pub window_session: bool,
    #[serde(default)]
    pub config_files: BTreeMap<String, String>,
    pub foreground: Option<Foreground>,
    pub name: String,
    #[serde(default, rename = "interactiveOnly")]
    interactive_only: bool,
    #[serde(default, rename = "managesChildren")]
    manages_children: bool,
    #[serde(default)]
    pub tools: BTreeMap<String, BundledTool>,
}

pub static BUNDLED: LazyLock<Vec<BundledPlugin>> = LazyLock::new(|| {
    serde_json::from_str(BUNDLED_MANIFEST).expect("invalid embedded bundled plugin manifest")
});

// Only trust the embedded policy for the package's own server. Third-party
// manifests and additional services cannot opt out of tree cleanup.
pub fn manages_children(external: bool, plugin: &str, server: &str) -> bool {
    !external
        && plugin.strip_prefix("rmt-") == Some(server)
        && BUNDLED
            .iter()
            .any(|p| p.name == plugin && p.manages_children)
}

pub fn provider(server: &str) -> Option<&'static BundledPlugin> {
    BUNDLED
        .iter()
        .find(|p| p.name.strip_prefix("rmt-") == Some(server))
}

pub fn bundled_tool(server: &str, name: &str) -> Option<&'static BundledTool> {
    provider(server)?.tools.get(name)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Confirmation {
    Question,
    Session,
}

pub fn interactive_only(group: &str) -> bool {
    BUNDLED
        .iter()
        .any(|p| p.interactive_only && p.name.strip_prefix("rmt-") == Some(group))
}

pub fn shared_servers(name: &str) -> Option<&'static [String]> {
    BUNDLED.iter().find_map(|p| {
        let servers = &p.tools.get(name)?.shared_servers;
        (!servers.is_empty()).then_some(servers.as_slice())
    })
}

// Group and confirmation participate in the definition fingerprint. Only
// audited built-ins can override the normal one-shot confirmation.
pub fn classify<'a>(
    server: &'a str,
    raw: &str,
    external: bool,
    read_only: bool,
    local_only: bool,
) -> (&'a str, &'static str) {
    if external {
        return ("external", "once");
    }
    let group = shared_servers(raw)
        .filter(|servers| servers.iter().any(|s| s == server))
        .and_then(|_| bundled_owner(raw)?.strip_prefix("rmt-"))
        .unwrap_or(server);
    let rule = bundled_tool(server, raw);
    let confirm = match rule.and_then(|r| r.confirmation.as_ref()) {
        Some(Confirmation::Question) => "question",
        Some(Confirmation::Session) if read_only && local_only => "session",
        _ if read_only && local_only && rule.is_some_and(|r| r.auto) => "none",
        _ => "once",
    };
    (group, confirm)
}

pub fn bundled_owner(tool: &str) -> Option<&'static str> {
    BUNDLED
        .iter()
        .find(|p| p.tools.contains_key(tool))
        .map(|p| p.name.as_str())
}

// Streaming calls carry the globally unique public name, before dispatch.
pub fn argument_limit(name: &str) -> usize {
    BUNDLED
        .iter()
        .find_map(|p| p.tools.get(name)?.argument_kib)
        .unwrap_or(16)
        * 1024
}
pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(s, "{b:02x}").unwrap();
    }
    s
}
