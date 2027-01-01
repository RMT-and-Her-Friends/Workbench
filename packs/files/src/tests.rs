use super::*;
use rmt_local_path::ACCESS;
use std::fs;

pub(super) fn isolated(test: impl FnOnce(&Path)) {
    let root = std::env::temp_dir().join(format!("rmt-files-{}", rmt_mcp_server::token().unwrap()));
    fs::create_dir(&root).unwrap();
    test(&dunce::canonicalize(&root).unwrap());
    fs::remove_dir_all(root).unwrap();
}

pub(super) fn call(name: &str, args: Value) -> Result<Value, ToolError> {
    execute(name, &args.to_string(), &Arc::default())
}

fn validation_error(name: &str, message: &str) -> ToolError {
    match name {
        "write_file" | "edit_file" | "append_file" => {
            ToolError::from(message).with_effect(Effect::None)
        }
        _ => ToolError::from(message),
    }
}

fn cancelled(name: &str, args: Value) {
    assert_eq!(
        execute(name, &args.to_string(), &Arc::new(AtomicBool::new(true))).unwrap_err(),
        validation_error(name, "已取消")
    );
}

fn create(path: &Path, text: &str) -> Result<Value, ToolError> {
    call("write_file", json!({"path":path,"content":text}))
}

fn edit(path: &Path, old: &str, new: &str) -> Result<Value, ToolError> {
    call(
        "edit_file",
        json!({"path":path,"old_text":old,"new_text":new}),
    )
}

#[test]
fn tools_declare_explicit_approval_and_reject_invalid_inputs() {
    let tools = catalog();
    assert_eq!(tools.len(), 13);
    for item in tools {
        let name = item["name"].as_str().unwrap();
        let mode = match name {
            "list_directory" | "read_file" => "chat",
            "write_file" | "edit_file" | "search_files" | "view_image" | "file_info"
            | "append_file" | "create_directory" | "copy_path" | "move_path" | "archive_files"
            | "recycle_path" => "once",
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
                execute(name, args, &Arc::default()).unwrap_err(),
                validation_error(name, BAD_ARGS)
            );
        }
    }
    assert!(call("other", json!({})).is_err());
}

#[test]
fn text_errors_preserve_publication_status_without_classifying_other_writes() {
    for (error, effect) in [
        (SaveError::Unchanged("same".into()), Effect::None),
        (SaveError::Applied("same".into()), Effect::Applied),
        (SaveError::Unknown("same".into()), Effect::Unknown),
    ] {
        assert_eq!(
            write_error(error),
            ToolError::from("same").with_effect(effect)
        );
    }
    isolated(|root| {
        let path = root.join("note.txt");
        assert_eq!(
            call("append_file", json!({"path": path, "content":"a"})).unwrap_err(),
            ToolError::from(ACCESS).with_effect(Effect::None)
        );
        assert!(matches!(
            call("create_directory", json!({"path": root})),
            Err(ToolError::Failure(_))
        ));
    });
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
        assert_eq!(read().unwrap_err(), ToolError::from(ACCESS));
        fs::write(&path, "\u{feff}你好\n").unwrap();
        assert_eq!(read().unwrap()["text"], "你好\n");
        fs::write(&path, vec![b'a'; MAX_TEXT]).unwrap();
        assert_eq!(read().unwrap()["text"].as_str().unwrap().len(), MAX_TEXT);
        fs::write(&path, vec![b'a'; MAX_TEXT + 1]).unwrap();
        assert!(read().is_err());
        for bytes in [b"a\0b".as_slice(), &[0xff, 0xfe]] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(read().unwrap_err(), ToolError::from(NOT_TEXT));
        }
        fs::write(&path, b"plain").unwrap();
        fs::hard_link(&path, root.join("credentials")).unwrap();
        assert_eq!(read().unwrap_err(), ToolError::from(ACCESS));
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
            json!({"entries":[{"name":"docs","kind":"directory"},{"name":"text.txt","kind":"file"}],
                "paths":[root.join("docs"),root.join("text.txt")],"truncated":false})
        );
        for n in 0..100 {
            fs::write(root.join(format!("item-{n}.txt")), b"").unwrap();
        }
        let result = list().unwrap();
        assert_eq!(result["truncated"], true);
        assert_eq!(result["entries"].as_array().unwrap().len(), 100);
        assert_eq!(result["paths"].as_array().unwrap().len(), 100);
        cancelled("list_directory", json!({"path":root}));
    });
}

