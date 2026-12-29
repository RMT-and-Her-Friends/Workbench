// Reserve every bundled name on all platforms, in host discovery order.
// Only the packaging script filters by platform and applies stageOrder.
const BUNDLED_MANIFEST: &str = include_str!("../packs/bundled.json");
// Only compiled-in exceptions can change default confirmation or resource
// limits. User plugin manifests cannot supply this policy.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct BundledTool {
    pub auto: bool,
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
pub(crate) struct SavedMacro {
    pub current: String,
    pub previous: String,
    #[serde(default, rename = "additionalPrevious")]
    pub additional_previous: Vec<String>,
    pub destructive: bool,
    #[serde(default, rename = "previousFields")]
    pub previous_fields: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct BundledPlugin {
    name: String,
    #[serde(default, rename = "managesChildren")]
    manages_children: bool,
    #[serde(default)]
    tools: BTreeMap<String, BundledTool>,
}

static BUNDLED: LazyLock<Vec<BundledPlugin>> = LazyLock::new(|| {
    serde_json::from_str(BUNDLED_MANIFEST).expect("invalid embedded bundled plugin manifest")
});

// Only trust the embedded policy for the package's own server. Third-party
// manifests and additional services cannot opt out of tree cleanup.
pub(crate) fn manages_children(external: bool, plugin: &str, server: &str) -> bool {
    !external
        && plugin.strip_prefix("rmt-") == Some(server)
        && BUNDLED
            .iter()
            .any(|p| p.name == plugin && p.manages_children)
}

pub(crate) fn bundled_tool(server: &str, name: &str) -> Option<&'static BundledTool> {
    BUNDLED
        .iter()
        .find(|p| p.name.strip_prefix("rmt-") == Some(server))?
        .tools
        .get(name)
}

pub(crate) fn bundled_owner(tool: &str) -> Option<&'static str> {
    BUNDLED
        .iter()
        .find(|p| p.tools.contains_key(tool))
        .map(|p| p.name.as_str())
}

// Streaming calls carry the globally unique model name, before dispatch.
pub(crate) fn argument_limit(name: &str) -> usize {
    BUNDLED
        .iter()
        .find_map(|p| p.tools.get(name)?.argument_kib)
        .unwrap_or(16)
        * 1024
}
pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(s, "{b:02x}").unwrap();
    }
    s
}
