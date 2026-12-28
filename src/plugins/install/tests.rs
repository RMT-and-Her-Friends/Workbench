use super::*;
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
    assert!(!off.enabled && off.compatibility_error.is_none());
    assert_eq!(off.launches.len(), 1);
    f.toggle(true);
    let on = f.plugin();
    assert!(on.enabled && !on.services_ready());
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
    assert!(original.enabled && !path.exists());
    f.toggle(false);
    f.install(&community("1.0.0", "one"), false).unwrap();
    let load = |change| Catalog::load(&f.home, &f.bundled, change);
    let demo = load(None).unwrap().plugins.pop().unwrap();
    let enable = |p: &Plugin| {
        Some(Change {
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

#[test]
fn interrupted_publish_restores_only_the_original_folder() {
    let f = Fixture::new();
    f.install(&community("1.0.0", "one"), false).unwrap();
    let p = f.plugin();
    let area = Area::new(&f.home, &f.bundled, false).unwrap();
    let mut r = area.receipt("demo").unwrap().unwrap();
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