#[test]
fn long_directory_results_keep_paths_aligned_and_under_the_output_limit() {
    isolated(|root| {
        // Exceed the listing budget without exceeding 255 UTF-8 bytes per component.
        let root = root.join("目录".repeat(25));
        fs::create_dir(&root).unwrap();
        let prefix = "长".repeat(80);
        for n in 0..100 {
            fs::write(root.join(format!("{prefix}{n}.txt")), b"").unwrap();
        }
        let result = call("list_directory", json!({"path":root})).unwrap();
        assert!(result.to_string().len() < 64 * 1024);
        assert_eq!(result["truncated"], true);
        let paths = result["paths"].as_array().unwrap();
        let items = result["entries"].as_array().unwrap();
        assert!((1..100).contains(&items.len()));
        assert_eq!(items.len(), paths.len());
        for (item, path) in items.iter().zip(paths) {
            assert_eq!(*path, json!(root.join(item["name"].as_str().unwrap())));
        }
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
        assert!(call("file_info", json!({"path":shortcut.join("missing")})).is_err());
        assert!(call("create_directory", json!({"path":shortcut.join("new")})).is_err());
        assert!(transfer("archive_files", &shortcut, root).is_err());
        assert!(transfer("archive_files", root, &shortcut).is_err());
        assert!(transfer("archive_files", root, &folder).is_err());
        for name in ["copy_path", "move_path"] {
            assert!(transfer(name, &folder, &shortcut.join("new")).is_err());
            assert!(transfer(name, &shortcut, &root.join("new")).is_err());
        }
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

fn transfer(name: &str, path: &Path, destination: &Path) -> Result<Value, ToolError> {
    call(name, json!({"path":path,"destination":destination}))
}

#[test]
fn archive_moves_only_top_level_data_files_in_two_batches() {
    isolated(|root| {
        let source = root.join("下载");
        let target = root.join("归档");
        fs::create_dir_all(source.join("folder.txt")).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("folder.txt/nested.txt"), b"keep").unwrap();
        fs::write(source.join("run.exe"), b"keep").unwrap();
        let archive = || transfer("archive_files", &source, &target).unwrap();
        for (first, second) in [("正文.txt", "附件.pdf"), ("note.md", "photo.JPG")] {
            fs::write(source.join(first), b"data").unwrap();
            fs::write(source.join(second), [0xff, 1]).unwrap();
            assert_eq!(archive(), json!({"moved":2,"bytes":6}));
            assert_eq!(fs::read(target.join(first)).unwrap(), b"data");
            assert_eq!(fs::read(target.join(second)).unwrap(), [0xff, 1]);
            assert!(!source.join(first).exists() && !source.join(second).exists());
        }
        assert_eq!(archive(), json!({"moved":0,"bytes":0}));
        assert_eq!(
            fs::read(source.join("folder.txt/nested.txt")).unwrap(),
            b"keep"
        );
        assert!(source.join("run.exe").is_file());
    });
}

#[test]
fn archive_rejects_unsafe_or_occupied_targets_before_moving_any_file() {
    isolated(|root| {
        let source = root.join("downloads");
        let target = root.join("archive");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("a.txt"), b"keep").unwrap();
        let reject = |destination: &Path| {
            assert!(transfer("archive_files", &source, destination).is_err());
            assert!(source.join("a.txt").is_file());
        };
        cancelled("archive_files", json!({"path":source,"destination":target}));
        reject(&source);
        reject(root.ancestors().last().unwrap());
        let startup = root.join("Startup");
        fs::create_dir(&startup).unwrap();
        reject(&startup);
        reject(&root.join("missing"));
        reject(&source.join("a.txt"));
        reject(&source.join("../archive"));
        let denied = source.join("package.json");
        fs::write(&denied, b"keep").unwrap();
        reject(&target);
        fs::remove_file(denied).unwrap();
        let file = source.join("b.txt");
        fs::hard_link(source.join("a.txt"), &file).unwrap();
        reject(&target);
        fs::remove_file(&file).unwrap();
        fs::write(&file, b"new").unwrap();
        fs::write(target.join("b.txt"), b"old").unwrap();
        reject(&target);
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(fs::read(target.join("b.txt")).unwrap(), b"old");
    });
}

#[test]
fn archive_rejects_excess_bytes_or_file_count_before_moving() {
    isolated(|root| {
        let source = root.join("src");
        let target = root.join("dst");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("a.txt"), b"a").unwrap();
        let file = source.join("b.txt");
        fs::File::create(&file)
            .unwrap()
            .set_len(64 * 1024 * 1024)
            .unwrap();
        assert!(transfer("archive_files", &source, &target).is_err());
        fs::remove_file(&file).unwrap();
        for n in 0..100 {
            fs::write(source.join(format!("{n}.txt")), b"b").unwrap();
        }
        assert!(transfer("archive_files", &source, &target).is_err());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    });
}

