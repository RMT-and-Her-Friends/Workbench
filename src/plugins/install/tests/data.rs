use super::*;

fn package(version: &str, body: &str) -> Vec<u8> {
    zip(
        json!({"$schema":SCHEMA,"name":"demo","version":version,
        "extensions":{"local.rmt.workbench":{"requires":{"runtime":{"node":">=22"}},
            "frontend":{"api":1,"permissions":["storage","configuration"]}}}}),
        &[
            ("main.js", body),
            (
                "mcp.json",
                r#"{"$schema":"https://agent-plugins.org/schemas/1.1.0/mcp.schema.json","mcpServers":{"demo":{"type":"stdio","command":"node","args":["${PLUGIN_DATA}"]}}}"#,
            ),
        ],
    )
}

fn address(plugin: &Plugin) -> PathBuf {
    let launch = &plugin.launches[0].1;
    assert_eq!(launch.env["PLUGIN_DATA"], launch.args[0]);
    PathBuf::from(&launch.env["PLUGIN_DATA"])
}

#[test]
fn a_new_source_never_receives_old_data_just_by_claiming_the_same_package() {
    let f = Fixture::new();
    let original = package("1.0.0", "source a");
    let other = package("1.1.0", "source b");
    let legacy = f.home.join("plugin-data/p-demo");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("personal"), "legacy").unwrap();
    f.install(&original, true).unwrap();
    let first = f.plugin();
    let path = address(&first);
    assert_ne!(path, legacy);
    assert!(!path.exists());
    f.toggle(true);
    if f.plugin().services_ready() {
        assert!(path.is_dir());
    } else {
        fs::create_dir_all(&path).unwrap();
    }
    fs::write(path.join("notes"), "private").unwrap();
    f.toggle(false);
    f.install(&other, false).unwrap();
    let replacement = f.plugin();
    assert_ne!(address(&replacement), path);
    assert!(!address(&replacement).join("notes").exists());
    assert!(!replacement.enabled);
    f.rollback().unwrap();
    let restored = f.plugin();
    assert_ne!(restored.stamp, first.stamp);
    assert!(!restored.enabled);
    assert_eq!(address(&restored), path);
    assert_eq!(fs::read(path.join("notes")).unwrap(), b"private");
    assert_eq!(fs::read(legacy.join("personal")).unwrap(), b"legacy");
}

#[test]
fn verified_updates_keep_data_but_neither_local_updates_nor_file_edits_can_borrow_it() {
    let f = Fixture::new();
    let original = package("1.0.0", "one");
    let update = package("2.0.0", "two");
    f.install(&original, true).unwrap();
    let first = f.plugin();
    f.install(&update, true).unwrap();
    let second = f.plugin();
    assert_ne!(second.stamp, first.stamp);
    assert_eq!(address(&first), address(&second));
    assert!(!second.enabled);
    fs::write(second.root.join("main.js"), "different").unwrap();
    let edited = f.plugin();
    assert_ne!(address(&second), address(&edited));
    assert_eq!(address(&edited), address(&f.plugin()));

    let other = Fixture::new();
    other.install(&original, false).unwrap();
    let prior = address(&other.plugin());
    other.install(&update, false).unwrap();
    assert_ne!(address(&other.plugin()), prior);
    other.rollback().unwrap();
    assert_eq!(address(&other.plugin()), prior);
    let stamp = other.plugin().stamp;
    uninstall(&other.home, &other.bundled, "demo", &stamp).unwrap();
    other.install(&original, false).unwrap();
    assert_ne!(address(&other.plugin()), prior);
}

