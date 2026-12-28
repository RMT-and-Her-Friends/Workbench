//! Agent Plugins 1.1.0 mcp.json. Only stdio entries become launches.
//! https://agent-plugins.org/specification (§4, §7.2, §9)
use super::{Launch, runtime::Node};
use serde_json::{Map, Value};
use std::{
    env,
    path::{Path, PathBuf},
};

const ROOT: &str = "PLUGIN_ROOT";
const DATA: &str = "PLUGIN_DATA";
const SCHEMA: &str = "https://agent-plugins.org/schemas/1.1.0/mcp.schema.json";
const BAD: &str = "stdio 配置无效。";
const PATH_ERROR: &str = "程序或工作目录不存在，或超出允许的目录。";

pub(super) fn parse(
    raw: &[u8],
    root: &Path,
    data: &Path,
    node: Option<&Node>,
    warnings: &mut Vec<String>,
) -> Vec<(String, Launch)> {
    let servers = serde_json::from_slice::<Map<String, Value>>(raw)
        .ok()
        .filter(|doc| doc.len() == 2 && doc.get("$schema").and_then(Value::as_str) == Some(SCHEMA))
        .and_then(|mut doc| doc.remove("mcpServers"));
    let Some(Value::Object(servers)) = servers else {
        warnings.push("mcp.json 格式无效或标准版本与 plugin.json 不符。".into());
        return Vec::new();
    };
    let mut result = Vec::new();
    for (name, value) in servers {
        match launch(value, root, data, node) {
            Ok(launch) => result.push((name, launch)),
            Err(reason) => warnings.push(format!("MCP 服务「{name}」未加载。{reason}")),
        }
    }
    result
}

fn launch(
    mut value: Value,
    root: &Path,
    data: &Path,
    node: Option<&Node>,
) -> Result<Launch, &'static str> {
    let obj = value.as_object_mut().ok_or(BAD)?;
    if obj.remove("type").as_ref().and_then(Value::as_str) != Some("stdio") {
        return Err("仅支持 type 为 stdio 的本地服务。");
    }
    if let Some(extensions) = obj.remove("extensions")
        && !super::valid_extensions(&extensions)
    {
        return Err("extensions 字段无效。");
    }
    let cwd = obj.remove("cwd");
    let mut launch: Launch = serde_json::from_value(value).map_err(|_| BAD)?;
    let root_str = root.to_str().ok_or(PATH_ERROR)?;
    let data_str = data.to_str().ok_or(PATH_ERROR)?;
    let expand = |s: &str| expand_once(s, root_str, data_str);
    let command = launch.command.to_str().ok_or(BAD)?;
    launch.command = if let Some(runtime) = node.filter(|_| command == "node") {
        // Preserve the service declaration and validate the remaining fields
        // even when Node is missing. An empty path can never pass verify().
        runtime.path.clone().unwrap_or_default()
    } else {
        executable(root, command)?
    };
    launch.cwd = Some(match cwd {
        None => root.to_owned(),
        Some(Value::String(dir)) => {
            let (base, suffix) = if let Some(rest) = dir.strip_prefix("./") {
                (root, rest)
            } else {
                let (prefix, rest) = dir.split_once('/').unwrap_or((&dir, ""));
                match prefix {
                    "${PLUGIN_ROOT}" => (root, rest),
                    "${PLUGIN_DATA}" => (data, rest),
                    _ => return Err(PATH_ERROR),
                }
            };
            if suffix.is_empty() || suffix == "." {
                // The host creates the data directory only on explicit enable.
                base.to_owned()
            } else {
                let path = contained(base, &expand(suffix))?;
                if !path.is_dir() {
                    return Err(PATH_ERROR);
                }
                path
            }
        }
        _ => return Err(BAD),
    });
    for arg in &mut launch.args {
        if arg.contains('\0') {
            return Err(BAD);
        }
        *arg = expand(arg);
    }
    for (key, val) in &mut launch.env {
        let upper = key.to_ascii_uppercase();
        let native = if cfg!(windows) {
            upper.as_str()
        } else {
            key.as_str()
        };
        if key.is_empty()
            || key.contains(['\0', '='])
            || val.contains('\0')
            || matches!(
                native,
                ROOT | DATA | "PLUGIN_INSTANCE_ID" | "PLUGIN_INSTANCE_DATA"
            )
            || upper.starts_with("RMT_")
        {
            return Err("环境变量无效或使用了保留名称。");
        }
        *val = expand(val);
    }
    launch.env.insert(ROOT.into(), root_str.to_owned());
    launch.env.insert(DATA.into(), data_str.to_owned());
    Ok(launch)
}

