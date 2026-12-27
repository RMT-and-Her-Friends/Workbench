use super::{MAX_BYTES, MAX_ITEMS, tool};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

const BAD_ARGS: &str = "请检查文本工具的参数名称、类型和必填项。";
const TOO_LARGE: &str = "文本结果过长，请减少输入或缩短替换内容。";
const MAX_PATTERN: usize = 1024;

pub(super) fn catalog() -> Vec<Value> {
    let text = json!({"type":"string","title":"原文"});
    let result = json!({"type":"string","title":"结果文本"});
    let pattern =
        json!({"type":"string","title":"正则表达式","minLength":1,"maxLength":MAX_PATTERN});
    let list = json!({
        "items":{"type":"array","title":"文本列表","items":{"type":"string"},"maxItems":MAX_ITEMS},
        "count":{"type":"integer","title":"项数","minimum":0,"maximum":MAX_ITEMS}
    });
    vec![
        tool(
            "text_split",
            "文本分割",
            "按分隔符（默认英文逗号）、换行、固定字符数（默认 1）或正则分割。保留空项，按行时忽略末尾换行。",
            json!({
                "text":text,
                "mode":{"type":"string","title":"分割方式","enum":["分隔符","按行","定长","正则"],"default":"分隔符"},
                "separator":{"type":"string","title":"分隔符","minLength":1,"description":"默认按英文逗号分割。"},
                "length":{"type":"integer","title":"每段字符数","minimum":1,"maximum":MAX_BYTES,"description":"默认每段一个字符。"},
                "pattern":pattern
            }),
            &["text"],
            list.clone(),
        ),
        tool(
            "text_extract",
            "文本提取",
            "依次提取数字（含负号和小数）、连续英文字母、连续汉字或正则表达式的完整匹配。没有匹配时返回空数组。",
            json!({
                "text":text,
                "mode":{"type":"string","title":"提取方式","enum":["数字","字母","中文","正则"],"default":"数字"},
                "pattern":pattern
            }),
            &["text"],
            list,
        ),
        tool(
            "text_to_number",
            "文本转数字",
            "将整段十进制数字文本转为数值，忽略首尾空白，允许正负号、小数和科学计数法。空白、单位、表达式或超出安全范围时失败。",
            json!({"text":text}),
            &["text"],
            json!({"value":{"type":"number","title":"数值"}}),
        ),
        tool(
            "text_replace",
            "文本替换",
            "替换所有匹配，替换内容留空可删除。正则模式可用 $1 引用捕获组、$$ 表示美元符号。",
            json!({
                "text":text,
                "mode":{"type":"string","title":"匹配方式","enum":["字面","正则"],"default":"字面"},
                "search":{"type":"string","title":"查找内容或正则表达式","minLength":1},
                "replacement":{"type":"string","title":"替换内容","default":""}
            }),
            &["text", "search"],
            json!({"text":result}),
        ),
        tool(
            "text_join",
            "文本拼接",
            "依次连接数组中的文本、数字或布尔值。分隔符留空可直接拼接。",
            json!({
                "items":{"type":"array","title":"待拼接数组","items":{"type":["string","number","boolean"]},"maxItems":MAX_ITEMS},
                "separator":{"type":"string","title":"分隔符","default":""}
            }),
            &["items"],
            json!({"text":result}),
        ),
        tool(
            "text_transform",
            "文本转换",
            "整理空白字符或转换大小写，同时返回结果的 Unicode 码点数。字符计数保留原文。",
            json!({
                "text":text,
                "mode":{"type":"string","title":"处理方式","enum":["去首尾空白","去开头空白","去末尾空白","去全部空白","大写","小写","字符计数"],"default":"去首尾空白"}
            }),
            &["text"],
            json!({"text":result,"count":{"type":"integer","title":"字符数","minimum":0}}),
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Split {
    text: String,
    #[serde(default = "delimiter")]
    mode: String,
    #[serde(default = "comma")]
    separator: String,
    #[serde(default = "one")]
    length: usize,
    #[serde(default)]
    pattern: String,
}

fn delimiter() -> String {
    "分隔符".into()
}
fn comma() -> String {
    ",".into()
}
fn one() -> usize {
    1
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extract {
    text: String,
    #[serde(default = "digits")]
    mode: String,
    #[serde(default)]
    pattern: String,
}

fn digits() -> String {
    "数字".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replace {
    text: String,
    search: String,
    #[serde(default = "literal")]
    mode: String,
    #[serde(default)]
    replacement: String,
}

fn literal() -> String {
    "字面".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Join {
    items: Vec<Value>,
    #[serde(default)]
    separator: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transform {
    text: String,
    #[serde(default = "trim")]
    mode: String,
}

fn trim() -> String {
    "去首尾空白".into()
}

pub(super) fn execute(name: &str, args: &str) -> Result<Value, String> {
    match name {
        "text_split" => split(serde_json::from_str(args).map_err(|_| BAD_ARGS)?),
        "text_extract" => extract(serde_json::from_str(args).map_err(|_| BAD_ARGS)?),
        "text_to_number" => to_number(serde_json::from_str(args).map_err(|_| BAD_ARGS)?),
        "text_replace" => replace(serde_json::from_str(args).map_err(|_| BAD_ARGS)?),
        "text_join" => join(serde_json::from_str(args).map_err(|_| BAD_ARGS)?),
        "text_transform" => transform(serde_json::from_str(args).map_err(|_| BAD_ARGS)?),
        _ => Err("未知文本工具。".into()),
    }
}

fn to_number(input: super::Parse) -> Result<Value, String> {
    let text = input.text.trim();
    let n = text
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or("请输入完整的十进制数字，不能包含单位或表达式。")?;
    if n == 0.0
        && text
            .split(['e', 'E'])
            .next()
            .unwrap()
            .bytes()
            .any(|c| matches!(c, b'1'..=b'9'))
    {
        return Err("数字太小，无法表示。".into());
    }
    let value = json!(n);
    super::check_json(&value)?;
    Ok(if n.fract() == 0.0 {
        json!({"value": n as i64})
    } else {
        json!({"value": value})
    })
}

fn compile(pattern: &str) -> Result<Regex, String> {
    if pattern.is_empty() || pattern.chars().count() > MAX_PATTERN {
        return Err(format!("正则表达式需为 1 至 {MAX_PATTERN} 个字符。"));
    }
    RegexBuilder::new(pattern)
        .size_limit(512 * 1024)
        .dfa_size_limit(1024 * 1024)
        .nest_limit(64)
        .build()
        .map_err(|_| "正则表达式无效或过于复杂。".into())
}

fn collect<'a>(parts: impl Iterator<Item = &'a str>) -> Result<Value, String> {
    let items: Vec<_> = parts.take(MAX_ITEMS + 1).collect();
    if items.len() > MAX_ITEMS {
        return Err(format!("结果最多允许 {MAX_ITEMS} 项。"));
    }
    Ok(json!({"items":items,"count":items.len()}))
}

fn split(
    Split {
        text,
        mode,
        separator,
        length,
        pattern,
    }: Split,
) -> Result<Value, String> {
    if !(1..=MAX_BYTES).contains(&length) || separator.is_empty() {
        return Err("请填写非空分隔符和有效的每段字符数。".into());
    }
    match mode.as_str() {
        "分隔符" => collect(text.split(&separator)),
        "按行" => collect(text.lines()),
        "正则" => collect(compile(&pattern)?.split(&text)),
        "定长" => {
            let mut chars = text.chars();
            let parts = std::iter::from_fn(|| {
                let rest = chars.as_str();
                if rest.is_empty() {
                    return None;
                }
                chars.nth(length - 1);
                Some(&rest[..rest.len() - chars.as_str().len()])
            });
            collect(parts)
        }
        _ => Err("未知分割方式。".into()),
    }
}

fn extract(
    Extract {
        text,
        mode,
        pattern,
    }: Extract,
) -> Result<Value, String> {
    // Only cache fixed patterns. User expressions stay local to their calls.
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-?\d+(?:\.\d+)?").unwrap());
    static LETTERS: LazyLock<Regex> = LazyLock::new(|| Regex::new("[A-Za-z]+").unwrap());
    static HAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Han}+").unwrap());
    let custom;
    let expression: &Regex = match mode.as_str() {
        "数字" => &NUMBERS,
        "字母" => &LETTERS,
        "中文" => &HAN,
        "正则" => {
            custom = compile(&pattern)?;
            &custom
        }
        _ => return Err("未知提取方式。".into()),
    };
    collect(expression.find_iter(&text).map(|m| m.as_str()))
}

fn append(output: &mut String, part: &str) -> Result<(), String> {
    if part.len() > MAX_BYTES - output.len() {
        return Err(TOO_LARGE.into());
    }
    output.push_str(part);
    Ok(())
}

fn replace(
    Replace {
        text,
        mode,
        search,
        replacement,
    }: Replace,
) -> Result<Value, String> {
    if search.is_empty() {
        return Err("请填写查找内容。".into());
    }
    let mut output = String::new();
    let mut start = 0;
    match mode.as_str() {
        "字面" => {
            for (index, _) in text.match_indices(&search) {
                append(&mut output, &text[start..index])?;
                append(&mut output, &replacement)?;
                start = index + search.len();
            }
        }
        "正则" => {
            let regex = compile(&search)?;
            let dollars = replacement.matches('$').count();
            if dollars > 0 && replacement.chars().count() > MAX_PATTERN {
                return Err(format!(
                    "含 $ 的正则替换模板最多允许 {MAX_PATTERN} 个字符。"
                ));
            }
            let mut expanded = String::new();
            for (i, caps) in regex.captures_iter(&text).enumerate() {
                if i >= MAX_ITEMS {
                    return Err(format!("正则替换最多允许 {MAX_ITEMS} 次匹配。"));
                }
                let found = caps.get(0).unwrap();
                append(&mut output, &text[start..found.start()])?;
                // Each reference can insert at most the entire match. Bound scratch
                // space before expand, even when many groups capture the same text.
                if dollars.saturating_mul(found.len()) > MAX_BYTES * 4 {
                    return Err("正则替换可能展开过长，请减少捕获组引用。".into());
                }
                expanded.clear();
                caps.expand(&replacement, &mut expanded);
                append(&mut output, &expanded)?;
                start = found.end();
            }
        }
        _ => return Err("未知匹配方式。".into()),
    }
    append(&mut output, &text[start..])?;
    Ok(json!({"text":output}))
}

fn join(Join { items, separator }: Join) -> Result<Value, String> {
    if items.len() > MAX_ITEMS {
        return Err(format!("拼接最多允许 {MAX_ITEMS} 项。"));
    }
    let mut output = String::new();
    for (index, item) in items.iter().enumerate() {
        if index != 0 {
            append(&mut output, &separator)?;
        }
        match item {
            Value::String(s) => append(&mut output, s)?,
            Value::Number(_) | Value::Bool(_) => {
                super::check_json(item)?;
                append(&mut output, &item.to_string())?;
            }
            _ => return Err("拼接数组仅接受文本、数字和布尔值。".into()),
        }
    }
    Ok(json!({"text":output}))
}

fn transform(Transform { text, mode }: Transform) -> Result<Value, String> {
    let output = match mode.as_str() {
        "去首尾空白" => text.trim().to_owned(),
        "去开头空白" => text.trim_start().to_owned(),
        "去末尾空白" => text.trim_end().to_owned(),
        "去全部空白" => text.chars().filter(|c| !c.is_whitespace()).collect(),
        "大写" => text.to_uppercase(),
        "小写" => text.to_lowercase(),
        "字符计数" => text,
        _ => return Err("未知文本处理方式。".into()),
    };
    Ok(json!({"text":output,"count":output.chars().count()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, args: Value) -> Value {
        execute(name, &args.to_string()).unwrap()
    }

    #[test]
    fn explicit_decimal_conversion_rejects_partial_or_lossy_ids() {
        for (text, expected) in [
            ("　-02.50 ", json!(-2.5)),
            ("+003", json!(3)),
            ("0e-99", json!(0)),
            ("1.2e3", json!(1200)),
        ] {
            assert_eq!(
                run("text_to_number", json!({"text":text}))["value"],
                expected
            );
        }
        for text in [
            "",
            " ",
            "1+1",
            "12px",
            "NaN",
            "-inf",
            "1e400",
            "1e-4000",
            "9007199254740992",
        ] {
            assert!(execute("text_to_number", &json!({"text":text}).to_string()).is_err());
        }
        assert!(execute("text_to_number", r#"{"text":1}"#).is_err());
    }

    #[test]
    fn split_respects_utf8_and_preserves_empty_fields() {
        assert_eq!(
            run("text_split", json!({"text":",甲,,"})),
            json!({"items":["","甲","",""],"count":4})
        );
        assert_eq!(
            run(
                "text_split",
                json!({"text":"甲🐰a","mode":"定长","length":2})
            )["items"],
            json!(["甲🐰", "a"])
        );
        assert_eq!(
            run("text_split", json!({"text":"甲\r\n\n乙\n","mode":"按行"}))["items"],
            json!(["甲", "", "乙"])
        );
        assert_eq!(
            run(
                "text_split",
                json!({"text":"甲；乙,丙","mode":"正则","pattern":"[；,]"})
            )["items"],
            json!(["甲", "乙", "丙"])
        );
        assert_eq!(
            run("text_split", json!({"text":"","mode":"定长"}))["items"],
            json!([])
        );
    }

    #[test]
    fn extract_keeps_numeric_spelling_and_full_matches() {
        let text = "A12兔🐰-02.5aB你好";
        assert_eq!(
            run("text_extract", json!({"text":text})),
            json!({"items":["12","-02.5"],"count":2})
        );
        assert_eq!(
            run("text_extract", json!({"text":text,"mode":"字母"}))["items"],
            json!(["A", "aB"])
        );
        assert_eq!(
            run("text_extract", json!({"text":text,"mode":"中文"}))["items"],
            json!(["兔", "你好"])
        );
        assert_eq!(
            run(
                "text_extract",
                json!({"text":text,"mode":"正则","pattern":r"A(\d+)"})
            )["items"],
            json!(["A12"])
        );
        assert_eq!(
            run("text_extract", json!({"text":""})),
            json!({"items":[],"count":0})
        );
    }

    #[test]
    fn replace_only_expands_captures_for_regex() {
        assert_eq!(
            run(
                "text_replace",
                json!({"text":"a.a","search":".","replacement":"$1"})
            )["text"],
            "a$1a"
        );
        assert_eq!(
            run("text_replace", json!({"text":"a.a","search":"a"}))["text"],
            "."
        );
        assert_eq!(
            run(
                "text_replace",
                json!({"text":"码1码2","search":r"码(\d)","mode":"正则","replacement":"[$1]"})
            )["text"],
            "[1][2]"
        );
    }

    #[test]
    fn join_and_transform_count_the_result() {
        assert_eq!(run("text_join", json!({"items":[] }))["text"], "");
        assert_eq!(
            run(
                "text_join",
                json!({"items":["",2,true,"甲"],"separator":"|"})
            )["text"],
            "|2|true|甲"
        );
        assert_eq!(
            run("text_transform", json!({"text":"\t🐰　"})),
            json!({"text":"🐰","count":1})
        );
        assert_eq!(
            run("text_transform", json!({"text":"ß","mode":"大写"})),
            json!({"text":"SS","count":2})
        );
        assert_eq!(
            run("text_transform", json!({"text":"\n甲","mode":"字符计数"})),
            json!({"text":"\n甲","count":2})
        );
    }

    #[test]
    fn rejects_bad_input_and_limits_growth() {
        for (name, args) in [
            ("text_split", json!({"text":"x","length":0})),
            ("text_split", json!({"text":"x","separator":""})),
            ("text_split", json!({"text":"x","mode":"正则"})),
            (
                "text_extract",
                json!({"text":"x","mode":"正则","pattern":"("}),
            ),
            (
                "text_extract",
                json!({"text":"x","mode":"正则","pattern":"a{1000000}"}),
            ),
            ("text_replace", json!({"text":"x","search":""})),
            ("text_transform", json!({"text":"x","mode":"?"})),
            ("text_join", json!({"items":[null]})),
            ("text_join", json!({"items":[9007199254740993_u64]})),
            ("text_join", json!({"items":[],"extra":true})),
            (
                "text_join",
                json!({"items":["","","",""],"separator":"A".repeat(MAX_BYTES/2)}),
            ),
            ("text_split", json!({"text":",".repeat(MAX_ITEMS)})),
            (
                "text_replace",
                json!({"text":"a".repeat(1000),"search":"a","replacement":"b".repeat(100)}),
            ),
            (
                "text_replace",
                json!({"text":"a".repeat(10000),"mode":"正则","search":"(a+)","replacement":"$1".repeat(100)}),
            ),
        ] {
            assert!(execute(name, &args.to_string()).is_err(), "{name}");
        }
    }
}
