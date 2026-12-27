use crate::decode;
use serde_json::json;

const BASIC: &str = r#"
[Normal]
ModuleOrder = ["Module1"]
["Normal.Module1"]
MacroOrder = ["Macro2", "Macro1"]
Remark = "模块"
ForbidState = 1
["Normal.Module1.Macro1"]
Macro = "按键_a_点击_100_10_200,间隔_3000"
["Normal.Module1.Macro2"]
Macro = "间隔7"
Remark = "等待"
LoopCount = "2"
[[table]]
id = "Normal"
name = "我的宏"
"#;

fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut data = b"RMPK".to_vec();
    data.extend((files.len() as u32).to_le_bytes());
    data.extend(0x524d434eu32.to_le_bytes());
    data.extend(1u32.to_le_bytes());
    for (name, bytes) in files {
        data.extend((name.len() as u32 + 1).to_le_bytes());
        data.extend(name.as_bytes());
        data.push(0);
        data.extend((bytes.len() as u64).to_le_bytes());
        data.extend(*bytes);
    }
    data
}

#[test]
fn quoted_paths_preserve_order_titles_and_metadata() {
    let result = decode(format!("\u{feff}{BASIC}").as_bytes()).unwrap();
    assert_eq!(result["warnings"], json!([]));
    assert_eq!(result["files"], json!({}));
    let first = &result["macros"][0];
    assert_eq!(first["key"], "Normal.Module1.Macro2");
    assert_eq!(first["name"], "等待");
    assert_eq!(first["source"], "间隔7");
    assert_eq!(first["module"]["ForbidState"], 1);
    assert_eq!(first["meta"]["LoopCount"], "2");
    assert_eq!(first["folders"], json!(["我的宏", "模块"]));
    assert_eq!(
        first["folderKeys"],
        json!(["table:Normal", "module:Normal.Module1"])
    );
    assert_eq!(
        result["macros"][1]["source"],
        "按键_a_点击_100_10_200,间隔_3000"
    );
}

