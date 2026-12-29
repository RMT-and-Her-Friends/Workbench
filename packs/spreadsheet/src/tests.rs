use super::*;
use std::{fs, path::PathBuf};

fn isolated(test: impl FnOnce(&Path)) {
    // Test binaries live under Cargo's target tree. Avoid system temp paths
    // which can be symlinks or restricted application data directories.
    let base = dunce::canonicalize(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let dir = base.join(format!("rmt-sheet-{}", rmt_mcp_server::token().unwrap()));
    fs::create_dir(&dir).unwrap();
    test(&dir);
    assert_eq!(
        dunce::canonicalize(&dir).unwrap().parent(),
        Some(base.as_path())
    );
    fs::remove_dir_all(dir).unwrap();
}

fn call(path: &Path, name: &str, mut args: Value) -> Result<Value, ToolError> {
    args["path"] = json!(path);
    execute(name, &args.to_string(), &AtomicBool::new(false))
}

#[test]
fn declarations_and_validation() {
    let manifest: Value = serde_json::from_str(include_str!("../workbench.json")).unwrap();
    assert!(
        manifest["errorHints"]["save_failed"]
            .as_str()
            .unwrap()
            .contains(".rmt-")
    );
    assert_eq!(
        manifest["toolMetadata"]["local.rmt.actions.v1"]
            .as_object()
            .unwrap()
            .len(),
        5
    );
    for spec in catalog::catalog() {
        let name = spec["name"].as_str().unwrap();
        assert_eq!(
            manifest["toolMetadata"]["local.rmt.actions.v1"][format!("spreadsheet/{name}")]["macro"],
            true
        );
        assert_eq!(
            spec["risk"],
            if matches!(name, "write_range" | "append_range") {
                "localWrite"
            } else {
                "localRead"
            }
        );
        assert_eq!(spec["parameters"]["additionalProperties"], false);
        let validation_error = |message: &str| {
            let error = ToolError::from(message);
            if spec["risk"] == "localWrite" {
                error.with_effect(Effect::None)
            } else {
                error
            }
        };
        for args in ["{}", "[]", r#"{"other":1}"#, r#"{"path":"a","path":"b"}"#] {
            assert_eq!(
                execute(name, args, &AtomicBool::new(false)).unwrap_err(),
                validation_error(BAD_ARGS)
            );
        }
        assert_eq!(
            execute(name, "{}", &AtomicBool::new(true)).unwrap_err(),
            validation_error("已取消")
        );
    }
}

#[test]
fn save_hint_keeps_the_publication_status() {
    for (error, effect) in [
        (SaveError::Unchanged("same".into()), Effect::None),
        (SaveError::Unknown("same".into()), Effect::Unknown),
        (SaveError::Applied("same".into()), Effect::Applied),
    ] {
        assert_eq!(
            save_error(error),
            ToolError::Hint {
                message: "same".into(),
                key: "save_failed"
            }
            .with_effect(effect)
        );
    }
}

#[test]
fn cells_ranges_iteration_and_lookup() {
    isolated(|root| {
        let p = root.join("test.xlsx");
        let data = json!([[" 编号 ", "_x0041_", "\r\n<&>"], [123, false, "=A1+1"]]);
        let result = call(
            &p,
            "write_range",
            json!({"sheet":"收支 & 记录","row":3,"column":2,"values":data}),
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"sheet":"收支 & 记录","row":3,"column":2,"rows":2,"columns":3,"created":true})
        );
        assert_eq!(
            call(&p, "list_sheets", json!({})).unwrap()["sheets"],
            json!(["收支 & 记录"])
        );
        let result = call(&p, "read_range", json!({"row":3,"column":2})).unwrap();
        assert_eq!(result["values"], data);
        assert_eq!(result["value"], " 编号 ");
        assert_eq!(
            call(
                &p,
                "read_range",
                json!({"row":3,"column":2,"order":"按列","columns":2})
            )
            .unwrap()["values"],
            json!([[" 编号 ", 123], ["_x0041_", false]])
        );
        assert_eq!(
            call(
                &p,
                "read_range",
                json!({"row":4,"column":3,"rows":1,"columns":1})
            )
            .unwrap()["values"],
            json!([[false]])
        );
        assert_eq!(
            call(&p, "find_cell", json!({"query":"A1"})).unwrap(),
            json!({"found":true,"row":4,"column":4,"sheet":"收支 & 记录","value":"=A1+1"})
        );
        assert_eq!(
            call(&p, "find_cell", json!({"query":"A1","exact":true})).unwrap()["found"],
            false
        );
        assert_eq!(
            call(&p, "find_cell", json!({"query":"23","rows":3})).unwrap()["row"],
            0
        );
        assert!(call(&p, "read_range", json!({"sheet":"错误"})).is_err());
        call(&p, "write_range", json!({"row":3,"column":3,"values":null})).unwrap();
        assert_eq!(
            call(&p, "read_range", json!({"row":3,"column":2})).unwrap()["values"],
            json!([[" 编号 ", null, "\r\n<&>"], [123, false, "=A1+1"]])
        );
    })
}

