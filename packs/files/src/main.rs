//! Standalone MCP server for local files. The client owns approval prompts.
mod image;
mod read;
#[cfg(test)]
mod tests;
mod write;

use rmt_local_path::{MAX_PATH, NOT_TEXT, check, identity, validate_path};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::AtomicBool};

const BAD_ARGS: &str = "工具参数格式不正确。";
const MAX_TEXT: usize = 16 * 1024;
const MAX_QUERY: usize = 100;
const TOO_LONG: &str = "仅支持不超过 16 KiB 的 UTF-8 文本。";

fn main() {
    rmt_mcp_server::serve("rmt-files", env!("CARGO_PKG_VERSION"), catalog(), execute)
}

fn catalog() -> Vec<Value> {
    let spec = |name: &str, title: &str, description: &str, fields: &[(&str, usize, usize)]| {
        let mut properties = json!({"path":{"type":"string","minLength":1,"maxLength":MAX_PATH}});
        let mut required = vec!["path"];
        for &(key, min, max) in fields {
            properties[key] = json!({"type":"string","minLength":min,"maxLength":max});
            required.push(key);
        }
        let confirm = match name {
            "list_directory" | "read_file" => "chat",
            _ => "once",
        };
        json!({"name":name, "title":title, "description":description,
            "group":"files","approval":true,"confirm":confirm,
            "parameters":{"type":"object","additionalProperties":false,"properties":properties,"required":required}})
    };
    vec![
        spec(
            "list_directory",
            "列出目录",
            "经用户批准，列出指定本机绝对路径下的普通文件和子目录名称。仅当前层，最多 100 项，跳过敏感名称和链接。",
            &[],
        ),
        spec(
            "read_file",
            "读取文本文件",
            "经用户批准，读取指定本机绝对路径的 UTF-8 文本文件，最大 16 KiB。禁止访问敏感文件和链接。",
            &[],
        ),
        spec(
            "write_file",
            "新建文本文件",
            "经用户确认，在已有目录中新建不超过 16 KiB 的 UTF-8 文本文件。使用本机绝对路径，不覆盖已有文件。支持 txt、md、markdown、rst、log、csv、tsv、json、jsonl。",
            &[("content", 0, MAX_TEXT)],
        ),
        spec(
            "edit_file",
            "编辑文本文件",
            "经用户确认，在指定本机绝对路径的 UTF-8 文本文件中精确替换唯一一处 old_text。区分大小写和换行。修改前后均不得超过 16 KiB。支持 txt、md、markdown、rst、log、csv、tsv、json、jsonl。",
            &[("old_text", 1, MAX_TEXT), ("new_text", 0, MAX_TEXT)],
        ),
        spec(
            "search_files",
            "搜索本地文件",
            "经用户确认，在指定本机目录下按字面量搜索文件名和 UTF-8 文本。区分大小写，最多 4 层、256 项、每文件 16 KiB，返回至多 20 处匹配。跳过敏感路径和链接。",
            &[("query", 1, MAX_QUERY)],
        ),
        spec(
            "view_image",
            "查看本地图片",
            "经用户确认，读取本机绝对路径指定的静态 PNG 或 JPEG 图片，去除元数据后转为 PNG。输入及输出各限 3 MiB，单边最多 4096 像素，总计最多 900 万像素。",
            &[],
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Location {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    path: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    path: String,
    old_text: String,
    new_text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    path: String,
    query: String,
}

fn execute(name: &str, arguments: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    check(cancelled)?;
    // An edit can contain two complete text fragments, including JSON escapes.
    let limit = match name {
        "write_file" | "edit_file" => 224 * 1024,
        _ => 16 * 1024,
    };
    if arguments.len() > limit || !arguments.trim_start().starts_with('{') {
        return Err(BAD_ARGS.into());
    }
    match name {
        "list_directory" | "read_file" | "view_image" => {
            let Location { path } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            match name {
                "list_directory" => read::list_directory(Path::new(&path), cancelled),
                "read_file" => {
                    validate_path(&path, false)?;
                    read::read_file(Path::new(&path), cancelled)
                }
                _ => image::view_image(Path::new(&path), cancelled),
            }
        }
        "write_file" => {
            let Create { path, content } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            validate_text(&content)?;
            write::validate_destination(&path)?;
            write::create(Path::new(&path), &content, cancelled)
        }
        "edit_file" => {
            let Edit {
                path,
                old_text,
                new_text,
            } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            if old_text.is_empty() || old_text == new_text {
                return Err("原文不能为空，替换后的内容须有变化。".into());
            }
            validate_text(&old_text)?;
            validate_text(&new_text)?;
            write::validate_destination(&path)?;
            write::edit(Path::new(&path), &old_text, &new_text, cancelled)
        }
        "search_files" => {
            let Search { path, query } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            validate_text(&query)?;
            if query.trim().is_empty()
                || query.chars().count() > MAX_QUERY
                || query.contains(char::is_control)
            {
                return Err("请输入不超过 100 个字符的单行搜索词。".into());
            }
            read::search(Path::new(&path), &query, cancelled)
        }
        _ => Err(BAD_ARGS.into()),
    }
}

fn validate_text(text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT {
        return Err(TOO_LONG.into());
    }
    if text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    }) {
        return Err(NOT_TEXT.into());
    }
    Ok(())
}
