//! Windows OCR commands on a single local frame.
use rmt_ocr_core::{MAX_MATCHES, MAX_QUERY, Query, Reader};
use rmt_vision_source::Region;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
const BAD: &str = "请检查 OCR 参数，window_id、path 和 desktop=true 必须且只能指定一项。";
pub(super) fn catalog() -> Vec<Value> {
    let source = json!({
        "window_id":{"type":"string","minLength":1,"description":"list_windows 返回的编号，与 path 二选一"},
        "path":{"type":"string","minLength":1,"description":"PNG 或 JPEG 本机绝对路径，与 window_id 二选一"},
        "desktop":rmt_vision_source::desktop_schema(),
        "region":rmt_vision_source::region_schema(),
        "language":{"type":"string","minLength":1,"maxLength":64,"description":"已安装的 OCR 语言标记，省略时使用系统偏好"}
    });
    let mut search = source.clone();
    search["text"] = json!({"type":"string","minLength":1,"maxLength":MAX_QUERY});
    search["case_sensitive"] = json!({"type":"boolean","default":false});
    search["regex"] =
        json!({"type":"boolean","default":false,"description":"开启后按 Rust 正则表达式匹配"});
    let tool = |name: &str,
                title: &str,
                description: &str,
                properties: Value,
                required: &[&str]| {
        json!({"name":name,"risk":"localRead","title":title,"description":description,
            "parameters":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
    };
    vec![
        rmt_vision_source::list_spec(),
        tool(
            "list_ocr_languages",
            "列出 OCR 语言",
            "查看本机已安装的 Windows OCR 语言和默认语言。",
            json!({}),
            &[],
        ),
        tool(
            "read_text",
            "识别文字",
            "本机识别窗口或图片中的文字。返回原图或客户区坐标的行框与文字，最多 128 行、16 KiB 正文，不发送图片。",
            source,
            &[],
        ),
        tool(
            "find_text",
            "查找文字",
            "逐行查找 OCR 文字，默认按字面忽略大小写。返回匹配文字、原图或客户区的估计边框和中心点，最多 100 处。未找到返回 found=false。",
            search,
            &["text"],
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    window_id: Option<String>,
    path: Option<String>,
    #[serde(default)]
    desktop: bool,
    region: Option<Region>,
    language: Option<String>,
    text: Option<String>,
    case_sensitive: Option<bool>,
    regex: Option<bool>,
}

impl Args {
    fn query(&self, name: &str) -> Result<Query, String> {
        match (
            self.window_id.as_deref(),
            self.path.as_deref(),
            self.desktop,
        ) {
            (None, None, true) => {}
            (Some(s), None, false) | (None, Some(s), false) if !s.trim().is_empty() => {}
            _ => return Err(BAD.into()),
        }
        match name {
            "read_text"
                if self.text.is_none() && self.case_sensitive.is_none() && self.regex.is_none() =>
            {
                Ok(Query::read())
            }
            "find_text" => Query::find(
                self.text.as_deref().unwrap_or_default(),
                self.regex.unwrap_or(false),
                self.case_sensitive.unwrap_or(false),
                MAX_MATCHES,
            ),
            _ => Err(BAD.into()),
        }
    }
}

pub(super) fn execute(
    name: &str,
    arguments: &str,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if name == "list_windows" {
        return rmt_vision_source::list_windows(arguments, cancelled);
    }
    if arguments.len() > 16 * 1024 || !arguments.trim_start().starts_with('{') {
        return Err(BAD.into());
    }
    if name == "list_ocr_languages" {
        if serde_json::from_str::<Value>(arguments).ok() != Some(json!({})) {
            return Err("列出 OCR 语言不需要参数。".into());
        }
        return rmt_ocr_core::languages();
    }
    let args: Args = serde_json::from_str(arguments).map_err(|_| BAD)?;
    let query = args.query(name)?;
    let reader = Reader::new(args.language.as_deref())?;
    let frame = rmt_vision_source::load(
        args.window_id.as_deref(),
        args.path.as_deref(),
        args.desktop,
        args.region,
        cancelled,
    )?;

    let deadline = Instant::now() + Duration::from_secs(25);
    Ok(reader
        .run(frame, args.desktop, vec![query], cancelled, deadline)?
        .remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(args: Value) -> Result<Query, String> {
        let args: Args = serde_json::from_value(args).unwrap();
        args.query("find_text")
    }

    #[test]
    fn rejects_ambiguous_sources_and_invalid_patterns() {
        assert!(search(json!({"desktop":true,"path":"p","text":"bc"})).is_err());
        assert!(search(json!({"desktop":true,"window_id":"w","text":"bc"})).is_err());
        assert!(search(json!({"path":"p","window_id":"w","text":"兔"})).is_err());
        assert!(search(json!({"path":"p","text":"[","regex":true})).is_err());
        assert!(search(json!({"path":"p","text":"["})).is_ok());
        assert!(search(json!({"text":"a"})).is_err());
    }
}
