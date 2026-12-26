//! Thread-local registrations for the macro scheduler's Windows message queue.
#[cfg(windows)]
use windows::Win32::{
    Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, HWND},
    UI::{
        Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
            UnregisterHotKey, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
            VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_NUMPAD0, VK_PRIOR, VK_RETURN, VK_RIGHT,
            VK_SPACE, VK_TAB, VK_UP,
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

    pub(super) fn drain(&self) -> Vec<String> {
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
                events.push(key.clone());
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
    pub(super) fn drain(&self) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_9, VK_A, VK_F24, VK_NUMPAD9, VK_Q};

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
