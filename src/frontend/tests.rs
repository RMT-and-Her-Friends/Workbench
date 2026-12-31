use super::*;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

#[test]
fn recovery_uses_the_distribution_shell_identity() {
    let status = State::default().status();
    assert_eq!(status.get("builtinName"), Some(&json!(DEFAULT_NAME)));
    assert_eq!(status["builtinVersion"], DEFAULT_VERSION);
}

struct Fixture {
    home: PathBuf,
    pair: Ed25519KeyPair,
    key: Key,
}

impl Fixture {
    fn new() -> Self {
        let home = std::env::temp_dir().join(format!("rmt-ui-{}", storage::unique()));
        fs::create_dir(&home).unwrap();
        let pair = Ed25519KeyPair::generate().unwrap();
        let key = pair.public_key().as_ref().try_into().unwrap();
        Self {
            home: dunce::canonicalize(home).unwrap(),
            pair,
            key,
        }
    }

    fn sign(&self, marker: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut message = [marker, payload].concat();
        message.extend_from_slice(self.pair.sign(&message).as_ref());
        message
    }

    fn ui(&self, manifest: &Value) -> Vec<u8> {
        self.sign(release::UI, manifest.to_string().as_bytes())
    }

    fn install(&self, version: &str) -> Value {
        let bytes = self.ui(&manifest(version));
        let info = preview(&State::read(&self.home).unwrap(), &bytes, Ok(self.key))
            .unwrap()
            .1;
        install_with(&self.home, &bytes, &info, Ok(self.key)).unwrap()
    }

    fn load(&self) -> Frontend {
        load_with(&self.home, false, Ok(self.key))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.home).unwrap();
    }
}

fn manifest(version: &str) -> Value {
    json!({"host":format!("={HOST}"),"api":UI_API,"version":version,"files":[
        {"path":"index.html","text":"<script type=\"module\" src=\"./main.js\"></script>"},
        {"path":"main.js","text":"export const ok = true"}
    ]})
}