#[cfg(windows)]
#[test]
fn archive_reports_partial_effect_when_a_later_file_cannot_be_renamed() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    isolated(|root| {
        let source = root.join("src");
        let target = root.join("dst");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(source.join(name), b"data").unwrap();
        }
        let _lock = fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .open(source.join("b.txt"))
            .unwrap();
        let error = transfer("archive_files", &source, &target).unwrap_err();
        assert!(matches!(
            error,
            ToolError::WithEffect {
                effect: Effect::Applied,
                ..
            }
        ));
        assert!(target.join("a.txt").is_file());
        assert!(source.join("b.txt").is_file() && source.join("c.txt").is_file());
    });
}

#[test]
fn info_distinguishes_missing_paths_from_forbidden_entries() {
    isolated(|root| {
        let get = |path: &Path| call("file_info", json!({"path":path}));
        let folder = root.join("目录");
        let file = folder.join("图片.png");
        assert_eq!(
            get(&file).unwrap(),
            json!({"exists":false,"kind":"missing","bytes":0})
        );
        let mkdir = || call("create_directory", json!({"path":folder}));
        assert!(call("create_directory", json!({"path":folder.join("more")})).is_err());
        assert_eq!(mkdir().unwrap(), json!({"created":true}));
        assert!(mkdir().is_err());
        assert_eq!(
            get(&folder).unwrap(),
            json!({"exists":true,"kind":"directory","bytes":0})
        );
        fs::write(&file, [0, 1, 2]).unwrap();
        assert_eq!(
            get(&file).unwrap(),
            json!({"exists":true,"kind":"file","bytes":3})
        );
        assert!(get(&folder.join("credentials.json")).is_err());
        fs::hard_link(&file, root.join("alias.png")).unwrap();
        assert!(get(&file).is_err());
        assert!(call("create_directory", json!({"path":root.join("Startup")})).is_err());
        cancelled("file_info", json!({"path":file}));
    });
}

#[test]
fn append_preserves_original_text_and_never_truncates_or_creates() {
    isolated(|root| {
        let file = root.join("output.log");
        let append = |text: &str| call("append_file", json!({"path":file,"content":text}));
        assert!(append("new").is_err());
        assert!(!file.exists());
        create(&file, "\u{feff}前\r\n").unwrap();
        assert_eq!(append("新").unwrap(), json!({"appended":3,"bytes":11}));
        assert!(append("").is_err());
        assert!(append(&"a".repeat(MAX_TEXT - 10)).is_err());
        cancelled("append_file", json!({"path":file,"content":"b"}));
        assert_eq!(fs::read_to_string(&file).unwrap(), "\u{feff}前\r\n新");
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    });
}