fn expand_once(mut text: &str, root: &str, data: &str) -> String {
    let mut out = String::new();
    while let Some((prefix, rest)) = text.split_once('$') {
        out.push_str(prefix);
        if let Some(tail) = rest.strip_prefix("{PLUGIN_ROOT}") {
            out.push_str(root);
            text = tail;
        } else if let Some(tail) = rest.strip_prefix("{PLUGIN_DATA}") {
            out.push_str(data);
            text = tail;
        } else {
            out.push('$');
            text = rest;
        }
    }
    out.push_str(text);
    out
}

// Resolve links and junctions before comparing whole path components.
fn contained(base: &Path, suffix: &str) -> Result<PathBuf, &'static str> {
    if suffix.starts_with(['/', '\\'])
        || suffix.contains('\0')
        || (cfg!(windows) && suffix.contains(':'))
    {
        return Err(PATH_ERROR);
    }
    let path = dunce::canonicalize(base.join(suffix)).map_err(|_| PATH_ERROR)?;
    if !path.starts_with(base) {
        return Err(PATH_ERROR);
    }
    Ok(path)
}

pub(super) fn node_executable() -> Option<PathBuf> {
    // The fixed bare name never uses the plugin folder.
    executable(Path::new(""), "node").ok()
}

fn executable(root: &Path, command: &str) -> Result<PathBuf, &'static str> {
    let relative = command.strip_prefix("./");
    let name = relative.unwrap_or(command);
    if name.is_empty()
        || name.contains('\0')
        || (relative.is_none()
            && (name.contains(['/', '\\', ':']) || name.chars().any(char::is_whitespace)))
    {
        return Err("command 须为单个程序名或 ./ 开头的插件路径。");
    }
    #[cfg(windows)]
    let name = match Path::new(name).extension() {
        None => format!("{name}.exe"),
        Some(ext) if ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com") => {
            name.to_owned()
        }
        _ => return Err("Windows 仅支持 .exe 或 .com 程序，不通过命令解释器启动脚本。"),
    };
    #[cfg(windows)]
    let name = name.as_str();
    let path = if relative.is_some() {
        contained(root, name)?
    } else {
        // Use the host's search path, never the plugin cwd or its env.PATH.
        env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .find(|p| runnable(p))
            .and_then(|p| dunce::canonicalize(p).ok())
            .ok_or("未在系统 PATH 中找到可执行程序。")?
    };
    if !runnable(&path) {
        return Err(PATH_ERROR);
    }
    Ok(path)
}

fn runnable(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path.is_file()
            && path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com")
            })
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
}

// Only the child receives the shared Windows runtime directory. Resolve the
// server executable first, independently of this path and the manifest's PATH.
#[cfg(windows)]
pub(crate) fn runtime_path(launch: &Launch) -> Result<Option<std::ffi::OsString>, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or(PATH_ERROR)?;
    if !dir.join("vcruntime140.dll").is_file() {
        return Ok(None);
    }
    let inherited = launch
        .env
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| std::ffi::OsString::from(value))
        .or_else(|| env::var_os("PATH"));
    let shared = dunce::simplified(dir);
    let original = inherited.iter().flat_map(env::split_paths);
    env::join_paths(std::iter::once(shared.to_owned()).chain(original.filter(|p| p != shared)))
        .map(Some)
        .map_err(|_| "无法为插件设置工作台运行库目录。".into())
}

