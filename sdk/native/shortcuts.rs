//! Registered shortcuts only. Ordinary input samples remain local to the
//! active recorder. No page or external script receives global key events.
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
pub struct Press {
    pub key: String,
    pub at: Instant,
    pub tick: u64,
}
pub fn tick() -> u64 {
    #[cfg(windows)]
    unsafe {
        windows::Win32::System::SystemInformation::GetTickCount64()
    }
    #[cfg(not(windows))]
    {
        0
    }
}
fn request(action: &str, key: &str) -> Result<Value, String> {
    super::rpc(json!({"op":"shortcuts","action":action,"key":key}), None)
}
pub fn arm(key: &str) -> Result<(), String> {
    request("arm", key).map(drop)
}
pub fn release(key: &str) -> Result<(), String> {
    request("release", key).map(drop)
}
#[derive(Default)]
pub struct Hotkeys(HashSet<String>);
impl Hotkeys {
    pub fn register(&mut self, key: &str) -> Result<(), String> {
        request("register", key)?;
        self.0.insert(key.into());
        Ok(())
    }
    pub fn unregister(&mut self, key: &str) {
        if self.0.remove(key) {
            let _ = request("unregister", key);
        }
    }
    pub fn held(key: &str) -> bool {
        request("held", key).is_ok_and(|v| v == true)
    }
    pub fn drain(&self) -> Vec<Press> {
        self.drain_checked().unwrap_or_default()
    }
    pub fn drain_checked(&self) -> Result<Vec<Press>, String> {
        if self.0.is_empty() {
            return Ok(Vec::new());
        }
        let Value::Array(events) = request("drain", "")? else {
            return Err("快捷键通知格式无效。".into());
        };
        let now = Instant::now();
        let current = tick();
        Ok(events
            .iter()
            .filter_map(|e| {
                let key = e[0].as_str()?;
                if !self.0.contains(key) {
                    return None;
                }
                let tick = e[1].as_u64()?;
                Some(Press {
                    key: key.to_owned(),
                    tick,
                    at: now
                        .checked_sub(Duration::from_millis(current.saturating_sub(tick)))
                        .unwrap_or(now),
                })
            })
            .collect())
    }
}
