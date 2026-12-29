//! One assessment for discovery, offline preview, signed update variants and
//! the standalone updater. Optional desktop capabilities never grant access.
use super::runtime::{self, Installation, Node};
use super::{CAPABILITIES, DESKTOP};
use semver::{Version, VersionReq};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, OnceLock},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn host_info() -> Value {
    json!({"version":VERSION,"capabilities":CAPABILITIES,"platform":Platform::current()})
}

// Older manifests used requires.capabilities to declare the format of
// their tool annotations. Accept only the frozen names on their original
// platforms. They do not promise an installed service or confer access.
fn legacy_metadata(name: &str, os: &str) -> bool {
    static FORMATS: LazyLock<HashMap<String, HashSet<String>>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../migrations/metadata-requirements.json"))
            .expect("frozen metadata requirements")
    });
    ["all", os]
        .iter()
        .any(|key| FORMATS.get(*key).is_some_and(|set| set.contains(name)))
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Platform {
    pub os: &'static str,
    pub arch: &'static str,
    pub desktop: &'static [&'static str],
}

impl Platform {
    pub const fn current() -> Self {
        Self {
            os: std::env::consts::OS,
            arch: if cfg!(target_arch = "x86_64") {
                "x64"
            } else if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                std::env::consts::ARCH
            },
            desktop: DESKTOP,
        }
    }
}

#[derive(Clone)]
pub struct Assessment {
    pub problem: Option<String>,
    pub node: Option<Node>,
    pub platform: Platform,
    pub missing_optional: Vec<String>,
}

impl Assessment {
    // Local plugins can be installed dormant, with runtime-dependent
    // services suspended. Online selection requires a ready runtime.
    pub fn compatible(&self) -> Result<(), String> {
        self.problem.as_ref().map_or(Ok(()), |e| Err(e.clone()))
    }
    pub fn ready(&self) -> Result<(), String> {
        self.compatible()?;
        if let Some(node) = &self.node
            && !node.ready()
        {
            return Err(node.warning());
        }
        Ok(())
    }
    pub fn view(&self) -> Value {
        json!({"os":self.platform.os,"arch":self.platform.arch,
            "desktop":self.platform.desktop,"missingOptional":self.missing_optional,
            "problem":self.problem,"runtime":self.node.as_ref().map(Node::view)})
    }
}

pub struct Environment {
    pub platform: Platform,
    node: OnceLock<Installation>,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            platform: Platform::current(),
            node: OnceLock::new(),
        }
    }
}

impl Environment {
    pub fn assess(&self, value: &Value) -> Assessment {
        let mut report = Assessment {
            problem: None,
            node: None,
            platform: self.platform,
            missing_optional: Vec::new(),
        };
        report.problem = self.check(value, &mut report).err();
        report
    }
    fn check(&self, value: &Value, report: &mut Assessment) -> Result<(), String> {
        let requires = value.as_object().ok_or("requires 必须是对象。")?;
        if requires
            .keys()
            .any(|k| !matches!(k.as_str(), "host" | "capabilities" | "runtime" | "platform"))
        {
            return Err("requires 仅支持 host、capabilities、runtime 和 platform 字段。".into());
        }
        if let Some(host) = requires.get("host") {
            let expected = host
                .as_str()
                .and_then(|s| VersionReq::parse(s).ok())
                .ok_or("requires.host 需要有效的 Cargo 版本范围。")?;
            if !expected.matches(&Version::parse(VERSION).expect("Cargo package version")) {
                return Err(format!("插件要求工作台版本 {expected}，当前为 {VERSION}。"));
            }
        }
        if let Some(required) = requires.get("capabilities") {
            const INVALID: &str = "requires.capabilities 必须是能力名称数组。";
            for item in required.as_array().ok_or(INVALID)? {
                let name = item
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or(INVALID)?;
                if !CAPABILITIES.contains(&name) && !legacy_metadata(name, self.platform.os) {
                    return Err(format!("当前工作台不支持插件所需的能力「{name:.80}」。"));
                }
            }
        }
        if let Some(platform) = requires.get("platform") {
            self.check_platform(platform, report)?;
        }
        if let Some(runtime) = requires.get("runtime") {
            let required = runtime::requirement(runtime)?;
            report.node = Some(self.node.get_or_init(Installation::detect).check(required));
        }
        Ok(())
    }

    fn check_platform(&self, value: &Value, report: &mut Assessment) -> Result<(), String> {
        let invalid = "requires.platform 仅支持 os、arch、desktop 和 optionalDesktop。";
        let attrs = value.as_object().filter(|m| !m.is_empty()).ok_or(invalid)?;
        if attrs
            .keys()
            .any(|k| !matches!(k.as_str(), "os" | "arch" | "desktop" | "optionalDesktop"))
        {
            return Err(invalid.into());
        }
        for (key, label, actual) in [
            ("os", "操作系统", self.platform.os),
            ("arch", "CPU 架构", self.platform.arch),
        ] {
            if let Some(v) = attrs.get(key) {
                let expected = token(v).ok_or("平台名称必须为有效的小写标识符。")?;
                if expected != actual {
                    return Err(format!("要求{label} {expected}，当前为 {actual}。"));
                }
            }
        }
        let mut seen = HashSet::new();
        for field in ["desktop", "optionalDesktop"] {
            if let Some(v) = attrs.get(field) {
                let bad = "桌面能力应为不重复的名称数组，不能同时声明必需和可选。";
                for name in v.as_array().filter(|a| a.len() <= 64).ok_or(bad)? {
                    let name = token(name).filter(|s| seen.insert(*s)).ok_or(bad)?;
                    if !self.platform.desktop.contains(&name) {
                        if field == "desktop" {
                            return Err(format!("缺少必需的桌面能力「{name}」。"));
                        }
                        report.missing_optional.push(name.to_owned());
                    }
                }
            }
        }
        Ok(())
    }
}

