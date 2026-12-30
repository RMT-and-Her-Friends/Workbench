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
    intake: Mutex<Intake>,
}

#[derive(Debug, Default)]
struct Intake {
    period: Arc<()>,
    paused: bool,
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
        *self.0.intake.lock().unwrap() = Intake::default();
    }
}

impl Activation {
    pub(super) fn new(name: &str, stamp: &str) -> Self {
        Self {
            name: name.into(),
            stamp: stamp.into(),
            life: Arc::new(Life {
                id: rmt_workbench::storage::unique(),
                intake: Mutex::default(),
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
        let current = self.life.intake.lock().unwrap();
        if current.paused {
            return Err("服务正在等待停用，不再接收新工作。".into());
        }
        Ok(AdmissionWindow(current.period.clone()))
    }

    // This snapshot grants no admission. A continuation must also hold
    // the capability of the exact live task through dispatch.
    pub fn continuation_window(&self) -> AdmissionWindow {
        AdmissionWindow(self.life.intake.lock().unwrap().period.clone())
    }

    pub fn pause_admission(&self) -> Option<Pause> {
        let mut current = self.life.intake.lock().unwrap();
        if current.paused {
            return None;
        }
        *current = Intake {
            period: Arc::new(()),
            paused: true,
        };
        Some(Pause(self.life.clone()))
    }

    // The closure must only assign the dispatch state. Never block on IPC
    // or call plugin code while making this decision.
    pub fn accept(&self, window: &AdmissionWindow, commit: impl FnOnce()) -> bool {
        let state = self.life.intake.lock().unwrap();
        if Arc::ptr_eq(&state.period, &window.0) {
            commit();
            true
        } else {
            false
        }
    }

    // A nested call crosses several admission windows. Always acquire their
    // gates in the same order, including when two chains run in reverse.
    pub(crate) fn accept_chain(
        mut gates: Vec<(&Self, &AdmissionWindow)>,
        commit: impl FnOnce(),
    ) -> bool {
        gates.sort_unstable_by_key(|(a, _)| Arc::as_ptr(&a.life));
        let mut held = Vec::with_capacity(gates.len());
        let mut previous = None;
        for (activation, window) in gates {
            if previous == Some(activation) {
                return false;
            }
            previous = Some(activation);
            let guard = activation.life.intake.lock().unwrap();
            if guard.paused || !Arc::ptr_eq(&guard.period, &window.0) {
                return false;
            }
            held.push(guard);
        }
        commit();
        true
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
    fn every_original_window_must_remain_open_through_nested_dispatch() {
        let a = Activation::sample("a", "a");
        let b = Activation::sample("b", "b");
        let old = a.admission().unwrap();
        let target = b.admission().unwrap();
        assert!(Activation::accept_chain(
            vec![(&a, &old), (&b, &target)],
            || {}
        ));
        assert!(Activation::accept_chain(
            vec![(&b, &target), (&a, &old)],
            || {}
        ));
        assert!(!Activation::accept_chain(
            vec![(&a, &old), (&a, &old)],
            || panic!("cycle")
        ));
        let pause = a.pause_admission().unwrap();
        assert!(!Activation::accept_chain(
            vec![(&a, &old), (&b, &target)],
            || panic!("pause")
        ));
        drop(pause);
        assert!(!Activation::accept_chain(
            vec![(&b, &target), (&a, &old)],
            || panic!("stale")
        ));
        assert!(Activation::accept_chain(
            vec![(&b, &target), (&a, &a.admission().unwrap())],
            || {}
        ));
    }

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
