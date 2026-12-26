use super::*;
use rmt_local_path::ACCESS;
use std::fs;

pub(super) fn isolated(test: impl FnOnce(&Path)) {
    let root = std::env::temp_dir().join(format!("rmt-files-{}", rmt_mcp_server::token().unwrap()));
    fs::create_dir(&root).unwrap();
    test(&dunce::canonicalize(&root).unwrap());
    fs::remove_dir_all(root).unwrap();
}

pub(super) fn call(name: &str, args: Value) -> Result<Value, String> {
    execute(name, &args.to_string(), &AtomicBool::new(false))
}

fn cancelled(name: &str, args: Value) {
    assert_eq!(
        execute(name, &args.to_string(), &AtomicBool::new(true)).unwrap_err(),
        "已取消"
    );
}

fn create(path: &Path, text: &str) -> Result<Value, String> {
    call("write_file", json!({"path":path,"content":text}))
}

fn edit(path: &Path, old: &str, new: &str) -> Result<Value, String> {
    call(
        "edit_file",
        json!({"path":path,"old_text":old,"new_text":new}),
    )
}

#[test]
fn six_tools_declare_explicit_approval_and_reject_invalid_inputs() {
    let tools = catalog();
    assert_eq!(tools.len(), 6);
    for item in tools {
        let name = item["name"].as_str().unwrap();
        let mode = match name {
            "list_directory" | "read_file" => "chat",
            "write_file" | "edit_file" | "search_files" | "view_image" => "once",
            _ => panic!("unexpected tool"),
        };
        assert_eq!(item["approval"], true);
        assert_eq!(item["confirm"], mode);
        assert_eq!(item["group"], "files");
        assert_eq!(item["parameters"]["additionalProperties"], false);
        assert_eq!(item["parameters"]["type"], "object");
        for args in [
            "[]",
            "null",
            "{}{}",
            r#"["file"]"#,
            r#"{"other":"arg"}"#,
            r#"{"path":"","path":""}"#,
        ] {
            assert_eq!(
                execute(name, args, &AtomicBool::new(false)).unwrap_err(),
                BAD_ARGS
            );
        }
    }
    assert!(call("other", json!({})).is_err());
}

#[test]
fn rejects_unsafe_writes_before_creating_anything() {
    isolated(|root| {
        for name in [
            "deploy.ps1",
            "setup.exe",
            "item.txt.bat",
            "credentials.txt",
            "package.json",
            "Startup/hook.md",
        ] {
            let path = root.join(name);
            assert!(create(&path, "test").is_err());
            assert!(edit(&path, "a", "b").is_err());
        }
        let path = root.join("file.txt");
        for params in [
            json!({"path":path,"content":"a","extra":true}),
            json!({"path":path,"content":"\u{0000}"}),
            json!({"path":path,"content":"a".repeat(MAX_TEXT+1)}),
            json!([path, "test"]),
        ] {
            assert!(call("write_file", params).is_err());
        }
        assert!(call("search_files", json!({"path":root,"query":" "})).is_err());
        assert!(edit(&path, "", "a").is_err());
        assert!(create(&root.join("docs/../file.txt"), "test").is_err());
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    });
}

#[test]
fn text_reads_are_bounded_cancellable_and_reject_links_and_binary_data() {
    isolated(|root| {
        let path = root.join("中文文档.txt");
        let read = || call("read_file", json!({"path":path}));
        cancelled("read_file", json!({"path":path}));
        assert_eq!(read().unwrap_err(), ACCESS);
        fs::write(&path, "\u{feff}你好\n").unwrap();
        assert_eq!(read().unwrap()["text"], "你好\n");
        fs::write(&path, vec![b'a'; MAX_TEXT]).unwrap();
        assert_eq!(read().unwrap()["text"].as_str().unwrap().len(), MAX_TEXT);
        fs::write(&path, vec![b'a'; MAX_TEXT + 1]).unwrap();
        assert!(read().is_err());
        for bytes in [b"a\0b".as_slice(), &[0xff, 0xfe]] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(read().unwrap_err(), NOT_TEXT);
        }
        fs::write(&path, b"plain").unwrap();
        fs::hard_link(&path, root.join("credentials")).unwrap();
        assert_eq!(read().unwrap_err(), ACCESS);
        assert!(call("read_file", json!({"path":root})).is_err());
        assert!(call("list_directory", json!({"path":path})).is_err());
    });
}

#[test]
fn directory_is_shallow_filtered_bounded_and_cancellable() {
    isolated(|root| {
        let list = || call("list_directory", json!({"path":root}));
        for name in [
            ".env",
            "id_ed25519",
            "api-key.txt",
            "credentials.json",
            "key.pem",
        ] {
            let path = root.join(name);
            fs::write(&path, b"private").unwrap();
            assert!(call("read_file", json!({"path":path})).is_err());
        }
        fs::create_dir(root.join("docs")).unwrap();
        fs::write(root.join("docs").join("child.txt"), b"hidden").unwrap();
        fs::write(root.join("text.txt"), b"sample").unwrap();
        assert_eq!(
            list().unwrap(),
            json!({"entries":[{"name":"docs","kind":"directory"},{"name":"text.txt","kind":"file"}],"truncated":false})
        );
        for n in 0..100 {
            fs::write(root.join(format!("item-{n}.txt")), b"").unwrap();
        }
        let result = list().unwrap();
        assert_eq!(result["truncated"], true);
        assert_eq!(result["entries"].as_array().unwrap().len(), 100);
        cancelled("list_directory", json!({"path":root}));
    });
}