#[test]
fn reinstalling_the_same_verified_package_keeps_data_but_requires_new_execution_approval() {
    use crate::plugins::erasure::Erasure;

    let f = Fixture::new();
    let bytes = package("1.0.0", "release");
    f.install(&bytes, true).unwrap();
    f.toggle(true);
    let first = f.plugin();
    let grant = prefs(&f.home).unwrap()[&first.name].clone();
    assert!(first.enabled && first.trusted(Some(&grant)));
    first.owner.prepare_tools().unwrap();
    fs::write(first.owner.tools().join("notes"), b"private").unwrap();
    f.toggle(false);
    uninstall(&f.home, &f.bundled, &first.name, &first.stamp).unwrap();

    let catalog = Directory::open(&f.home).0.snapshot();
    let list = catalog
        .storage_request("plugins.storage.retained", &json!({}))
        .unwrap();
    let item = &list["items"][0];
    assert_eq!(item["owner"], first.owner.key());
    assert_eq!(item["sourceKind"], "distribution");
    assert_eq!(item["installed"], false);
    let target = json!({"name":first.name,"owner":first.owner.key()});
    let offer = catalog
        .storage_request("plugins.storage.erasePreview", &target)
        .unwrap();
    let approval = Erasure::review(&catalog, &offer).unwrap();
    assert!(approval.text().contains("资料来源　已卸载 · 发行资料"));

    f.install(&bytes, true).unwrap();
    let reinstalled = f.plugin();
    assert_eq!(reinstalled.owner, first.owner);
    assert_eq!(
        fs::read(reinstalled.owner.tools().join("notes")).unwrap(),
        b"private"
    );
    assert_ne!(reinstalled.stamp, first.stamp);
    assert!(!reinstalled.enabled);
    assert!(!reinstalled.trusted(Some(&grant)));
    f.toggle(true);
    assert!(f.plugin().enabled);
    assert_ne!(prefs(&f.home).unwrap()[&first.name], grant);
}

#[test]
fn copying_a_manual_tree_does_not_restore_data_after_explicit_removal() {
    let f = Fixture::new();
    let root = f.home.join("plugins/other-folder");
    let unpack = || {
        fs::create_dir_all(&root).unwrap();
        let bytes = package("1.0.0", "manual");
        Package::open(&bytes).unwrap().unpack(Some(&root)).unwrap();
    };
    unpack();
    let prior = f.plugin();
    assert_eq!(address(&prior), address(&f.plugin()));
    uninstall(&f.home, &f.bundled, "demo", &prior.stamp).unwrap();
    unpack();
    assert_ne!(address(&prior), address(&f.plugin()));
}

#[test]
fn an_invalid_owner_receipt_blocks_the_install_without_recreating_a_name_directory() {
    let f = Fixture::new();
    f.install(&package("1.0.0", "first"), false).unwrap();
    let root = f.plugin().root;
    let receipt = f.home.join(".rmt-plugin-install/demo.json");
    let mut raw: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    raw["data"] = json!({"copy":"../someone-else"});
    let damaged = serde_json::to_vec(&raw).unwrap();
    fs::write(&receipt, &damaged).unwrap();
    assert!(Plugin::discover(root, false, &f.home).is_err());
    assert!(f.install(&package("1.1.0", "second"), true).is_err());
    assert_eq!(fs::read(&receipt).unwrap(), damaged);
    assert!(!f.home.join("plugin-data").exists());
}

#[test]
fn failure_to_prepare_a_private_directory_never_falls_back_to_another_copy() {
    let f = Fixture::new();
    f.install(&package("1.0.0", "first"), false).unwrap();
    let original = f.plugin();
    let data = address(&original);
    let bucket = data.parent().unwrap().parent().unwrap();
    fs::create_dir_all(bucket.parent().unwrap()).unwrap();
    fs::write(bucket, b"keep").unwrap();
    assert!(original.owner.prepare_tools().is_err());
    assert!(!data.exists());
    assert_eq!(fs::read(bucket).unwrap(), b"keep");
    assert!(!f.home.join("plugin-data/p-demo").exists());
}

#[test]
fn redirecting_the_owner_directory_cannot_create_a_child_outside_the_bucket() {
    let f = Fixture::new();
    f.install(&package("1.0.0", "first"), false).unwrap();
    let p = f.plugin();
    let data = address(&p);
    let base = data.parent().unwrap();
    let elsewhere = base.parent().unwrap().join("neighbor");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&elsewhere, base).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let leaf = base.file_name().unwrap().to_str().unwrap();
        assert!(hash(leaf));
        let output = std::process::Command::new("cmd.exe")
            .current_dir(base.parent().unwrap())
            .args(["/d", "/c", "mklink", "/J", leaf, "neighbor"])
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    assert!(p.owner.prepare_tools().is_err());
    assert!(!elsewhere.join("tools").exists());
    #[cfg(windows)]
    fs::remove_dir(base).unwrap();
}
