//! The scheduler owns semantics. OS registrations live in the host.
pub(super) use crate::native::shortcuts::{Hotkeys, Press, tick};
pub(super) const STOP: &str = "Ctrl+Alt+End";
#[derive(Default)]
pub(super) struct Emergency {
    armed: Vec<String>,
}
impl Emergency {
    pub(super) fn keys(&self) -> &[String] {
        &self.armed
    }
    pub(super) fn set(&mut self, enabled: bool, backup: Option<&str>) -> bool {
        let desired = std::iter::once(STOP)
            .chain(backup)
            .filter(|_| enabled)
            .collect::<Vec<_>>();
        // Add new keys before releasing old ones. The primary remains
        // registered when a backup changes or fails to register.
        for key in &desired {
            if !self.armed.iter().any(|k| k == key) && crate::native::shortcuts::arm(key).is_ok() {
                self.armed.push(key.to_string());
            }
        }
        self.armed.retain(|k| {
            if desired.contains(&k.as_str()) {
                return true;
            }
            let _ = crate::native::shortcuts::release(k);
            false
        });
        !self.armed.is_empty()
    }
}
impl Drop for Emergency {
    fn drop(&mut self) {
        self.set(false, None);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Stops;
    use std::time::Instant;
    #[test]
    fn emergency_stops_running_and_queued_jobs_while_storage_blocks_a_full_inbox() {
        use crate::macros::{
            End, RunControl,
            tasks::{
                Emit, Pool,
                tests::{finish_cancelled, register},
            },
        };
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        use std::time::Duration;
        let stops = Stops::default();
        let pool = Arc::new(Pool::default());
        stops.bind("page", &pool);
        let emit: Emit = Arc::new(|_, _| true);
        let live = RunControl::new("root", &Arc::new(AtomicBool::new(false)), 0, &emit);
        let start = stops.reserve("page", "root", Some("root")).unwrap();
        stops.activate(start, "root", &live, false).unwrap();
        let child = register(&pool, "child", &["root"]);
        let detached = register(&pool, "detached", &[]);

        // The host is inside a simulated synchronous save and cannot read
        // its bounded inbox until storage is released by this test.
        let (inbox, requests) = mpsc::sync_channel(1);
        let (saving, entered) = mpsc::sync_channel(0);
        let (release, storage) = mpsc::channel();
        let host = std::thread::spawn(move || {
            saving.send(()).unwrap();
            storage.recv().unwrap();
            requests.recv().unwrap()
        });
        entered.recv().unwrap();
        inbox
            .try_send(stops.reserve("page", "queued", Some("m")).unwrap())
            .unwrap();
        assert!(matches!(
            inbox.try_send(stops.reserve("page", "extra", None).unwrap()),
            Err(mpsc::TrySendError::Full(_))
        ));
        // The host delivers emergency independently of normal request traffic.
        let signal = stops.clone();
        std::thread::spawn(move || signal.emergency())
            .join()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !live.cancelled()
            || !child.load(Ordering::Acquire)
            || !detached.load(Ordering::Acquire)
        {
            assert!(
                Instant::now() < deadline,
                "the listener never observed WM_HOTKEY"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!host.is_finished());
        assert!(stops.automatic("late", "other").is_err());
        release.send(()).unwrap();
        let pending = host.join().unwrap();
        assert_eq!(stops.take_interrupt(), Some(true));
        let control = RunControl::new("queued", &Arc::new(AtomicBool::new(false)), 0, &emit);
        assert!(stops.activate(pending, "queued", &control, false).is_err());
        assert_eq!(live.finish(&mut Ok(None)), End::Stopped);
        finish_cancelled(&pool, "child");
        finish_cancelled(&pool, "detached");
        assert!(!pool.running());
    }
}