#[test]
fn symlinks_are_not_listed_or_followed() {
    isolated(|root| {
        let folder = root.join("docs");
        let shortcut = root.join("shortcut");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("test.txt"), b"sample").unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_dir(&folder, &shortcut) {
            if error.raw_os_error() == Some(1314) {
                return;
            }
            panic!("{error}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&folder, &shortcut).unwrap();
        assert!(call("list_directory", json!({"path":shortcut})).is_err());
        assert!(call("read_file", json!({"path":shortcut.join("test.txt")})).is_err());
        assert!(create(&shortcut.join("new.txt"), "note").is_err());
        assert!(edit(&shortcut.join("test.txt"), "sample", "update").is_err());
        assert_eq!(fs::read(folder.join("test.txt")).unwrap(), b"sample");
        assert!(!folder.join("new.txt").exists());
        assert_eq!(
            call("list_directory", json!({"path":root})).unwrap()["entries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    });
}

#[test]
fn competing_creations_publish_one_complete_file_without_overwriting() {
    isolated(|root| {
        let path = root.join("说明.md");
        let first = "第一行\n第二行";
        let second = "另一个写入者";
        cancelled("write_file", json!({"path":path,"content":first}));
        assert!(!path.exists());
        std::thread::scope(|scope| {
            let a = scope.spawn(|| create(&path, first));
            let b = scope.spawn(|| create(&path, second));
            let (a, b) = (a.join().unwrap(), b.join().unwrap());
            assert_ne!(a.is_ok(), b.is_ok());
            let expected = if a.is_ok() { first } else { second };
            let result = a.or(b).unwrap();
            assert_eq!(result, json!({"created":true,"bytes":expected.len()}));
            assert!(create(&path, "replacement").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        });
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    });
}

#[test]
fn editing_preserves_bom_and_line_endings_and_rejects_ambiguous_text() {
    isolated(|root| {
        let path = root.join("稿件.txt");
        let before = "\u{feff}aaa\r\n你好\r\n";
        fs::write(&path, before).unwrap();
        cancelled(
            "edit_file",
            json!({"path":path,"old_text":"你好","new_text":"收到"}),
        );
        assert!(edit(&path, "aa", "b").is_err());
        assert!(edit(&path, "不存在", "b").is_err());
        assert!(edit(&path, "你好", &"x".repeat(MAX_TEXT)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        let result = edit(&path, "你好", "收到").unwrap();
        let after = "\u{feff}aaa\r\n收到\r\n";
        assert_eq!(result, json!({"replacements":1,"bytes":after.len()}));
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
        fs::hard_link(&path, root.join("alias.txt")).unwrap();
        assert!(edit(&path, "收到", "changed").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
    });
}

#[test]
fn file_names_include_images_and_large_files_without_reading_their_contents() {
    isolated(|root| {
        fs::write(root.join("报告.png"), "报告内容").unwrap();
        fs::write(root.join("报告.txt"), "报告内容".repeat(2000)).unwrap();
        fs::write(root.join("报告.key"), "报告内容").unwrap();
        let result = call("search_files", json!({"path":root,"query":"报告"})).unwrap();
        let hits = result["matches"].as_array().unwrap();
        assert_eq!(hits.len(), 2);
        assert!(
            hits.iter()
                .all(|hit| hit["kind"] == "name" && hit["line"].is_null())
        );
    });
}

#[test]
fn search_is_bounded_and_returns_only_matching_names_and_lines() {
    isolated(|root| {
        let child = root.join("docs");
        fs::create_dir(&child).unwrap();
        let path = child.join("查找.md");
        fs::write(&path, "不匹配\r\n上下文 查找").unwrap();
        fs::write(root.join(".env"), "查找").unwrap();
        fs::write(root.join("key.pem"), "查找").unwrap();
        fs::write(root.join("ignored.txt"), "查找\0").unwrap();
        let args = json!({"path":root,"query":"查找"});
        cancelled("search_files", args.clone());
        let search = || call("search_files", args.clone());
        assert_eq!(
            search().unwrap(),
            json!({"matches":[
            {"path":path,"kind":"name","line":null,"snippet":"查找.md"},
            {"path":path,"kind":"text","line":2,"snippet":"上下文 查找"}
        ],"truncated":false})
        );
        fs::write(&path, "查找\n".repeat(30)).unwrap();
        let result = search().unwrap();
        assert_eq!(result["matches"].as_array().unwrap().len(), 20);
        assert_eq!(result["truncated"], true);
    });
}
