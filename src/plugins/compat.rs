//! Host requirements are independent of the plugin's own version and trust.
use semver::{Version, VersionReq};
use serde_json::{Value, json};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CAPABILITIES: &[&str] = &[
    "mcp.tools",
    "mcp.errorEffect",
    "skills",
    "plugin.instances",
    "tasks.v1",
    "services.v1",
    "services.capabilities.v1",
    "services.operations.v1",
    "services.requiredOperations.v1",
    "services.initializers.v1",
    "services.resume.v1",
    "services.toolFilters.v1",
    "services.skills.v1",
    "services.environment.v1",
    "process.v1",
    "sdk.workbench.v1",
    "sdk.lifecycle.v1",
    "sdk.workspace.v1",
    "sdk.workspace.v2",
    "sdk.workspace.v3",
    "services.contracts.v1",
    #[cfg(windows)]
    "windows.overlay",
    "session.preview",
    "ui.editors",
    "ui.contributions",
    "ui.pages",
    "ui.sidebars",
    "ui.panels",
    "ui.toolActions",
    "ui.packages",
    "plugin.packages",
];

// Compatibility for existing manifests is independent of service discovery.
// Runtime availability is always checked through the enabled service catalog.
fn capabilities() -> &'static [&'static str] {
    static NAMES: std::sync::OnceLock<Vec<&str>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names = CAPABILITIES.to_vec();
        let legacy: Vec<&str> = serde_json::from_str(include_str!(concat!(
            env!("OUT_DIR"),
            "/legacy-capabilities.json"
        )))
        .unwrap();
        names.extend(legacy);
        names
    })
}
pub(crate) fn host_info() -> Value {
    json!({"version":VERSION,"capabilities":capabilities()})
}

pub(super) fn check(value: &Value) -> Result<(), String> {
    let requires = value.as_object().ok_or("requires 必须是对象。")?;
    if requires
        .keys()
        .any(|k| !matches!(k.as_str(), "host" | "capabilities" | "runtime"))
    {
        return Err("requires 仅支持 host、capabilities 和 runtime 字段。".into());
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
            if !capabilities().contains(&name) {
                return Err(format!("当前工作台不支持插件所需的能力「{name:.80}」。"));
            }
        }
    }
    if let Some(runtime) = requires.get("runtime") {
        super::runtime::requirement(runtime)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{Catalog, Change, SCHEMA};
    use rmt_workbench::storage;
    use std::fs;

    #[test]
    fn published_capabilities_and_cargo_ranges_match_the_loader() {
        let info = host_info();
        assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(capabilities().contains(&"macro.recording"), cfg!(windows));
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
        ] {
            assert!(check(&value).is_err(), "{value}");
        }
    }

    #[test]
    fn incompatible_plugins_stay_visible_without_granting_or_erasing_trust() {
        let home = std::env::temp_dir().join(format!("rmt-compat-{}", storage::unique()));
        let package = home.join("plugins/demo");
        let builtins = home.join("bundled");
        let bundled = builtins.join("rmt-input");
        let prefs = home.join("plugins.enabled.json");
        fs::create_dir_all(package.join("skills/test")).unwrap();
        fs::create_dir_all(bundled.join("bin")).unwrap();
        let builtins = dunce::canonicalize(builtins).unwrap();
        let load = |change| Catalog::load(&home, &builtins, change);

        let bin = format!("bin/rmt-input{}", std::env::consts::EXE_SUFFIX);
        fs::write(bundled.join(&bin), []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(bundled.join(&bin), fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(
            bundled.join("mcp.json"),
            json!({"$schema":"https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
                "mcpServers":{"input":{"type":"stdio","command":format!("./{bin}")}}})
            .to_string(),
        )
        .unwrap();
        fs::write(
            bundled.join("plugin.json"),
            json!({"$schema":SCHEMA,"name":"rmt-input",
                "extensions":{"local.rmt.workbench":{"requires":null}}})
            .to_string(),
        )
        .unwrap();
        fs::write(
            package.join("skills/test/SKILL.md"),
            "---\nname: test\ndescription: hello\n---\ntext",
        )
        .unwrap();
        let put = |requires: Value| {
            fs::write(
                package.join("plugin.json"),
                json!({"$schema":SCHEMA,"name":"demo","version":"preview",
                    "extensions":{"local.rmt.workbench":{"requires":requires}}})
                .to_string(),
            )
            .unwrap();
        };
        let change = |stamp| {
            Some(Change {
                name: "demo".into(),
                enabled: true,
                stamp,
            })
        };
        let unsupported = json!({"capabilities":["new.feature"]});
        put(unsupported.clone());
        let catalog = load(None).unwrap();
        let builtin = &catalog.plugins[0];
        assert!(builtin.bundled && !builtin.enabled);
        assert_eq!(builtin.launches.len(), 1);
        assert!(!home.join("plugin-data").exists());
        assert!(builtin.view()["requires"].is_null());
        assert_eq!(builtin.view()["compatible"], false);
        let plugin = &catalog.plugins[1];
        let view = plugin.view();
        assert_eq!(view["version"], "preview");
        assert_eq!(view["requires"], unsupported);
        assert_eq!(view["compatible"], false);
        let error = load(change(plugin.stamp.clone())).err().unwrap();
        assert_eq!(view["compatibilityError"], error);
        assert!(!prefs.exists());

        // Simulate trust granted by a host with a different set of capabilities.
        let saved = json!({"demo":plugin.stamp}).to_string();
        fs::write(&prefs, &saved).unwrap();
        let restored = load(None).unwrap();
        assert!(!restored.plugins[1].enabled);
        assert_eq!(restored.skills().count(), 0);
        assert!(restored.skill("/demo:test").is_err());
        assert!(load(change(plugin.stamp.clone())).is_err());
        assert_eq!(fs::read_to_string(&prefs).unwrap(), saved);

        put(json!({"capabilities":["skills"]}));
        let fixed = load(None).unwrap();
        let plugin = &fixed.plugins[1];
        assert!(!plugin.enabled);
        assert_eq!(plugin.view()["compatible"], true);
        assert!(plugin.view()["compatibilityError"].is_null());
        assert_eq!(
            load(change(plugin.stamp.clone())).unwrap().skills().count(),
            1
        );
        load(None).unwrap().skill("/demo:test").unwrap();
        fs::remove_dir_all(home).unwrap();
    }
}
