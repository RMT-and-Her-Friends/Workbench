//! Parse a single Agent Skill. Discovery and permissions belong to the host.
mod contribution;
pub(crate) mod policy;
mod spec;
pub(crate) use contribution::Skill;
use serde_yaml_ng::{Mapping, Value};
pub(crate) use spec::Needs;

#[derive(Clone, Debug, PartialEq)]
struct Header {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) manual: bool,
    pub(super) automatic: bool,
    pub(super) spec: spec::Spec,
}

const HEADER: &str = "SKILL.md 缺少完整的 YAML 文件头。";
const INVALID: &str = "SKILL.md 的 YAML 字段格式不正确。";

fn split(text: &str) -> Result<(&str, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (first, rest) = text.split_once('\n').ok_or(HEADER)?;
    if first.trim_end() != "---" {
        return Err(HEADER.into());
    }
    // Indented separators can be part of a YAML block scalar.
    let mut start = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Ok((&rest[..start], &rest[start + line.len()..]));
        }
        start += line.len();
    }
    Err(HEADER.into())
}

fn parse(folder: &str, text: &str) -> Result<(Header, String), String> {
    let (header, body) = split(text)?;
    // Never expose YAML diagnostics containing a plugin's source to the UI.
    let fields: Mapping = serde_yaml_ng::from_str(header).map_err(|_| INVALID)?;
    let string = |key: &str| fields.get(key).and_then(Value::as_str).ok_or(INVALID);
    let name = string("name")?;
    if name != folder
        || !(1..=64).contains(&name.chars().count())
        || name.starts_with('-')
        || name.ends_with('-')
        || name.contains("--")
        || !name
            .chars()
            .all(|c| c == '-' || c.is_alphanumeric() && !c.is_uppercase())
    {
        return Err("技能名称无效或与所在目录不一致。".into());
    }
    let description = string("description")?;
    if description.trim().is_empty() || description.chars().count() > 1024 {
        return Err("技能描述须为 1 至 1024 个字符。".into());
    }
    if let Some(value) = fields.get("compatibility") {
        let requirements = value.as_str().ok_or(INVALID)?;
        if requirements.trim().is_empty() || requirements.chars().count() > 500 {
            return Err("技能兼容性说明须为 1 至 500 个字符。".into());
        }
    }
    if fields.get("license").is_some_and(|v| !v.is_string())
        || fields.get("metadata").is_some_and(|v| {
            v.as_mapping()
                .is_none_or(|map| map.iter().any(|(k, v)| !k.is_string() || !v.is_string()))
        })
    {
        return Err(INVALID.into());
    }
    if body.trim().is_empty() {
        return Err("SKILL.md 缺少正文。".into());
    }

    // Invocation flags only restrict discovery. Neither allowed-tools nor
    // vendor-specific fields can enable a tool or approve a call.
    let flag = |key: &str, default: bool| match fields.get(key) {
        None => Ok(default),
        Some(value) => value.as_bool().ok_or(INVALID),
    };
    let skill = Header {
        name: name.to_owned(),
        description: description.trim().to_owned(),
        manual: flag("user-invocable", true)?,
        automatic: !flag("disable-model-invocation", false)?,
        spec: spec::Spec::parse(fields.get("x-workbench"))?,
    };
    Ok((skill, body.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_changes_invalidate_the_guide_without_exposing_file_names() {
        let home =
            std::env::temp_dir().join(format!("rmt-guide-{}", rmt_workbench::storage::unique()));
        std::fs::create_dir_all(home.join("guide/examples")).unwrap();
        let home = dunce::canonicalize(home).unwrap();
        let dir = home.join("guide");
        let file = dir.join("examples/first.json");
        let text = "---\nname: guide\ndescription: Outline\nx-workbench:\n  version: 1.0.0\n  resources: [{id: sample, kind: example, path: examples/first.json, version: 1.0.0}]\n---\nprivate instructions";
        std::fs::write(dir.join("SKILL.md"), text).unwrap();
        std::fs::write(&file, "private example").unwrap();
        let discover = || super::super::Skill::discover(&dir, "editor", &mut Default::default());
        let old = discover().unwrap();
        let view = old.view();
        assert_eq!(view["resources"][0]["id"], "sample");
        for hidden in ["private", "first.json", "examples/"] {
            assert!(!view.to_string().contains(hidden))
        }
        assert_eq!(old.load(&[]).unwrap()["resources"], serde_json::json!([]));
        assert_eq!(
            old.load(&["sample".into()]).unwrap()["resources"][0]["text"],
            "private example"
        );
        assert!(old.load(&["examples/first.json".into()]).is_err());
        std::fs::write(&file, "updated example").unwrap();
        assert!(old.load(&[]).is_err());
        let fresh = discover().unwrap();
        assert_ne!(fresh.view()["revision"], view["revision"]);
        let extra = home.join("other");
        std::fs::hard_link(&file, &extra).unwrap();
        assert!(fresh.load(&["sample".into()]).is_err());
        assert!(discover().is_err());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn preserves_markdown_and_multiline_yaml() {
        let text = concat!(
            "\u{feff}---\r\nname: 提取-pdf\r\ndescription: |-\r\n",
            "  提取正文\r\n  ---\r\n  Extract: text\r\n",
            "metadata:\r\n  version: '1.0'\r\n---\r\n    code\r\n---\r\n"
        );
        let (skill, body) = parse("提取-pdf", text).unwrap();
        assert_eq!(skill.description, "提取正文\n---\nExtract: text");
        assert!(skill.manual && skill.automatic);
        assert_eq!(body, "    code\r\n---\r\n");
    }

    #[test]
    fn invocation_flags_are_independent() {
        let read = |fields: &str| {
            parse(
                "a",
                &format!("---\nname: a\ndescription: test\n{fields}\n---\nbody"),
            )
        };
        let (a, _) =
            read("disable-model-invocation: true\nallowed-tools: Bash\ncustom: [x]").unwrap();
        assert!(a.manual && !a.automatic);
        let (b, _) = read("user-invocable: false").unwrap();
        assert!(!b.manual && b.automatic);
        assert!(read("disable-model-invocation: maybe").is_err());
        assert!(read("user-invocable: true\nuser-invocable: false").is_err());
    }

    #[test]
    fn typed_requirements_and_resources_are_not_permissions_or_executables() {
        let sample = |spec: &str| {
            parse(
                "guide",
                &format!(
                    "---\nname: guide\ndescription: Outline\nx-workbench:\n{spec}\n---\nprivate instructions"
                ),
            )
        };
        let good = "  version: 1.2.3\n  resources: [{id: example, kind: example, path: examples/a.json, version: 1.0.0}]\n  requires:\n    services: [{name: format, version: 1, publisher: example.lab, contractId: format}]\n  optional:\n    tools: [{plugin: examples, server: core, rawName: spell}]";
        assert!(sample(good).is_ok());
        for bad in [
            good.replace("version: 1.2.3", "version: latest"),
            good.replace("kind: example", "kind: script"),
            good.replace("path: examples/a.json", "path: ../a.json"),
            good.replace("path: examples/a.json", "path: examples/a.bat"),
            good.replace("kind: example", "kind: example, run: true"),
            good.replace("rawName: spell", "rawName: '*'"),
            good.replace("publisher: example.lab", "publisher: ''"),
            good.replace("version: 1,", "version: 0,"),
            "  permissions: [system]".to_string(),
        ] {
            assert!(
                sample(&bad).is_err(),
                "invalid specification accepted: {bad}"
            );
        }
    }

    #[test]
    fn rejects_invalid_fields_without_echoing_source() {
        for name in ["a--b", "Bad", "-a", "a-", "a.b", "a/b", &"a".repeat(65)] {
            assert!(
                parse(
                    name,
                    &format!("---\nname: {name}\ndescription: test\n---\nbody")
                )
                .is_err()
            );
        }
        let text = "---\nname: a\ndescription: ok\n---\nbody";
        assert!(parse("b", text).is_err());
        assert!(parse("a", &text.replace("ok", "'  '")).is_err());
        assert!(parse("a", &text.replace("ok", &"汉".repeat(1025))).is_err());
        assert!(parse("a", &text.replace("ok", &"汉".repeat(1024))).is_ok());
        assert!(parse("a", &text.replace("body", "")).is_err());
        assert!(parse("a", &text.replace("ok", "ok\nmetadata: []")).is_err());
        let error = parse("a", &text.replace("ok", "[hidden")).unwrap_err();
        assert!(error.contains("YAML") && !error.contains("hidden"));
    }
}
