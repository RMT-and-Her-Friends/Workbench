use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    compile_host_contract(&out, &os);
    compile_distribution(&out, &os);
}

// Packaging computes the digests from the exact files it stages. Cargo alone
// never reads a workspace, service, or distribution's package selection.
fn compile_distribution(out: &Path, os: &str) {
    println!("cargo:rerun-if-env-changed=RMT_DISTRIBUTION_MANIFEST");
    println!("cargo:rustc-check-cfg=cfg(minimal_host)");
    let manifest = match env::var_os("RMT_DISTRIBUTION_MANIFEST") {
        None => json!({"workbench":{"version":"0.0.0","files":{}},"plugins":{}}),
        Some(path) => {
            let path = PathBuf::from(path);
            println!("cargo:rerun-if-changed={}", path.display());
            let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(doc["schema"], 1);
            assert_eq!(doc["os"], os);
            assert_eq!(doc["host"], env!("CARGO_PKG_VERSION"));
            if doc.get("workbench") == Some(&Value::Null) {
                assert!(doc["plugins"].as_object().unwrap().is_empty());
                println!("cargo:rustc-cfg=minimal_host");
                json!({"workbench":{"version":"0.0.0","files":{}},"plugins":{}})
            } else {
                assert!(doc["workbench"]["files"]["index.html"].is_string());
                assert!(doc["workbench"]["files"]["plugin.json"].is_string());
                doc
            }
        }
    };
    let shell = &manifest["workbench"];
    let shell_name = if shell["files"]["plugin.json"].is_string() {
        let name = shell["name"].as_str().expect("缺少发行外壳名称");
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        );
        assert!(manifest["plugins"].get(name).is_none());
        name
    } else {
        ""
    };
    println!("cargo:rustc-env=RMT_WORKBENCH_UI_NAME={shell_name}");
    let version = shell["version"].as_str().unwrap();
    assert!(!version.is_empty() && !version.contains(char::is_control));
    println!("cargo:rustc-env=RMT_WORKBENCH_UI_VERSION={version}");
    let mut extensions = BTreeSet::new();
    if shell["files"]["plugin.json"].is_string() {
        extensions.insert(format!("plugins/{shell_name}.zip"));
    }
    for (name, package) in manifest["plugins"].as_object().unwrap() {
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        );
        assert!(package["files"]["plugin.json"].is_string());
        if package["service"] == true {
            let exe = format!("bin/{name}{}", if os == "windows" { ".exe" } else { "" });
            assert_eq!(package["files"].as_object().unwrap().len(), 2);
            assert!(package["files"][&exe].is_string());
            extensions.insert(format!("plugins/{name}/plugin.json"));
            extensions.insert(format!("plugins/{name}/{exe}"));
        } else {
            extensions.insert(format!("plugins/{name}.zip"));
        }
    }
    for (name, data) in [
        ("defaults", &manifest["plugins"]),
        ("workbench", &shell["files"]),
        ("distribution-extensions", &json!(extensions)),
    ] {
        fs::write(
            out.join(format!("{name}.json")),
            serde_json::to_vec(data).unwrap(),
        )
        .unwrap();
    }
}

fn compile_host_contract(out: &Path, os: &str) {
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

    let available: Vec<String> =
        serde_json::from_value(doc["workbenchHandshake"]["available"].clone()).unwrap();
    let required: Vec<String> =
        serde_json::from_value(doc["workbenchHandshake"]["required"].clone()).unwrap();
    assert!(!required.is_empty() && required.iter().all(|n| available.contains(n)));
    for (name, items) in [
        ("CAPABILITIES", platform("capabilities")),
        ("DESKTOP", platform("desktop")),
        ("SHELL_AVAILABLE", available.into_iter().collect()),
        ("SHELL_REQUIRED", required.into_iter().collect()),
    ] {
        let set: Vec<_> = items.into_iter().collect();
        constants.push_str(&format!("pub const {name}:&[&str]=&{set:?};\n"));
    }
    fs::write(out.join("host-contract.rs"), constants).unwrap();
}