// Revalidate the resolved paths on every (re)connect, not just at discovery.
pub(crate) fn verify(launch: &Launch) -> Result<(), String> {
    let cwd = launch.cwd.as_ref().ok_or(PATH_ERROR)?;
    let root = Path::new(launch.env.get(ROOT).ok_or(PATH_ERROR)?);
    let data = Path::new(launch.env.get(DATA).ok_or(PATH_ERROR)?);
    if !(cwd.starts_with(root) || cwd.starts_with(data))
        || ![cwd.as_path(), root, data].iter().all(|p| p.is_dir())
        || !runnable(&launch.command)
        || [root, data, cwd, &launch.command]
            .iter()
            .any(|p| dunce::canonicalize(p).as_deref().ok() != Some(*p))
    {
        return Err(PATH_ERROR.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn local() -> (PathBuf, PathBuf, String) {
        // Use an existing executable as the package fixture. Never spawn it.
        let exe = dunce::canonicalize(env::current_exe().unwrap()).unwrap();
        let root = exe.parent().unwrap().to_owned();
        let data = dunce::canonicalize(env::temp_dir()).unwrap();
        let command = format!("./{}", exe.file_name().unwrap().to_str().unwrap());
        (root, data, command)
    }

    #[test]
    fn valid_servers_survive_individual_failures() {
        let (root, data, cmd) = local();
        let config = json!({
            "$schema":"https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
            "mcpServers":{
                "ok":{"type":"stdio","command":cmd,"extensions":{"org.example":{}}},
                "extra":{"type":"stdio","command":cmd,"disabled":true},
                "mixed":{"type":"stdio","command":cmd,"url":"https://example.com"},
                "remote":{"type":"streamable-http","url":"https://example.com"},
                "reserved":{"type":"stdio","command":cmd,"env":{"PLUGIN_DATA":"other"}},
                "fakeId":{"type":"stdio","command":cmd,"env":{"PLUGIN_INSTANCE_ID":"other"}},
                "fakeDir":{"type":"stdio","command":cmd,"env":{"PLUGIN_INSTANCE_DATA":"other"}},
                "outside":{"type":"stdio","command":cmd,"cwd":"./.."},
                "absolute":{"type":"stdio","command":env::current_exe().unwrap()},
                "shell":{"type":"stdio","command":"node server.js"}
            }
        })
        .to_string();
        let mut warnings = Vec::new();
        let servers = parse(config.as_bytes(), &root, &data, None, &mut warnings);
        assert_eq!(warnings.len(), 9);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].0, "ok");
        assert_eq!(servers[0].1.cwd.as_ref(), Some(&root));
        verify(&servers[0].1).unwrap();
        let old = config.replace("1.1.0", "1.0.0");
        assert!(parse(old.as_bytes(), &root, &data, None, &mut warnings).is_empty());
    }

    #[test]
    fn placeholders_expand_once_without_expanding_ambient_variables() {
        assert_eq!(
            expand_once(
                "${PLUGIN_ROOT}/${PLUGIN_DATA}/${USER}",
                "${PLUGIN_DATA}",
                "data"
            ),
            "${PLUGIN_DATA}/data/${USER}"
        );
        let (root, data, cmd) = local();
        let mut server = launch(
            json!({
                "type":"stdio","command":cmd,
                "env":{"STORE":"${PLUGIN_DATA}/store"},
                "args":["${PLUGIN_ROOT}/my script.js","$HOME"],
                "cwd":"${PLUGIN_DATA}"
            }),
            &root,
            &data,
            None,
        )
        .unwrap();
        assert_eq!(
            server.args,
            [
                format!("{}/my script.js", root.display()),
                String::from("$HOME")
            ]
        );
        assert_eq!(server.env[ROOT], root.to_str().unwrap());
        assert_eq!(server.env[DATA], data.to_str().unwrap());
        assert_eq!(server.env["STORE"], format!("{}/store", data.display()));
        assert_eq!(server.cwd.as_ref(), Some(&data));
        verify(&server).unwrap();
        server.cwd = Some(root.join(".."));
        assert!(verify(&server).is_err());
    }

    #[test]
    fn resolve_bare_executables_without_using_package_path() {
        let (root, data, _) = local();
        let server = launch(
            json!({
                "type":"stdio","command":"cargo","env":{"PATH":""},"cwd":"${PLUGIN_ROOT}"
            }),
            &root,
            &data,
            None,
        )
        .unwrap();
        assert!(server.command.is_absolute());
        verify(&server).unwrap();
        #[cfg(windows)]
        for cmd in ["npx.cmd", "./run.bat", "./C:/bad.exe"] {
            assert!(executable(&root, cmd).is_err());
        }
    }
}
