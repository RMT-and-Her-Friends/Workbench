//! Resolve the data directory while holding the per-user instance lock.
use rmt_workbench::storage;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub fn resolve(legacy: &Path) -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("RMT_WORKBENCH_HOME").filter(|s| !s.is_empty()) {
        return Ok(path.into());
    }
    let profile = dirs::home_dir().ok_or_else(|| io::Error::other("无法定位用户主目录。"))?;
    default_home(&profile, legacy)
}

// Only import data used by this workbench. Leave runtime locks, WebView caches
// and unrelated files belonging to previous applications in place.
fn profile_entries() -> Vec<&'static str> {
    let entries: Vec<&str> =
        serde_json::from_str(include_str!("../migrations/profile-entries.json"))
            .expect("frozen profile entries");
    assert!(entries.iter().all(|entry| {
        !entry.contains(['/', '\\', ':']) && Path::new(entry).file_name().is_some()
    }));
    entries
}

fn default_home(profile: &Path, legacy: &Path) -> io::Result<PathBuf> {
    let home = profile.join(".rmt");
    let marker = legacy.join("migrated-to-dot-rmt");
    if home.try_exists()? || marker.try_exists()? {
        return Ok(home);
    }

    let mut entries = Vec::new();
    for name in profile_entries() {
        if legacy.join(name).try_exists()? {
            entries.push(name);
        }
    }
    if entries.is_empty() {
        return Ok(home);
    }

    // Publish only a complete copy. A failed copy must not hide the old library.
    let staging = profile.join(format!(".rmt-import-{}", storage::unique()));
    #[cfg(not(unix))]
    fs::create_dir(&staging)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&staging)?;
    }
    let result = (|| {
        for name in entries {
            copy_entry(&legacy.join(name), &staging.join(name))?;
        }
        fs::rename(&staging, &home)
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    // Deleting the new data directory later should not resurrect old triggers.
    fs::write(marker, b".rmt\n")?;
    Ok(home)
}

fn copy_entry(source: &Path, destination: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(source)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::Error::other("迁移目录包含重解析点。"));
        }
    }
    if meta.is_dir() {
        fs::create_dir(destination)?;
        for item in fs::read_dir(source)? {
            let item = item?;
            copy_entry(&item.path(), &destination.join(item.file_name()))?;
        }
    } else if meta.is_file() {
        fs::copy(source, destination)?;
    } else {
        return Err(io::Error::other("迁移目录包含链接或特殊文件。"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn failed_import_can_retry_and_never_merges_into_an_existing_home() {
        use std::os::windows::fs::OpenOptionsExt;
        let profile = std::env::temp_dir().join(format!("rmt-home-{}", storage::unique()));
        let old = profile.join("legacy");
        let home = profile.join(".rmt");
        fs::create_dir_all(old.join("macros")).unwrap();
        fs::write(old.join("macros/library.json"), "old").unwrap();
        let locked = fs::File::options()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open(old.join("window.json"))
            .unwrap();
        assert!(default_home(&profile, &old).is_err());
        assert_eq!(fs::read_dir(&profile).unwrap().count(), 1);
        drop(locked);

        fs::create_dir(&home).unwrap();
        assert_eq!(default_home(&profile, &old).unwrap(), home);
        assert!(!home.join("macros").exists());
        fs::remove_dir(&home).unwrap();
        default_home(&profile, &old).unwrap();
        assert_eq!(fs::read(home.join("macros/library.json")).unwrap(), b"old");
        fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn import_once_without_copying_runtime_state_or_overwriting_user_changes() {
        let profile = std::env::temp_dir().join(format!("rmt-home-{}", storage::unique()));
        let old = profile.join("legacy");
        let home = profile.join(".rmt");
        fs::create_dir_all(old.join("instance")).unwrap();
        assert_eq!(default_home(&profile, &old).unwrap(), home);
        assert!(!home.exists());

        for path in [
            "ai/chats/chat.json",
            "ai/settings.json",
            "macros/library.json",
            "macro-tool-contracts.json",
            "plugins/test/plugin.json",
            "plugin-data/test/config",
            "plugins.enabled.json",
            "plugins.permissions.json",
            "rmt-input.json",
            "window.json",
            "webview/cache",
            "session.lock",
        ] {
            let file = old.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, path).unwrap();
        }
        assert_eq!(default_home(&profile, &old).unwrap(), home);
        for name in profile_entries() {
            assert!(home.join(name).exists());
            assert!(old.join(name).exists());
        }
        for skipped in ["instance", "webview", "session.lock"] {
            assert!(!home.join(skipped).exists());
        }
        let library = home.join("macros/library.json");
        assert_eq!(fs::read(&library).unwrap(), b"macros/library.json");
        fs::write(&library, "edited").unwrap();
        default_home(&profile, &old).unwrap();
        assert_eq!(fs::read(&library).unwrap(), b"edited");
        fs::remove_dir_all(&home).unwrap();
        default_home(&profile, &old).unwrap();
        assert!(!home.exists());
        fs::remove_dir_all(profile).unwrap();
    }
}
