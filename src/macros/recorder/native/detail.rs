//! Sample only opted-in key categories. As in smart recording, never adopt
//! a press already in progress after focus, a pause or a protected field.
use super::super::track::{Precision, Track};
use super::{Content, NAVIGATION, ORDINARY, *};
use windows::Win32::System::SystemInformation::GetTickCount64;

#[derive(Default)]
pub(super) struct Detail {
    track: Track,
    ready: bool,
    gate: Gate,
    last_free: Option<((i32, i32), u32)>,
    wheel: Mouse,
}

// When a modifier or an editable field changes which categories can be
// sampled, keys already down in a newly allowed category are not new presses.
#[derive(Default)]
struct Gate {
    enabled: [bool; 3],
    blocked: Vec<String>,
}

fn selected(
    gate: &mut Gate,
    content: Content,
    down: impl Fn(VIRTUAL_KEY) -> bool,
) -> Option<Vec<String>> {
    let unsupported = || down(VK_LWIN) || down(VK_RWIN) || down(VK_RMENU);
    if unsupported() {
        return None;
    }
    let modifiers = || [down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT)];
    let mods = modifiers();
    let [ctrl, alt, shift] = mods;
    let shortcut = ctrl || alt || shift;
    let mut keys = Vec::new();
    let use_group = |enabled| if shortcut { content.shortcut } else { enabled };
    let enabled = [
        use_group(content.navigation),
        use_group(content.function),
        if ctrl || alt {
            content.shortcut
        } else {
            content.ordinary
        },
    ];
    if enabled[0] {
        for &(vk, name) in NAVIGATION {
            if down(vk) {
                keys.push(name.to_string())
            }
        }
    }
    if enabled[1] {
        for n in VK_F1.0..=VK_F24.0 {
            if down(VIRTUAL_KEY(n)) {
                keys.push(format!("F{}", n - VK_F1.0 + 1))
            }
        }
    }
    if enabled[2] {
        for c in ('A'..='Z').chain('0'..='9') {
            if down(VIRTUAL_KEY(c as u16)) {
                keys.push(c.to_string())
            }
        }
        for &(vk, name) in ORDINARY {
            if down(vk) {
                keys.push(name.to_string())
            }
        }
    }
    if unsupported()
        || mods != modifiers()
        || keys.iter().any(|s| match s.as_str() {
            "Escape" => ctrl || alt,
            "Tab" | "Delete" => alt,
            "End" => ctrl && alt,
            _ => false,
        })
    {
        return None;
    }
    gate.blocked.retain(|key| keys.contains(key));
    for key in &keys {
        let category = if NAVIGATION.iter().any(|(_, name)| *name == key) {
            0
        } else if key.starts_with('F') && key.len() > 1 {
            1
        } else {
            2
        };
        if !gate.enabled[category] && !gate.blocked.contains(key) {
            gate.blocked.push(key.clone())
        }
    }
    gate.enabled = enabled;
    keys.retain(|key| !gate.blocked.contains(key));
    if shortcut && (content.shortcut || !keys.is_empty()) {
        for (name, pressed) in ["Ctrl", "Alt", "Shift"].into_iter().zip(mods).rev() {
            if pressed {
                keys.insert(0, name.to_owned())
            }
        }
    }
    Some(keys)
}

