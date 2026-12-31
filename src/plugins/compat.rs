//! Integration test of compatibility and user trust across catalog reloads.
use super::{Catalog, Change, SCHEMA};
use rmt_workbench::storage;
use serde_json::{Value, json};
use std::fs;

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
            allow_frontend: None,
            allow_services: None,
            wait_id: None,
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
    assert_eq!(
        load(None).unwrap().skills().next().unwrap().command,
        "/demo:test"
    );
    fs::remove_dir_all(home).unwrap();
}
