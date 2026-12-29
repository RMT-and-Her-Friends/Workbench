//! Signed static indexes. Trust comes from the program directory or a build-time pin.
use crate::{
    platform::{Assessment, Environment},
    storage,
};
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::prelude::*;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{env, path::PathBuf};
pub const TEST: bool = cfg!(feature = "distribution-test");
pub const LOCAL: bool = cfg!(feature = "local-package") && !TEST && PRIVATE_DRAFT.is_none();
// Only the signed private build can opt into a specific repository draft.
pub const PRIVATE_DRAFT: Option<&str> = if TEST {
    None
} else {
    option_env!("RMT_PRIVATE_DRAFT")
};
pub type Key = [u8; 32];
const INVALID_KEY: &str =
    "请在可信的工作台程序目录预置有效的官方发布公钥 rmt-release.pub，或使用内置公钥的工作台。";
pub fn public_key(dir: &std::path::Path) -> Result<Key, &'static str> {
    // Packaging tools check this embedded marker in both binaries.
    let marker = if TEST {
        "RMT-DISTRIBUTION-TEST-V1"
    } else {
        "RMT-DISTRIBUTION-RELEASE-V1"
    };
    std::hint::black_box(marker);
    #[cfg(all(windows, debug_assertions, feature = "architecture-e2e"))]
    std::hint::black_box("RMT-ARCHITECTURE-REVIEW-V1");
    #[cfg(feature = "sandbox-e2e")]
    std::hint::black_box("RMT-BUILD-SANDBOX-V1");
    if LOCAL {
        std::hint::black_box("RMT-LOCAL-PACKAGE-V1");
    }
    let sidecar;
    let text = if let Some(text) = if TEST {
        None
    } else {
        option_env!("RMT_RELEASE_PUBLIC_KEY")
    } {
        text
    } else {
        let dir = dunce::canonicalize(dir).map_err(|_| INVALID_KEY)?;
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
        sidecar = storage::read(
            &dir.join(if TEST {
                "rmt-test.pub"
            } else {
                "rmt-release.pub"
            }),
            256,
        )
        .map_err(|_| INVALID_KEY)?;
        std::str::from_utf8(&sidecar).map_err(|_| INVALID_KEY)?
    };
    BASE64_STANDARD
        .decode(text.trim())
        .map_err(|_| INVALID_KEY)?
        .try_into()
        .map_err(|_| INVALID_KEY)
}

