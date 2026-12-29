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
    pub confirmation: Option<Confirmation>,
    pub shared_servers: Vec<String>,
    pub monitor_dependency: bool,
    pub send_preview: Option<String>,
    pub receipt: bool,
    pub summary_only: bool,
    pub timeout_seconds: Option<u64>,
    pub saved_macro: Option<SavedMacro>,
    #[serde(rename = "argumentKiB")]
    pub argument_kib: Option<usize>,
}

// Audited definitions for saved steps, never an approval.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedMacro {
    pub current: String,
    pub previous: String,
    #[serde(default, rename = "additionalPrevious")]
    pub additional_previous: Vec<String>,
    pub destructive: bool,
    #[serde(default, rename = "previousFields")]
    pub previous_fields: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub struct BundledPlugin {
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

pub fn bundled_tool(server: &str, name: &str) -> Option<&'static BundledTool> {
    BUNDLED
        .iter()
        .find(|p| p.name.strip_prefix("rmt-") == Some(server))?
        .tools
        .get(name)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Confirmation {
    Question,
    Chat,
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
        Some(Confirmation::Chat) if read_only && local_only => "chat",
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

// Streaming calls carry the globally unique model name, before dispatch.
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
