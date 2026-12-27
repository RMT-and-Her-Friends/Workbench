//! The portable selector is data, never a native handle or a grant.
use serde_json::Value;

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::*;

fn display_title(title: &str) -> String {
    title.chars().filter(|c| !c.is_control() &&
        !matches!(c,'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .collect::<String>().trim().to_owned()
}

pub fn validate(selector: &Value) -> Result<(), String> {
    let valid = |s: &str| !s.is_empty() && s.encode_utf16().count() <= 512 && display_title(s) == s;
    if selector.as_str().is_some_and(valid) {
        return Ok(());
    }
    let fields = selector.as_object().ok_or("请填写完整标题或窗口条件。")?;
    if fields.is_empty() || fields.contains_key("title") && fields.contains_key("titleContains") {
        return Err("请至少填写一个窗口条件，完整标题与标题片段不能同时使用。".into());
    }
    for (name, value) in fields {
        let text = value
            .as_str()
            .filter(|s| valid(s))
            .ok_or("窗口条件不能为空、含不可见字符或超过 512 个 UTF-16 单元。")?;
        match name.as_str() {
            "title" | "titleContains" | "class" => (),
            "process" if !text.contains(['/', '\\', ':']) => (),
            "process" => return Err("请填写进程文件名，不含路径。".into()),
            _ => return Err("无法识别的窗口条件。".into()),
        }
    }
    Ok(())
}

fn test_fields(selector: &Value, row: &Value) -> bool {
    if let Some(title) = selector.as_str() {
        return row["title"] == title;
    }
    selector.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, expected)| {
            let value = expected.as_str().unwrap_or_default();
            match key.as_str() {
                "titleContains" => row["title"].as_str().is_some_and(|s| s.contains(value)),
                "process" => row["process"]
                    .as_str()
                    .is_some_and(|s| s.to_lowercase() == value.to_lowercase()),
                "class" | "title" => row[key] == *expected,
                _ => false,
            }
        })
    })
}

pub fn matches(selector: &Value, row: &Value) -> bool {
    validate(selector).is_ok() && test_fields(selector, row)
}

pub fn describe(selector: &Value) -> Result<String, String> {
    validate(selector)?;
    if let Some(title) = selector.as_str() {
        return Ok(format!("完整标题「{title}」"));
    }
    Ok(selector
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| {
            let field = match key.as_str() {
                "title" => "完整标题",
                "titleContains" => "标题包含",
                "process" => "进程名",
                _ => "窗口类",
            };
            format!("{field}「{}」", value.as_str().unwrap())
        })
        .collect::<Vec<_>>()
        .join(" · "))
}

pub fn unique_id<'a>(list: &'a Value, selector: &Value) -> Result<&'a str, String> {
    validate(selector)?;
    if list["truncated"] == true {
        return Err("窗口列表已截断，无法确认目标唯一。请减少打开的窗口后重试。".into());
    }
    let windows = list["windows"].as_array().ok_or("无法读取窗口列表。")?;
    let mut found = windows.iter().filter(|w| test_fields(selector, w));
    let Some(window) = found.next() else {
        return Err(format!("找不到符合以下条件的窗口。{}", describe(selector)?));
    };
    if found.next().is_some() {
        return Err(format!(
            "存在多个符合条件的窗口，请补充进程名、窗口类或标题。{}",
            describe(selector)?
        ));
    }
    window["window_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "窗口编号无效。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_titles_are_preserved_and_all_criteria_must_match() {
        let mut list = json!({"windows":[
            {"window_id":"a","title":"草稿 · 编辑器","process":"note.EXE","class":"Edit"},
            {"window_id":"b","title":"草稿 · 编辑器","process":"other.exe","class":"Edit"},
            {"window_id":"c","title":"预览","process":"note.exe","class":"Popup"}
        ]});
        assert_eq!(unique_id(&list, &json!("预览")).unwrap(), "c");
        assert!(unique_id(&list, &json!("编辑器")).is_err());
        assert!(unique_id(&list, &json!("草稿 · 编辑器")).is_err());
        assert!(unique_id(&list, &json!({"process":"note.exe"})).is_err());
        let selector = json!({"titleContains":"编辑","class":"Edit","process":"NOTE.exe"});
        assert_eq!(unique_id(&list, &selector).unwrap(), "a");
        assert!(!matches(&selector, &json!({"title":"编辑","class":"Edit"})));
        assert_eq!(unique_id(&list, &json!({"class":"Popup"})).unwrap(), "c");
        assert!(unique_id(&list, &json!({"class":"popup"})).is_err());
        list["truncated"] = json!(true);
        assert!(unique_id(&list, &selector).is_err());
    }

    #[test]
    fn invalid_conditions_never_broaden_a_match() {
        for value in [
            json!(""),
            json!({}),
            json!({"class":""}),
            json!({"process":"x/y"}),
            json!({"title":"A","titleContains":"A"}),
            json!({"title":"A","bad":true}),
            json!({"titleContains":"\u{202e}"}),
            json!({"process":null}),
            json!({"class":"🙂".repeat(257)}),
        ] {
            assert!(validate(&value).is_err());
            assert!(!matches(&value, &json!({"title":"A"})));
        }
    }
}
