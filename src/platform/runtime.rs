//! Local runtime requirements are independent of host compatibility and trust.
//! The manifest names a runtime, never a probe, arguments or search paths.
use semver::{Version, VersionReq};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) fn requirement(runtime: &Value) -> Result<&str, &'static str> {
    runtime
        .as_object()
        .filter(|map| map.len() == 1)
        .and_then(|map| map.get("node")?.as_str())
        .filter(|text| {
            text.len() <= 128
                && !text.chars().any(char::is_control)
                && VersionReq::parse(text).is_ok()
        })
        .ok_or("requires.runtime 仅支持 node 字段，值为 Cargo 版本范围，例如 >=22。")
}

#[derive(Clone)]
pub struct Node {
    pub path: Option<PathBuf>,
    required: String,
    version: Option<Version>,
}

// Resolution is shared with stdio. The application PATH is read once per
// assessment batch. Neither the index nor a plugin can provide the probe.
pub fn installed_program(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains(['/', '\\', ':']) {
        return None;
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| runnable(p))
        .and_then(|p| dunce::canonicalize(p).ok())
        .filter(|p| runnable(p))
}

pub fn runnable(path: &Path) -> bool {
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

pub(super) struct Installation {
    pub(super) path: Option<PathBuf>,
    pub(super) version: Option<Version>,
}

impl Installation {
    pub(super) fn detect() -> Self {
        let path = installed_program(if cfg!(windows) { "node.exe" } else { "node" });
        #[cfg(windows)]
        let version = path.as_deref().and_then(file_version);
        #[cfg(unix)]
        let version = None;
        Self { path, version }
    }
    pub(super) fn check(&self, required: &str) -> Node {
        Node {
            required: required.to_owned(),
            path: self.path.clone(),
            version: self.version.clone(),
        }
    }
}

impl Node {
    fn status(&self) -> &'static str {
        if self.path.is_none() {
            "missing"
        } else if let Some(version) = &self.version {
            if VersionReq::parse(&self.required).is_ok_and(|range| range.matches(version)) {
                "ok"
            } else {
                "outdated"
            }
        } else {
            "unknown"
        }
    }

    pub fn ready(&self) -> bool {
        self.status() == "ok"
    }

    pub fn view(&self) -> Value {
        json!({"node":{"required":self.required,"status":self.status(),
            "version":self.version.as_ref().map(ToString::to_string)}})
    }

    pub fn warning(&self) -> String {
        let reason = match self.status() {
            "missing" => "未在工作台的 PATH 中找到 Node.js".to_owned(),
            "outdated" => format!("当前 Node.js 版本为 {}", self.version.as_ref().unwrap()),
            _ => "无法确认 Node.js 版本".to_owned(),
        };
        format!(
            "{reason}，需要 Node.js {}。MCP 服务未启动。请在「更新」中重新检测。",
            self.required
        )
    }

    // Unix executables lack a standard version resource. Only after explicit
    // trust, use the fixed host binary and no plugin args, cwd or environment.
    #[cfg(unix)]
    pub fn probe_enabled(&mut self, home: &Path, bundled: &Path) {
        use std::{
            io::Read,
            process::{Command, Stdio},
            time::{Duration, Instant},
        };
        let Some(path) = self.path.as_ref() else {
            return;
        };
        if path.starts_with(home) || path.starts_with(bundled) {
            return;
        }
        let Ok(mut child) = Command::new(path)
            .arg("--version")
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
        else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match child.try_wait() {
                Ok(Some(exit)) if exit.success() => break,
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
            }
        }
        let Some(stdout) = child.stdout.take() else {
            return;
        };
        let mut output = String::new();
        if stdout.take(128).read_to_string(&mut output).is_ok() {
            self.version = output
                .trim()
                .strip_prefix('v')
                .and_then(|s| Version::parse(s).ok());
        }
    }
}

// Read the fixed PE resource without executing node.exe, even before trust.
#[cfg(windows)]
fn file_version(path: &Path) -> Option<Version> {
    use windows::{
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FFI_SIGNATURE, VS_FIXEDFILEINFO,
            VerQueryValueW,
        },
        core::{HSTRING, w},
    };
    let name = HSTRING::from(path.as_os_str());
    // SAFETY: the buffer spans the reported resource and outlives the queried
    // pointer. The root query returns a VS_FIXEDFILEINFO in this buffer.
    unsafe {
        let size = GetFileVersionInfoSizeW(&name, None);
        if !(1..=1024 * 1024).contains(&size) {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&name, None, size, data.as_mut_ptr().cast()).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        if !VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut ptr, &mut len).as_bool()
            || ptr.is_null()
            || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let info = ptr.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let ms = info.dwFileVersionMS;
        (info.dwSignature == VS_FFI_SIGNATURE as u32).then(|| {
            Version::new(
                (ms >> 16).into(),
                (ms & 0xffff).into(),
                (info.dwFileVersionLS >> 16).into(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_report_distinguishes_absence_unknown_old_and_supported_versions() {
        let mut node = Node {
            required: ">=22".into(),
            path: None,
            version: None,
        };
        assert_eq!(node.status(), "missing");
        node.path = Some(PathBuf::from("node"));
        assert_eq!(node.status(), "unknown");
        node.version = Some(Version::new(21, 99, 0));
        assert_eq!(node.status(), "outdated");
        assert!(!node.ready());
        node.version = Some(Version::new(22, 0, 0));
        assert!(node.ready());
        assert_eq!(
            node.view(),
            json!({"node":{"required":">=22","status":"ok","version":"22.0.0"}})
        );
    }
}