#[test]
fn copy_move_and_rename_preserve_binary_data_and_never_overwrite() {
    isolated(|root| {
        let dir = root.join("原始");
        let copy = root.join("副本");
        let moved = root.join("已移动");
        fs::create_dir_all(dir.join("子目录")).unwrap();
        let file = dir.join("子目录").join("image.jpg");
        let bytes = vec![0xfe; MAX_TEXT * 2];
        fs::write(&file, &bytes).unwrap();
        assert_eq!(
            transfer("copy_path", &dir, &copy).unwrap(),
            json!({"destination":copy,"files":1,"bytes":bytes.len()})
        );
        assert!(transfer("copy_path", &dir, &copy).is_err());
        assert!(transfer("move_path", &dir, &copy).is_err());
        assert!(file.exists());
        transfer("move_path", &copy, &moved).unwrap();
        assert!(!copy.exists());
        let from = moved.join("子目录").join("image.jpg");
        let to = moved.join("renamed.jpg");
        transfer("move_path", &from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(fs::read(&to).unwrap(), bytes);
        transfer("copy_path", &to, &from).unwrap();
        fs::write(&from, b"keep").unwrap();
        for name in ["copy_path", "move_path"] {
            assert!(transfer(name, &to, &from).is_err());
            assert_eq!(fs::read(&from).unwrap(), b"keep");
            assert_eq!(fs::read(&to).unwrap(), bytes);
        }
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    });
}

#[test]
fn reject_unsafe_trees_extensions_hardlinks_and_oversize_before_publication() {
    isolated(|root| {
        let src = root.join("src");
        let dest = root.join("dest");
        fs::create_dir(&src).unwrap();
        let file = src.join("one.txt");
        create(&file, "hello").unwrap();
        let bad = |a: &Path, b: &Path| {
            for name in ["copy_path", "move_path"] {
                assert!(transfer(name, a, b).is_err());
                assert!(a.exists() && !b.exists());
            }
        };
        bad(&src, &src.join("child"));
        bad(&file, &root.join("run.exe"));
        bad(&file, &root.join("two.md"));
        bad(&file, &root.join("api-key.txt"));
        bad(&file, &root.join("src/../alias.txt"));
        for name in ["run.ps1", "private_key.txt", ".env", "package.json"] {
            let path = src.join(name);
            fs::write(&path, b"secret").unwrap();
            bad(&src, &dest);
            fs::remove_file(path).unwrap();
        }
        let link = root.join("alias.txt");
        fs::hard_link(&file, &link).unwrap();
        bad(&src, &dest);
        fs::remove_file(&link).unwrap();
        fs::File::create(&file)
            .unwrap()
            .set_len(64 * 1024 * 1024 + 1)
            .unwrap();
        bad(&src, &dest);
        fs::write(&file, b"ok").unwrap();
        fs::create_dir_all(src.join("a/b/c/d/e")).unwrap();
        bad(&src, &dest);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    });
}

#[test]
fn cancellation_and_invalid_recycle_targets_leave_originals_alone() {
    isolated(|root| {
        let source = root.join("docs");
        fs::create_dir(&source).unwrap();
        let file = source.join("file.txt");
        create(&file, "keep").unwrap();
        let target = root.join("new");
        for name in ["copy_path", "move_path"] {
            cancelled(name, json!({"path":source,"destination":target}));
        }
        cancelled("create_directory", json!({"path":target}));
        cancelled("recycle_path", json!({"path":file}));
        assert!(call("recycle_path", json!({"path":source})).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
        assert!(!target.exists());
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
