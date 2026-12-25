//! Validate the shell's resources and embed only the files the WebView needs.
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Write,
    fs,
    path::Path,
};

fn read(file: &str) -> Value {
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn embed(dir: &Path, table: &mut String) {
    let mut paths = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        if path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            embed(&path, table);
            continue;
        }
        if !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("js" | "css" | "html")
        ) {
            continue;
        }
        let url = path.to_str().unwrap().replace('\\', "/");
        writeln!(
            table,
            "{:?} => Some(include_bytes!({:?})),",
            format!("/{url}"),
            path.canonicalize().unwrap()
        )
        .unwrap();
    }
}

fn main() {
    for path in ["ui", "resources", "i18n"] {
        println!("cargo:rerun-if-changed={path}")
    }
    let out = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut table = String::new();
    embed(Path::new("ui"), &mut table);
    fs::write(
        out.join("bundled.rs"),
        format!(
            r#"pub fn asset(path:&str)->Option<&'static [u8]>{{
        match path{{
          "/ui/resources.js"=>Some(include_bytes!(concat!(env!("OUT_DIR"),"/resources.js"))),
          {table} _=>None
        }}
    }}"#
        ),
    )
    .unwrap();

    let config = read("resources/workbench.json");
    let commands = read("resources/commands.json");
    let icons = read("resources/icons.json");
    let settings = read("resources/settings.json");
    let menus = read("resources/menus.json");
    let mut languages = BTreeMap::new();
    let mut parameters = BTreeMap::new();
    let mut keys = None;
    let locales = config["locales"].as_array().unwrap();
    assert_eq!(fs::read_dir("i18n").unwrap().count(), locales.len());
    for locale in locales {
        let id = locale.as_str().unwrap();
        let dict: BTreeMap<String, String> =
            serde_json::from_value(read(&format!("i18n/{id}.json"))).unwrap();
        let ids = dict.keys().cloned().collect::<Vec<_>>();
        assert_eq!(
            keys.get_or_insert(ids.clone()),
            &ids,
            "{id} translation keys"
        );
        for (k, v) in &dict {
            let mut names = v
                .split('{')
                .skip(1)
                .map(|part| {
                    part.split_once('}')
                        .expect("unclosed placeholder")
                        .0
                        .to_owned()
                })
                .collect::<Vec<_>>();
            names.sort();
            assert_eq!(
                parameters.entry(k.clone()).or_insert_with(|| names.clone()),
                &names,
                "placeholder mismatch {id}/{k}"
            );
            assert!(!v.trim().is_empty(), "empty {id}/{k}");
            assert!(k.is_ascii(), "use a stable identifier for {k}");
        }
        for (key, item) in commands
            .as_object()
            .unwrap()
            .iter()
            .chain(settings.as_object().unwrap())
        {
            assert!(dict.contains_key(key), "missing {key}");
            let icon = item
                .get("glyph")
                .or_else(|| item.get("icon"))
                .unwrap()
                .as_str()
                .unwrap();
            assert!(icons[icon].is_string(), "missing icon {icon}");
        }
        languages.insert(id, dict);
    }
    assert!(languages.contains_key(config["fallback"].as_str().unwrap()));
    for (menu, items) in menus.as_object().unwrap() {
        for item in items.as_array().unwrap() {
            let name = item.as_str().unwrap();
            assert!(
                name == "-" || commands[name].is_object(),
                "{menu} references {name}"
            );
        }
    }
    for name in config["topMenus"].as_array().unwrap() {
        let id = name.as_str().unwrap();
        assert!(menus[id].is_array() && languages.values().all(|l| l.contains_key(id)));
    }
    for ids in config["viewActions"].as_object().unwrap().values() {
        for id in ids.as_array().unwrap() {
            assert!(commands[id.as_str().unwrap()].is_object())
        }
    }
    let mut shortcuts = BTreeSet::new();
    for (id, cmd) in commands.as_object().unwrap() {
        let key = cmd["key"].as_str().unwrap();
        assert!(
            key.is_empty() || shortcuts.insert(key),
            "duplicate shortcut on {id}"
        );
    }
    for (id, setting) in settings.as_object().unwrap() {
        let default = &setting["default"];
        assert!(
            match setting["kind"].as_str().unwrap() {
                "boolean" => default.is_boolean(),
                "integer" => (setting["min"].as_i64().unwrap()..=setting["max"].as_i64().unwrap())
                    .contains(&default.as_i64().unwrap()),
                "enum" => setting["values"].as_array().unwrap().contains(default),
                _ => false,
            },
            "invalid default for {id}"
        );
    }
    let mut labels = String::from("pub fn tray_labels(lang:&str)->[&'static str;3]{match lang{\n");
    let mut prompt = String::from("pub fn close_labels(lang:&str)->[&'static str;3]{match lang{\n");
    let fallback = config["fallback"].as_str().unwrap();
    for locale in languages
        .keys()
        .copied()
        .filter(|id| *id != fallback)
        .chain([fallback])
    {
        let dict = &languages[locale];
        let pattern = if locale == fallback {
            "_".to_owned()
        } else {
            format!("{locale:?}")
        };
        let text = ["showWorkbench", "hideToTray", "quit"].map(|id| &dict[id]);
        writeln!(labels, "{pattern} => {text:?},").unwrap();
        let text = ["closeTimeout", "keepWaiting", "exitAnyway"].map(|id| &dict[id]);
        writeln!(prompt, "{pattern} => {text:?},").unwrap();
    }
    labels.push_str("}}\n");
    prompt.push_str("}}\n");
    let languages = serde_json::to_string(&languages).unwrap();
    let platform = env::var("CARGO_CFG_TARGET_OS").unwrap();
    fs::write(out.join("resources.js"),format!("export const config={config},commands={commands},icons={icons},settings={settings},menus={menus},languages={languages},platform={platform:?};\n")).unwrap();

    let mut constants = format!(
        "pub const NAME:&str={:?};\n",
        config["name"].as_str().unwrap()
    );
    for (name, array) in [
        ("BUILTIN_VIEWS", &config["layout"]["activity"]),
        ("BUILTIN_PAGES", &config["pages"]),
    ] {
        let ids: Vec<&str> = array
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(ids.iter().all(|id| commands[*id].is_object()));
        writeln!(constants, "pub const {name}:&[&str]=&{ids:?};").unwrap();
    }
    for (id, key) in [
        ("WIDTH", "width"),
        ("HEIGHT", "height"),
        ("MIN_WIDTH", "minWidth"),
        ("MIN_HEIGHT", "minHeight"),
    ] {
        writeln!(
            constants,
            "pub const {id}:f64={}.0;",
            config["window"][key].as_u64().unwrap()
        )
        .unwrap();
    }
    let rgba: [u8; 4] = serde_json::from_value(config["window"]["background"].clone()).unwrap();
    writeln!(constants, "pub const BACKGROUND:[u8;4]={rgba:?};").unwrap();
    for (id, field, scale) in [
        ("STATE_LIMIT", &config["stateLimitMiB"], 1024 * 1024),
        ("EXTENSION_PROTOCOL", &config["extensionProtocol"], 1),
        ("MANIFEST_LIMIT", &config["packages"]["manifestKiB"], 1024),
        (
            "SOURCE_LIMIT",
            &config["packages"]["sourceMiB"],
            1024 * 1024,
        ),
        ("PACKAGE_FILES", &config["packages"]["maxFiles"], 1),
        ("PACKAGE_COUNT", &config["packages"]["maxInstalled"], 1),
        ("EXT_STORAGE_LIMIT", &config["runtime"]["storageKiB"], 1024),
        ("MESSAGE_LIMIT", &config["runtime"]["messageKiB"], 1024),
        (
            "SNAPSHOT_OWNER",
            &config["runtime"]["snapshotOwnerKiB"],
            1024,
        ),
        (
            "SNAPSHOT_TOTAL",
            &config["runtime"]["snapshotTotalKiB"],
            1024,
        ),
        ("HISTORY_SIZE", &config["runtime"]["historySize"], 1),
        ("HISTORY_SECONDS", &config["runtime"]["historySeconds"], 1),
        ("UPLOAD_LIMIT", &config["runtime"]["uploadKiB"], 1024),
        (
            "ASSET_CACHE_LIMIT",
            &config["runtime"]["assetCacheMiB"],
            1024 * 1024,
        ),
        ("IDLE_LIMIT", &config["runtime"]["idle"], 1),
        ("PROGRESS_MS", &config["runtime"]["progress"], 1),
        ("POLL_LIMIT", &config["runtime"]["poll"], 1),
        ("STOP_LIMIT", &config["runtime"]["stop"], 1),
        ("BACKOFF_LIMIT", &config["runtime"]["backoff"], 1),
        ("FAILURES_LIMIT", &config["runtime"]["failures"], 1),
        ("MAX_TASKS_LIMIT", &config["runtime"]["maxTasks"], 1),
        ("MAX_DEPTH_LIMIT", &config["runtime"]["maxDepth"], 1),
        ("WORKER_QUEUE", &config["runtime"]["queue"], 1),
        ("WORKER_TIMEOUT", &config["runtime"]["timeout"], 1),
        ("MAX_WORKERS", &config["runtime"]["maxWorkers"], 1),
        ("LOCK_MS", &config["timing"]["lock"], 1),
        ("LOCK_RETRY_MS", &config["timing"]["lockRetry"], 1),
        ("HOST_QUEUE", &config["limits"]["hostQueue"], 1),
        ("MAX_GROUPS", &config["limits"]["maxGroups"], 1),
        ("WAKE_MS", &config["timing"]["windowWake"], 1),
        ("WAKE_POLL_MS", &config["timing"]["wakePoll"], 1),
        ("WAKE_TIMEOUT_MS", &config["timing"]["wakeTimeout"], 1),
        ("CLOSE_TIMEOUT_MS", &config["timing"]["closeTimeout"], 1),
        ("PROFILES", &config["limits"]["maxProfiles"], 1),
    ] {
        let n = field.as_u64().unwrap() * scale;
        assert!(n > 0);
        writeln!(constants, "pub const {id}:usize={n};").unwrap();
    }
    constants.push_str(&labels);
    let permissions: Vec<String> =
        serde_json::from_value(config["runtime"]["permissions"].clone()).unwrap();
    writeln!(constants, "pub const PERMISSIONS:&[&str]=&{permissions:?};").unwrap();
    constants.push_str(&prompt);
    let mut icon = png::Decoder::new(std::io::Cursor::new(
        fs::read("resources/tray.png").unwrap(),
    ))
    .read_info()
    .unwrap();
    let mut pixels = vec![0; icon.output_buffer_size().unwrap()];
    let image = icon.next_frame(&mut pixels).unwrap();
    assert_eq!(
        (image.color_type, image.bit_depth),
        (png::ColorType::Rgba, png::BitDepth::Eight)
    );
    fs::write(out.join("tray.rgba"), &pixels[..image.buffer_size()]).unwrap();
    writeln!(
        constants,
        "pub const ICON_SIZE:(u32,u32)=({},{});",
        image.width, image.height
    )
    .unwrap();
    fs::write(out.join("config.rs"), constants).unwrap();
}