#[test]
fn preserves_hook_only_macros_and_skips_truly_empty_rows() {
    let text = r#"
        [Normal]
        ModuleOrder=["Module1"]
        [Normal.Module1]
        MacroOrder=["Pre","Empty","Post","Stop"]
        [Normal.Module1.Pre]
        PreMacro="间隔_1"
        [Normal.Module1.Empty]
        Macro=" "
        PreMacro=" "
        [Normal.Module1.Post]
        Macro=""
        PostMacro="间隔_2"
        [Normal.Module1.Stop]
        Macro=" "
        StopMacro="间隔_3"
    "#;
    let result = decode(text.as_bytes()).unwrap();
    let rows = result["macros"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (i, hook) in ["PreMacro", "PostMacro", "StopMacro"].iter().enumerate() {
        assert!(rows[i]["source"].as_str().unwrap().trim().is_empty());
        assert_eq!(rows[i]["meta"][*hook], format!("间隔_{}", i + 1));
    }
    assert!(result["warnings"].to_string().contains("空宏"));
}

#[test]
fn group_order_and_membership_win_over_physical_paths() {
    let text = r#"
        [MacroGroups]
        Names = '{"g1":"甲","g2":"乙"}'
        Order = ["g2","g1"]
        [Normal]
        ModuleOrder=["Module1","Menu.Module3"]
        [Normal.Module1]
        GroupID="g1"
        MacroOrder=["Macro6"]
        [Normal.Module1.Macro6]
        Macro="间隔_50"
        ["Menu.Module3"]
        GroupID="g2"
        Remark="移动目标"
        MacroOrder=["SubMacro.Module1.Macro4"]
        ["SubMacro.Module1.Macro4"]
        Macro="间隔_30"
        ["Menu.Module3.Macro4"]
        Macro="已删除的旧同名宏"
    "#;
    let result = decode(text.as_bytes()).unwrap();
    assert_eq!(result["macros"].as_array().unwrap().len(), 2);
    assert_eq!(result["macros"][0]["key"], "SubMacro.Module1.Macro4");
    assert_eq!(
        result["macros"][0]["folders"],
        json!(["宏", "乙", "移动目标"])
    );
    assert_eq!(
        result["macros"][0]["folderKeys"],
        json!(["table:Normal", "group:g2", "module:Menu.Module3"])
    );
    assert_eq!(result["macros"][1]["source"], "间隔_50");
    assert!(!result["warnings"].as_array().unwrap().is_empty());
}

#[test]
fn duplicate_titles_have_distinct_table_group_and_module_keys() {
    let text = r#"
        [[table]]
        id = "A"
        name = "表"
        [[table]]
        id = "B"
        name = "表"
        [MacroGroups]
        Names = '{"g1":"组","g2":"组"}'
        [A]
        ModuleOrder=["M1","M2","M3"]
        [B]
        ModuleOrder=["M1"]
    "#;
    let mut text = text.to_string();
    for (key, group) in [
        ("A.M1", "g1"),
        ("A.M2", "g1"),
        ("A.M3", "g2"),
        ("B.M1", "g1"),
    ] {
        text.push_str(&format!(
            "[{key}]\nGroupID='{group}'\nRemark='模块'\nMacroOrder=['X']\n[{key}.X]\nMacro='间隔_1'\n"
        ));
    }
    let result = decode(text.as_bytes()).unwrap();
    let rows = result["macros"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(
        rows.iter()
            .all(|row| row["folders"] == json!(["表", "组", "模块"]))
    );
    assert_eq!(
        rows[0]["folderKeys"],
        json!(["table:A", "group:g1", "module:A.M1"])
    );
    assert_eq!(
        rows[1]["folderKeys"],
        json!(["table:A", "group:g1", "module:A.M2"])
    );
    assert_eq!(
        rows[2]["folderKeys"],
        json!(["table:A", "group:g2", "module:A.M3"])
    );
    assert_eq!(
        rows[3]["folderKeys"],
        json!(["table:B", "group:g1", "module:B.M1"])
    );
}

#[test]
fn both_rmpk_headers_forward_only_root_command_settings() {
    let commands = r#"[UserSettings]
        "间隔7" = '{"Time1":350}'
        [Backup]
        token = "sensitive"
    "#;
    let mut data = pack(&[
        ("MACROFILE.toml", BASIC.as_bytes()),
        ("IntervalFile.toml", commands.as_bytes()),
        ("MainSettings.toml", b"sensitive"),
        ("HttpRequestFile.toml", b"sensitive"),
        ("BrowserFile.toml", b"sensitive"),
        ("Images\\KeyDataFile.toml", b"sensitive"),
        ("Images\\测试.png", &[255, 254, 0]),
    ]);
    let result = decode(&data).unwrap();
    assert!(!result.to_string().contains("sensitive"));
    assert_eq!(
        result["files"],
        json!({"intervalfile.toml":{"UserSettings":{"间隔7":"{\"Time1\":350}"}}})
    );
    data[4..12].copy_from_slice(&123456789u64.to_le_bytes());
    assert_eq!(decode(&data).unwrap(), result);
}

#[test]
fn graph_window_and_timing_tables_are_kept_without_opening_other_resources() {
    let root = r#"
        [[table]]
        id = 't_4'
        symbol = 'Timing'
        [t_4]
        ModuleOrder = ['M']
        [t_4.M]
        MacroOrder = ['A']
        FrontInfo = '草稿⎖Edit⎖note.exe'
        [t_4.M.A]
        TimingSerial = 'Timing1'
        BindWindow = '{模块窗口绑定}'
        Macro = '图形开始节点1'
    "#;
    let raw = pack(&[
        ("MacroFile.toml", root.as_bytes()),
        (
            "GraphStartNodeFile.toml",
            r#"[UserSettings]
            "图形开始节点1" = '{"NodeArr":["图形节点2"]}'
        "#
            .as_bytes(),
        ),
        (
            "GraphNodeFile.ini",
            "[UserSettings]\n图形节点2={\"CurCMD\":\"按键1\",\"NextNodeArr\":[]}".as_bytes(),
        ),
        ("BGKeyFile.ini", "[UserSettings]\n后台按键3={}".as_bytes()),
        ("BGMouseFile.ini", "[UserSettings]\n后台鼠标3={}".as_bytes()),
        (
            "WindowManageFile.ini",
            "[UserSettings]\n窗口管理4={}".as_bytes(),
        ),
        (
            "TimingFile.ini",
            "[UserSettings]\nTiming1={\"Type\":\"软件启动时\"}\n[Other]\nsecret=unused".as_bytes(),
        ),
        ("backup\\TimingFile.ini", b"unused"),
        ("RunFile.ini", b"unused"),
    ]);
    let result = decode(&raw).unwrap();
    assert_eq!(result["macros"][0]["symbol"], "Timing");
    assert_eq!(result["macros"][0]["meta"]["TimingSerial"], "Timing1");
    assert_eq!(
        result["macros"][0]["module"]["FrontInfo"],
        "草稿⎖Edit⎖note.exe"
    );
    assert_eq!(result["files"].as_object().unwrap().len(), 6);
    assert_eq!(
        result["files"]["graphnodefile.ini"]["UserSettings"]["图形节点2"],
        r#"{"CurCMD":"按键1","NextNodeArr":[]}"#
    );
    assert!(!result.to_string().contains("unused"));
}

#[test]
fn bounds_nesting_and_repeated_module_payloads() {
    let deep = format!(
        "{BASIC}\nExtra={}0{}",
        "[".repeat(10_000),
        "]".repeat(10_000)
    );
    assert!(decode(deep.as_bytes()).is_err());
    let folds = format!(
        "[UserSettings]\nNormalMacroArr1=间隔_2\nNormalFoldInfo={}1{}",
        "[".repeat(5000),
        "]".repeat(5000)
    );
    assert!(decode(folds.as_bytes()).is_err());
    let module = BASIC.replace(
        "ForbidState = 1",
        &format!("FrontInfo='{}'", "x".repeat(1_000_000)),
    );
    assert!(decode(module.as_bytes()).is_err());
    let mut large = format!(
        "[Normal]\nModuleOrder=['Module1']\n[Normal.Module1]\nRemark='{}'\nMacroOrder=[",
        "a".repeat(4096)
    );
    for i in 0..1050 {
        large.push_str(&format!("'Macro{i}',"));
    }
    large.push_str("]\n");
    for i in 0..1050 {
        large.push_str(&format!("[Normal.Module1.Macro{i}]\nMacro='间隔_1'\n"));
    }
    assert_eq!(decode(large.as_bytes()).unwrap_err(), crate::TOO_BIG);
}

#[test]
fn rejects_truncation_and_inconsistent_binary_fields() {
    let data = pack(&[("MacroFile.toml", BASIC.as_bytes())]);
    for i in 0..data.len() {
        assert!(decode(&data[..i]).is_err(), "accepted {i} bytes");
    }
    for i in [
        4,
        12,
        16,
        20,
        20 + "MacroFile.toml".len(),
        20 + "MacroFile.toml".len() + 8,
    ] {
        let mut bad = data.clone();
        bad[i] = 255;
        assert!(decode(&bad).is_err(), "accepted invalid byte at {i}");
    }
    assert!(decode(b"RMTC").unwrap_err().contains("加密"));
}

#[test]
fn paths_and_duplicates_checked_even_for_skipped_entries() {
    for name in [
        "..\\a",
        "a//b",
        "a\\",
        "\\a",
        "C:\\temp",
        "a\\aux.ini",
        "COM1",
        "x. ",
        "a\0b",
        "MacroFile.toml\\file",
        "MACROFILE.TOML",
        "MacroFile.ini",
    ] {
        assert!(
            decode(&pack(&[("MacroFile.toml", BASIC.as_bytes()), (name, b"")])).is_err(),
            "{name}"
        );
    }
    assert!(decode(&pack(&[("data\\MacroFile.toml", BASIC.as_bytes())])).is_err());
}

#[test]
fn rejects_ambiguous_broken_empty_and_oversized_tables() {
    for sample in [
        BASIC.replace(
            "\"Macro2\", \"Macro1\"",
            "\"Macro2\", \"Normal.Module1.Macro2\"",
        ),
        BASIC
            .replace("间隔7", "")
            .replace("按键_a_点击_100_10_200,间隔_3000", ""),
        BASIC.replace("间隔7", &"a".repeat(128 * 1024 + 1)),
        BASIC.replace("MacroOrder", "MacroOrder=[]\nMacroOrder"),
        BASIC.replace("Macro2\"]", "Missing\"]"),
        format!("{BASIC}\n[Normal.Module1]\nExtra=true"),
        "[UserSettings]\nNormalModeArr=1\nNormalModeArr=2\nNormalMacroArr1=按键_a".into(),
        format!(
            "[UserSettings]\nNormalModeArr={}1\nNormalMacroArr1=间隔_2",
            "1π".repeat(2000)
        ),
        " ".repeat(crate::MAX_TEXT + 1),
    ] {
        assert!(decode(sample.as_bytes()).is_err());
    }
}

#[test]
fn flat_utf16_and_utf8_keep_fold_and_serial_but_skip_deleted_rows() {
    let ini = r#"[UserSettings]
NormalModeArr=1π1π1
NormalRemarkArr=宏甲π宏乙π宏丙
NormalSerialArr=aπbπc
NormalFoldInfo={"IndexSpanArr":["1-2","3-3"],"RemarkArr":["第一组","第二组"],"ForbidStateArr":[0,1]}
NormalMacroArr1=按键_a⫶间隔_2
NormalMacroArr2=间隔_5
NormalMacroArr3=间隔7
NormalMacroArr4=残留正文
"#;
    let utf16: Vec<u8> = std::iter::once(0xfeff)
        .chain(ini.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let result = decode(ini.as_bytes()).unwrap();
    assert_eq!(decode(&utf16).unwrap(), result);
    let rows = &result["macros"];
    assert_eq!(rows.as_array().unwrap().len(), 3);
    assert_eq!(rows[0]["source"], "按键_a\n间隔_2");
    assert_eq!(rows[1]["key"], "Normal.Module1.Macro2");
    assert_eq!(rows[2]["key"], "Normal.Module2.Macro1");
    assert_eq!(rows[2]["meta"]["Serial"], "c");
    assert_eq!(rows[2]["name"], "宏丙");
    assert_eq!(rows[2]["folders"], json!(["宏", "第二组"]));
    assert_eq!(rows[2]["module"]["ForbidState"], 1);
    let bundle = pack(&[
        ("MacroFile.ini", &utf16),
        (
            "IntervalFile.ini",
            "[UserSettings]\n间隔7={\"Time1\":10}".as_bytes(),
        ),
    ]);
    assert_eq!(
        decode(&bundle).unwrap()["files"]["intervalfile.ini"]["UserSettings"]["间隔7"],
        "{\"Time1\":10}"
    );
}