pub const MAX_INDEX: usize = 1024 * 1024;
pub const HOST: &str = env!("CARGO_PKG_VERSION");
pub const BAD: &str = "分发清单格式、平台、渠道或版本无效。";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    schema: u32,
    draft: Option<String>,
    test: bool,
    platform: String,
    channel: String,
    scope: String,
    items: Vec<Item>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Item {
    pub kind: String,
    pub name: String,
    pub display_name: String,
    pub version: String,
    pub origin: String,
    pub notes: String,
    pub path: String,
    pub size: usize,
    pub sha256: String,
    pub requires: Value,
    // The v1 index has a single signed target shared by every item. In v2
    // the target belongs to the per-item requirements.
    #[serde(skip)]
    legacy_target: Option<String>,
}
pub fn newer(a: &str, b: &str) -> bool {
    matches!((Version::parse(a),Version::parse(b)),(Ok(x),Ok(y)) if x.cmp_precedence(&y).is_gt())
}
// Exactly one installable variant per identity. No preference by manifest
// order. A failed group still has a representative row for diagnostics.
pub struct Selection<'a> {
    pub item: &'a Item,
    pub assessment: Assessment,
    pub problem: Option<String>,
}
impl<'a> Selection<'a> {
    pub fn require(self) -> Result<&'a Item, String> {
        if let Some(problem) = self.problem {
            return Err(problem);
        }
        Ok(self.item)
    }
}
pub fn select<'a>(items: &'a [Item], env: &Environment) -> Vec<Selection<'a>> {
    let mut groups: Vec<Vec<&Item>> = Vec::new();
    let mut positions = std::collections::HashMap::new();
    for item in items {
        let i = *positions
            .entry((&item.kind, &item.name))
            .or_insert_with(|| {
                groups.push(vec![]);
                groups.len() - 1
            });
        groups[i].push(item)
    }
    groups
        .into_iter()
        .map(|variants| {
            let mut matching = Vec::new();
            let mut reasons = Vec::new();
            for &item in &variants {
                let mut assessment = env.assess(&item.requires);
                if let Some(target) = &item.legacy_target {
                    let current = format!("{}-{}", env.platform.os, env.platform.arch);
                    if target != &current {
                        assessment.problem =
                            Some(format!("分发包要求 {target}，当前为 {current}。"));
                    }
                }
                match assessment.ready() {
                    Ok(()) => matching.push(Selection {
                        item,
                        assessment,
                        problem: None,
                    }),
                    Err(error) => {
                        if !reasons.contains(&error) {
                            reasons.push(error)
                        }
                    }
                }
            }
            if matching.len() == 1 {
                return matching.pop().unwrap();
            }
            let problem = if matching.is_empty() {
                format!(
                    "没有可用的包变体。{}",
                    reasons.into_iter().take(5).collect::<Vec<_>>().join(" ")
                )
            } else {
                format!(
                    "有 {} 个可用的包变体，请发布者消除重复匹配。",
                    matching.len()
                )
            };
            let item = variants[0];
            let mut assessment = env.assess(&item.requires);
            assessment.problem = Some(problem.clone());
            Selection {
                item,
                assessment,
                problem: Some(problem),
            }
        })
        .collect()
}