#[test]
fn append_never_overwrites_holes_and_respects_direction() {
    isolated(|root| {
        for ext in ["xlsx", "csv"] {
            let p = root.join(format!("test.{ext}"));
            call(&p, "write_range", json!({"row":2,"values":["a","b"]})).unwrap();
            let added = call(
                &p,
                "append_range",
                json!({"column":2,"values":[["c","d"],["e","f"]]}),
            )
            .unwrap();
            assert_eq!(added["row"], 3);
            let added = call(
                &p,
                "append_range",
                json!({"row":2,"order":"按列","values":[["g","h","i"],["j","k","l"]]}),
            )
            .unwrap();
            assert_eq!(added["column"], 4);
            let empty = if ext == "csv" { json!("") } else { Value::Null };
            assert_eq!(
                call(&p, "read_range", json!({"row":2,"column":2})).unwrap()["values"],
                json!([
                    ["b", empty, "g", "j"],
                    ["c", "d", "h", "k"],
                    ["e", "f", "i", "l"]
                ])
            );
            assert_eq!(
                call(&p, "append_range", json!({"row":8,"values":"after"})).unwrap()["row"],
                8
            );
        }
    })
}

#[test]
fn csv_preserves_bom_empty_lines_quotes_multiline_and_text() {
    isolated(|root| {
        let p = root.join("example.CSV");
        fs::write(&p, "\u{feff}001,\"含,号\"\n\n\"a\"\"b\",\"c\nd\"\n").unwrap();
        assert_eq!(
            call(&p, "list_sheets", json!({})).unwrap()["sheets"],
            json!(["CSV"])
        );
        let before = call(&p, "read_range", json!({})).unwrap();
        assert_eq!(
            before["values"],
            json!([["001", "含,号"], ["", null], ["a\"b", "c\nd"]])
        );
        call(&p, "append_range", json!({"values":[-7,false,null]})).unwrap();
        let text = fs::read_to_string(&p).unwrap();
        assert!(text.starts_with('\u{feff}') && text.ends_with("-7,false,\n"));
        assert_eq!(
            call(&p, "read_range", json!({"rows":3,"columns":2})).unwrap(),
            before
        );
        for s in ["+cmd", " \t=1+1", "@A1", "-A1", "＝x"] {
            assert!(call(&p, "write_range", json!({"values":s})).is_err());
            assert_eq!(fs::read_to_string(&p).unwrap(), text);
        }
    })
}

