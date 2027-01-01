use super::*;
mod authorization;
mod clear;
mod data;
mod workspace;
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    bundled: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("rmt-packages-{}", storage::unique()));
        fs::create_dir(&root).unwrap();
        let root = dunce::canonicalize(root).unwrap();
        let home = root.join("home");
        let bundled = root.join("host/plugins");
        fs::create_dir_all(&bundled).unwrap();
        fs::create_dir_all(&home).unwrap();
        Self {
            root,
            home,
            bundled,
        }
    }
    fn inspect(&self, bytes: &[u8], signed: bool) -> Result<Value, String> {
        inspect(&self.home, &self.bundled, bytes, signed)
    }
    fn install(&self, bytes: &[u8], signed: bool) -> Result<Value, String> {
        let preview = self.inspect(bytes, signed)?;
        install(&self.home, &self.bundled, bytes, signed, &preview)
    }
    fn plugin(&self) -> Plugin {
        let mut catalog = Catalog::load(&self.home, &self.bundled, None).unwrap();
        assert_eq!(catalog.plugins.len(), 1);
        catalog.plugins.pop().unwrap()
    }
    fn toggle(&self, enabled: bool) {
        let p = self.plugin();
        Catalog::load(
            &self.home,
            &self.bundled,
            Some(Change {
                allow_frontend: None,
                allow_services: None,
                wait_id: None,
                name: p.name,
                stamp: p.stamp,
                enabled,
            }),
        )
        .unwrap();
    }
    fn rollback(&self) -> Result<Value, String> {
        let p = self.plugin();
        rollback(&self.home, &self.bundled, &p.name, &p.stamp)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn zip(doc: Value, files: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o700);
    zip.start_file("plugin.json", options).unwrap();
    zip.write_all(doc.to_string().as_bytes()).unwrap();
    for (path, content) in files {
        zip.start_file(*path, options).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn community(version: &str, content: &str) -> Vec<u8> {
    zip(
        json!({"$schema":SCHEMA,"name":"demo","version":version}),
        &[("bin/tool", content)],
    )
}

#[test]
fn platform_assessment_agrees_across_preview_activation_and_diagnostics() {
    let f = Fixture::new();
    let host = rmt_workbench::platform::Platform::current();
    let package = |platform: Value| {
        zip(
            json!({"$schema":SCHEMA,"name":"demo","version":"1.0.0",
        "extensions":{"local.rmt.workbench":{"requires":{"platform":platform}}}}),
            &[(
                "skills/example/SKILL.md",
                "---\nname: example\ndescription: example\n---\nhello",
            )],
        )
    };
    for invalid in [
        json!({"os":"fictional"}),
        json!({"arch":"other"}),
        json!({"desktop":["no.hardware"]}),
    ] {
        let bytes = package(invalid);
        assert!(f.inspect(&bytes, false).is_err());
        assert!(f.install(&bytes, false).is_err());
    }
    let bytes = package(json!({"os":host.os,"arch":host.arch,"optionalDesktop":["no.hardware"]}));
    let preview = f.inspect(&bytes, false).unwrap();
    assert_eq!(
        preview["platform"]["missingOptional"],
        json!(["no.hardware"])
    );
    f.install(&bytes, false).unwrap();
    f.toggle(true);
    let on = f.plugin();
    assert!(on.enabled && on.services_ready());
    assert_eq!(on.view()["platform"], preview["platform"]);
    assert_eq!(on.package_view()["platform"], preview["platform"]);
}

#[test]
fn unmet_node_requirement_preserves_trust_but_never_enables_mcp() {
    let f = Fixture::new();
    let manifest = json!({"$schema":SCHEMA,"name":"demo","version":"1.0.0",
        "extensions":{"local.rmt.workbench":{"requires":{"runtime":{"node":">=9999"}}}}});
    let package = |service: Value| {
        let mcp = json!({"$schema":"https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
            "mcpServers":{"demo":service}});
        zip(manifest.clone(), &[("mcp.json", &mcp.to_string())])
    };
    for command in ["./missing", "../node"] {
        assert!(
            f.install(&package(json!({"type":"stdio","command":command})), false)
                .is_err()
        );
    }
    assert!(
        f.install(
            &package(json!({"type":"stdio","command":"node","env":{"PLUGIN_ROOT":"unsafe"}})),
            false
        )
        .is_err()
    );
    let bytes = package(json!({"type":"stdio","command":"node","args":["missing.mjs"]}));
    assert_eq!(
        f.inspect(&bytes, false).unwrap()["runtimeRequirement"]["node"],
        ">=9999"
    );
    f.install(&bytes, false).unwrap();
    let off = f.plugin();
    assert!(!off.enabled && off.assessment.problem.is_none());
    assert_eq!(off.launches.len(), 1);
    f.toggle(true);
    let on = f.plugin();
    assert!(on.enabled && !on.services_ready());
    assert_eq!(on.view()["platform"]["runtime"], on.view()["runtime"]);
    assert_ne!(on.view()["runtime"]["node"]["status"], "ok");
    assert_eq!(on.stamp, off.stamp);
    assert_eq!(on.view()["servers"], json!(["demo"]));
    assert!(
        on.view()["warnings"][0]
            .as_str()
            .unwrap()
            .contains("服务未启动")
    );
    assert!(!f.home.join("plugin-data").exists());
    f.toggle(false);
    assert!(!f.plugin().enabled);
}

fn official(version: &str) -> Vec<u8> {
    let exe = format!("bin/rmt-basic{}", std::env::consts::EXE_SUFFIX);
    let mcp = json!({"$schema":"https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
        "mcpServers":{"basic":{"type":"stdio","command":format!("./{exe}")}}});
    zip(
        json!({"$schema":SCHEMA,"name":"rmt-basic","version":version}),
        &[("mcp.json", &mcp.to_string()), (&exe, version)],
    )
}

#[test]
fn broken_preferences_pause_plugins_without_overwriting_the_users_choices() {
    let f = Fixture::new();
    let path = f.home.join("plugins.enabled.json");
    let bundled = f.bundled.join("rmt-basic");
    fs::create_dir(&bundled).unwrap();
    Package::open(&official("1.0.0"))
        .unwrap()
        .unpack(Some(&bundled))
        .unwrap();
    let original = f.plugin();
    assert!(!original.enabled && !path.exists());
    assert_eq!(original.pending_review, Some(execution::Review::Proposed));
    f.toggle(true);
    assert!(f.plugin().enabled);
    f.toggle(false);
    f.install(&community("1.0.0", "one"), false).unwrap();
    let load = |change| Catalog::load(&f.home, &f.bundled, change);
    let demo = load(None).unwrap().plugins.pop().unwrap();
    let enable = |p: &Plugin| {
        Some(Change {
            allow_frontend: None,
            allow_services: None,
            wait_id: None,
            name: p.name.clone(),
            stamp: p.stamp.clone(),
            enabled: true,
        })
    };
    load(enable(&demo)).unwrap();
    let saved = fs::read(&path).unwrap();
    for bad in ["{", "[]", r#"{"rmt-basic":"of"}"#, r#"{"demo":false}"#] {
        fs::write(&path, bad).unwrap();
        let paused = load(None).unwrap();
        assert_eq!(paused.plugins.len(), 2);
        assert!(paused.plugins.iter().all(|p| !p.enabled));
        assert!(
            paused
                .warnings
                .iter()
                .any(|s| s.contains("plugins.enabled.json"))
        );
        assert!(load(enable(&original)).is_err());
        assert!(f.install(&community("2.0.0", "two"), false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
    fs::write(&path, saved).unwrap();
    let restored = load(None).unwrap();
    assert!(!restored.plugins[0].enabled);
    assert!(restored.plugins[1].enabled);
    load(enable(&original)).unwrap();
    assert!(load(None).unwrap().plugins.iter().all(|p| p.enabled));
}

#[test]
fn missing_old_backup_only_disables_rollback_until_the_next_update() {
    for remove_slot in [false, true] {
        let f = Fixture::new();
        f.install(&community("1.0.0", "one"), false).unwrap();
        f.install(&community("2.0.0", "two"), false).unwrap();
        let area = Area::new(&f.home, &f.bundled, false).unwrap();
        let r = area.receipt("demo").unwrap().unwrap();
        fs::remove_dir_all(area.backup(&r).unwrap().unwrap()).unwrap();
        if remove_slot {
            fs::remove_dir(area.slot(&r)).unwrap();
            fs::write(area.slot(&r), b"unexpected file").unwrap();
            assert!(f.install(&community("3.0.0", "three"), false).is_err());
            fs::remove_file(area.slot(&r)).unwrap();
        }
        assert_eq!(previous(&f.home, &f.bundled, "demo"), None);
        assert!(f.rollback().is_err());
        assert_eq!(f.plugin().version, "2.0.0");
        f.install(&community("3.0.0", "three"), false).unwrap();
        assert_eq!(f.plugin().version, "3.0.0");
        assert_eq!(
            previous(&f.home, &f.bundled, "demo").as_deref(),
            Some("2.0.0")
        );
        f.rollback().unwrap();
        let restored = f.plugin();
        assert!(!restored.enabled);
        assert_eq!(fs::read(restored.root.join("bin/tool")).unwrap(), b"two");
    }
}

#[test]
fn a_manual_restore_does_not_block_the_next_update() {
    let f = Fixture::new();
    f.install(&community("1.0.0", "one"), false).unwrap();
    let root = f.plugin().root;
    let original = fs::read(root.join("plugin.json")).unwrap();
    f.install(&community("2.0.0", "two"), false).unwrap();
    fs::write(root.join("plugin.json"), original).unwrap();
    fs::write(root.join("bin/tool"), b"one").unwrap();
    f.install(&community("3.0.0", "three"), false).unwrap();
    assert_eq!(f.plugin().version, "3.0.0");
    f.rollback().unwrap();
    assert_eq!(f.plugin().version, "1.0.0");
}

#[test]
fn preview_and_swap_never_grant_old_permissions_or_touch_data() {
    let f = Fixture::new();
    let data = f.home.join("plugin-data/p-demo");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("notes"), b"original").unwrap();
    let v1 = community("1.0.0", "old");
    let preview = f.inspect(&v1, false).unwrap();
    assert_eq!(preview["installedVersion"], Value::Null);
    assert!(!f.home.join("plugins").exists());
    let changed = community("1.0.0", "changed");
    assert!(install(&f.home, &f.bundled, &changed, false, &preview).is_err());
    f.install(&v1, false).unwrap();
    let first = f.plugin();
    assert!(!first.enabled);
    f.toggle(true);
    assert!(f.inspect(&changed, false).unwrap()["enabled"] == true);
    assert!(f.install(&changed, false).is_err());
    f.toggle(false);
    f.install(&changed, false).unwrap();
    let second = f.plugin();
    assert!(!second.enabled);
    assert_ne!(first.stamp, second.stamp);
    assert!(rollback(&f.home, &f.bundled, "demo", &first.stamp).is_err());
    f.toggle(true);
    assert!(f.rollback().is_err());
    f.toggle(false);
    f.rollback().unwrap();
    let restored = f.plugin();
    assert_ne!(restored.stamp, first.stamp);
    assert_ne!(restored.stamp, second.stamp);
    assert!(!restored.enabled);
    assert_eq!(fs::read(restored.root.join("bin/tool")).unwrap(), b"old");
    assert_eq!(fs::read(data.join("notes")).unwrap(), b"original");
}

#[test]
fn padded_versions_match_preview_and_cannot_bypass_downgrade_checks() {
    let f = Fixture::new();
    let padded = community(" 2.0.0 ", "new");
    assert_eq!(f.inspect(&padded, false).unwrap()["version"], "2.0.0");
    assert_eq!(f.install(&padded, false).unwrap()["version"], "2.0.0");
    let installed = f.plugin();
    assert_eq!(installed.version, "2.0.0");
    let raw: Value =
        serde_json::from_slice(&fs::read(installed.root.join("plugin.json")).unwrap()).unwrap();
    assert_eq!(raw["version"], " 2.0.0 ");
    let older = community("1.0.0", "old");
    assert!(f.install(&older, false).unwrap_err().contains("低于"));
    let newer = community(" 3.0.0 ", "next");
    assert_eq!(
        f.inspect(&newer, false).unwrap()["installedVersion"],
        "2.0.0"
    );
    f.install(&newer, false).unwrap();
    assert_eq!(
        previous(&f.home, &f.bundled, "demo").as_deref(),
        Some("2.0.0")
    );
    assert_eq!(f.rollback().unwrap()["version"], "2.0.0");
}

#[test]
fn removal_generations_rotate_manual_stamps_and_leave_managed_receipts_in_charge() {
    let f = Fixture::new();
    let dir = f.home.join("plugins/custom folder");
    let manifest = json!({"$schema":SCHEMA,"name":"demo","version":"1.0.0"}).to_string();
    let restore = || {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("plugin.json"), &manifest).unwrap();
    };
    restore();
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    fs::create_dir_all(&area.state).unwrap();
    let marker = area.state.join("demo.removed");
    let original = f.plugin().stamp;
    fs::write(&marker, b"1").unwrap();
    assert_eq!(original, f.plugin().stamp);
    uninstall(&f.home, &f.bundled, "demo", &original).unwrap();
    restore();
    let restored = f.plugin();
    assert!(!restored.enabled);
    assert_ne!(original, restored.stamp);
    let generation = fs::read(&marker).unwrap();
    fs::write(&marker, b"invalid").unwrap();
    assert!(Plugin::discover(dir.clone(), false, &f.home).is_err());
    fs::write(&marker, &generation).unwrap();
    assert_eq!(restored.stamp, f.plugin().stamp);
    f.install(&community("2.0.0", "two"), false).unwrap();
    let updated = f.plugin().stamp;
    fs::remove_file(&marker).unwrap();
    assert_eq!(updated, f.plugin().stamp);
    fs::write(&marker, generation).unwrap();
    f.rollback().unwrap();
    let previous = f.plugin();
    assert_eq!(previous.version, "1.0.0");
    assert!(!previous.enabled);
    assert_ne!(previous.stamp, restored.stamp);
    assert_ne!(previous.stamp, original);
}

#[test]
fn manual_folder_stale_preview_duplicate_and_rollback() {
    let f = Fixture::new();
    let old = f.home.join("plugins/my manual install");
    fs::create_dir_all(&old).unwrap();
    let doc = json!({"$schema":SCHEMA,"name":"demo","version":" preview "}).to_string();
    fs::write(old.join("plugin.json"), &doc).unwrap();
    let stamp = f.plugin().stamp;
    let settings = f.home.join("plugins.enabled.json");
    fs::write(
        &settings,
        json!({"demo":"stale","other":"preserve"}).to_string(),
    )
    .unwrap();
    let v2 = community("2.0.0", "two");
    let preview = f.inspect(&v2, false).unwrap();
    assert_eq!(preview["installedVersion"], "preview");
    fs::write(old.join("old"), b"changed").unwrap();
    assert!(install(&f.home, &f.bundled, &v2, false, &preview).is_err());
    let duplicate = f.home.join("plugins/duplicate");
    fs::create_dir(&duplicate).unwrap();
    fs::write(duplicate.join("plugin.json"), &doc).unwrap();
    assert!(f.inspect(&v2, false).is_err());
    fs::remove_dir_all(duplicate).unwrap();
    f.install(&v2, false).unwrap();
    assert_eq!(f.plugin().root, old);
    assert_eq!(
        previous(&f.home, &f.bundled, "demo").as_deref(),
        Some("preview")
    );
    assert!(f.inspect(&community("1.0.0", "one"), false).is_err());
    f.rollback().unwrap();
    assert_ne!(f.plugin().stamp, stamp);
    assert_eq!(fs::read(old.join("old")).unwrap(), b"changed");
    let saved = prefs(&f.home).unwrap();
    assert_eq!(saved["demo"], "off");
    assert_eq!(saved["other"], "preserve");
}

#[test]
fn reserved_names_require_signature_and_tampered_backups_are_rejected() {
    let f = Fixture::new();
    let first = official("1.0.0");
    assert!(f.inspect(&first, false).is_err());
    f.install(&first, true).unwrap();
    assert!(!f.plugin().enabled);
    let prefs = f.home.join("plugins.enabled.json");
    fs::write(&prefs, r#"{"rmt-basic":"on"}"#).unwrap();
    assert!(!f.plugin().enabled);
    fs::remove_file(&prefs).unwrap();
    assert!(!f.plugin().enabled);
    let next = official("2.0.0");
    f.toggle(true);
    assert!(f.install(&next, true).is_err());
    f.toggle(false);
    f.install(&next, true).unwrap();
    f.rollback().unwrap();
    assert_eq!(f.plugin().version, "1.0.0");
    let area = Area::new(&f.home, &f.bundled, true).unwrap();
    let p = area.receipt("rmt-basic").unwrap().unwrap();
    let backup = area.backup(&p).unwrap().unwrap();
    let exe = format!("bin/rmt-basic{}", std::env::consts::EXE_SUFFIX);
    fs::write(backup.join(exe), b"altered").unwrap();
    assert!(f.rollback().is_err());
    assert!(f.install(&official("3.0.0"), true).is_err());
    assert_eq!(f.plugin().version, "1.0.0");
    assert!(!f.plugin().enabled);
}

#[test]
fn trust_covers_the_installed_script_even_when_the_manifest_does_not_change() {
    let f = Fixture::new();
    let result = f.install(&community("1.0.0", "one"), false).unwrap();
    let plugin = f.plugin();
    assert_eq!(result["stamp"], plugin.stamp);
    f.toggle(true);
    assert!(f.plugin().enabled);
    fs::write(plugin.root.join("bin/tool"), b"two").unwrap();
    assert!(!f.plugin().enabled);
    assert_ne!(f.plugin().stamp, result["stamp"]);
}

#[test]
fn bad_packages_do_not_replace_existing_files() {
    let f = Fixture::new();
    f.install(&community("1.0.0", "one"), false).unwrap();
    let doc = json!({"$schema":SCHEMA,"name":"demo","version":"2.0.0"});
    for name in [
        "../outside",
        "a//b",
        "/foo",
        "a/./b",
        "bin/../bad",
        "C:/evil",
        "NUL.txt",
        "com¹",
        "file:stream",
        "trailing. ",
        "Plugin.json",
        "a\\b",
    ] {
        assert!(
            f.inspect(&zip(doc.clone(), &[(name, "x")]), false).is_err(),
            "{name}"
        );
    }
    let mut damaged = community("2.0.0", "payload-to-corrupt");
    let at = damaged.windows(7).position(|w| w == b"payload").unwrap();
    damaged[at] ^= 1;
    assert!(f.inspect(&damaged, false).is_err());
    assert!(
        f.install(&zip(doc, &[("mcp.json", "invalid")]), false)
            .is_err()
    );
    let version = community("2.0.0", "two");
    let plugin = f.plugin();
    fs::hard_link(plugin.root.join("bin/tool"), f.home.join("second")).unwrap();
    assert!(f.inspect(&version, false).is_err());
    assert_eq!(f.plugin().version, "1.0.0");
    assert!(!f.home.join("outside").exists());
}

fn interrupted_update(f: &Fixture, plugin: &Plugin, switched: bool) -> (Area, Receipt) {
    assert!(!plugin.enabled);
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    let prior = area.receipt(&plugin.name).unwrap();
    let candidate = f.root.join("candidate");
    fs::create_dir(&candidate).unwrap();
    let doc = json!({"$schema":SCHEMA,"name":plugin.name,"version":"2.0.0"});
    fs::write(candidate.join("plugin.json"), doc.to_string()).unwrap();
    let backup = tree(&plugin.root).unwrap();
    let next = Receipt {
        previous_receipt: Some(area.receipt_digest(&plugin.name).unwrap()),
        previous_source: Receipt::source_for(prior.as_ref(), &plugin.root, Some(&backup)),
        previous_data: Some(plugin.owner.lineage.clone()),
        source: "local".into(),
        data: None,
        name: plugin.name.clone(),
        folder: plugin.root.file_name().unwrap().to_str().unwrap().into(),
        revision: storage::unique(),
        current: tree(&candidate).unwrap(),
        backup: Some(backup),
        version: Some(plugin.version.clone()),
    };
    fs::write(
        area.state.join("pending"),
        serde_json::to_vec(&next).unwrap(),
    )
    .unwrap();
    fs::create_dir(area.slot(&next)).unwrap();
    fs::rename(&plugin.root, area.slot(&next).join(&plugin.name)).unwrap();
    if switched {
        fs::rename(candidate, &plugin.root).unwrap();
    }
    (area, next)
}

#[test]
fn an_interrupted_update_uses_the_reviewed_manual_tree_without_inheriting_its_former_source() {
    for switched in [false, true] {
        let f = Fixture::new();
        f.install(&community("1.0.0", "one"), true).unwrap();
        let original = f.plugin();
        fs::write(original.root.join("notes"), "local").unwrap();
        let edited = f.plugin();
        assert_ne!(edited.owner, original.owner);
        let (area, mut next) = interrupted_update(&f, &edited, switched);
        assert!(next.previous_source.is_empty());
        let pending = area.state.join("pending");
        let valid = fs::read(&pending).unwrap();
        next.previous_receipt = None;
        fs::write(&pending, serde_json::to_vec(&next).unwrap()).unwrap();
        assert!(recover(&f.home, &f.bundled).is_err());
        assert!(pending.exists());
        fs::write(&pending, valid).unwrap();
        recover(&f.home, &f.bundled).unwrap();
        assert!(!pending.exists());
        if switched {
            assert_eq!(f.plugin().version, "2.0.0");
            assert!(!f.plugin().enabled);
            f.rollback().unwrap();
        }
        let restored = f.plugin();
        assert_eq!(restored.version, "1.0.0");
        assert_eq!(restored.owner, edited.owner);
        assert_eq!(fs::read(restored.root.join("notes")).unwrap(), b"local");
        assert!(!restored.enabled);
    }
}

#[test]
fn an_interrupted_update_preserves_ownership_data_and_the_disabled_preference() {
    let f = Fixture::new();
    f.install(&community("1.0.0", "one"), false).unwrap();
    f.toggle(true);
    f.toggle(false);
    let old = f.plugin();
    old.owner.prepare_tools().unwrap();
    let data = old.owner.tools();
    fs::write(data.join("settings"), "before").unwrap();
    let (area, _) = interrupted_update(&f, &old, false);
    fs::write(data.join("note"), "after").unwrap();
    recover(&f.home, &f.bundled).unwrap();
    assert!(!area.state.join("pending").exists());
    let restored = f.plugin();
    assert_eq!(restored.stamp, old.stamp);
    assert_eq!(restored.owner, old.owner);
    assert!(!restored.enabled);
    assert_eq!(fs::read(data.join("settings")).unwrap(), b"before");
    assert_eq!(fs::read(data.join("note")).unwrap(), b"after");
}

#[test]
fn a_manual_installation_cannot_acquire_an_unrelated_receipt_during_recovery() {
    let f = Fixture::new();
    let root = f.home.join("plugins/manual");
    fs::create_dir_all(&root).unwrap();
    let bytes = community("1.0.0", "manual");
    Package::open(&bytes).unwrap().unpack(Some(&root)).unwrap();
    f.toggle(false);
    let old = f.plugin();
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    drop(area.lock().unwrap());
    let (area, next) = interrupted_update(&f, &old, false);
    let path = area.state.join("demo.json");
    let unrelated =
        json!({"name":"demo","folder":"manual","current":next.backup,"revision":storage::unique()});
    fs::write(&path, unrelated.to_string()).unwrap();
    assert!(recover(&f.home, &f.bundled).is_err());
    assert!(!root.exists());
    fs::remove_file(path).unwrap();
    recover(&f.home, &f.bundled).unwrap();
    assert_eq!(f.plugin().stamp, old.stamp);
}

#[test]
fn an_ambiguous_switch_never_restores_files_or_replaces_the_original_receipt() {
    for switched in [false, true] {
        for damage in [
            "lost", "invalid", "revision", "source", "unknown", "owner", "backup", "settings",
        ] {
            let f = Fixture::new();
            f.install(&community("1.0.0", "one"), false).unwrap();
            let old = f.plugin();
            let (area, mut next) = interrupted_update(&f, &old, switched);
            let receipt = area.state.join("demo.json");
            let pending = area.state.join("pending");
            let backup = area.slot(&next).join("demo");
            match damage {
                "lost" => fs::remove_file(&receipt).unwrap(),
                "invalid" => fs::write(&receipt, "broken").unwrap(),
                "revision" => {
                    let mut replaced = area.receipt("demo").unwrap().unwrap();
                    replaced.revision = storage::unique();
                    fs::write(&receipt, serde_json::to_vec(&replaced).unwrap()).unwrap();
                }
                "source" => next.previous_source = "optional".into(),
                "unknown" => next.source = "unknown".into(),
                "owner" => next.previous_data = Some(super::data::Lineage::Distribution),
                "backup" => fs::remove_file(backup.join("bin/tool")).unwrap(),
                "settings" => save_prefs(&f.home, &BTreeMap::new()).unwrap(),
                _ => unreachable!(),
            }
            let bytes = serde_json::to_vec(&next).unwrap();
            fs::write(&pending, &bytes).unwrap();
            let before = fs::read(&receipt).ok();
            let reason = recover(&f.home, &f.bundled).unwrap_err();
            assert!(reason.contains("核对原安装回执"), "{damage}: {reason}");
            assert_eq!(fs::read(&pending).unwrap(), bytes);
            assert_eq!(fs::read(&receipt).ok(), before);
            assert!(backup.exists());
            assert_eq!(old.root.exists(), switched);
        }
    }
}

#[test]
fn interrupted_publish_restores_only_the_original_folder() {
    let f = Fixture::new();
    f.install(&community("1.0.0", "one"), false).unwrap();
    let p = f.plugin();
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    let mut r = area.receipt("demo").unwrap().unwrap();
    // A legacy publication predating the previous-receipt digest.
    r.previous_receipt = None;
    r.revision = storage::unique();
    let slot = area.slot(&r);
    fs::create_dir(&slot).unwrap();
    r.backup = Some(r.current);
    r.current = digest(b"new");
    r.version = Some("1.0.0".into());
    let pending = area.state.join("pending");
    fs::write(&pending, serde_json::to_vec(&r).unwrap()).unwrap();
    let held = f.root.join("held");
    fs::rename(&p.root, &held).unwrap();
    assert!(recover(&f.home, &f.bundled).is_err());
    assert!(pending.exists());
    fs::rename(held, slot.join("demo")).unwrap();
    recover(&f.home, &f.bundled).unwrap();
    assert!(!pending.exists());
    assert_eq!(f.plugin().stamp, p.stamp);
    r.folder = "../../host/plugins/rmt-basic".into();
    fs::write(&pending, serde_json::to_vec(&r).unwrap()).unwrap();
    assert!(recover(&f.home, &f.bundled).is_err());
    assert!(!f.bundled.join("rmt-basic").exists());
}

#[test]
fn recovery_only_removes_owned_unmodified_stages_after_unlock() {
    let f = Fixture::new();
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    let lock = area.lock().unwrap();
    let bytes = community("1.0.0", "one");
    let stage = || {
        let mut package = Package::open(&bytes).unwrap();
        let stage = area.stage("demo", &package.layout).unwrap();
        package.unpack(Some(&stage.join("demo"))).unwrap();
        stage
    };
    let complete = stage();
    let partial = stage();
    fs::remove_file(partial.join("demo/bin/tool")).unwrap();
    let unknown = stage();
    fs::remove_file(unknown.with_extension("owner")).unwrap();
    let altered = stage();
    fs::write(altered.join("demo/bin/tool"), "two").unwrap();
    let extra = stage();
    fs::write(extra.join("demo/notes"), "keep").unwrap();
    let linked = stage();
    fs::hard_link(linked.join("demo/bin/tool"), f.home.join("second")).unwrap();
    recover(&f.home, &f.bundled).unwrap();
    assert!(complete.exists());
    drop(lock);
    recover(&f.home, &f.bundled).unwrap();
    for path in [complete, partial] {
        assert!(!path.exists() && !path.with_extension("owner").exists());
    }
    for path in [unknown, altered, extra, linked] {
        assert!(path.join("demo/bin/tool").exists());
    }
}

#[test]
fn finishing_a_swapped_update_retires_only_the_verified_old_backup() {
    for modified in [false, true] {
        let f = Fixture::new();
        f.install(&community("1.0.0", "one"), false).unwrap();
        f.install(&community("2.0.0", "two"), false).unwrap();
        let area = Area::new(&f.home, &f.bundled, false).unwrap();
        let old = area.receipt("demo").unwrap().unwrap();
        let target = area.dir.join("demo");
        let bytes = community("3.0.0", "three");
        let mut package = Package::open(&bytes).unwrap();
        let stage = area.stage("demo", &package.layout).unwrap();
        let incoming = stage.join("demo");
        package.unpack(Some(&incoming)).unwrap();
        let next = Receipt {
            previous_receipt: None,
            data: None,
            previous_data: None,
            source: String::new(),
            previous_source: String::new(),
            name: "demo".into(),
            folder: "demo".into(),
            revision: storage::unique(),
            current: tree(&incoming).unwrap(),
            backup: Some(old.current.clone()),
            version: Some("2.0.0".into()),
        };
        let pending = area.state.join("pending");
        fs::write(&pending, serde_json::to_vec(&next).unwrap()).unwrap();
        fs::create_dir(area.slot(&next)).unwrap();
        fs::rename(&target, area.slot(&next).join("demo")).unwrap();
        fs::rename(incoming, &target).unwrap();
        if modified {
            fs::write(area.slot(&old).join("demo/bin/tool"), "keep").unwrap();
        }
        recover(&f.home, &f.bundled).unwrap();
        assert!(!pending.exists() && !stage.exists());
        assert_eq!(area.slot(&old).exists(), modified);
        assert_eq!(f.plugin().version, "3.0.0");
        // A stale cleanup marker cannot retire the live rollback slot.
        area.retire(&next);
        recover(&f.home, &f.bundled).unwrap();
        f.rollback().unwrap();
        assert_eq!(f.plugin().version, "2.0.0");
        assert!(!area.slot(&next).exists());
    }
}

#[cfg(windows)]
#[test]
fn windows_tar_archive_with_recursive_directory_is_supported() {
    use std::os::windows::process::CommandExt;
    let f = Fixture::new();
    let source = f.root.join("package");
    fs::create_dir_all(source.join("bin")).unwrap();
    fs::write(
        source.join("plugin.json"),
        json!({"$schema":SCHEMA,"name":"demo","version":"preview"}).to_string(),
    )
    .unwrap();
    fs::write(source.join("bin/tool.exe"), b"fixture").unwrap();
    let zip = f.root.join("plugin.zip");
    let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/tar.exe");
    let result = std::process::Command::new(tar)
        .creation_flags(0x08000000)
        .args(["-a", "-cf"])
        .arg(&zip)
        .arg("-C")
        .arg(&source)
        .args(["plugin.json", "bin"])
        .status()
        .unwrap();
    assert!(result.success());
    f.install(&fs::read(&zip).unwrap(), false).unwrap();
    assert_eq!(f.plugin().version, "preview");
}

#[cfg(windows)]
#[test]
fn locked_receipt_reverts_the_directory_swap_and_preserves_the_older_backup() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    f.install(&community("1.0.0", "one"), false).unwrap();
    f.install(&community("2.0.0", "two"), false).unwrap();
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    let locked = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(area.state.join("demo.json"))
        .unwrap();
    assert!(f.install(&community("3.0.0", "three"), false).is_err());
    assert!(!area.state.join("pending").exists());
    drop(locked);
    assert_eq!(f.plugin().version, "2.0.0");
    f.rollback().unwrap();
    assert_eq!(f.plugin().version, "1.0.0");
}

#[test]
#[ignore = "run via npm run test:plugin-kit with the standalone CLI output"]
fn standalone_task_meter_zip() {
    let bytes = fs::read(std::env::var_os("RMT_TEST_METER_ZIP").unwrap()).unwrap();
    let f = Fixture::new();
    let preview = f.inspect(&bytes, false).unwrap();
    assert_eq!(preview["name"], "task-meter");
    assert_eq!(preview["version"], "1.0.1");
    assert_eq!(preview["displayName"], "我的任务计数");
    let disclosure = preview["disclosures"].to_string();
    for item in [
        "titlebar",
        "tasks.summary",
        "跨来源",
        "名称",
        "进度",
        "未申请 tasks.control",
        "可选服务",
        "tasks.navigation",
    ] {
        assert!(disclosure.contains(item), "{disclosure}");
    }
    install(&f.home, &f.bundled, &bytes, false, &preview).unwrap();
    let plugin = f.plugin();
    assert!(!plugin.enabled);
    let manifest = &plugin.frontend.unwrap()["manifest"];
    assert_eq!(manifest["permissions"], json!(["tasks.summary"]));
    assert_eq!(manifest["views"], json!(["titlebar"]));
    println!(
        "{} tasks.summary {}",
        preview["displayName"], preview["sha256"]
    );
}

#[test]
fn preview_separates_ui_background_service_and_runtime_tool_discovery() {
    let f = Fixture::new();
    let mut doc = service_doc("mixed", "forecast", "1.0.0", "weather");
    let ext = &mut doc["extensions"]["local.rmt.workbench"];
    ext["frontend"] = json!({"api":1,"views":["titlebar"],"permissions":["tasks.summary","tasks.control"],"uses":{"navigation":1}});
    let entry = ext["runtimeService"]["executable"]
        .as_str()
        .unwrap()
        .to_owned();
    let bytes = zip(
        doc,
        &[
            (&entry, "fixture"),
            ("main.js", "fixture"),
            ("mcp.json", "{}"),
        ],
    );
    let preview = f.inspect(&bytes, false).unwrap();
    let text = preview["disclosures"].to_string();
    for item in [
        "界面权限",
        "tasks.control",
        "本机服务 forecast",
        "后台启动",
        "data.private",
        "当前账户",
        "MCP",
        "待运行时核对",
    ] {
        assert!(text.contains(item), "{text}");
    }
    assert!(!text.contains("未申请 tasks.control"));
    assert_eq!(preview["uiUses"]["navigation"], 1);
    assert!(!f.home.join("plugins/mixed").exists());
    let mut changed = preview;
    changed["disclosures"] = json!([]);
    assert!(install(&f.home, &f.bundled, &bytes, false, &changed).is_err());
}

#[test]
fn shared_service_permission_changes_identify_the_receiving_channel() {
    let preview = |first, second| {
        disclosure::preview(
            &json!({"runtimeService":{"provides":{"north":1,"south":1},"channels":{
                "north":{"permissions":[first]},
                "south":{"permissions":[second]}
            }}}),
            false,
        )
    };
    let previous = preview("journal.write", "tools.catalog");
    let update = preview("tools.catalog", "journal.write");
    let changes = update
        .iter()
        .filter(|line| !previous.contains(line))
        .collect::<Vec<_>>();
    assert!(
        changes
            .iter()
            .any(|line| line.contains("north 服务申请　tools.catalog"))
    );
    assert!(
        changes
            .iter()
            .any(|line| line.contains("south 服务申请　journal.write"))
    );
}

#[test]
fn update_compares_complete_declarations_without_changing_the_current_grant() {
    let f = Fixture::new();
    let mut doc = service_doc("mixed", "forecast", "1.0.0", "weather");
    let ext = &mut doc["extensions"]["local.rmt.workbench"];
    ext["frontend"] = json!({"api":1,"permissions":["tasks.summary"],"uses":{"navigation":1}});
    let entry = ext["runtimeService"]["executable"]
        .as_str()
        .unwrap()
        .to_owned();
    let old = zip(
        doc,
        &[
            (&entry, "private fixture"),
            ("main.js", "private script"),
            (
                "skills/report/SKILL.md",
                "---\nname: report\ndescription: report\n---\nprivate body",
            ),
        ],
    );
    let initial = f.inspect(&old, false).unwrap();
    assert!(initial["previousDisclosures"].is_null());
    f.install(&old, false).unwrap();
    let p = f.plugin();
    Catalog::load(
        &f.home,
        &f.bundled,
        Some(Change {
            enabled: true,
            allow_frontend: Some(true),
            allow_services: Some(vec![]),
            ..Change::disable(p.name.clone(), p.stamp.clone())
        }),
    )
    .unwrap();
    let new = zip(
        json!({"$schema":SCHEMA,"name":"mixed","version":"2.0.0",
        "extensions":{"local.rmt.workbench":{"frontend":{
            "api":1,"permissions":["tasks.summary","tasks.control"],"uses":{"navigation":2}
        }}}}),
        &[("main.js", "updated")],
    );
    let preview = f.inspect(&new, false).unwrap();
    assert_eq!(preview["previousDisclosures"], initial["disclosures"]);
    assert_eq!(preview["installedStamp"], p.stamp);
    assert!(
        preview["previousDisclosures"]
            .to_string()
            .contains("本机服务 forecast")
    );
    assert!(preview["disclosures"].to_string().contains("navigation v2"));
    assert!(!preview.to_string().contains("private "));
    let active = f.plugin();
    assert!(active.enabled && active.runtime.is_none());
    f.toggle(false);
    let mut changed = f.inspect(&new, false).unwrap();
    changed["previousDisclosures"] = json!([]);
    assert!(install(&f.home, &f.bundled, &new, false, &changed).is_err());
    assert_eq!(f.plugin().stamp, p.stamp);
    f.install(&new, false).unwrap();
    let updated = f.plugin();
    assert_ne!(updated.stamp, p.stamp);
    assert!(!updated.enabled);
}

#[test]
fn uninstall_review_keeps_ungranted_dependencies_bound_to_their_revision_and_channel() {
    let f = Fixture::new();
    let channel = |id: &str| {
        json!({
            "links":{"meter":{"version":1,"publisher":"sample.lab","contractId":"meter",
                "permissions":["meter.read"],"operations":["read"]}},
            "contract":{"publisher":"sample.lab","contractId":id,"requires":["display.read"],
                "operations":{"report":{"params":{"type":"object"},"result":{"type":"object"}}}}
        })
    };
    let package = |version: &str| {
        zip(
            json!({"$schema":SCHEMA,"name":"dashboard","version":version,
            "extensions":{"local.rmt.workbench":{
                "requires":{"capabilities":["services.bindings.v1","services.channels.v1","services.clients.v1"]},
                "frontend":{"api":1,"permissions":[],"provides":{"panel":1},"uses":{"meter":1},
                    "serviceContracts":{"meter":{"publisher":"sample.lab","contractId":"meter"}}},
                "runtimeService":{"api":1,"script":"server.mjs","provides":{"chart":1,"table":1},
                    "channels":{"chart":channel("chart"),"table":channel("table")}}
            }}}),
            &[("main.js", "fixture"), ("server.mjs", "fixture")],
        )
    };
    f.install(&package("1.0.0"), false).unwrap();
    let p = f.plugin();
    let path = f.home.join("service-bindings.json");
    let key = digest(format!("service-client/v1/{}/table", p.stamp).as_bytes());
    let page = json!({"plugin":"east","stamp":"a".repeat(64)});
    let table = json!({"plugin":"west","stamp":"b".repeat(64)});
    fs::write(
        &path,
        json!({"schema":1,"entries":{
            (p.stamp.clone()):{"meter":page},(key):{"meter":table}
        }})
        .to_string(),
    )
    .unwrap();
    Catalog::load(
        &f.home,
        &f.bundled,
        Some(Change {
            enabled: true,
            allow_frontend: Some(false),
            allow_services: Some(vec!["chart".into()]),
            ..Change::disable(p.name, p.stamp)
        }),
    )
    .unwrap();
    let active = f.plugin();
    let view = active.package_view();
    let installed = &view["installedScope"];
    assert_eq!(view["installScope"]["offers"].as_array().unwrap().len(), 1);
    assert!(view["uiProvides"].is_null());
    assert!(active.linked_installation("table", "meter").is_none());
    assert_eq!(installed["uiProvides"]["panel"], 1);
    assert_eq!(installed["offers"].as_array().unwrap().len(), 2);
    assert_eq!(installed["unavailable"], false);
    let needs = installed["needs"].as_array().unwrap();
    assert_eq!(needs.len(), 3);
    for need in needs {
        assert_eq!(
            need["selected"],
            match need["channel"].as_str() {
                None => page.clone(),
                Some("table") => table.clone(),
                Some("chart") => Value::Null,
                _ => unreachable!(),
            }
        );
    }
    f.toggle(false);
    f.install(&package("2.0.0"), false).unwrap();
    let updated = f.plugin().package_view();
    assert!(
        updated["installedScope"]["needs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|need| need["selected"].is_null())
    );
    fs::write(path, "{").unwrap();
    assert_eq!(
        f.plugin().package_view()["installedScope"]["unavailable"],
        true
    );
}

#[test]
fn mixed_installation_restores_only_the_confirmed_contributions() {
    let f = Fixture::new();
    let mut doc = service_doc("mixed", "forecast", "1.0.0", "weather");
    let ext = &mut doc["extensions"]["local.rmt.workbench"];
    ext["frontend"] = json!({"api":1,"views":["titlebar"],"permissions":["tasks.summary"],"uses":{"navigation":1},"requiresServices":{"forecast":1}});
    let entry = ext["runtimeService"]["executable"]
        .as_str()
        .unwrap()
        .to_owned();
    let bytes = zip(doc, &[(&entry, "fixture"), ("main.js", "fixture")]);
    let preview = f.inspect(&bytes, false).unwrap();
    let scope = &preview["installScope"];
    assert_eq!(scope["mixed"], true);
    assert_eq!(scope["needs"][0]["required"], true);
    assert_eq!(scope["needs"][1]["required"], false);
    assert_eq!(scope["offers"][0]["service"], "forecast");
    f.install(&bytes, false).unwrap();
    let p = f.plugin();
    let enable = |ui: bool, services: Vec<String>| {
        Catalog::load(
            &f.home,
            &f.bundled,
            Some(Change {
                enabled: true,
                allow_frontend: Some(ui),
                allow_services: Some(services),
                ..Change::disable(p.name.clone(), p.stamp.clone())
            }),
        )
    };
    let verify = || validate_runtime_entry(&p.root, &p.name, &p.stamp, &f.home);
    assert!(enable(false, vec![]).is_err());
    assert!(enable(true, vec!["extra".into()]).is_err());
    enable(true, vec![]).unwrap();
    let page = f.plugin();
    assert!(page.enabled && page.runtime.is_none() && page.frontend.is_some());
    assert!(verify().is_err());
    assert!(enable(true, vec!["forecast".into()]).is_err());
    f.toggle(false);
    enable(false, vec!["forecast".into()]).unwrap();
    let native = f.plugin();
    assert!(native.enabled && native.frontend.is_none() && native.runtime.is_some());
    assert!(verify().unwrap().channels.is_none());
    assert!(native.runtime.unwrap().get("channels").is_none());
    f.toggle(false);
    enable(true, vec!["forecast".into()]).unwrap();
    assert!(f.plugin().frontend.is_some());
    verify().unwrap();
}

#[test]
fn frontend_uses_granted_bytes_and_invalidates_changes() {
    let f = Fixture::new();
    let doc = json!({"$schema":SCHEMA,"name":"demo","version":"1.0.0",
        "extensions":{"local.rmt.workbench":{"frontend":{"api":1,"permissions":["tasks.summary"]}}}});
    f.install(
        &zip(
            doc,
            &[
                ("main.js", "export function activate(ctx){}"),
                ("style.css", "body{}"),
            ],
        ),
        false,
    )
    .unwrap();
    assert!(!f.plugin().enabled);
    f.toggle(true);
    let approved = f.plugin();
    assert!(approved.enabled);
    assert_eq!(approved.view()["frontend"], true);
    assert_eq!(approved.frontend.as_ref().unwrap()["isolated"], true);
    assert!(approved.frontend.as_ref().unwrap().get("pinned").is_none());
    fs::write(approved.root.join("main.js"), "changed").unwrap();
    assert_eq!(
        approved.frontend.unwrap()["scripts"]["main.js"],
        "export function activate(ctx){}"
    );
    let changed = f.plugin();
    assert!(!changed.enabled);
    assert_ne!(changed.stamp, approved.stamp);
}

#[test]
fn unverified_default_zip_cannot_bootstrap_trust() {
    let f = Fixture::new();
    let dir = &f.bundled;
    let doc = json!({"$schema":SCHEMA,"name":"rmt-task-center","version":"1.0.0",
        "extensions":{"local.rmt.workbench":{"frontend":{"api":1,"permissions":[]}}}});
    fs::write(
        dir.join("rmt-task-center.zip"),
        zip(doc, &[("main.js", "changed"), ("style.css", "body{}")]),
    )
    .unwrap();
    let warnings = frontend::seed(&f.home, &f.bundled);
    let defaults: Value =
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/defaults.json"))).unwrap();
    assert_eq!(
        !warnings.is_empty(),
        defaults.get("rmt-task-center").is_some()
    );
    assert!(prefs(&f.home).unwrap().is_empty());
    assert!(
        Catalog::load(&f.home, &f.bundled, None)
            .unwrap()
            .plugins
            .is_empty()
    );
}

fn default_ui(version: &str, script: &str) -> Vec<u8> {
    zip(
        json!({"$schema":SCHEMA,"name":"rmt-macro","version":version,
        "extensions":{"local.rmt.workbench":{"frontend":{"api":1,"permissions":["workspace"]}}}}),
        &[("main.js", script)],
    )
}

#[test]
fn startup_updates_only_managed_defaults_and_preserves_user_choices() {
    let old = default_ui("1.0.0", "old");
    let new = default_ui("1.1.0", "new");
    let f = Fixture::new();
    let seed = |bytes: &[u8]| sync_default(&f.home, &f.bundled, "rmt-macro", bytes).unwrap();
    seed(&old);
    let first = f.plugin();
    assert!(!first.enabled);
    assert_eq!(first.pending_review, Some(execution::Review::Proposed));
    f.toggle(true);
    assert!(f.plugin().enabled);
    seed(&default_ui("1.0.0", "changed bytes, no version bump"));
    seed(&default_ui("1.0.0+other", "different build"));
    assert_eq!(f.plugin().stamp, first.stamp);
    assert_eq!(f.plugin().frontend.unwrap()["scripts"]["main.js"], "old");
    seed(&new);
    let updated = f.plugin();
    assert!(!updated.enabled);
    assert_eq!(updated.pending_review, Some(execution::Review::Proposed));
    f.toggle(true);
    assert!(f.plugin().enabled);
    assert_ne!(updated.stamp, first.stamp);
    assert_eq!(updated.version, "1.1.0");
    assert_eq!(
        previous(&f.home, &f.bundled, "rmt-macro").as_deref(),
        Some("1.0.0")
    );
    assert_eq!(updated.frontend.unwrap()["scripts"]["main.js"], "new");
    seed(&new);
    assert_eq!(updated.stamp, f.plugin().stamp);
    f.toggle(false);
    f.rollback().unwrap();
    assert_eq!(origin(&f.home, &f.bundled, "rmt-macro"), "default");
    seed(&new);
    assert_eq!(f.plugin().frontend.unwrap()["scripts"]["main.js"], "old");
    assert!(!f.plugin().enabled);

    let f = Fixture::new();
    let seed = |bytes: &[u8]| sync_default(&f.home, &f.bundled, "rmt-macro", bytes).unwrap();
    seed(&old);
    f.toggle(false);
    seed(&new);
    let disabled = f.plugin();
    assert!(!disabled.enabled);
    assert!(disabled.pending_review.is_none());
    assert_eq!(disabled.frontend.unwrap()["scripts"]["main.js"], "new");
    uninstall(&f.home, &f.bundled, "rmt-macro", &disabled.stamp).unwrap();
    seed(&new);
    assert!(!disabled.root.exists());
}

#[test]
fn same_name_or_locally_edited_plugins_are_not_replaced_at_startup() {
    for manual in [false, true] {
        let f = Fixture::new();
        let old = default_ui("1.0.0", "user copy");
        if manual {
            f.install(&old, false).unwrap();
        } else {
            sync_default(&f.home, &f.bundled, "rmt-macro", &old).unwrap();
            fs::write(f.plugin().root.join("main.js"), "local edit").unwrap();
        }
        f.toggle(true);
        let before = f.plugin();
        sync_default(
            &f.home,
            &f.bundled,
            "rmt-macro",
            &default_ui("1.1.0", "new"),
        )
        .unwrap();
        let after = f.plugin();
        assert_eq!(before.stamp, after.stamp);
        assert!(after.enabled);
    }
}

#[test]
fn default_upgrades_use_semver_precedence() {
    assert!(newer_default("1.10.0", "1.9.9"));
    assert!(newer_default("1.1.0", "1.1.0-rc.1"));
    for (incoming, installed) in [
        ("1.1.0", "1.1.0"),
        ("1.1.0+2", "1.1.0+1"),
        ("1.1.0", "2.0.0"),
        ("1.1.0-rc.1", "1.1.0"),
        ("invalid", "1.0.0"),
        ("1.1.0", "unversioned"),
    ] {
        assert!(
            !newer_default(incoming, installed),
            "{incoming} vs {installed}"
        );
    }
}

#[test]
fn an_installed_workspace_cannot_claim_shell_execution() {
    let f = Fixture::new();
    let doc = json!({"$schema":SCHEMA,"name":"demo","version":"1.0.0",
        "extensions":{"local.rmt.workbench":{"frontend":{"api":1,"permissions":["workspace"],"execution":"shell"}}}});
    let bytes = zip(doc, &[("main.js", "export function activate(ctx){}")]);
    assert!(f.install(&bytes, false).is_err());
}

#[test]
fn external_workspace_uses_public_layout_and_can_upgrade_without_a_new_host() {
    let f = Fixture::new();
    let package = |version: &str, permissions: Value, script: &str| {
        let doc = json!({"$schema":SCHEMA,"name":"sample-editor","version":version,
            "extensions":{"local.rmt.workbench":{"requires":{"capabilities":["sdk.workspace.v2"]},
                "frontend":{"api":1,"permissions":permissions,"layout":true,"views":["content"]}}}});
        zip(
            doc,
            &[
                ("main.js", script),
                (
                    "layout.html",
                    "<template data-view='content'>Editor</template>",
                ),
            ],
        )
    };
    assert!(
        f.install(&package("1.0.0", json!([]), "old"), false)
            .is_err()
    );
    for (version, code) in [("1.0.0", "first"), ("1.0.1", "updated")] {
        f.install(&package(version, json!(["workspace"]), code), false)
            .unwrap();
        let module = f.plugin().frontend.unwrap();
        assert_eq!(module["isolated"], true);
        assert_eq!(module["scripts"]["main.js"], code);
        assert!(module.get("pinned").is_none());
    }
}

fn service_doc(name: &str, id: &str, version: &str, source: &str) -> Value {
    json!({"$schema":SCHEMA, "name":name, "version":version,
        "extensions":{"local.rmt.workbench":{
            "requires":{"capabilities":["services.capabilities.v1","services.storage.v1","services.inputs.v1"]},
            "runtimeService":{
                "api":1, "provides":{(id):1},"taskSource":source,
                "executable":format!("bin/engine{}",std::env::consts::EXE_SUFFIX),
                "permissions":["window.session","data.private","journal.write","tools.catalog","tools.remember","service.inputs"],
                "inputs":["REGION"],
                "background":true,"contract":{"requires":["service.read"],"shortcuts":true,
                    "toolSets":{"actions":"automation"},
                    "operations":{"pick":{"picker":"image"},"approve":{"approval":{"kind":"action","field":"mode","target":"id","choices":{"apply":"应用"}}},
                                  "lookup":{"runAuthority":"other"}}
                }
            }
        }}
    })
}

fn service_zip(doc: Value) -> Vec<u8> {
    let entry = format!("bin/engine{}", std::env::consts::EXE_SUFFIX);
    zip(doc, &[(&entry, "fixture")])
}

#[test]
fn retired_grants_block_execution_until_an_independently_verified_upgrade() {
    let name = "example-weather";
    for enabled in [true, false] {
        let f = Fixture::new();
        let mut doc = service_doc(name, "weather", "1.0.0", "forecasts");
        let spec = &mut doc["extensions"]["local.rmt.workbench"]["runtimeService"];
        spec.as_object_mut().unwrap().remove("inputs");
        spec["permissions"] = json!(["service.environment"]);
        spec["environment"] = json!(["REGION"]);
        spec["contract"]["operations"]["approve"]["approval"] = json!("decision");
        let old = service_zip(doc);
        assert!(f.inspect(&old, false).is_err());
        // Reproduce a prior installation without asking the current installer
        // to accept a retired capability. Its original receipt binds all bytes.
        let area = Area::new(&f.home, &f.bundled, false).unwrap();
        let path = area.dir.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::create_dir_all(&area.state).unwrap();
        Package::open(&old).unwrap().unpack(Some(&path)).unwrap();
        let receipt = json!({"name":name,"folder":name,"revision":"prior","source":"default",
            "current":tree(&path).unwrap(),"backup":null,"version":null});
        fs::write(area.state.join(format!("{name}.json")), receipt.to_string()).unwrap();
        let stamp = f.plugin().stamp;
        let setting = if enabled { stamp.clone() } else { "off".into() };
        save_prefs(&f.home, &BTreeMap::from([(name.into(), setting.clone())])).unwrap();
        let legacy = f.plugin();
        assert!(!legacy.enabled && legacy.assessment.problem.is_some());
        assert!(validate_runtime_entry(&path, name, &stamp, &f.home).is_err());
        assert!(
            Catalog::load(
                &f.home,
                &f.bundled,
                Some(Change {
                    allow_frontend: None,
                    allow_services: None,
                    wait_id: None,
                    name: name.into(),
                    stamp: stamp.clone(),
                    enabled: true
                })
            )
            .is_err()
        );
        assert_eq!(prefs(&f.home).unwrap()[name], setting);
        let alternative = service_doc("preinstalled", "weather", "1.0.0", "other");
        assert_eq!(
            service::has_other_provider(
                &f.home,
                "preinstalled",
                &alternative["extensions"]["local.rmt.workbench"]["runtimeService"],
                &prefs(&f.home).unwrap(),
            )
            .unwrap(),
            enabled
        );
        let new = service_zip(service_doc(name, "weather", "2.0.0", "forecasts"));
        sync_default(&f.home, &f.bundled, name, &new).unwrap();
        let p = f.plugin();
        assert_ne!(p.stamp, stamp);
        assert_eq!(p.version, "2.0.0");
        assert!(!p.enabled);
        assert_eq!(p.pending_review.is_some(), enabled);
        if enabled {
            f.toggle(true);
            assert!(f.plugin().enabled);
        }
        assert_eq!(
            previous(&f.home, &f.bundled, name).as_deref(),
            Some("1.0.0")
        );
        assert!(validate_runtime_entry(&path, name, &stamp, &f.home).is_err());
    }
}

#[test]
fn service_providers_are_normal_packages_bound_to_the_installed_bytes() {
    for (name, id) in [("alternative", "macro"), ("rmt-ai-service", "ai")] {
        let f = Fixture::new();
        let package = |version| service_zip(service_doc(name, id, version, "job"));
        f.install(&package("1.0.0"), false).unwrap();
        let p = f.plugin();
        assert!(!p.bundled && !p.enabled);
        let verify = || validate_runtime_entry(&p.root, name, &p.stamp, &f.home);
        assert!(verify().is_err());
        f.toggle(true);
        verify().unwrap();
        assert!(f.install(&package("2.0.0"), false).is_err());
        f.toggle(false);
        f.install(&package("2.0.0"), false).unwrap();
        assert_eq!(f.rollback().unwrap()["version"], "1.0.0");
        f.toggle(true);
        assert!(
            verify().is_err(),
            "restoring bytes must not restore an old grant"
        );
        let p = f.plugin();
        fs::write(
            p.root
                .join(format!("bin/engine{}", std::env::consts::EXE_SUFFIX)),
            "changed",
        )
        .unwrap();
        assert!(validate_runtime_entry(&p.root, name, &p.stamp, &f.home).is_err());
        assert!(!f.plugin().enabled);
    }
}

#[test]
fn service_entry_and_capability_claims_are_validated_before_installation() {
    let f = Fixture::new();
    let base = service_doc("third-party", "ai", "1.0.0", "chat");
    for (key, value) in [
        ("executable", json!("bin/../engine.exe")),
        ("executable", json!("bin/sub/engine.exe")),
        ("executable", json!("bin/NUL.exe")),
        ("script", json!("server.mjs")),
        ("permissions", json!(["tools.unknown"])),
        ("provides", json!({"runtime":1})),
        ("background", json!(1)),
        ("taskSource", json!("fake.service")),
        ("contract", json!({"requires":["read"],"shortcuts":1})),
        (
            "contract",
            json!({"requires":["read"],"initializer":"missing","operations":{}}),
        ),
        (
            "contract",
            json!({"requires":["read"],"initializer":"pick","operations":{"pick":{"picker":"file"}}}),
        ),
        (
            "contract",
            json!({"requires":["read"],"operations":{"op":{"picker":"unknown"}}}),
        ),
        (
            "contract",
            json!({"requires":["read"],"operations":{"op":{"approval":"unknown"}}}),
        ),
        (
            "contract",
            json!({"requires":["read"],"operations":{"op":{"runAuthority":false}}}),
        ),
    ] {
        let mut doc = base.clone();
        let spec = &mut doc["extensions"]["local.rmt.workbench"]["runtimeService"];
        spec[key] = value;
        assert!(service::validate(spec).is_err(), "{key}");
        assert!(f.inspect(&service_zip(doc), false).is_err());
    }
    let mut script = base;
    let spec = &mut script["extensions"]["local.rmt.workbench"]["runtimeService"];
    spec.as_object_mut().unwrap().remove("executable");
    spec["script"] = json!("server.mjs");
    f.install(&zip(script, &[("server.mjs", "fixture")]), false)
        .unwrap();
}

#[test]
fn selected_service_cannot_be_displaced_by_a_default_or_a_duplicate_source() {
    let f = Fixture::new();
    let first = service_zip(service_doc("chosen", "macro", "1.0.0", "jobs"));
    f.install(&first, false).unwrap();
    f.toggle(true);
    let seed = service_zip(service_doc("rmt-macro-service", "macro", "1.0.0", "other"));
    sync_default(&f.home, &f.bundled, "rmt-macro-service", &seed).unwrap();
    let same_source = service_zip(service_doc("another", "unrelated", "1.0.0", "jobs"));
    f.install(&same_source, false).unwrap();
    let load = |change| Catalog::load(&f.home, &f.bundled, change);
    let catalog = load(None).unwrap();
    let proposed = catalog
        .plugins
        .iter()
        .find(|p| p.name == "rmt-macro-service")
        .unwrap();
    assert_eq!(proposed.pending_review, Some(execution::Review::Individual));
    assert!(
        execution::Proposal::review(
            &catalog,
            &json!({"items":[{"name":proposed.name,"stamp":proposed.stamp}]})
        )
        .is_err()
    );
    let change = |name: &str, enabled| {
        let p = catalog.plugins.iter().find(|p| p.name == name).unwrap();
        Some(Change {
            allow_frontend: None,
            allow_services: None,
            wait_id: None,
            name: p.name.clone(),
            stamp: p.stamp.clone(),
            enabled,
        })
    };
    assert_eq!(
        catalog
            .plugins
            .iter()
            .filter(|p| p.enabled)
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["chosen"]
    );
    let before = prefs(&f.home).unwrap();
    for duplicate in ["rmt-macro-service", "another"] {
        assert!(load(change(duplicate, true)).is_err());
        assert_eq!(prefs(&f.home).unwrap(), before);
    }
    load(change("chosen", false)).unwrap();
    load(change("rmt-macro-service", true)).unwrap();
    let mut old = prefs(&f.home).unwrap();
    old.insert("chosen".to_owned(), change("chosen", true).unwrap().stamp);
    save_prefs(&f.home, &old).unwrap();
    assert!(
        load(None)
            .unwrap()
            .plugins
            .iter()
            .any(|p| p.name == "rmt-macro-service" && p.enabled)
    );
    assert!(load(change("chosen", true)).is_err());
    // Exercise an actual tie between two explicitly granted revisions.
    old.insert("chosen".to_owned(), before["chosen"].clone());
    save_prefs(&f.home, &old).unwrap();
    assert!(load(None).unwrap().plugins.iter().all(|p| !p.enabled));
    assert_eq!(prefs(&f.home).unwrap(), old);
    load(change("chosen", true)).unwrap();
    assert_eq!(prefs(&f.home).unwrap()["rmt-macro-service"], "off");
    assert!(
        load(None)
            .unwrap()
            .plugins
            .iter()
            .any(|p| p.name == "chosen" && p.enabled)
    );
}

#[test]
fn verified_service_defaults_respect_existing_choices_and_uninstall() {
    let name = "rmt-macro-service";
    let doc = service_doc(name, "macro", "1.0.0", "macro").to_string();
    let entry = format!("bin/engine{}", std::env::consts::EXE_SUFFIX);
    let program = vec![0u8; 1024 * 1024 + 1];
    let files = BTreeMap::from([
        ("plugin.json".to_string(), digest(doc.as_bytes())),
        (entry.clone(), digest(&program)),
    ]);
    for setting in [None, Some("off".to_owned()), Some("a".repeat(64))] {
        let f = Fixture::new();
        let source = f.bundled.join(name);
        fs::create_dir_all(source.join("bin")).unwrap();
        fs::write(source.join("plugin.json"), &doc).unwrap();
        fs::write(source.join(&entry), "tampered").unwrap();
        assert!(frontend::service_package(&source, &files).is_err());
        fs::write(source.join(&entry), &program).unwrap();
        let bytes = frontend::service_package(&source, &files).unwrap();
        if let Some(s) = setting.clone() {
            save_prefs(&f.home, &BTreeMap::from([(name.to_owned(), s)])).unwrap();
        }
        let seed = || sync_default(&f.home, &f.bundled, name, &bytes).unwrap();
        seed();
        if let Some(choice) = setting {
            // 无安装回执时不能靠名称认领用户选择，或恢复已移除的包。
            assert!(!f.home.join("plugins").join(name).exists());
            assert_eq!(prefs(&f.home).unwrap()[name], choice);
            continue;
        }
        let p = f.plugin();
        assert!(!p.enabled);
        assert!(p.pending_review.is_some());
        assert_eq!(p.root, f.home.join("plugins").join(name));
        assert_eq!(origin(&f.home, &f.bundled, name), "default");
        f.toggle(false);
        uninstall(&f.home, &f.bundled, name, &p.stamp).unwrap();
        seed();
        assert!(
            Catalog::load(&f.home, &f.bundled, None)
                .unwrap()
                .plugins
                .is_empty()
        );
        f.install(&bytes, false).unwrap();
        assert!(!f.plugin().enabled);
        f.toggle(true);
        assert!(f.plugin().enabled);
    }
}

#[test]
fn invalid_delegation_never_hides_a_package_or_restores_execute_permission_on_repair() {
    let examples: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/delegation.json")).unwrap();
    for name in ["relay", "client-a", "writer"] {
        let f = Fixture::new();
        let make = |version: &str, settings: &Value| {
            zip(
                json!({"$schema":SCHEMA,"name":name,"version":version,
                "extensions":{"local.rmt.workbench":settings}}),
                &[
                    ("main.js", "export function activate(){}"),
                    ("server.mjs", "export {}"),
                ],
            )
        };
        let mut damaged = examples[name].clone();
        if name == "writer" {
            damaged["delegatedOutputs"]["store/append"] = json!(["artifact", "artifact"]);
        } else {
            damaged["requires"]["capabilities"] = json!([]);
        }
        let original = make("1.0.0", &damaged);
        assert!(
            f.inspect(&original, false).is_err(),
            "{name}: invalid package preview"
        );
        let root = f.home.join("plugins").join(name);
        fs::create_dir_all(&root).unwrap();
        Package::open(&original)
            .unwrap()
            .unpack(Some(&root))
            .unwrap();
        let bytes = fs::read(root.join("plugin.json")).unwrap();
        let data = f.home.join("plugin-data").join(format!("p-{name}"));
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("original"), b"untouched").unwrap();
        let pending = f.plugin();
        assert_eq!(pending.name, name);
        assert!(pending.assessment.problem.is_some());
        let old = pending.stamp;
        save_prefs(&f.home, &BTreeMap::from([(name.to_owned(), old.clone())])).unwrap();
        assert!(!f.plugin().enabled);
        let enable = Change {
            allow_frontend: None,
            allow_services: None,
            wait_id: None,
            name: name.into(),
            stamp: old.clone(),
            enabled: true,
        };
        assert!(Catalog::load(&f.home, &f.bundled, Some(enable)).is_err());
        assert_eq!(prefs(&f.home).unwrap()[name], old);
        assert_eq!(fs::read(root.join("plugin.json")).unwrap(), bytes);
        let repaired = make("1.1.0", &examples[name]);
        f.install(&repaired, false).unwrap();
        let current = f.plugin();
        assert!(current.assessment.problem.is_none(), "{name}");
        assert_ne!(current.stamp, old);
        assert!(!current.enabled);
        assert_eq!(fs::read(data.join("original")).unwrap(), b"untouched");
    }
}
