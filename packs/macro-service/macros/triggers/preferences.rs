//! Pause is a local safety choice, outside the portable library and its history.
use super::super::hotkeys::{self, Press};
use super::{STOP, Scheduler, storage};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

const PAUSE_FILE: &str = "trigger-pause.json";

impl super::Stops {
    pub(crate) fn persist_emergency(&self, root: &Path, version: u64) -> bool {
        let Ok(dir) = super::super::library::directory(root.join("macros")) else {
            return false;
        };
        self.publish_pause(&dir.join(PAUSE_FILE), true, Some(version))
            .unwrap_or(false)
    }
}

const FAILED: &str = "无法保存触发暂停状态，当前保持暂停。请检查宏服务存储并重试。";

pub(super) fn backup(lib: &Value) -> Result<Option<&str>, String> {
    chord(lib, "backupStop")
}

fn chord<'a>(lib: &'a Value, field: &str) -> Result<Option<&'a str>, String> {
    let Some(v) = lib["settings"].get(field) else {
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
        return Err("请选择与默认急停键不同的有效按键。".into());
    }
    Ok(Some(key))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Command {
    PauseTriggers,
    PauseRuns,
    ResumeRuns,
    StopRuns,
}

pub(super) fn commands(lib: &Value) -> Result<std::collections::HashMap<String, Command>, String> {
    let mut result = std::collections::HashMap::new();
    let stop = backup(lib)?;
    for (field, action) in [
        ("pauseTriggersKey", Command::PauseTriggers),
        ("pauseRunsKey", Command::PauseRuns),
        ("resumeRunsKey", Command::ResumeRuns),
        ("stopRunsKey", Command::StopRuns),
    ] {
        if let Some(key) = chord(lib, field)?
            && (Some(key) == stop || result.insert(key.to_owned(), action).is_some())
        {
            return Err("全局控制键之间不能重复。".into());
        }
    }
    if result.values().any(|v| *v == Command::PauseRuns)
        != result.values().any(|v| *v == Command::ResumeRuns)
    {
        return Err("请同时设置暂停运行和恢复运行键。".into());
    }
    Ok(result)
}

impl Scheduler {
    pub(super) fn control_keys(&mut self, events: &[Press], runs: &super::Runs) -> bool {
        let mut changed = false;
        for e in events {
            if e.tick <= self.control_boundary || e.at.elapsed() >= super::OFFER_TTL {
                continue;
            }
            // A previous mapping retains only the exact instances it paused.
            if let Some(jobs) = self.paused_runs.remove(&e.key) {
                for job in jobs.iter().filter_map(|j| j.upgrade()) {
                    job.pause_global(false);
                }
                changed |= self.refresh_shortcuts(true);
            }
            let Some(action) = self.controls.get(&e.key).copied() else {
                continue;
            };
            match action {
                Command::PauseTriggers => {
                    let _ = self.set_user_pause(true, runs.running());
                    changed = true;
                }
                Command::StopRuns => runs.stop_all(),
                Command::ResumeRuns => {}
                Command::PauseRuns => {
                    let Some((resume, _)) = self
                        .controls
                        .iter()
                        .find(|(_, cmd)| **cmd == Command::ResumeRuns)
                    else {
                        continue;
                    };
                    if !self.shortcuts.subscribed(resume) {
                        continue;
                    }
                    let mut controls = runs.tasks.active_controls();
                    controls.extend(
                        runs.by_id
                            .values()
                            .filter(|run| run.owner.is_some() && run.debug.is_none())
                            .map(|run| run.control.clone()),
                    );
                    for job in controls {
                        if job.pause_global(true) {
                            self.paused_runs
                                .entry(resume.clone())
                                .or_default()
                                .push(Arc::downgrade(&job));
                        }
                    }
                }
            }
        }
        changed
    }

    pub(in crate::macros) fn load_pause(&mut self, root: &Path, running: bool) {
        if self.pause_file.is_some() {
            return;
        }
        let file = root.join("macros").join(PAUSE_FILE);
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
            match self.stops.publish_pause(file, paused, None) {
                Ok(true) => self.pause_error = false,
                Ok(false) => {
                    self.pause(true, running);
                    return Ok(());
                }
                Err(_) => {
                    self.pause_error = true;
                    self.pause(true, running);
                    return Err(FAILED.into());
                }
            }
        }
        if !paused {
            self.pause(false, running);
        }
        Ok(())
    }
    pub(in crate::macros) fn update_backup(&mut self, lib: &Value, running: bool) {
        let controls = commands(lib).unwrap_or_default();
        if self.controls != controls {
            self.control_boundary = hotkeys::tick();
            self.controls = controls;
        }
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
        let file = root.join("macros").join(PAUSE_FILE);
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
    fn emergency_publication_respects_resume_order_in_both_directions() {
        let dir = std::env::temp_dir().join(storage::unique());
        fs::create_dir_all(dir.join("macros")).unwrap();
        let root = dunce::canonicalize(&dir).unwrap();
        let mut s = Scheduler::default();
        s.load_pause(&root, false);
        let file = root.join("macros/trigger-pause.json");

        // 恢复请求已通过序号核对，实际写入前又收到急停。
        s.set_user_pause(true, false).unwrap();
        let first = s.stops.emergency();
        assert!(s.stops.persist_emergency(&root, first));
        s.set_user_pause(false, false).unwrap();
        assert!(s.paused());
        assert_eq!(fs::read(&file).unwrap(), b"true");

        // 先由调度器保存暂停，随后用户明确恢复。较慢的回执线程不能再次暂停。
        let latest = s.stops.emergency();
        assert_eq!(s.stops.take_interrupt(), Some(true));
        s.interrupted(true, &Default::default(), |_, _| {});
        s.set_user_pause(false, false).unwrap();
        assert!(s.stops.persist_emergency(&root, latest));
        assert!(!s.stops.persist_emergency(&root, first));
        assert_eq!(fs::read(&file).unwrap(), b"false");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pause_command_precedes_shared_launch_and_skips_no_other_control() {
        let mut s = Scheduler::default();
        let mut runs = super::super::Runs::default();
        runs.track("job", Some("m"));
        let lib = json!({"settings":{"pauseTriggersKey":"F7","pauseRunsKey":"F8","resumeRunsKey":"F9"},
        "items":[{"id":"m","kind":"macro","triggers":[{"kind":"hotkey","key":"F7","id":"rule","enabled":true}]}]});
        for key in ["F7", "F8", "F9"] {
            s.shortcuts.simulate_registered(key);
        }
        s.update_backup(&lib, true);
        s.configure(super::super::bindings(&lib).unwrap(), true);
        s.watches[0].gesture.registered = true;
        let press = |name: &str| hotkeys::Press {
            at: std::time::Instant::now(),
            key: name.to_owned(),
            tick: hotkeys::tick() + 1,
        };
        let events = [press("F7"), press("F8")];
        assert!(s.control_keys(&events, &runs));
        assert!(s.paused());
        assert!(
            s.shortcuts_due(std::time::Instant::now(), &events, &runs, |_| true)
                .is_empty()
        );
        assert_eq!(runs.by_id["job"].control.status(), "pausing");
        s.update_backup(&json!({}), true);
        s.configure(vec![], true);
        assert!(s.shortcuts.subscribed("F9"));
        s.control_keys(&[press("F9")], &runs);
        assert!(!s.shortcuts.subscribed("F9"));
        assert_eq!(runs.by_id["job"].control.status(), "running");
        assert!(s.paused());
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
