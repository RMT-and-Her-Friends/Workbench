// Platform-owned native registrations. One queue per service connection,
// one independent queue for emergency cancellation.
use std::time::Instant;

pub(crate) const STOP: &str = "Ctrl+Alt+End";

pub(crate) struct Emergency {
    close: std::sync::mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Emergency {
    pub(crate) fn listen(stop: impl Fn() + Send + 'static) -> Option<Self> {
        if !cfg!(windows) || cfg!(test) {
            return None;
        }
        Self::spawn(stop, |keys| keys.register(STOP).is_ok())
    }

    pub(crate) fn spawn(
        stop: impl Fn() + Send + 'static,
        register: impl FnOnce(&mut Hotkeys) -> bool + Send + 'static,
    ) -> Option<Self> {
        use std::sync::mpsc;
        use std::time::Duration;
        let (ready, status) = mpsc::channel();
        let (close, shutdown) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("platform-emergency".into())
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
                        stop();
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

pub(crate) struct Press {
    pub key: String,
    pub at: Instant,
    // Keep the OS clock for ordering against run boundaries. Reconstructing
    // an Instant from message age loses precision within a Windows tick.
    pub tick: u64,
}

pub(crate) fn tick() -> u64 {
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
pub(crate) struct Hotkeys {
    // Unregistered IDs stay reserved until the queue has been drained.
    #[cfg(windows)]
    pub(crate) ids: std::cell::RefCell<std::collections::HashMap<i32, Option<String>>>,
    // RegisterHotKey(None, ...) binds to the calling thread, including cleanup.
    thread: std::marker::PhantomData<*mut ()>,
}

#[cfg(windows)]
pub(crate) fn parse(key: &str) -> Option<(HOT_KEY_MODIFIERS, VIRTUAL_KEY)> {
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
    pub(crate) fn register(&mut self, key: &str) -> Result<(), String> {
        let (modifiers, vk) = parse(key).ok_or("快捷键格式无效。")?;
        let ids = self.ids.get_mut();
        if ids.values().flatten().any(|s| s == key) {
            return Err(format!("快捷键 {key} 已绑定到其他操作。"));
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

    pub(crate) fn unregister(&mut self, key: &str) {
        for (&id, registered) in self.ids.get_mut() {
            if registered.as_deref() == Some(key) {
                let _ = unsafe { UnregisterHotKey(None, id) };
                *registered = None;
                break;
            }
        }
    }

    // Only query a shortcut already registered and reported by Windows.
    pub(crate) fn held(key: &str) -> bool {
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

    pub(crate) fn drain(&self) -> Vec<Press> {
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
    pub(crate) fn register(&mut self, _: &str) -> Result<(), String> {
        Err("当前系统不支持全局快捷键。".into())
    }
    pub(crate) fn unregister(&mut self, _: &str) {}
    pub(crate) fn held(_: &str) -> bool {
        false
    }
    pub(crate) fn drain(&self) -> Vec<Press> {
        Vec::new()
    }
}