fn token(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        (1..=64).contains(&s.len())
            && s.as_bytes()[0].is_ascii_lowercase()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(&b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(value: &Value) -> Result<(), String> {
        Environment::default().assess(value).compatible()
    }

    #[test]
    fn an_ota_transition_does_not_extend_plugin_host_ranges() {
        check(&json!({"host":">=0.9.7, <2.0.0"})).unwrap();
        check(&json!({"host":">=1.0.0, <2.0.0"})).unwrap();
        for range in [">=0.9.7, <1.0.0", ">=2.0.0"] {
            let error = check(&json!({"host":range})).unwrap_err();
            assert!(error.contains(VERSION));
        }
    }

    #[test]
    fn published_capabilities_and_cargo_ranges_match_the_loader() {
        let info = host_info();
        assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
        assert!(!CAPABILITIES.iter().any(|name| name.starts_with("macro.")));
        assert!(legacy_metadata("macro.recording", "windows"));
        assert!(!legacy_metadata("macro.recording", "linux"));
        check(&json!({"capabilities":["macro.definition.v2","mcp.tools"]})).unwrap();
        assert!(check(&json!({"capabilities":["macro.future"]})).is_err());
        check(&json!({})).unwrap();
        check(&json!({"runtime":{"node":">=22"}})).unwrap();
        check(&json!({"host":format!(">={VERSION}, <9999.0.0"),
            "capabilities":info["capabilities"]}))
        .unwrap();
        let error = check(&json!({"host":format!("<{VERSION}")})).unwrap_err();
        assert!(error.contains(VERSION));
        let error = check(&json!({"capabilities":["skills","new.feature"]})).unwrap_err();
        assert!(error.contains("new.feature"));
    }

    #[test]
    fn desktop_and_runtime_are_independent_of_the_build_target_and_plugin_trust() {
        let mut env = Environment {
            platform: Platform {
                os: "linux",
                arch: "arm64",
                desktop: &["file.dialog"],
            },
            ..Default::default()
        };
        let mut req = json!({"platform":{"os":"linux","arch":"arm64",
            "desktop":["file.dialog"],"optionalDesktop":["screen.capture"]}});
        let report = env.assess(&req);
        report.ready().unwrap();
        assert_eq!(report.view()["missingOptional"], json!(["screen.capture"]));
        assert_eq!(report.view()["os"], "linux");
        for (name, value, reason) in [
            ("os", json!("windows"), "操作系统"),
            ("arch", json!("x64"), "CPU"),
            ("desktop", json!(["input.recording"]), "input.recording"),
        ] {
            let mut bad = req.clone();
            bad["platform"][name] = value;
            assert!(env.assess(&bad).ready().unwrap_err().contains(reason));
        }
        req["runtime"] = json!({"node":">=22"});
        for (state, path, version) in [
            ("missing", None, None),
            ("unknown", Some("bin"), None),
            ("outdated", Some("bin"), Some(Version::new(20, 0, 0))),
            ("ok", Some("bin"), Some(Version::new(22, 0, 0))),
        ] {
            env.node = OnceLock::from(Installation {
                path: path.map(Into::into),
                version,
            });
            let report = env.assess(&req);
            report.compatible().unwrap();
            assert_eq!(report.ready().is_ok(), state == "ok");
            assert_eq!(report.view()["runtime"]["node"]["status"], state);
        }
    }

    #[test]
    fn malformed_requirements_fail_closed() {
        for value in [
            Value::Null,
            json!([]),
            json!({"hosts":"*"}),
            json!({"host":null}),
            json!({"host":"bad"}),
            json!({"host":1}),
            json!({"capabilities":null}),
            json!({"capabilities":"skills"}),
            json!({"capabilities":["skills",1]}),
            json!({"capabilities":[""]}),
            json!({"runtime":null}),
            json!({"runtime":{}}),
            json!({"runtime":{"node":22}}),
            json!({"runtime":{"node":"22+"}}),
            json!({"runtime":{"node":">=22","command":"run"}}),
            json!({"runtime":{"python":">=3"}}),
            json!({"platform":null}),
            json!({"platform":{}}),
            json!({"platform":{"processor":"x64"}}),
            json!({"platform":{"os":["windows"]}}),
            json!({"platform":{"arch":"x64/x86"}}),
            json!({"platform":{"desktop":[null]}}),
            json!({"platform":{"optionalDesktop":["a","a"]}}),
            json!({"platform":{"desktop":["a"],"optionalDesktop":["a"]}}),
        ] {
            assert!(check(&value).is_err(), "{value}");
        }
    }
}
