//! Direct Windows program launch. Never interpolate arguments into shell text.
use super::terminal;
use rmt_local_path::{MAX_PATH, check, open_path, validate_path};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::AtomicBool};

pub(super) fn spec() -> Value {
    json!({
        "name":"run_program","risk":"openWrite","title":"运行程序","description":"经授权启动指定的本机 .exe。默认独立运行，停止宏不会关闭它。开启等待后最多执行 20 秒，超时、停止或主进程退出会终止进程树，返回退出码和 UTF-8 输出（各限 16 KiB）。",
        "parameters":{"type":"object","additionalProperties":false,"required":["executable"],
            "properties":{
                "executable":{"type":"string","title":"程序路径","minLength":1,"maxLength":MAX_PATH,"description":"本机 .exe 的完整路径，不含引号和参数。"},
                "arguments":{"type":"array","title":"启动参数","maxItems":128,"items":{"type":"string"},"description":"每个参数单独一项，例如 [\"--version\"]，无需自行添加命令行引号。"},
                "cwd":{"type":"string","title":"工作目录","description":"默认使用程序所在目录。","maxLength":MAX_PATH},
                "wait":{"type":"boolean","title":"等待结束","enum":[false,true],"default":false},
                "stdin":{"type":"string","title":"标准输入","description":"仅等待模式可选，按原文发送 UTF-8，最多 4096 字节。"}
            }},
        "outputSchema":{"type":"object","additionalProperties":false,"required":["pid","waited"],
            "properties":{"pid":{"type":"integer","title":"进程 ID"},"waited":{"type":"boolean"},
                "exit_code":{"type":"integer"},"stdout":{"type":"string"},"stderr":{"type":"string"},
                "stdout_bytes":{"type":"integer"},"stderr_bytes":{"type":"integer"},"truncated":{"type":"boolean"}}}
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    executable: String,
    #[serde(default)]
    arguments: Vec<String>,
    cwd: Option<String>,
    #[serde(default)]
    wait: bool,
    stdin: Option<String>,
}

// Quote every argument using the Windows C runtime rules. Only backslashes
// preceding a quote (including the closing quote) need doubling.
fn command_line(exe: &str, arguments: &[String]) -> Result<Vec<u16>, String> {
    let mut line = format!("\"{exe}\"");
    for arg in arguments {
        if arg.chars().any(|c| c.is_control() || matches!(c,'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')){
            return Err("启动参数含有不可见控制字符。".into())
        }
        line.push_str(" \"");
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '\\' {
                slashes += 1;
                continue;
            }
            let count = if c == '"' { slashes * 2 + 1 } else { slashes };
            line.extend(std::iter::repeat_n('\\', count));
            line.push(c);
            slashes = 0;
        }
        line.extend(std::iter::repeat_n('\\', slashes * 2));
        line.push('"');
    }
    let line: Vec<_> = line.encode_utf16().chain([0]).collect();
    if line.len() > 32767 {
        return Err("启动参数过长。".into());
    }
    Ok(line)
}

pub(super) fn execute(
    raw: &str,
    cancelled: &AtomicBool,
) -> Result<Value, rmt_mcp_server::ToolError> {
    if raw.len() > 16 * 1024 {
        return Err("启动参数超过 16 KiB。".into());
    }
    let p: Program = serde_json::from_str(raw).map_err(|_| "请核对程序路径和启动参数。")?;
    let exe = Path::new(&p.executable);
    if !exe
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        || p.arguments.len() > 128
    {
        return Err("请指定本机 .exe 文件，启动参数最多 128 项。".into());
    }
    if let Some(input) = &p.stdin
        && (!p.wait || input.len() > 4096)
    {
        return Err("标准输入仅用于等待模式，最多 4096 字节。".into());
    }
    let cwd = p
        .cwd
        .as_deref()
        .or_else(|| exe.parent()?.to_str())
        .ok_or("无法确定工作目录。")?;
    validate_path(cwd, true)?;
    let _program = open_path(exe, false, cancelled)?;
    let _directory = open_path(Path::new(cwd), true, cancelled)?;
    let line = command_line(&p.executable, &p.arguments)?;
    check(cancelled)?;
    if !p.wait {
        let pid = terminal::launch(exe, line, cwd).map_err(|e| format!("无法启动程序：{e}"))?;
        return Ok(json!({"pid":pid,"waited":false}));
    }
    let (pid, mut result) = terminal::run(
        exe,
        line,
        cwd,
        p.stdin.as_deref().unwrap_or_default(),
        cancelled,
    )?;
    result["pid"] = json!(pid);
    result["waited"] = json!(true);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_separate_and_preserve_empty_strings_quotes_and_trailing_slashes() {
        let line = command_line(
            r"C:\Program Files\A.exe",
            &[
                "".into(),
                r#"a"b"#.into(),
                r"C:\x y\".into(),
                "甲 & 乙".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            String::from_utf16(&line[..line.len() - 1]).unwrap(),
            r#""C:\Program Files\A.exe" "" "a\"b" "C:\x y\\" "甲 & 乙""#
        );
        assert!(command_line("app.exe", &["a\0b".into()]).is_err());
    }

    #[test]
    fn rejects_non_local_paths_scripts_and_ambiguous_parameters() {
        for args in [
            json!({"executable":"relative.exe"}),
            json!({"executable":r"\\host\share\tool.exe"}),
            json!({"executable":r"C:\run.bat"}),
            json!({"executable":r"C:\run.exe","stdin":"ignored"}),
            json!({"executable":r"C:\run.exe","arguments":"two words"}),
            json!({"executable":r"C:\run.exe","cwd":r"C:\..\dir"}),
            json!({"executable":r"C:\run.exe","wait":true,"stdin":"1".repeat(4097)}),
        ] {
            assert!(execute(&args.to_string(), &AtomicBool::new(false)).is_err());
        }
    }
    #[test]
    fn waits_for_a_local_program_and_captures_output() {
        let exe = std::env::var_os("SystemRoot").unwrap();
        let input = json!({"executable":Path::new(&exe).join("System32").join("findstr.exe"),
            "wait":true,"arguments":["/L","ok"],"stdin":"ok\r\nskip\r\n"});
        let result = execute(&input.to_string(), &AtomicBool::new(false)).unwrap();
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["stdout"].as_str().unwrap().trim(), "ok");
        assert_eq!(result["waited"], true);
        assert!(result["pid"].as_u64().unwrap() > 0);
    }
}
