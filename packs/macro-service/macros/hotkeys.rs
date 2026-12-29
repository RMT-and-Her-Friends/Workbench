//! Shortcut semantics belong to the scheduler. The host owns OS registrations.
#[cfg(any(not(test), windows))]
use super::Stops;
#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/services/shortcuts.rs"
));
#[cfg(not(test))]
pub(super) use crate::native::shortcuts::{Hotkeys, Press, STOP, tick};
#[cfg(not(test))]
pub(super) struct Emergency;
#[cfg(not(test))]
impl Emergency {
    pub(super) fn listen(_: Stops) -> Option<Self> {
        crate::native::shortcuts::arm(true).then_some(Self)
    }
}
#[cfg(not(test))]
impl Drop for Emergency {
    fn drop(&mut self) {
        crate::native::shortcuts::arm(false);
    }
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_9, VK_A, VK_F24, VK_NUMPAD9, VK_Q};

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
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::PostThreadMessageW,
        };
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
        let (tx, rx) = mpsc::channel();
        // A private thread notification exercises the same drain path as
        // RegisterHotKey without registering a shortcut or synthesizing input.
        let _listener = Emergency::spawn(
            {
                let stops = stops.clone();
                move || stops.emergency()
            },
            move |keys| {
                keys.drain();
                keys.ids.get_mut().insert(0x4000, Some(STOP.into()));
                tx.send(unsafe { GetCurrentThreadId() }).is_ok()
            },
        )
        .unwrap();
        let thread = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        unsafe { PostThreadMessageW(thread, WM_HOTKEY, WPARAM(0x4000), LPARAM(0)).unwrap() };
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

    #[test]
    fn a_queued_press_cannot_follow_a_shortcut_to_its_new_window() {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::PostThreadMessageW,
        };
        // Only post notifications to this test thread. No system shortcuts
        // are registered, and no key events are sent to other applications.
        let mut keys = Hotkeys::default();
        keys.drain(); // Create the thread message queue.
        let post = |id| unsafe {
            PostThreadMessageW(GetCurrentThreadId(), WM_HOTKEY, WPARAM(id), LPARAM(0)).unwrap()
        };
        post(0x4000);
        keys.ids.get_mut().insert(0x4000, None);
        keys.ids.get_mut().insert(0x4001, Some("F15".into()));
        post(0x4001);
        let events = keys.drain();
        assert!(!keys.ids.get_mut().contains_key(&0x4000));
        keys.ids.get_mut().clear();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].key, "F15");
        assert!(keys.drain().is_empty());
    }

    #[test]
    fn canonical_shortcuts_include_no_repeat_and_emergency_stop() {
        assert_eq!(parse("F1"), Some((MOD_NOREPEAT, VK_F1)));
        assert_eq!(parse("F24"), Some((MOD_NOREPEAT, VK_F24)));
        assert_eq!(
            parse("Ctrl+Alt+End"),
            Some((MOD_NOREPEAT | MOD_CONTROL | MOD_ALT, VK_END))
        );
        assert_eq!(
            parse("Ctrl+Alt+Shift+A"),
            Some((MOD_NOREPEAT | MOD_CONTROL | MOD_ALT | MOD_SHIFT, VK_A))
        );
        assert_eq!(
            parse("Shift+Numpad9"),
            Some((MOD_NOREPEAT | MOD_SHIFT, VK_NUMPAD9))
        );
        assert_ne!(parse("Alt+9"), parse("Alt+Numpad9"));
    }

    #[test]
    fn bare_keys_keep_no_repeat() {
        for (key, vk) in [
            ("Q", VK_Q),
            ("9", VK_9),
            ("Numpad9", VK_NUMPAD9),
            ("Space", VK_SPACE),
            ("End", VK_END),
            ("ArrowUp", VK_UP),
            ("Esc", VK_ESCAPE),
        ] {
            assert_eq!(parse(key), Some((MOD_NOREPEAT, vk)), "{key}");
        }
    }

    #[test]
    fn reject_noncanonical_shortcuts() {
        for key in [
            "",
            "q",
            "Ctrl",
            "Numpad10",
            "F0",
            "F01",
            "F+1",
            "Ctrl+F25",
            "Alt+Ctrl+F1",
            "Ctrl+Ctrl+A",
            "Ctrl+",
            "Ctrl++A",
            "Ctrl+a",
            "Ctrl+Numpad10",
            "Alt+Esc ",
            "shift+Space",
            "Ctrl+未知",
        ] {
            assert_eq!(parse(key), None, "{key}");
        }
    }
}
