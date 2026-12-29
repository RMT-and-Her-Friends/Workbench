use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, fs, path::PathBuf};

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        write!(&mut hex, "{b:02x}").unwrap();
    }
    hex
}

fn main() {
    // Only the allowlist ships in the executable. The ZIPs can be removed,
    // installed or updated independently through the normal plugin manager.
    let minimal = env::var_os("CARGO_FEATURE_NATIVE_SERVICES").is_none();
    let files: BTreeMap<String, Vec<String>> = if minimal {
        BTreeMap::new()
    } else {
        println!("cargo:rerun-if-changed=packs/frontend.json");
        serde_json::from_slice(&fs::read("packs/frontend.json").unwrap()).unwrap()
    };
    // Only explicitly registered compatibility data is part of a host.
    // The release inventory consumes this same set of inputs.
    println!("cargo:rerun-if-changed=packs/host-inputs.json");
    let inputs: BTreeMap<String, BTreeMap<String, String>> =
        serde_json::from_slice(&fs::read("packs/host-inputs.json").unwrap()).unwrap();
    assert_eq!(inputs.len(), 2);
    assert!(
        minimal
            || inputs["storage"]
                .keys()
                .all(|name| files.contains_key(name))
    );
    let kit = if minimal {
        serde_json::Value::Null
    } else {
        println!("cargo:rerun-if-changed=ui/kit");
        serde_json::from_slice(&fs::read("ui/kit/library.json").unwrap()).unwrap()
    };
    let mut hashes = BTreeMap::new();
    let mut migrations = BTreeMap::new();
    let mut shell_version = None;
    let mut workbench = BTreeMap::new();
    // The staging tool hashes generated JS before archiving. A bare cargo
    // build has no staged modules, so it cannot grant trust to those packages.
    println!("cargo:rerun-if-env-changed=RMT_STAGED_MODULES");
    let generated: BTreeMap<String, BTreeMap<String, String>> = env::var("RMT_STAGED_MODULES")
        .map(|s| serde_json::from_str(&s).unwrap())
        .unwrap_or_default();
    'plugin: for (name, mut paths) in files {
        let dir = match name.as_str() {
            "rmt-workbench-ui" => "packs/workbench".to_owned(),
            _ => format!("packs/{}", name.strip_prefix("rmt-").unwrap()),
        };
        // Pre-namespace storage is owned by the original distribution. Only
        // accept migration rules compiled with this host, never from a ZIP.
        println!("cargo:rerun-if-changed={dir}");
        if let Some(rules) = inputs["storage"].get(&name) {
            println!("cargo:rerun-if-changed={rules}");
            let fields: BTreeMap<String, Vec<String>> =
                serde_json::from_slice(&fs::read(rules).unwrap()).unwrap();
            assert!(fields.iter().all(|(kind, keys)| {
                matches!(kind.as_str(), "keys" | "prefixes")
                    && keys
                        .iter()
                        .all(|key| !key.is_empty() && !key.starts_with("workbench."))
            }));
            migrations.insert(name.clone(), fields);
        }
        let doc: serde_json::Value =
            serde_json::from_slice(&fs::read(format!("{dir}/plugin.json")).unwrap()).unwrap();
        assert_eq!(doc["name"], name);
        let ext = &doc["extensions"]["local.rmt.workbench"];
        let frontend = ext.get("workbench").unwrap_or(&ext["frontend"]);
        if let Some(modules) = frontend["modules"].as_array() {
            paths.extend(modules.iter().map(|v| v.as_str().unwrap().to_owned()));
        }
        let config = PathBuf::from(&dir).join("ui-build.json");
        let uses_kit = config.exists();
        if uses_kit {
            let descriptor: serde_json::Value =
                serde_json::from_slice(&fs::read(config).unwrap()).unwrap();
            assert_eq!(descriptor["library"], kit["name"]);
        }
        let mut package = BTreeMap::new();
        for path in paths {
            let local = PathBuf::from(&dir).join(&path);
            let shared = uses_kit && !local.exists();
            let hash = if shared {
                let workspace = frontend["layout"] == true;
                if workspace && kit["theme"]["module"] == path {
                    // Only the theme is serialized during packaging. A bare
                    // build cannot bless a package without that generated input.
                    let Some(hash) = generated.get(&name).and_then(|m| m.get(&path)) else {
                        assert!(env::var_os("RMT_STAGED_SERVICES").is_none());
                        continue 'plugin;
                    };
                    hash.clone()
                } else {
                    let extra = if workspace {
                        &kit["workspace"]
                    } else {
                        &kit["theme"]["styles"]
                    };
                    assert!(
                        [&kit["shared"], extra].into_iter().any(|set| set
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|f| f == &path))
                    );
                    digest(&fs::read(PathBuf::from("ui/kit").join(&path)).unwrap())
                }
            } else {
                digest(&fs::read(&local).unwrap_or_else(|e| panic!("{}: {e}", local.display())))
            };
            assert!(package.insert(path, hash).is_none());
        }
        let version = doc["version"]
            .as_str()
            .expect("missing default plugin version");
        if ext.get("workbench").is_some() {
            assert_eq!(name, "rmt-workbench-ui");
            shell_version = Some(version.to_owned());
            workbench = package;
            continue;
        }
        hashes.insert(name, serde_json::json!({"version":version,"files":package}));
    }
    // A standalone build has no shell sources and accepts signed plugins.
    let shell_version = if minimal {
        "0.0.0".to_owned()
    } else {
        shell_version.expect("missing default workbench in packs/frontend.json")
    };
    println!("cargo:rustc-env=RMT_WORKBENCH_UI_VERSION={shell_version}");
    // Staging supplies already-built launchers. This table is used only
    // to verify a distribution copy before installing it as a normal plugin.
    println!("cargo:rerun-if-changed=packs/services.json");
    println!("cargo:rerun-if-env-changed=RMT_STAGED_SERVICES");
    let services: Vec<String> =
        serde_json::from_slice(&fs::read("packs/services.json").unwrap()).unwrap();
    // These names describe old tool metadata formats, not live providers.
    // They never grant a service or plugin access to a resource.
    let mut legacy = std::collections::BTreeSet::new();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    for (name, file) in &inputs["capabilities"] {
        assert!(services.contains(name));
        println!("cargo:rerun-if-changed={file}");
        let names: BTreeMap<String, Vec<String>> =
            serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        for (platform, ids) in names {
            if platform == "all" || platform == os {
                legacy.extend(ids);
            }
        }
    }
    if !minimal && let Some(base) = env::var_os("RMT_STAGED_SERVICES") {
        let base = PathBuf::from(base);
        for name in services {
            let dir = base.join(&name);
            let manifest = dir.join("plugin.json");
            println!("cargo:rerun-if-changed={}", manifest.display());
            let bytes = fs::read(manifest).unwrap();
            let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(doc["name"], name);
            let entry = doc["extensions"]["local.rmt.workbench"]["runtimeService"]["executable"]
                .as_str()
                .unwrap();
            let suffix = if env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
                ".exe"
            } else {
                ""
            };
            assert_eq!(entry, format!("bin/{name}{suffix}"));
            let path = entry;
            let file = dir.join(path);
            println!("cargo:rerun-if-changed={}", file.display());
            let mut files = BTreeMap::new();
            files.insert("plugin.json", digest(&bytes));
            files.insert(path, digest(&fs::read(file).unwrap()));
            let package =
                serde_json::json!({"version":doc["version"],"files":files,"service":true});
            assert!(hashes.insert(name, package).is_none());
        }
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    compile_host_contract(&out, &os, legacy);
    fs::write(
        out.join("storage-migrations.json"),
        serde_json::to_vec(&migrations).unwrap(),
    )
    .unwrap();
    fs::write(
        out.join("workbench.json"),
        serde_json::to_vec(&workbench).unwrap(),
    )
    .unwrap();
    fs::write(
        out.join("defaults.json"),
        serde_json::to_vec(&hashes).unwrap(),
    )
    .unwrap();
}