fn archive(files: &std::collections::BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, bytes) in files {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn only_staged_default_zip_is_repairable_offline_and_checks_every_asset() {
    let f = Fixture::new();
    let expected: std::collections::BTreeMap<String, String> =
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/workbench.json"))).unwrap();
    if expected.is_empty() {
        assert_eq!(DEFAULT_VERSION, "0.0.0");
        let candidate = archive(&std::collections::BTreeMap::from([
            ("plugin.json".into(), serde_json::to_vec(&json!({
                "$schema":"https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
                "name":"rmt-workbench-ui","version":"1.0.0","extensions":{"local.rmt.workbench":{
                    "workbench":{"api":UI_API,"entry":"index.html","modules":["main.js"]}
                }}
            })).unwrap()),
            ("index.html".into(), b"<script type=module src='./main.js'></script>".to_vec()),
            ("main.js".into(), b"export const ok=true".to_vec()),
        ]));
        assert!(release::pinned(&candidate).is_err());
        assert!(preview(&State::default(), &candidate, Err("missing key")).is_err());
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/workbench");
    let mut files = expected
        .into_keys()
        .map(|p| {
            let file = dir.join(&p);
            let raw = if file.exists() {
                fs::read(file)
            } else {
                fs::read(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("ui/kit")
                        .join(&p),
                )
            }
            .unwrap();
            (p, raw)
        })
        .collect();
    let bytes = archive(&files);
    release::pinned(&bytes).unwrap();
    let no_key = Err("missing key");
    let (_, info) = preview(&State::default(), &bytes, no_key).unwrap();
    assert_eq!(info["version"], DEFAULT_VERSION);
    assert_eq!(info["pinned"], true);
    assert_eq!(info["signed"], false);
    install_with(&f.home, &bytes, &info, no_key).unwrap();
    let ui = load_with(&f.home, false, no_key);
    assert!(!ui.recovery());
    assert_eq!(ui.status()["activeName"], DEFAULT_NAME);
    assert!(ui.asset("/ui/styles/shell.css").is_some());
    assert!(ui.asset("/ui/views/window.js").is_some());
    assert!(ui.asset("/ui/plugin.json").is_none());
    ui.ready(&f.home).unwrap();
    assert_eq!(status(&f.home)["pending"], false);
    files.get_mut("views/window.js").unwrap().push(b' ');
    let altered = archive(&files);
    assert!(release::pinned(&altered).is_err());
    assert!(install_with(&f.home, &altered, &info, no_key).is_err());
    assert_eq!(load_with(&f.home, false, no_key).status()["builtin"], false);
}

#[test]
fn only_explicit_signed_workbenches_can_replace_the_shell_and_roll_back() {
    let f = Fixture::new();
    let doc = json!({
        "$schema":"https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
        "name":"alternative-shell", "version":"0.1.0",
        "extensions":{"local.rmt.workbench":{
            "requires":{"host":format!("={HOST}")},
            "workbench":{"api":UI_API,"entry":"index.html","modules":["views/start.js","styles/ui.css"]}
        }}
    });
    let build = |doc: &Value| {
        archive(&std::collections::BTreeMap::from([
            ("plugin.json".into(), serde_json::to_vec(doc).unwrap()),
            (
                "index.html".into(),
                b"<link href='./styles/ui.css'><script src='./views/start.js'></script>".to_vec(),
            ),
            (
                "views/start.js".into(),
                b"export const started = true".to_vec(),
            ),
            ("styles/ui.css".into(), b"body {}".to_vec()),
        ]))
    };
    let raw = build(&doc);
    assert!(release::is_workbench(&raw).unwrap());
    let key = Ok(f.key);
    assert!(release::parse_package(key, &raw).is_err());
    let mut ordinary = doc.clone();
    ordinary["extensions"]["local.rmt.workbench"] = json!({"frontend":{"api":1}});
    let ordinary = build(&ordinary);
    assert!(!release::is_workbench(&ordinary).unwrap());
    assert!(release::parse_package(key, &f.sign(release::PLUGIN, &ordinary)).is_err());
    let mut mixed = doc.clone();
    mixed["extensions"]["local.rmt.workbench"]["frontend"] = json!({"api":1});
    assert!(release::parse_package(key, &f.sign(release::PLUGIN, &build(&mixed))).is_err());
    for (field, value) in [
        ("/workbench/api", json!(UI_API + 1)),
        ("/workbench/entry", json!("views/start.js")),
        ("/workbench/modules", json!(["views/start.js"])),
        ("/workbench/modules/1", json!("views/start.js")),
        ("/requires/host", json!(">9999.0.0")),
    ] {
        let mut bad = doc.clone();
        *bad["extensions"]["local.rmt.workbench"]
            .pointer_mut(field)
            .unwrap() = value;
        let signed = f.sign(release::PLUGIN, &build(&bad));
        assert!(release::parse_package(key, &signed).is_err(), "{field}");
    }
    let mut unsupported = doc.clone();
    unsupported["extensions"]["local.rmt.workbench"]["requires"]["capabilities"] =
        json!(["sdk.unavailable.v1"]);
    let signed = f.sign(release::PLUGIN, &build(&unsupported));
    assert!(matches!(
        preview(&State::default(), &signed, key),
        Err(reason) if reason.contains("sdk.unavailable.v1")
    ));

    f.install("100.0.1");
    f.load().ready(&f.home).unwrap();
    let bytes = f.sign(release::PLUGIN, &raw);
    let state = State::read(&f.home).unwrap();
    let (record, info) = preview(&state, &bytes, key).unwrap();
    assert_eq!(info["kind"], "frontend");
    assert_eq!(info["signed"], true);
    assert_eq!(info["pinned"], false);
    install_with(&f.home, &bytes, &info, key).unwrap();
    assert_eq!(record.path(&f.home).extension().unwrap(), "rmtplugin");
    let ui = f.load();
    assert_eq!(ui.status()["activeVersion"], "0.1.0");
    assert!(ui.asset("/ui/views/start.js").is_some());
    assert!(ui.asset("/ui/updates.js").is_none());
    assert!(ui.asset("/ui/recovery.js").is_none());
    ui.ready(&f.home).unwrap();
    rollback_with(&f.home, key).unwrap();
    assert_eq!(f.load().status()["activeVersion"], "100.0.1");
}

#[test]
fn signature_binds_kind_key_and_all_bytes() {
    let f = Fixture::new();
    let raw = b"PK\x03\x04archive";
    let mut signed = f.sign(release::PLUGIN, raw);
    assert_eq!(
        release::verify(f.key, &signed, release::PLUGIN).unwrap(),
        raw
    );
    assert!(release::verify(f.key, &signed, release::UI).is_err());
    let changed = [release::UI, &signed[release::PLUGIN.len()..]].concat();
    assert!(release::verify(f.key, &changed, release::UI).is_err());
    let other = Fixture::new();
    assert!(release::verify(other.key, &signed, release::PLUGIN).is_err());
    signed[release::PLUGIN.len()] ^= 1;
    assert!(release::verify(f.key, &signed, release::PLUGIN).is_err());
    assert!(release::verify(f.key, &[], release::PLUGIN).is_err());
}

#[test]
fn preview_and_startup_keep_the_actual_ui_protocol() {
    let f = Fixture::new();
    // A compatible signed UI predating this host upgrade has no plugin
    // fields in its persisted record, and can now equal the host version.
    let legacy = f.ui(&manifest(HOST));
    let digest = crate::plugins::digest(&legacy);
    let dir = directory(&f.home, true).unwrap();
    fs::write(dir.join(format!("{digest}.rmtui")), legacy).unwrap();
    let state = json!({"phase":"Ready", "previous":null,
        "installed":{"version":HOST,"sha256":digest}});
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
    assert_eq!(f.load().status()["activeVersion"], HOST);
    for (version, api) in [("100.0.1", UI_API), ("100.0.2", UI_API)] {
        let mut doc = manifest(version);
        doc["api"] = json!(api);
        let bytes = f.ui(&doc);
        let (_, info) = preview(&State::read(&f.home).unwrap(), &bytes, Ok(f.key)).unwrap();
        assert_eq!(info["api"], api);
        install_with(&f.home, &bytes, &info, Ok(f.key)).unwrap();
        let page = f.load();
        assert_eq!(page.api(), api);
        page.ready(&f.home).unwrap();
    }
    let mut future = manifest("100.0.3");
    future["api"] = json!(UI_API + 1);
    assert!(preview(&State::read(&f.home).unwrap(), &f.ui(&future), Ok(f.key)).is_err());
    assert_eq!(f.load().status()["activeVersion"], "100.0.2");
}

#[test]
fn even_signed_files_must_match_the_host_and_asset_policy() {
    let f = Fixture::new();
    let valid = manifest("100.0.1");
    for (path, value) in [
        ("/version", json!(HOST)),
        ("/version", json!(format!("{HOST}+metadata"))),
        ("/version", json!("bad")),
        ("/host", json!(">9999.0.0")),
        ("/api", json!(1)),
        ("/api", json!(2)),
        ("/files/0/path", json!("extra.html")),
        ("/files/1/text", json!("bad\0data")),
        ("/files/0/text", json!("<script src='missing.js'></script>")),
        (
            "/files/0/text",
            json!("<script src='./main.js'></script><link href='./missing.css'>"),
        ),
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(
            preview(&State::default(), &f.ui(&bad), Ok(f.key)).is_err(),
            "{path}"
        );
    }
    for path in [
        "main.js",
        "../escape.js",
        "/file.js",
        "a\\b.js",
        "file.exe",
        "a//b.css",
        "a%20b.js",
    ] {
        let mut bad = valid.clone();
        bad["files"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":path,"text":"bad"}));
        assert!(release::parse(f.key, &f.ui(&bad)).is_err(), "{path}");
    }
}

#[test]
fn install_rechecks_preview_and_never_mixes_resources() {
    let f = Fixture::new();
    let home = &f.home;
    let bytes = f.ui(&manifest("100.0.1"));
    let info = preview(&State::read(home).unwrap(), &bytes, Ok(f.key))
        .unwrap()
        .1;
    assert!(!home.join("frontend").exists());
    let mut changed = manifest("100.0.1");
    changed["files"][1]["text"] = json!("export const ok = null");
    assert!(install_with(home, &f.ui(&changed), &info, Ok(f.key)).is_err());
    assert_eq!(
        install_with(home, &bytes, &info, Ok(f.key)).unwrap()["pending"],
        true
    );
    assert!(install_with(home, &bytes, &info, Ok(f.key)).is_err());
    assert!(
        preview(
            &State::read(home).unwrap(),
            &f.ui(&manifest("100.0.0")),
            Ok(f.key)
        )
        .is_err()
    );
    assert!(load_with(home, true, Ok(f.key)).status()["builtin"] == true);
    assert_eq!(
        load_with(home, false, Err("no key")).status()["trust"],
        false
    );
    let ui = f.load();
    assert_eq!(ui.status()["activeVersion"], "100.0.1");
    assert!(ui.asset("/ui/protocol.js").is_some());
    assert!(ui.asset("/ui/recovery.js").is_none());
    assert!(ui.asset("/ui/updates.js").is_none());
    assert!(ui.asset("/ui/index.html").is_some());
    ui.ready(home).unwrap();
    assert_eq!(status(home)["pending"], false);
    let path = State::read(home).unwrap().installed.unwrap().path(home);
    fs::write(path, f.ui(&changed)).unwrap();
    assert_eq!(
        ui.asset("/ui/main.js").unwrap().as_ref(),
        b"export const ok = true"
    );
    let fallback = f.load();
    assert_eq!(fallback.status()["builtin"], true);
    assert!(fallback.status()["warning"].is_string());
    assert!(fallback.asset("/ui/protocol.js").is_some());
}

#[test]
fn watchdog_retires_only_the_page_that_failed() {
    let f = Fixture::new();
    f.install("100.0.1");
    let old = f.load();
    old.ready(&f.home).unwrap();
    f.install("100.0.2");
    old.failed(&f.home).unwrap();
    let latest = f.load();
    assert_eq!(latest.status()["activeVersion"], "100.0.2");
    latest.ready(&f.home).unwrap();
    latest.failed(&f.home).unwrap();
    assert_eq!(f.load().status()["activeVersion"], "100.0.1");
    old.failed(&f.home).unwrap();
    assert_eq!(f.load().status()["builtin"], true);
}

#[test]
fn failed_boot_returns_to_the_last_confirmed_package_or_builtin() {
    let f = Fixture::new();
    let home = &f.home;
    f.install("100.0.1");
    f.load().ready(home).unwrap();
    f.install("100.0.2");
    assert_eq!(f.install("100.0.3")["previousVersion"], "100.0.1");
    let first = f.load();
    assert_eq!(first.status()["activeVersion"], "100.0.3");
    let recovered = f.load();
    assert!(recovered.status()["warning"].is_string());
    assert_eq!(recovered.status()["activeVersion"], "100.0.1");
    assert_eq!(f.load().status()["activeVersion"], "100.0.1");
    assert!(rollback(home).unwrap()["installedVersion"].is_null());
    f.install("100.0.4");
    let _failed = f.load();
    first.ready(home).unwrap();
    assert_eq!(f.load().status()["builtin"], true);
    assert!(status(home)["installedVersion"].is_null());
}

#[cfg(windows)]
fn lock_package(home: &Path, record: &Record) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    fs::File::options()
        .read(true)
        .share_mode(0)
        .open(record.path(home))
        .unwrap()
}

#[cfg(windows)]
#[test]
fn locked_package_only_falls_back_for_this_launch() {
    let f = Fixture::new();
    let home = &f.home;
    f.install("100.0.1");
    f.load().ready(home).unwrap();
    f.install("100.0.2");
    for pending in [true, false] {
        let before = status(home);
        assert_eq!(before["pending"], pending);
        let state = State::read(home).unwrap();
        let lock = lock_package(home, state.installed.as_ref().unwrap());
        let fallback = f.load();
        assert_eq!(fallback.status()["activeVersion"], "100.0.1");
        assert!(fallback.status()["warning"].is_string());
        fallback.ready(home).unwrap();
        assert_eq!(status(home), before);
        drop(lock);
        let latest = f.load();
        assert_eq!(latest.status()["activeVersion"], "100.0.2");
        latest.ready(home).unwrap();
    }
    assert_eq!(
        rollback_with(home, Ok(f.key)).unwrap()["installedVersion"],
        "100.0.1"
    );
}

#[cfg(windows)]
#[test]
fn a_failed_trial_does_not_discard_a_locked_backup() {
    let f = Fixture::new();
    let home = &f.home;
    f.install("100.0.1");
    f.load().ready(home).unwrap();
    f.install("100.0.2");
    let _trial = f.load();
    let state = State::read(home).unwrap();
    let lock = lock_package(home, state.previous.as_ref().unwrap());
    assert_eq!(f.load().status()["builtin"], true);
    assert_eq!(status(home), state.status());
    drop(lock);
    assert_eq!(f.load().status()["activeVersion"], "100.0.1");
    assert_eq!(status(home)["installedVersion"], "100.0.1");
    assert!(!state.installed.unwrap().path(home).exists());
}

#[test]
fn manual_rollback_verifies_the_previous_snapshot_before_replacing_anything() {
    let f = Fixture::new();
    let home = &f.home;
    f.install("100.0.1");
    f.load().ready(home).unwrap();
    f.install("100.0.2");
    f.load().ready(home).unwrap();
    let path = State::read(home).unwrap().previous.unwrap().path(home);
    let original = fs::read(&path).unwrap();
    fs::write(&path, b"broken").unwrap();
    assert!(rollback_with(home, Ok(f.key)).is_err());
    assert_eq!(f.load().status()["activeVersion"], "100.0.2");
    fs::write(path, original).unwrap();
    let result = rollback_with(home, Ok(f.key)).unwrap();
    assert_eq!(result["installedVersion"], "100.0.1");
    assert!(result["previousVersion"].is_null());
    assert_eq!(f.load().status()["activeVersion"], "100.0.1");
}

#[test]
fn malformed_state_cannot_select_external_paths_or_block_reset() {
    let f = Fixture::new();
    let home = &f.home;
    f.install("100.0.1");
    let mut state = State::read(home).unwrap();
    state.installed.as_mut().unwrap().sha256 = "../outside".to_string();
    state.save(home).unwrap();
    fs::write(home.join("outside.rmtui"), b"keep").unwrap();
    assert!(f.load().status()["warning"].is_string());
    assert!(status(home)["stateWarning"].is_string());
    assert!(reset(home).unwrap()["installedVersion"].is_null());
    assert_eq!(fs::read(home.join("outside.rmtui")).unwrap(), b"keep");
}
