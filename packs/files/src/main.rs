//! Standalone MCP server for local files. The client owns approval prompts.
mod image;
mod manage;
mod read;
#[cfg(windows)]
mod recycle;
#[cfg(test)]
mod tests;
mod write;

use rmt_local_path::{MAX_PATH, NOT_TEXT, check, identity, save::SaveError, validate_path};
use rmt_mcp_server::{Effect, ToolError};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

const BAD_ARGS: &str = "工具参数格式不正确。";
const MAX_TEXT: usize = 16 * 1024;
const MAX_QUERY: usize = 100;
const TOO_LONG: &str = "仅支持不超过 16 KiB 的 UTF-8 文本。";

fn main() {
    rmt_mcp_server::serve_shared("rmt-files", env!("CARGO_PKG_VERSION"), catalog(), execute)
}

fn catalog() -> Vec<Value> {
    let spec = |name: &str,
                risk: &str,
                title: &str,
                description: &str,
                fields: &[(&str, usize, usize)]| {
        let label = match name {
            "archive_files" => "来源目录",
            "copy_path" | "move_path" => "源路径",
            "list_directory" | "search_files" | "create_directory" => "目录路径",
            "recycle_path" | "file_info" => "文件或目录路径",
            _ => "文件路径",
        };
        let mut properties =
            json!({"path":{"type":"string","title":label,"minLength":1,"maxLength":MAX_PATH}});
        let mut required = vec!["path"];
        for &(key, min, max) in fields {
            let title = match key {
                "destination" if name == "archive_files" => "归档目录",
                "destination" => "完整目标路径（含新名称）",
                "content" => "内容",
                "old_text" => "原文",
                "new_text" => "替换为",
                _ => "搜索内容",
            };
            properties[key] =
                json!({"type":"string","title":title,"minLength":min,"maxLength":max});
            if min == 0 {
                properties[key]["default"] = json!("");
            }
            required.push(key);
        }
        let confirm = match name {
            "list_directory" | "read_file" => "chat",
            _ => "once",
        };
        let mut tool = json!({"name":name,"risk":risk, "title":title, "description":description,
            "group":"files","approval":true,"confirm":confirm,
            "parameters":{"type":"object","additionalProperties":false,"properties":properties,"required":required}});
        let outputs = match name {
            "file_info" => json!({"exists":{"type":"boolean","title":"是否存在"},
                "kind":{"type":"string","enum":["file","directory","missing"],"title":"类型"},
                "bytes":{"type":"integer","title":"文件字节数"}}),
            "list_directory" => {
                json!({"entries":{"type":"array","title":"目录项"},
                    "paths":{"type":"array","items":{"type":"string"},"title":"完整路径列表","description":"与 entries 一一对应的本机绝对路径，可直接用作遍历数组的输入。"},
                    "truncated":{"type":"boolean","title":"是否截断"}})
            }
            "search_files" => {
                json!({"matches":{"type":"array","title":"匹配项"},"truncated":{"type":"boolean","title":"是否截断"}})
            }
            "read_file" => json!({"text":{"type":"string","title":"正文"}}),
            "write_file" => json!({"created":{"type":"boolean"},"bytes":{"type":"integer"}}),
            "append_file" => {
                json!({"appended":{"type":"integer","title":"追加字节数"},"bytes":{"type":"integer","title":"总字节数"}})
            }
            "edit_file" => json!({"replacements":{"type":"integer"},"bytes":{"type":"integer"}}),
            "create_directory" => json!({"created":{"type":"boolean"}}),
            "copy_path" | "move_path" => {
                json!({"destination":{"type":"string","title":"目标路径"},"files":{"type":"integer","title":"文件数"},"bytes":{"type":"integer","title":"总字节数"}})
            }
            "archive_files" => {
                json!({"moved":{"type":"integer","title":"已归档文件数"},"bytes":{"type":"integer","title":"总字节数"}})
            }
            "recycle_path" => json!({"recycled":{"type":"boolean"}}),
            _ => return tool,
        };
        let keys: Vec<_> = outputs.as_object().unwrap().keys().collect();
        tool["outputSchema"] = json!({"type":"object","properties":outputs,"required":keys,"additionalProperties":false});
        tool
    };
    vec![
        spec(
            "file_info",
            "localRead",
            "检查文件或目录是否存在",
            "查询本机绝对路径是否存在、类型和文件字节数。不存在时 exists 为 false，敏感路径、链接或无权访问时报告错误。",
            &[],
        ),
        spec(
            "list_directory",
            "localRead",
            "列出目录",
            "经用户批准，列出指定本机目录下的普通文件和子目录，返回名称、类型和对应的完整路径列表 paths。仅当前层，最多 100 项，跳过敏感名称和链接。",
            &[],
        ),
        spec(
            "read_file",
            "localRead",
            "读取文本文件",
            "经用户批准，读取指定本机绝对路径的 UTF-8 文本文件，最大 16 KiB。禁止访问敏感文件和链接。",
            &[],
        ),
        spec(
            "write_file",
            "localCreate",
            "新建文本文件",
            "经用户确认，在已有目录中新建不超过 16 KiB 的 UTF-8 文本文件。使用本机绝对路径，不覆盖已有文件。支持 txt、md、markdown、rst、log、csv、tsv、json、jsonl。",
            &[("content", 0, MAX_TEXT)],
        ),
        spec(
            "edit_file",
            "localWrite",
            "编辑文本文件",
            "经用户确认，在指定本机绝对路径的 UTF-8 文本文件中精确替换唯一一处 old_text。区分大小写和换行。修改前后均不得超过 16 KiB。支持 txt、md、markdown、rst、log、csv、tsv、json、jsonl。",
            &[("old_text", 1, MAX_TEXT), ("new_text", 0, MAX_TEXT)],
        ),
        spec(
            "append_file",
            "localWrite",
            "追加文本",
            "在已有 UTF-8 文本文件末尾精确追加内容，不自动换行。与新建文本支持相同扩展名，追加后不超过 16 KiB。",
            &[("content", 1, MAX_TEXT)],
        ),
        spec(
            "create_directory",
            "localCreate",
            "新建目录",
            "在已有本机目录下新建一层目录。请填写完整绝对路径，目标已存在时报错。",
            &[],
        ),
        spec(
            "copy_path",
            "localCreate",
            "复制文件或目录",
            "将常见数据文件或目录复制到新的本机绝对路径，保留扩展名，不覆盖。目录最多 4 层、256 项，合计不超过 64 MiB，拒绝敏感路径和链接。",
            &[("destination", 1, MAX_PATH)],
        ),
        spec(
            "move_path",
            "localWrite",
            "移动或重命名",
            "在同一本机卷内移动或重命名常见数据文件或目录。填写完整目标路径，保留扩展名，不覆盖。目录最多 4 层、256 项，合计不超过 64 MiB，拒绝敏感路径和链接。",
            &[("destination", 1, MAX_PATH)],
        ),
        spec(
            "archive_files",
            "localWrite",
            "归档目录中的文件",
            "将来源目录本层的常见数据文件按原名移入同卷已有归档目录。跳过子目录和不支持的格式，拒绝链接、敏感路径和覆盖。最多扫描 1024 项、移动 100 个文件共 64 MiB。预检失败不移动，执行中失败即停，已移动的文件不回滚。",
            &[("destination", 1, MAX_PATH)],
        ),
        spec(
            "recycle_path",
            "localWrite",
            "移入回收站",
            "将一个不超过 64 MiB 的常见数据文件或空目录移入 Windows 回收站。拒绝敏感路径和链接。",
            &[],
        ),
        spec(
            "search_files",
            "localRead",
            "搜索本地文件",
            "经用户确认，在指定本机目录下按字面量搜索文件名和 UTF-8 文本。区分大小写，最多 4 层、256 项、每文件 16 KiB，返回至多 20 处匹配。跳过敏感路径和链接。",
            &[("query", 1, MAX_QUERY)],
        ),
        spec(
            "view_image",
            "localRead",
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    path: String,
    destination: String,
}

fn execute(name: &str, arguments: &str, cancelled: &Arc<AtomicBool>) -> Result<Value, ToolError> {
    match name {
        "archive_files" => {
            validate_request(arguments, 16 * 1024, cancelled)?;
            let Transfer { path, destination } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            manage::archive(Path::new(&path), Path::new(&destination), cancelled)
        }
        "write_file" | "edit_file" | "append_file" => {
            write_text(name, arguments, cancelled).map_err(write_error)
        }
        _ => execute_other(name, arguments, cancelled).map_err(Into::into),
    }
}

fn write_error(error: SaveError) -> ToolError {
    let (message, effect) = match error {
        SaveError::Unchanged(message) => (message, Effect::None),
        SaveError::Applied(message) => (message, Effect::Applied),
        SaveError::Unknown(message) => (message, Effect::Unknown),
    };
    ToolError::from(message).with_effect(effect)
}

fn validate_request(arguments: &str, limit: usize, cancelled: &AtomicBool) -> Result<(), String> {
    check(cancelled)?;
    if arguments.len() > limit || !arguments.trim_start().starts_with('{') {
        return Err(BAD_ARGS.into());
    }
    Ok(())
}

fn execute_other(
    name: &str,
    arguments: &str,
    cancelled: &Arc<AtomicBool>,
) -> Result<Value, String> {
    validate_request(arguments, 16 * 1024, cancelled)?;
    match name {
        "list_directory" | "read_file" | "view_image" | "file_info" | "create_directory"
        | "recycle_path" => {
            let Location { path } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            match name {
                "file_info" => manage::info(Path::new(&path), cancelled),
                "create_directory" => manage::create_directory(Path::new(&path), cancelled),
                "recycle_path" => manage::recycle(Path::new(&path), cancelled),
                "list_directory" => read::list_directory(Path::new(&path), cancelled),
                "read_file" => {
                    validate_path(&path, false)?;
                    read::read_file(Path::new(&path), cancelled)
                }
                _ => image::view_image(Path::new(&path), cancelled),
            }
        }
        "copy_path" | "move_path" => {
            let Transfer { path, destination } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            manage::transfer(
                Path::new(&path),
                Path::new(&destination),
                name == "move_path",
                cancelled,
            )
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

fn write_text(name: &str, arguments: &str, cancelled: &AtomicBool) -> Result<Value, SaveError> {
    // An edit can contain two complete text fragments, including JSON escapes.
    validate_request(arguments, 224 * 1024, cancelled)?;
    match name {
        "write_file" | "append_file" => {
            let Create { path, content } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            validate_text(&content)?;
            write::validate_destination(&path)?;
            if name == "append_file" {
                if content.is_empty() {
                    return Err("追加内容不能为空。".into());
                }
                write::append(Path::new(&path), &content, cancelled)
            } else {
                write::create(Path::new(&path), &content, cancelled)
            }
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
