//! Ordinary shortcuts belong to the scheduler. Emergency cancellation owns
//! a separate message queue so a stalled IPC handler cannot delay the stop.
use super::Stops;
use std::time::Instant;

pub(super) const STOP: &str = "Ctrl+Alt+End";

pub(super) struct Emergency {
    close: std::sync::mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Emergency {
    pub(super) fn listen(stops: Stops) -> Option<Self> {
        if !cfg!(windows) || cfg!(test) {
            return None;
        }
        Self::spawn(stops, |keys| keys.register(STOP).is_ok())
    }

    fn spawn(
        stops: Stops,
        register: impl FnOnce(&mut Hotkeys) -> bool + Send + 'static,
    ) -> Option<Self> {
        use std::sync::mpsc;
        use std::time::Duration;
        let (ready, status) = mpsc::channel();
        let (close, shutdown) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("macro-emergency".into())
            .spawn(move || {
                let mut keys = Hotkeys::default();
                if !register(&mut keys) || ready.send(()).is_err() {
                    return;
                }
                loop {
                    let quit = shutdown.recv_timeout(Duration::from_millis(8));
                    // Drain before disarming, including a notification racing
                    // the last completed job or a WebView reload.
                    if !keys.drain().is_empty() {
                        stops.emergency();
                    }
                    if !matches!(quit, Err(mpsc::RecvTimeoutError::Timeout)) {
                        return;
                    }
                }
            })
            .ok()?;
        status.recv().ok()?;
        Some(Self {
            close,
            thread: Some(thread),
        })
    }
}

impl Drop for Emergency {
    fn drop(&mut self) {
        let _ = self.close.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) struct Press {
    pub key: String,
    pub at: Instant,
    // Keep the OS clock for ordering against run boundaries. Reconstructing
    // an Instant from message age loses precision within a Windows tick.
    pub tick: u64,
}

pub(super) fn tick() -> u64 {
    #[cfg(windows)]
    unsafe {
        GetTickCount64()
    }
    #[cfg(not(windows))]
    {
        0
    } // No native hotkey events on these platforms.
}

#[cfg(windows)]
use windows::Win32::{
    Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, HWND},
    System::SystemInformation::GetTickCount64,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
            RegisterHotKey, UnregisterHotKey, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN,
            VK_END, VK_ESCAPE, VK_F1, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_NEXT, VK_NUMPAD0,
            VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
        },
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
    },
};

#[derive(Default)]
pub(super) struct Hotkeys {
    // Unregistered IDs stay reserved until the queue has been drained.
    #[cfg(windows)]
    ids: std::cell::RefCell<std::collections::HashMap<i32, Option<String>>>,
    // RegisterHotKey(None, ...) binds to the calling thread, including cleanup.
    thread: std::marker::PhantomData<*mut ()>,
}

#[cfg(windows)]
fn parse(key: &str) -> Option<(HOT_KEY_MODIFIERS, VIRTUAL_KEY)> {
    let mut modifiers = MOD_NOREPEAT;
    let mut main = key;
    for (prefix, flag) in [
        ("Ctrl+", MOD_CONTROL),
        ("Alt+", MOD_ALT),
        ("Shift+", MOD_SHIFT),
    ] {
        if let Some(rest) = main.strip_prefix(prefix) {
            modifiers |= flag;
            main = rest;
        }
    }
    let numbered = |prefix: &str| {
        let number = main.strip_prefix(prefix)?.parse::<u16>().ok()?;
        (format!("{prefix}{number}") == main).then_some(number)
    };
    if let Some(i @ 1..=24) = numbered("F") {
        return Some((modifiers, VIRTUAL_KEY(VK_F1.0 + i - 1)));
    }
    if let Some(i @ 0..=9) = numbered("Numpad") {
        return Some((modifiers, VIRTUAL_KEY(VK_NUMPAD0.0 + i)));
    }
    let vk = match main {
        "Space" => VK_SPACE,
        "Enter" => VK_RETURN,
        "Tab" => VK_TAB,
        "Backspace" => VK_BACK,
        "Insert" => VK_INSERT,
        "Delete" => VK_DELETE,
        "Home" => VK_HOME,
        "End" => VK_END,
        "PageUp" => VK_PRIOR,
        "PageDown" => VK_NEXT,
        "ArrowUp" => VK_UP,
        "ArrowDown" => VK_DOWN,
        "ArrowLeft" => VK_LEFT,
        "ArrowRight" => VK_RIGHT,
        "Esc" => VK_ESCAPE,
        _ => match main.as_bytes() {
            [c] if c.is_ascii_uppercase() || c.is_ascii_digit() => VIRTUAL_KEY((*c).into()),
            _ => return None,
        },
    };
    Some((modifiers, vk))
}

