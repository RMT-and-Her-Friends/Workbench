//! Work belongs to a continuous activation, including during a catalog
//! refresh. Pausing invalidates already queued work without replacing the
//! activation, so live connections can finish their original requests.
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub(crate) struct Activation {
    pub name: String,
    pub stamp: String,
    life: Arc<Life>,
}

#[derive(Debug)]
struct Life {
    id: String,
    // Pausing discards the prior generation. Reopening creates a fresh one.
    intake: Mutex<Option<Arc<()>>>,
}

impl PartialEq for Activation {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.life, &other.life) && self.name == other.name && self.stamp == other.stamp
    }
}
impl Eq for Activation {}

#[derive(Debug, Clone)]
pub(crate) struct AdmissionWindow(Arc<()>);

pub(crate) struct Pause(Arc<Life>);

impl Drop for Pause {
    fn drop(&mut self) {
        *self.0.intake.lock().unwrap() = Some(Arc::new(()));
    }
}

impl Activation {
    pub(super) fn new(name: &str, stamp: &str) -> Self {
        Self {
            name: name.into(),
            stamp: stamp.into(),
            life: Arc::new(Life {
                id: rmt_workbench::storage::unique(),
                intake: Mutex::new(Some(Arc::new(()))),
            }),
        }
    }

    pub fn id(&self) -> &str {
        &self.life.id
    }

    pub fn matches_hint(&self, expected: Option<&Value>) -> bool {
        expected.is_none_or(|v| v == self.id())
    }

    pub fn admission(&self) -> Result<AdmissionWindow, String> {
        self.life
            .intake
            .lock()
            .unwrap()
            .clone()
            .map(AdmissionWindow)
            .ok_or_else(|| "服务正在等待停用，不再接收新工作。".into())
    }

    pub fn pause_admission(&self) -> Option<Pause> {
        self.life.intake.lock().unwrap().take()?;
        Some(Pause(self.life.clone()))
    }

    // The closure must only assign the dispatch state. Never block on IPC
    // or call plugin code while making this decision.
    pub fn accept(&self, window: &AdmissionWindow, commit: impl FnOnce()) -> bool {
        let state = self.life.intake.lock().unwrap();
        if state.as_ref().is_some_and(|v| Arc::ptr_eq(v, &window.0)) {
            commit();
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn sample(name: &str, stamp: &str) -> Self {
        Self::new(name, stamp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pausing_preserves_live_identity_but_cancelling_cannot_revalidate_queued_work() {
        let active = Activation::new("pair", "a");
        let second = active.clone();
        let other = Activation::new("pair", "a");
        let before = active.admission().unwrap();
        assert!(second.accept(&before, || {}));
        assert!(!other.accept(&before, || panic!("wrong activation")));
        let hold = second.pause_admission().unwrap();
        assert!(active.admission().is_err());
        assert!(active.pause_admission().is_none());
        assert!(!active.accept(&before, || panic!("paused")));
        assert!(other.admission().is_ok());
        drop(hold);
        assert_eq!(second, active);
        assert!(!active.accept(&before, || panic!("old work reactivated")));
        assert!(second.accept(&active.admission().unwrap(), || {}));
    }
}
