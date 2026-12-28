//! Some Windows images include WebView2 without registering it with the loader.
//! Prefer the configured runtime and normal discovery before using installed files.
use std::{env, fs, path::PathBuf};

const FOLDER: &str = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";

fn version(name: &str) -> Option<[u32; 4]> {
    let mut parts = name.split('.');
    let mut version = [0; 4];
    for part in &mut version {
        let digits = parts.next()?;
        if !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *part = digits.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

fn installed(dir: PathBuf) -> Option<([u32; 4], PathBuf)> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = version(entry.file_name().to_str()?)?;
            let path = entry.path();
            (entry.file_type().ok()?.is_dir()
                && path.join("msedgewebview2.exe").is_file()
                && path.join("msedge.dll").is_file())
            .then_some((version, path))
        })
        .max()
}

pub(super) fn discover() {
    if env::var_os(FOLDER).is_some() || wry::webview_version().is_ok_and(|v| !v.is_empty()) {
        return;
    }
    let runtime = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .filter_map(|root| installed(root.join(r"Microsoft\EdgeWebView\Application")))
        .max();
    if let Some((_, path)) = runtime {
        // SAFETY: Windows only, before starting the host or any application
        // worker threads. The override is local to this process.
        unsafe { env::set_var(FOLDER, path) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_complete_runtime_wins_over_staging_and_partial_installs() {
        let root = env::temp_dir().join(rmt_workbench::storage::unique());
        for name in ["99.0.0.1", "100.0.0.2", "101.0.0.0", "200.0.0.1.old"] {
            let path = root.join(name);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("msedgewebview2.exe"), []).unwrap();
            if name != "101.0.0.0" {
                fs::write(path.join("msedge.dll"), []).unwrap();
            }
        }
        assert_eq!(installed(root.clone()).unwrap().1, root.join("100.0.0.2"));
        fs::remove_dir_all(root).unwrap();
    }
}
