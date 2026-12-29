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
    println!("cargo:rerun-if-changed=packs/frontend.json");
    let files: BTreeMap<String, Vec<String>> =
        serde_json::from_slice(&fs::read("packs/frontend.json").unwrap()).unwrap();
    let mut hashes = BTreeMap::new();
    let minimal = env::var_os("CARGO_FEATURE_NATIVE_SERVICES").is_none();
    let mut workbench = BTreeMap::new();
    for file in ["index.html", "shell.js", "plugin.json"] {
        let path = format!("packs/workbench/{file}");
        println!("cargo:rerun-if-changed={path}");
        if !minimal && let Ok(bytes) = fs::read(path) {
            workbench.insert(file, digest(&bytes));
        }
    }
    for (name, mut paths) in files {
        if minimal {
            continue;
        }
        let dir = format!("packs/{}", name.strip_prefix("rmt-").unwrap());
        let doc: serde_json::Value =
            serde_json::from_slice(&fs::read(format!("{dir}/plugin.json")).unwrap()).unwrap();
        assert_eq!(doc["name"], name);
        let frontend = &doc["extensions"]["local.rmt.workbench"]["frontend"];
        if let Some(modules) = frontend["modules"].as_array() {
            paths.extend(modules.iter().map(|v| v.as_str().unwrap().to_owned()));
        }
        let mut package = BTreeMap::new();
        for path in paths {
            let file = format!("{dir}/{path}");
            println!("cargo:rerun-if-changed={file}");
            package.insert(path, digest(&fs::read(file).unwrap()));
        }
        let version = doc["version"]
            .as_str()
            .expect("missing default plugin version");
        hashes.insert(name, serde_json::json!({"version":version,"files":package}));
    }
    // Staging supplies already-built launchers. This table is used only
    // to verify a distribution copy before installing it as a normal plugin.
    println!("cargo:rerun-if-changed=packs/services.json");
    println!("cargo:rerun-if-env-changed=RMT_STAGED_SERVICES");
    if !minimal && let Some(base) = env::var_os("RMT_STAGED_SERVICES") {
        let base = PathBuf::from(base);
        let services: Vec<String> =
            serde_json::from_slice(&fs::read("packs/services.json").unwrap()).unwrap();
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