// Release checks and runtime dispatch consume the same public declaration.
// The host uses only the selected platform and explicit legacy contributions.
fn compile_host_contract(
    out: &std::path::Path,
    os: &str,
    mut legacy: std::collections::BTreeSet<String>,
) {
    const PATH: &str = "src/platform/host.json";
    println!("cargo:rerun-if-changed={PATH}");
    let doc: serde_json::Value = serde_json::from_slice(&fs::read(PATH).unwrap()).unwrap();
    let mut constants = String::new();
    for (field, id) in [
        ("frontend", "FRONTEND_API"),
        ("workbench", "WORKBENCH_API"),
        ("runtimeService", "RUNTIME_API"),
    ] {
        let version = doc["api"][field]
            .as_u64()
            .filter(|v| *v > 0 && *v <= u32::MAX as u64)
            .unwrap();
        constants.push_str(&format!("pub const {id}:u32={version};\n"));
    }
    let platform = |field: &str| {
        let lists: BTreeMap<String, Vec<String>> =
            serde_json::from_value(doc[field].clone()).unwrap();
        lists
            .into_iter()
            .filter(|(name, _)| name == "all" || name == os)
            .flat_map(|(_, items)| items)
            .collect::<std::collections::BTreeSet<_>>()
    };
    legacy.extend(platform("capabilities"));
    let available: Vec<String> =
        serde_json::from_value(doc["workbenchHandshake"]["available"].clone()).unwrap();
    let required: Vec<String> =
        serde_json::from_value(doc["workbenchHandshake"]["required"].clone()).unwrap();
    assert!(!required.is_empty() && required.iter().all(|n| available.contains(n)));
    for (name, items) in [
        ("CAPABILITIES", legacy),
        ("DESKTOP", platform("desktop")),
        ("SHELL_AVAILABLE", available.into_iter().collect()),
        ("SHELL_REQUIRED", required.into_iter().collect()),
    ] {
        let set: Vec<_> = items.into_iter().collect();
        constants.push_str(&format!("pub const {name}:&[&str]=&{set:?};\n"));
    }
    fs::write(out.join("host-contract.rs"), constants).unwrap();
}