impl Item {
    pub fn validate_package(&self, requires: &Value) -> Result<(), String> {
        let empty = serde_json::json!({});
        let actual = if requires.is_null() { &empty } else { requires };
        Environment::default().assess(actual).ready()?;
        // A v1 channel can impose additional prerequisites on older ZIPs.
        // A v2 channel may fill in a narrower target for portable packages,
        // but may not remove or change any requirement of the package.
        if self.legacy_target.is_none() {
            let mut bound = actual.clone();
            for field in ["os", "arch"] {
                if bound["platform"].get(field).is_none() {
                    bound["platform"][field] = self.requires["platform"][field].clone();
                }
            }
            if self.requires != bound {
                return Err("下载包的平台或依赖声明与签名目录不符。".into());
            }
        }
        Ok(())
    }
    pub fn check_bytes(&self, bytes: &[u8]) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        if self.size != bytes.len()
            || Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                != self.sha256
        {
            return Err("下载包大小或 SHA-256 校验失败，请重试。".into());
        }
        Ok(())
    }
    pub fn check_host(&self) -> Result<(), String> {
        let host = Version::parse(HOST).unwrap();
        if self.kind != "workbench"
            || !newer(&self.version, HOST)
            || !self.requires["host"]
                .as_str()
                .and_then(|s| semver::VersionReq::parse(s).ok())
                .is_some_and(|r| r.matches(&host))
        {
            return Err("工作台版本不兼容或无需升级。".into());
        }
        Ok(())
    }
}
pub fn verify_index(
    key: Key,
    bytes: &[u8],
    scope: &str,
    channel: &str,
) -> Result<Vec<Item>, String> {
    const SIGN: &str = "分发清单签名验证失败，请检查发布公钥和分发源。";
    if bytes.len() > MAX_INDEX {
        return Err(BAD.into());
    }
    let wire: Envelope = serde_json::from_slice(bytes).map_err(|_| BAD)?;
    let signature = BASE64_STANDARD.decode(wire.signature).map_err(|_| SIGN)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(
            format!("RMTINDEX1\n{}", wire.payload).as_bytes(),
            &signature,
        )
        .map_err(|_| SIGN)?;
    let mut doc: Index = serde_json::from_str(&wire.payload).map_err(|_| BAD)?;
    let legacy = match (doc.schema, doc.platform.as_str()) {
        (1, "windows-x64") => true,
        (2, "variants") => false,
        _ => return Err(BAD.into()),
    };
    if doc.draft.as_deref() != PRIVATE_DRAFT
        || doc.test != TEST
        || doc.scope != scope
        || !matches!(channel, "stable" | "beta")
        || doc.channel != channel
        || doc.items.len() > 256
    {
        return Err(BAD.into());
    }
    let mut names = std::collections::HashMap::new();
    let mut paths = std::collections::HashSet::new();
    for item in &mut doc.items {
        let max = match (scope, item.kind.as_str(), item.origin.as_str()) {
            ("workbench", "workbench", "official") if item.name == "rmt-workbench" => 256,
            ("frontend", "frontend", "official") if item.name == "frontend" => 16,
            ("plugins", "plugin", "bundled" | "optional" | "community") => 128,
            _ => return Err(BAD.into()),
        };
        let version = Version::parse(&item.version).map_err(|_| BAD)?;
        if legacy {
            item.legacy_target = Some(doc.platform.clone());
        } else if !["os", "arch"]
            .iter()
            .all(|k| item.requires["platform"][k].is_string())
        {
            return Err(BAD.into());
        }
        // All variants of a published package have one version and origin.
        if let Some((version, origin)) = names.insert(&item.name, (&item.version, &item.origin))
            && (legacy || version != &item.version || origin != &item.origin)
        {
            return Err(BAD.into());
        }
        if !paths.insert(&item.path)
            || item.name.is_empty()
            || item.name.len() > 100
            || !item
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || item.version.len() > 100
            || channel == "stable" && !version.pre.is_empty()
            || item.size == 0
            || item.size > max * 1024 * 1024
            || item.sha256.len() != 64
            || !item.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || item.path.len() > 512
            || item.path.split('/').any(|s| {
                s.is_empty()
                    || s.starts_with('.')
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
            })
            || item.display_name.len() > 256
            || item.notes.len() > 8192
            || !item.requires.is_object()
        {
            return Err(BAD.into());
        }
    }
    Ok(doc.items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;
    #[test]
    fn variant_selection_is_per_package_and_never_resolves_ties_by_order() {
        let pair = Ed25519KeyPair::generate().unwrap();
        let key = pair.public_key().as_ref().try_into().unwrap();
        let verify = |items: Value| {
            let payload =
                json!({"schema":2,"draft":PRIVATE_DRAFT,"channel":"stable","scope":"plugins",
                "test":TEST,"platform":"variants","items":items})
                .to_string();
            let sig = pair.sign(format!("RMTINDEX1\n{payload}").as_bytes());
            let bytes = serde_json::to_vec(
                &json!({"payload":payload,"signature":BASE64_STANDARD.encode(sig)}),
            )
            .unwrap();
            verify_index(key, &bytes, "plugins", "stable")
        };
        let variant = |name: &str, path: &str, os: &str, arch: &str| {
            json!({
                "name":name,"kind":"plugin","version":"1.0.0","displayName":name,"origin":"optional",
                "requires":{"platform":{"os":os,"arch":arch}},"notes":"","path":path,
                "size":1,"sha256":"a".repeat(64)
            })
        };
        let win = variant("one", "win.zip", "windows", "x64");
        let linux = variant("one", "other.zip", "linux", "arm64");
        let mut env = Environment::default();
        env.platform = crate::platform::Platform {
            os: "linux",
            arch: "arm64",
            desktop: &[],
        };
        let mut other = variant("two", "two.zip", "linux", "arm64");
        other["requires"]["platform"]["optionalDesktop"] = json!(["input.recording"]);
        for variants in [json!([win, linux]), json!([linux, win])] {
            let items = verify(variants).unwrap();
            let selected = select(&items, &env).pop().unwrap().require().unwrap();
            assert_eq!(selected.path, "other.zip");
        }
        let mut also = linux.clone();
        also["path"] = json!("second.zip");
        let items = verify(json!([win, other, linux, also])).unwrap();
        let mut selected = select(&items, &env);
        assert_eq!(selected.len(), 2);
        let unaffected = selected.pop().unwrap();
        assert_eq!(unaffected.assessment.missing_optional, ["input.recording"]);
        assert_eq!(unaffected.require().unwrap().name, "two");
        assert!(
            selected
                .pop()
                .unwrap()
                .require()
                .unwrap_err()
                .contains("2 个")
        );
        also["requires"]["platform"]["desktop"] = json!(["input.recording"]);
        let items = verify(json!([win, also])).unwrap();
        let error = select(&items, &env).pop().unwrap().require().unwrap_err();
        assert!(error.contains("windows") && error.contains("input.recording"));
        also["version"] = json!("2.0.0");
        assert!(verify(json!([linux, also])).is_err());
        assert!(verify(json!([win, win])).is_err());
        let mut broken = win.clone();
        broken["requires"] = json!({});
        assert!(verify(json!([broken])).is_err());
    }

    #[test]
    fn signed_variant_can_only_narrow_a_portable_package_target() {
        let platform = crate::platform::Platform::current();
        let item:Item=serde_json::from_value(json!({
            "name":"one","kind":"plugin","version":"1.0.0","displayName":"one",
            "origin":"optional","requires":{"host":"*","platform":{"os":platform.os,"arch":platform.arch}},
            "notes":"","path":"one.zip","size":1,"sha256":"a".repeat(64)
        })).unwrap();
        item.validate_package(&json!({"host":"*"})).unwrap();
        item.validate_package(&item.requires).unwrap();
        for different in [
            json!({"host":"*","platform":{"arch":"other"}}),
            json!({"host":"*","platform":{"optionalDesktop":["extra.feature"]}}),
            json!({"host":"*","capabilities":["services.v1"]}),
            json!({"host":"*","runtime":{"node":">=9999"}}),
        ] {
            assert!(item.validate_package(&different).is_err());
        }
    }

    #[test]
    fn index_binds_scope_channel_path_platform_and_trust() {
        let pair = Ed25519KeyPair::generate().unwrap();
        let key = pair.public_key().as_ref().try_into().unwrap();
        let packet = |path: &str, test: bool| {
            let payload=json!({"schema":1,"draft":PRIVATE_DRAFT,"channel":"beta","scope":"workbench","platform":"windows-x64","test":test,
                "items":[{"name":"rmt-workbench","kind":"workbench","version":"1.2.3","displayName":"RMT",
                    "origin":"official","requires":{"host":"*"},"notes":"","path":path,"size":12,"sha256":"a".repeat(64)}]}).to_string();
            let sig = pair.sign(format!("RMTINDEX1\n{payload}").as_bytes());
            serde_json::to_vec(&json!({"payload":payload,"signature":BASE64_STANDARD.encode(sig)}))
                .unwrap()
        };
        let data = packet("workbench/releases/pkg.zip", TEST);
        let verify = |d: &[u8]| verify_index(key, d, "workbench", "beta");
        assert!(verify(&data).unwrap()[0].check_bytes(&[0; 12]).is_err());
        assert!(verify_index(key, &data, "workbench", "stable").is_err());
        assert!(verify_index(key, &data, "plugins", "beta").is_err());
        assert!(verify(&packet("a", !TEST)).is_err());
        for p in ["../x", "/x", "a//x", "https://foo", "a%2fb", "a\\b"] {
            assert!(verify(&packet(p, TEST)).is_err())
        }
        let changed = String::from_utf8(data).unwrap().replace("1.2.3", "2.0.0");
        assert!(verify(changed.as_bytes()).is_err());
        assert!(!newer("1.0.0+1", "1.0.0"));
    }
}