#[cfg(windows)]
impl Hotkeys {
    pub(super) fn register(&mut self, key: &str) -> Result<(), String> {
        let (modifiers, vk) = parse(key).ok_or("快捷键格式无效。")?;
        let ids = self.ids.get_mut();
        if ids.values().flatten().any(|s| s == key) {
            return Err(format!("快捷键 {key} 已绑定到其他宏。"));
        }
        let id = (0x4000..=0xbfff)
            .find(|id| !ids.contains_key(id))
            .ok_or("已达到可注册的快捷键数量上限。")?;
        unsafe { RegisterHotKey(None, id, modifiers, vk.0.into()) }.map_err(|err| {
            if err.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
                format!("快捷键 {key} 已被占用，请换一个。")
            } else {
                format!("无法注册快捷键 {key}。{err}")
            }
        })?;
        ids.insert(id, Some(key.to_owned()));
        Ok(())
    }

    pub(super) fn unregister(&mut self, key: &str) {
        for (&id, registered) in self.ids.get_mut() {
            if registered.as_deref() == Some(key) {
                let _ = unsafe { UnregisterHotKey(None, id) };
                *registered = None;
                break;
            }
        }
    }

    // Only query a shortcut already registered and reported by Windows.
    pub(super) fn held(key: &str) -> bool {
        let Some((flags, main)) = parse(key) else {
            return false;
        };
        let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) < 0 };
        down(main)
            && [
                (MOD_CONTROL, VK_CONTROL),
                (MOD_ALT, VK_MENU),
                (MOD_SHIFT, VK_SHIFT),
            ]
            .into_iter()
            .all(|(flag, key)| flags.0 & flag.0 == 0 || down(key))
    }

    pub(super) fn drain(&self) -> Vec<Press> {
        let mut events = Vec::new();
        let mut ids = self.ids.borrow_mut();
        let mut msg = MSG::default();
        // HWND(-1) only reads thread messages, leaving window messages alone.
        let thread = HWND(-1isize as _);
        while unsafe { PeekMessageW(&mut msg, Some(thread), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }
            .as_bool()
        {
            if msg.message == WM_HOTKEY
                && let Some(Some(key)) = ids.get(&(msg.wParam.0 as i32))
            {
                // Measure double presses from OS timestamps, including when
                // two messages arrive during a disk write. The counter wraps.
                let current = tick();
                let elapsed = (current as u32).wrapping_sub(msg.time);
                let now = Instant::now();
                events.push(Press {
                    key: key.clone(),
                    tick: current.saturating_sub(elapsed.into()),
                    at: now
                        .checked_sub(std::time::Duration::from_millis(elapsed.into()))
                        .unwrap_or(now),
                });
            }
        }
        ids.retain(|_, key| key.is_some());
        events
    }
}

#[cfg(windows)]
impl Drop for Hotkeys {
    fn drop(&mut self) {
        for (&id, key) in self.ids.get_mut() {
            if key.is_some() {
                let _ = unsafe { UnregisterHotKey(None, id) };
            }
        }
        self.drain();
    }
}

#[cfg(not(windows))]
impl Hotkeys {
    pub(super) fn register(&mut self, _: &str) -> Result<(), String> {
        Err("当前系统不支持全局快捷键。".into())
    }
    pub(super) fn unregister(&mut self, _: &str) {}
    pub(super) fn held(_: &str) -> bool {
        false
    }
    pub(super) fn drain(&self) -> Vec<Press> {
        Vec::new()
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
        let _listener = Emergency::spawn(stops.clone(), move |keys| {
            keys.drain();
            keys.ids.get_mut().insert(0x4000, Some(STOP.into()));
            tx.send(unsafe { GetCurrentThreadId() }).is_ok()
        })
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
