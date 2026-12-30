//! Pause is a local safety choice, outside the portable library and its history.
use super::{STOP, Scheduler, storage};
use serde_json::Value;
use std::path::Path;

const FAILED: &str = "无法保存触发暂停状态，当前保持暂停。请检查宏服务存储并重试。";

pub(super) fn backup(lib: &Value) -> Result<Option<&str>, String> {
    let Some(v) = lib["settings"].get("backupStop") else {
        return Ok(None);
    };
    let key = v.as_str().unwrap_or_default();
    let mut main = key;
    for prefix in ["Ctrl+", "Alt+", "Shift+"] {
        main = main.strip_prefix(prefix).unwrap_or(main);
    }
    let numbered = |prefix: &str, min: u8, max: u8| {
        main.strip_prefix(prefix)
            .and_then(|s| s.parse::<u8>().ok())
            .is_some_and(|n| (min..=max).contains(&n) && format!("{prefix}{n}") == main)
    };
    if key == STOP
        || !(matches!(main.as_bytes(), [b'A'..=b'Z' | b'0'..=b'9'])
            || numbered("F", 1, 24)
            || numbered("Numpad", 0, 9)
            || matches!(
                main,
                "Space"
                    | "Enter"
                    | "Tab"
                    | "Backspace"
                    | "Insert"
                    | "Delete"
                    | "Home"
                    | "End"
                    | "PageUp"
                    | "PageDown"
                    | "ArrowUp"
                    | "ArrowDown"
                    | "ArrowLeft"
                    | "ArrowRight"
                    | "Esc"
            ))
    {
        return Err("请选择与默认急停键不同的有效备用键。".into());
    }
    Ok(Some(key))
}

impl Scheduler {
    pub(in crate::macros) fn load_pause(&mut self, root: &Path, running: bool) {
        if self.pause_file.is_some() {
            return;
        }
        let file = root.join("macros/trigger-pause.json");
        let paused = match file.try_exists() {
            Ok(false) => false,
            Ok(true) => match storage::read(&file, 16).as_deref() {
                Ok(b"false") => false,
                Ok(b"true") => true,
                _ => {
                    self.pause_error = true;
                    true
                }
            },
            Err(_) => {
                self.pause_error = true;
                true
            }
        };
        self.pause_file = Some(file);
        if paused {
            self.pause(true, running);
        } else if self.user_paused {
            let _ = self.set_user_pause(true, running);
        }
    }
    pub(in crate::macros) fn set_user_pause(
        &mut self,
        paused: bool,
        running: bool,
    ) -> Result<(), String> {
        // Stop first. Resume only after durable publication succeeds.
        if paused {
            self.pause(true, running);
        }
        if let Some(file) = &self.pause_file {
            self.pause_error =
                storage::write(file, if paused { b"true" } else { b"false" }).is_err();
            if self.pause_error {
                self.pause(true, running);
                return Err(FAILED.into());
            }
        }
        if !paused {
            self.pause(false, running);
        }
        Ok(())
    }
    pub(in crate::macros) fn update_backup(&mut self, lib: &Value, running: bool) {
        let next = backup(lib).ok().flatten();
        if self.backup_stop.as_deref() != next {
            self.backup_stop = next.map(str::to_owned);
            self.emergency = self
                .listener
                .set(self.active() || running || self.recording, next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    #[test]
    fn pause_survives_restart_and_storage_failure_cannot_resume() {
        let root = std::env::temp_dir().join(storage::unique());
        fs::create_dir_all(root.join("macros")).unwrap();
        let file = root.join("macros/trigger-pause.json");
        let load = || {
            let mut s = Scheduler::default();
            s.load_pause(&root, false);
            s
        };
        for emergency in [false, true] {
            let mut s = load();
            assert!(!s.paused());
            if emergency {
                s.interrupted(true, &Default::default(), |_, _| {});
            } else {
                s.set_user_pause(true, false).unwrap();
            }
            let mut next = load();
            next.configure(vec![], false);
            assert!(next.paused());
            next.set_user_pause(false, false).unwrap();
        }
        fs::write(&file, b"bad").unwrap();
        assert!(load().paused());
        assert_eq!(fs::read(&file).unwrap(), b"bad");
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        let mut s = load();
        assert!(s.set_user_pause(false, false).is_err());
        assert!(s.paused() && s.pause_error);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn backup_is_reserved_and_never_replaces_the_default() {
        let mut lib = json!({"items":[{"kind":"macro","id":"a","triggers":[{"kind":"hotkey","id":"t","enabled":true,"key":"F7"}]}],"settings":{"backupStop":"Ctrl+F7"}});
        assert!(super::super::bindings(&lib).is_ok());
        for key in ["F7", STOP, "Ctrl+Ctrl+Q", "F01", "F25", ""] {
            lib["settings"]["backupStop"] = json!(key);
            assert!(super::super::bindings(&lib).is_err());
        }
    }
}