#[test]
fn invalid_files_and_unsafe_destinations_stay_untouched() {
    isolated(|root| {
        for (name, bytes) in [
            ("bad.csv", b"\"unclosed\n".as_slice()),
            ("bad.csv", b"\xff"),
            ("bad.xlsx", b"invalid"),
        ] {
            let p = root.join(name);
            fs::write(&p, bytes).unwrap();
            assert!(call(&p, "append_range", json!({"values":"x"})).is_err());
            assert_eq!(fs::read(&p).unwrap(), bytes);
        }
        for p in [
            PathBuf::from("relative.csv"),
            root.join("file.xlsm"),
            root.join("secret.csv"),
            root.join("file.csv.exe"),
            root.join("..").join("test.xlsx"),
        ] {
            assert!(call(&p, "write_range", json!({"values":1})).is_err());
        }
        let p = root.join("busy.csv");
        fs::write(&p, b"old").unwrap();
        let held = storage::Snapshot::open(&p, true, &AtomicBool::new(false)).unwrap();
        assert!(matches!(
            call(&p, "append_range", json!({"values":"x"})),
            Err(ToolError::WithEffect {
                effect: Effect::None,
                ..
            })
        ));
        assert_eq!(
            held.save(b"new", &AtomicBool::new(true)).unwrap_err(),
            SaveError::Unchanged("已取消".into())
        );
        assert_eq!(fs::read(&p).unwrap(), b"old");
        let linked = root.join("linked.csv");
        fs::hard_link(&p, &linked).unwrap();
        assert!(call(&linked, "read_range", json!({})).is_err());
        assert!(call(&p, "write_range", json!({"values":0})).is_err());
    })
}

#[test]
fn direct_clients_can_use_the_plugin_budget_independently_of_host_policy() {
    isolated(|root| {
        let path = root.join("large.csv");
        let text = "表".repeat(6000);
        let args = json!({"values":[text]});
        assert!(args.to_string().len() > 16 * 1024);
        call(&path, "write_range", args).unwrap();
        let reply = call(&path, "read_range", json!({})).unwrap();
        assert_eq!(reply["value"], text);
        assert!(reply.to_string().len() <= MAX_BYTES);
        let too_large = json!({"values":["表".repeat(22000)]});
        let error = call(&path, "write_range", too_large).unwrap_err();
        let ToolError::WithEffect {
            error,
            effect: Effect::None,
        } = error
        else {
            panic!("oversize write must not be published");
        };
        assert!(matches!(*error, ToolError::Failure(ref message) if message.contains("64 KiB")));
        assert_eq!(call(&path, "read_range", json!({})).unwrap(), reply);
    })
}

#[test]
fn limits_and_invalid_shapes_cannot_publish() {
    isolated(|root| {
        let p = root.join("invalid.xlsx");
        for args in [
            json!({"values":[]}),
            json!({"values":[[1],[2,3]]}),
            json!({"values":[1,[2]]}),
            json!({"values":{}}),
            json!({"values":1,"sheet":"a/b"}),
            json!({"values":0,"row":0}),
            json!({"values":[1,2],"column":MAX_COL}),
            json!({"row":usize::MAX,"values":1}),
            json!({"values":vec![1;4097]}),
            json!({"values":"x".repeat(65536)}),
            json!({"values":1,"columns":1}),
            json!({}),
        ] {
            assert!(call(&p, "write_range", args).is_err());
            assert!(!p.exists());
        }
        call(
            &p,
            "write_range",
            json!({"row":MAX_ROW,"column":MAX_COL,"values":7}),
        )
        .unwrap();
        assert!(call(&p, "read_range", json!({})).is_err());
        assert_eq!(
            call(&p, "find_cell", json!({"query":"7"})).unwrap()["row"],
            MAX_ROW
        );
        assert!(call(&p, "append_range", json!({"values":1})).is_err());
        assert!(call(&p, "append_range", json!({"values":1,"order":"按列"})).is_err());
        let oversize = root.join("oversize.csv");
        fs::write(&oversize, vec![b'a'; MAX_FILE + 1]).unwrap();
        assert!(call(&oversize, "read_range", json!({})).is_err());
    })
}
