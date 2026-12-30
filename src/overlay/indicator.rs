//! Only a private, host-owned summary WebView can answer. Each response
//! proves a subset of the rows offered to that specific visible window.
use super::{Duration, Instant, Value, host};
use tao::platform::windows::WindowExtWindows;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};

const INTERVAL: Duration = Duration::from_millis(450);

struct Question {
    token: String,
    ids: Vec<String>,
}

#[derive(Default)]
pub(super) struct Indicator {
    question: Option<Question>,
    next: Option<Instant>,
}

impl Indicator {
    pub fn withdraw(&mut self, key: &str, inbox: &host::inbox::Inbox) {
        self.question = None;
        if self.next.take().is_some() {
            inbox.shown(key, &[]);
        }
    }

    fn visible(surface: &super::Surface) -> bool {
        let hwnd = HWND(surface.window.hwnd() as _);
        surface.ready
            && surface.visible
            && unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
    }

    pub fn answer(
        &mut self,
        key: &str,
        surface: &super::Surface,
        msg: &Value,
        inbox: &host::inbox::Inbox,
    ) {
        let Some(q) = &self.question else {
            return;
        };
        if msg["indicator"] != q.token || self.next.is_none_or(|at| Instant::now() >= at) {
            return;
        }
        let q = self.question.take().expect("same question");
        if !Self::visible(surface) {
            return self.withdraw(key, inbox);
        }
        let ids: Vec<_> = msg["ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| q.ids.iter().any(|offered| offered == id))
            .collect();
        inbox.shown(key, &ids);
    }

    pub fn poll(
        &mut self,
        key: &str,
        surface: &super::Surface,
        snapshot: Option<&Value>,
        inbox: &host::inbox::Inbox,
        now: Instant,
    ) -> Option<Instant> {
        if !Self::visible(surface) {
            self.withdraw(key, inbox);
            return None;
        }
        if self.next.is_some_and(|due| now < due) {
            return self.next;
        }
        let ids: Vec<_> = snapshot
            .and_then(|s| s["active"].as_array())
            .into_iter()
            .flatten()
            .filter(|t| t["indicator"] == true && t["state"] != "stopping")
            .filter_map(|t| t["id"].as_str().map(str::to_owned))
            .collect();
        if ids.is_empty() {
            self.withdraw(key, inbox);
            return None;
        }
        self.question = None;
        self.next = Some(now + INTERVAL);
        if let Ok(token) = rmt_workbench::token() {
            let encoded = serde_json::json!(&token);
            if surface
                .view
                .evaluate_script(&format!("window.onTaskIndicator?.({encoded})"))
                .is_ok()
            {
                self.question = Some(Question { token, ids });
            }
        }
        self.next
    }
}