impl Detail {
    pub fn active(&self) -> bool {
        self.track.active()
    }
    pub fn conflict(&mut self, keys: &mut Self, state: &State) {
        // A desktop pointer has no stable client. Never split a combined
        // gesture into an unmodified click followed by unrelated keystrokes.
        *self = Self::default();
        *keys = Self::default();
        state.data().warn(
            "已跳过桌面上键盘与鼠标重叠的操作。需要保留组合轨迹时，请使用跟随前台窗口或指定窗口。",
        );
    }
    pub fn reset(&mut self, state: &State) {
        self.track.interrupt();
        self.warn(state);
        *self = Self::default();
    }
    pub fn warn(&mut self, state: &State) {
        if let Some(message) = self.track.warning() {
            state.data().warn(message)
        }
    }
    pub fn focus_lost(&mut self, state: &State) {
        if self.track.keyboard() {
            self.reset(state)
        }
        self.gate = Gate::default();
        self.ready = false;
    }
    pub fn keyboard(
        &mut self,
        state: &State,
        content: Content,
        emit: &mut impl FnMut(&str, Value) -> bool,
    ) -> bool {
        let Some(keys) = selected(&mut self.gate, content, |key| unsafe {
            GetAsyncKeyState(key.0.into()) < 0
        }) else {
            self.focus_lost(state);
            return true;
        };
        if !self.ready {
            self.ready = keys.is_empty();
            return true;
        }
        if !keys.is_empty() && !state.active() {
            self.focus_lost(state);
            return true;
        }
        let event = self
            .track
            .update_keys(unsafe { GetTickCount64() } as u32, keys);
        self.warn(state);
        // Never emit a standalone modifier when "shortcut" was selected.
        if let Some(args) = event
            && args["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| !matches!(e["key"].as_str(), Some("Ctrl" | "Shift" | "Alt")))
        {
            return emit("input_track", args);
        }
        true
    }

    pub fn mouse(
        &mut self,
        state: &State,
        point: (i32, i32),
        flags: u32,
        delta: i32,
        time: u32,
        emit: &mut impl FnMut(&str, Value) -> bool,
    ) -> bool {
        let c = state.content;
        let name = if state.desktop {
            "screen_track"
        } else {
            "input_track"
        };
        if flags != 0 {
            self.last_free = None
        }
        if c.click || c.drag {
            for (button, down, up) in [
                ("left", RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP),
                (
                    "right",
                    RI_MOUSE_RIGHT_BUTTON_DOWN,
                    RI_MOUSE_RIGHT_BUTTON_UP,
                ),
                (
                    "middle",
                    RI_MOUSE_MIDDLE_BUTTON_DOWN,
                    RI_MOUSE_MIDDLE_BUTTON_UP,
                ),
            ] {
                for (mask, pressed) in [(down, true), (up, false)] {
                    if flags & mask == 0 {
                        continue;
                    }
                    if pressed && !self.track.active() && !emit("pointer_down", Value::Null) {
                        return false;
                    }
                    if let Some(args) = self.track.pointer(time, point, button, pressed, c)
                        && !emit(name, args)
                    {
                        return false;
                    }
                }
            }
        }
        if c.wheel
            && flags & (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) != 0
            && let Some((_, args)) = self.wheel.update(
                point,
                flags & (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL),
                delta,
                time,
            )
        {
            if self.track.active() {
                self.track.scroll(time, args)
            } else {
                let mut scroll = args;
                scroll["action"] = json!("scroll");
                scroll["at_ms"] = json!(0);
                if !emit(name, json!({"events":[scroll]})) {
                    return false;
                }
            }
        }
        let raw = state.precision == Precision::Raw;
        if flags == 0 {
            if self.track.dragging() && c.drag || c.movement && self.track.active() {
                self.track.movement(time, point, raw);
            } else if self.track.dragging() {
                // A drag returning to its origin must not become a click.
                self.track.check_drag(point);
            } else if c.movement
                && self
                    .last_free
                    .is_none_or(|(p, t)| p != point && (raw || time.wrapping_sub(t) >= 16))
            {
                self.last_free = Some((point, time));
                return emit("track_move", json!({"x":point.0,"y":point.1,"time":time}));
            }
        }
        self.warn(state);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modifiers_and_edit_changes_never_adopt_a_preexisting_printable_key() {
        let mut gate = Gate::default();
        let ordinary = Content {
            ordinary: true,
            ..Default::default()
        };
        let shortcut = Content {
            shortcut: true,
            ..Default::default()
        };
        let mut read = |c, pressed: &[VIRTUAL_KEY]| {
            selected(&mut gate, c, |vk| pressed.contains(&vk)).unwrap()
        };
        assert!(read(ordinary, &[]).is_empty());
        assert!(read(ordinary, &[VK_CONTROL, VK_C]).is_empty());
        assert!(read(ordinary, &[VK_C]).is_empty());
        assert!(read(ordinary, &[VK_C]).is_empty());
        assert!(read(ordinary, &[]).is_empty());
        assert_eq!(read(ordinary, &[VK_C]), ["C"]);
        assert!(read(shortcut, &[VK_A]).is_empty());
        assert_eq!(read(shortcut, &[VK_A, VK_CONTROL]), ["Ctrl"]);
        assert_eq!(read(shortcut, &[VK_CONTROL]), ["Ctrl"]);
        assert_eq!(read(shortcut, &[VK_CONTROL, VK_A]), ["Ctrl", "A"]);
        assert!(read(Content::default(), &[VK_A]).is_empty());
        assert!(read(ordinary, &[VK_A]).is_empty());
    }

    #[test]
    fn precise_keys_obey_opt_in_even_with_shift_or_altgr() {
        let c = Content {
            shortcut: true,
            ..Default::default()
        };
        for modifier in [VK_SHIFT, VK_RMENU] {
            let keys = selected(&mut Gate::default(), c, |vk| {
                assert!(!(VK_A.0..=VK_Z.0).contains(&vk.0));
                assert_ne!(vk, VK_SPACE);
                modifier == vk
            });
            assert!(keys.is_none_or(|v| v == ["Shift"]));
        }
        let mut gate = Gate::default();
        selected(&mut gate, c, |vk| vk == VK_CONTROL);
        assert_eq!(
            selected(&mut gate, c, |vk| [VK_CONTROL, VK_A, VK_B].contains(&vk)).unwrap(),
            ["Ctrl", "A", "B"]
        );
        assert!(
            selected(&mut gate, c, |vk| [VK_CONTROL, VK_MENU, VK_END]
                .contains(&vk))
            .is_none()
        );
    }
}
