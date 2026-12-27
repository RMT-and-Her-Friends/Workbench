//! Read-only decoder for RMT exports. The caller supplies the complete selection.
//! The decoder never resolves external files or interprets command strings.

mod archive;
mod flat;
mod tables;
#[cfg(test)]
mod tests;

use serde_json::{Map, Value, json};
use std::{borrow::Cow, collections::BTreeSet};

type Result<T> = std::result::Result<T, String>;
type Warnings = BTreeSet<&'static str>;
type Object = Map<String, Value>;

const MAX_TEXT: usize = 6 * 1024 * 1024;
const MAX_RESULT: usize = 8 * 1024 * 1024;
const MAX_MACROS: usize = 2000;
const TOO_MANY: &str = "旧配置最多支持 2000 个宏";
const TOO_BIG: &str = "旧配置文本过大或过于复杂，请在旧版中分批导出";
const INVALID: &str = "旧宏表结构无效，请选择完整的 .rmt 或 MacroFile 配置文件";
const DUPLICATE: &str = "旧宏表包含重复的标识或顺序项";

pub fn decode(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > 32 * 1024 * 1024 {
        return Err("旧配置文件不能超过 32 MiB".into());
    }
    let mut warnings = Warnings::new();
    let contents = archive::read(bytes, &mut warnings)?;
    let mut remaining = MAX_TEXT;
    let mut root = None;
    let mut files = Object::new();
    for (name, data) in contents {
        let text = decode_text(data, remaining)?;
        remaining = remaining.checked_sub(text.len()).ok_or(TOO_BIG)?;
        let mut doc = parse(&name, &text)?;
        if name == "macrofile" || name.starts_with("macrofile.") {
            root = Some(doc);
        } else if let Some(store) = doc.get_mut("UserSettings") {
            let values = store.as_object_mut().ok_or("旧版指令配置格式错误")?;
            values.retain(|key, value| {
                let valid = key.len() <= 512
                    && key.ends_with(|c: char| c.is_ascii_digit())
                    && value.is_string();
                if !valid {
                    warnings.insert("已跳过缺少编号或内容格式不正确的指令配置");
                }
                valid
            });
            doc.retain(|section, _| section == "UserSettings");
            files.insert(name, Value::Object(doc));
        } else if !doc.is_empty() {
            warnings.insert("部分指令文件缺少 UserSettings 配置段，请核对相关步骤");
        }
    }
    let mut root = root.ok_or("旧配置包缺少根目录的 MacroFile.toml 或 MacroFile.ini")?;
    if let Some(settings) = root.remove("UserSettings") {
        flat::expand(
            &mut root,
            settings.as_object().ok_or(INVALID)?,
            &mut warnings,
        )?;
    }
    let rows = tables::collect(root, &mut warnings)?;
    if rows.is_empty() {
        return Err("旧配置中没有可导入的非空宏".into());
    }
    let mut result = json!({"warnings":warnings});
    result["macros"] = Value::Array(rows);
    result["files"] = Value::Object(files);
    if serde_json::to_vec(&result).map_err(|_| INVALID)?.len() > MAX_RESULT {
        return Err(TOO_BIG.into());
    }
    Ok(result)
}

fn decode_text(data: &[u8], remaining: usize) -> Result<Cow<'_, str>> {
    let text = if let Some(data) = data.strip_prefix(b"\xff\xfe") {
        if data.len() / 2 > remaining {
            return Err(TOO_BIG.into());
        }
        let (pairs, tail) = data.as_chunks::<2>();
        if !tail.is_empty() {
            return Err("旧版 UTF-16 文件不完整".into());
        }
        Cow::Owned(
            char::decode_utf16(pairs.iter().copied().map(u16::from_le_bytes))
                .collect::<std::result::Result<String, _>>()
                .map_err(|_| "旧版 UTF-16 文件编码错误")?,
        )
    } else {
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
        if data.len() > remaining {
            return Err(TOO_BIG.into());
        }
        Cow::Borrowed(
            std::str::from_utf8(data)
                .map_err(|_| "旧配置需采用 UTF-8 或带字节序标记的 UTF-16LE 编码")?,
        )
    };
    if text.contains('\0') {
        return Err(INVALID.into());
    }
    Ok(text)
}

fn parse(name: &str, text: &str) -> Result<Object> {
    use toml_parser::lexer::TokenKind::*;
    if name.ends_with(".ini") {
        return flat::ini(text);
    }
    // TOML collects tokens before decoding. Bound actual tokens, not punctuation
    // inside a quoted command. The format needs at most three path segments.
    let mut depth = 0usize;
    let mut dots = 0;
    for (i, token) in toml_parser::Source::new(text).lex().enumerate() {
        match token.kind() {
            LeftSquareBracket | LeftCurlyBracket => depth += 1,
            RightSquareBracket | RightCurlyBracket => depth = depth.saturating_sub(1),
            Dot => dots += 1,
            Newline | Equals | Comma => dots = 0,
            _ => {}
        }
        if i >= 500_000 || depth > 8 || dots > 8 {
            return Err(TOO_BIG.into());
        }
    }
    match toml::from_str(text) {
        Ok(doc) => Ok(doc),
        // A standalone selection has no filename. Only old flat [UserSettings]
        // files are eligible for the INI fallback, never broken hierarchical TOML.
        Err(_)
            if name == "macrofile"
                && !text.contains("ModuleOrder")
                && text.contains("MacroArr") =>
        {
            flat::ini(text)
        }
        Err(_) => Err(format!("{name} 的 TOML 格式错误或包含重复字段")),
    }
}

fn string<'a>(obj: &'a Object, key: &str) -> &'a str {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
}
