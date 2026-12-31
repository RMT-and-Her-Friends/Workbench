//! An opt-in, local observation of the selected window's focused editor.
//! No field values are added to list_controls, plugin callbacks or chat tools.
mod conflict;
use super::{Data, State, draft};
use conflict::Change;
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, thread, time::Duration};
use windows::Win32::{System::Com::*, UI::Accessibility::*};

// UI Automation can finish after focus has moved within one HWND. Ordinary
// key fragments stay private until a *subsequent* sample confirms the field.
// Pending indexes are stable until the final draft is materialized.
#[derive(Default)]
pub(super) struct Typing {
    revision: u64,
    pub allowed: bool,
    pending: Vec<usize>,
    pub edits: conflict::Edits,
}
impl Typing {
    pub fn stage(&mut self, index: usize) {
        self.pending.push(index)
    }
    pub fn revoke(&mut self, events: &mut [Value]) {
        self.allowed = false;
        self.revision = self.revision.wrapping_add(1);
        for index in self.pending.drain(..) {
            events[index] = Value::Null
        }
    }
    fn confirm(&mut self, revision: u64, count: usize) {
        if revision == self.revision {
            self.allowed = true;
            self.pending.retain(|index| *index >= count);
        }
    }
}

pub(super) fn ordinary(name: &str, args: &Value) -> bool {
    let printable = |key: &Value| {
        key.as_str()
            .is_some_and(|k| k.len() == 1 || super::native::ORDINARY.iter().any(|(_, n)| *n == k))
    };
    match name {
        "press_key" | "key_chord" => {
            printable(&args["key"])
                && args["modifiers"]
                    .as_array()
                    .is_none_or(|v| v.iter().all(|m| m == "Shift"))
        }
        "input_track" => {
            let mut modifiers = 0;
            for e in args["events"].as_array().into_iter().flatten() {
                let key = &e["key"];
                if key == "Ctrl" || key == "Alt" {
                    if e["action"] == "key_down" {
                        modifiers += 1
                    } else {
                        modifiers -= 1
                    }
                } else if modifiers == 0 && e["action"] == "key_down" && printable(key) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

enum Focus {
    Private,
    Other,
    Edit(Value, String),
}

// Check the focused element's ancestry before requesting its value. A
// framework such as WPF may use one HWND for every editor in the window.
fn focused(api: &IUIAutomation2, state: &State, window: &super::Binding) -> Option<Focus> {
    unsafe {
        let root = api.ElementFromHandle(window.target.hwnd()).ok()?;
        let node = api.GetFocusedElement().ok()?;
        let walker = api.ControlViewWalker().ok()?;
        let mut ancestor = node.clone();
        let mut selector = json!({"control_type":"Edit"});
        let mut parent = false;
        for depth in 0..=32 {
            if ancestor.CurrentIsPassword().ok()?.as_bool() {
                return Some(Focus::Private);
            }
            if api.CompareElements(&ancestor, &root).ok()?.as_bool() {
                if !state.content.text || node.CurrentControlType().ok()? != UIA_EditControlTypeId {
                    return Some(Focus::Other);
                }
                if selector["automation_id"].is_null() && selector["name"].is_null() {
                    state
                        .data()
                        .warn("输入框缺少 ID 或名称，无法生成填写控件步骤。");
                    return Some(Focus::Other);
                }
                if !node.CurrentHasKeyboardFocus().ok()?.as_bool()
                    || node.CurrentIsOffscreen().ok()?.as_bool()
                    || !node.CurrentIsEnabled().ok()?.as_bool()
                    || !state.active()
                {
                    return None;
                }
                let Ok(pattern) =
                    node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                else {
                    return Some(Focus::Other);
                };
                if pattern.CurrentIsReadOnly().ok()?.as_bool() {
                    return Some(Focus::Other);
                }
                if node.CurrentIsPassword().ok()?.as_bool() {
                    return Some(Focus::Private);
                }
                let value = String::from_utf16(&pattern.CurrentValue().ok()?).ok()?;
                if value.contains('\0')
                    || value.chars().count() > 16384
                    || !node.CurrentHasKeyboardFocus().ok()?.as_bool()
                {
                    return None;
                }
                return Some(Focus::Edit(selector, value));
            }
            if state.content.text && !parent {
                let id = String::from_utf16(&ancestor.CurrentAutomationId().ok()?).ok()?;
                let name = String::from_utf16(&ancestor.CurrentName().ok()?).ok()?;
                let (id_key, name_key) = if depth == 0 {
                    ("automation_id", "name")
                } else {
                    ("parent_id", "parent_name")
                };
                for (key, label) in [(id_key, id), (name_key, name)] {
                    if !label.trim().is_empty()
                        && !label.contains('\0')
                        && label.chars().count() <= 512
                    {
                        selector[key] = json!(label);
                        parent |= depth > 0;
                    }
                }
            }
            ancestor = walker.GetParentElement(&ancestor).ok()?;
        }
    }
    None
}

pub(super) fn sample(state: &State) {
    let Ok(_apartment) =
        (unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }).map(|_| Apartment)
    else {
        state
            .data()
            .warn("无法检查当前输入框，已跳过普通按键和文字。");
        return;
    };
    let Ok(api): windows::core::Result<IUIAutomation2> =
        (unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) })
    else {
        state
            .data()
            .warn("无法检查当前输入框，已跳过普通按键和文字。");
        return;
    };
    unsafe {
        let _ = api.SetConnectionTimeout(1000);
        let _ = api.SetTransactionTimeout(1000);
    }
    let mut previous = None;
    let mut focused_since = 0;
    let mut last = None;
    while !state.stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(85));
        if !state.active() {
            state.data().revoke_typing();
            previous = None;
            continue;
        }
        let (generation, window, revision, count, sampled) = {
            let data = state.data();
            (
                data.generation,
                data.window.clone(),
                data.typing.revision,
                data.events.len(),
                data.elapsed(),
            )
        };
        let Some(window) = window else { continue };
        let focus = focused(&api, state, &window);
        if !state.active() {
            state.data().revoke_typing();
            previous = None;
            continue;
        }
        let mut data = state.data();
        if data.generation != generation || data.typing.revision != revision {
            previous = None;
            continue;
        }
        if matches!(focus, Some(Focus::Other)) {
            data.typing.confirm(revision, count);
        } else {
            data.revoke_typing();
        }
        let Some(Focus::Edit(selector, text)) = focus else {
            previous = None;
            continue;
        };
        let prior = previous.replace((
            data.typing.revision,
            selector.clone(),
            text.clone(),
            sampled,
        ));
        let Some((_, _, before, from)) =
            prior.filter(|(r, s, _, _)| *r == revision && s == &selector)
        else {
            focused_since = sampled;
            last = None;
            continue;
        };
        if text == before {
            continue;
        }
        if !window.target.recording_foreground() || data.paused_at.is_some() {
            continue;
        }
        let Some(tool) = draft::find(&state.tools, "uia", "set_control_value") else {
            return;
        };
        let change = Change {
            generation,
            focused_since,
            from,
            until: data.elapsed(),
        };
        let mut args = selector;
        args["window_id"] = json!({"$window":window.selector});
        args["value"] = json!(text);
        if !fill(&mut data, &mut last, &tool.spec, args, change) {
            state.stop.store(true, Ordering::Release);
            return;
        }
    }
}

fn fill(
    data: &mut Data,
    last: &mut Option<usize>,
    spec: &Value,
    args: Value,
    change: Change,
) -> bool {
    let now = change.until;
    let captured = json!({"name":"set_control_value","args":args});
    let choice = draft::variant(spec, args, "text", "填写控件");
    let mut event = json!({"event":captured,"variants":[choice],"selected":true,"note":""});
    // Consecutive changes to the same editor form one editable step.
    if *last == Some(data.events.len()) {
        let row = data.events.last_mut().unwrap();
        let old = row.to_string().len();
        event["gapMs"] = row["gapMs"].clone();
        let size = event.to_string().len();
        if data.bytes.saturating_sub(old) + size > super::MAX_BYTES {
            data.warn("录制已达到容量上限，已停止采集。");
            return false;
        }
        *row = event;
        data.bytes = data.bytes.saturating_sub(old) + size;
        data.last_ms = now;
    } else if !data.push(event, now, now, None) {
        return false;
    }
    *last = Some(data.events.len());
    data.typing.edits.changed(change);
    true
}

#[cfg(test)]
mod tests {
    use super::super::{Entry, Snapshot};
    use super::*;
    use std::sync::Arc;

    fn keyboard(name: &str, args: Value) -> Value {
        let tool = Entry {
            spec: json!({"group":"input","rawName":name}),
            invoke: Arc::new(|_, _| panic!("a draft must not play input")),
            remember: None,
        };
        if name == "input_track" {
            draft::track(&[tool], name, args, None, None)
        } else {
            draft::input(&[tool], None, false, name, args, &Snapshot::default())
        }
    }

    #[test]
    fn edit_and_key_order_never_defaults_to_replaying_the_same_change_twice() {
        for key in [
            keyboard(
                "key_chord",
                json!({"modifiers":["Ctrl"],"key":"V","hold_ms":60}),
            ),
            keyboard("press_key", json!({"key":"Delete","hold_ms":60})),
            keyboard(
                "input_track",
                json!({"events":[
                    {"action":"key_down","key":"Ctrl","at_ms":0},
                    {"action":"key_down","key":"V","at_ms":10},
                    {"action":"key_up","key":"V","at_ms":50},
                    {"action":"key_up","key":"Ctrl","at_ms":60}
                ]}),
            ),
        ] {
            for release in [180, 220] {
                let mut data = Data::new();
                if release < 200 {
                    assert!(data.push(key.clone(), release - 60, release, None));
                }
                assert!(fill(
                    &mut data,
                    &mut None,
                    &json!({"rawName":"set_control_value"}),
                    json!({"automation_id":"edit","value":"demo"}),
                    Change {
                        generation: 0,
                        focused_since: 5,
                        from: 110,
                        until: 200
                    }
                ));
                if release > 200 {
                    assert!(data.push(key.clone(), release - 60, release, None));
                }
                let draft = data.draft();
                let rows = draft["events"].as_array().unwrap();
                assert_eq!(rows.len(), 2);
                let index = usize::from(release > 200);
                assert_eq!(rows[1 - index]["selected"], true);
                assert_eq!(rows[index]["variants"], key["variants"]);
                assert_eq!(rows[index]["selected"], false, "{draft}");
                assert!(rows[index]["note"].as_str().unwrap().contains("填写"));
                assert_eq!(rows[1]["gapMs"], if release < 200 { 20 } else { 0 });
            }
        }
    }

    #[test]
    fn edits_require_the_same_focus_and_actual_overlap_even_for_coalesced_changes() {
        let mut data = Data::new();
        let mut last = None;
        for (value, from, until) in [("ab", 90, 150), ("a", 320, 400)] {
            assert!(fill(
                &mut data,
                &mut last,
                &json!({"rawName":"set_control_value"}),
                json!({"automation_id":"edit","value":value}),
                Change {
                    generation: 0,
                    focused_since: 75,
                    from,
                    until
                }
            ));
        }
        // Late track releases. Ctrl alone can span the entire observation.
        for (down, up) in [(50, 100), (100, 140), (200, 230), (330, 390), (410, 430)] {
            let track = keyboard(
                "input_track",
                json!({"events":[
                    {"action":"key_down","key":"Ctrl","at_ms":0},
                    {"action":"key_down","key":"Backspace","at_ms":down},
                    {"action":"key_up","key":"Backspace","at_ms":up},
                    {"action":"key_up","key":"Ctrl","at_ms":450}
                ]}),
            );
            assert!(data.push(track, 0, 450, None));
        }
        data.generation += 1;
        assert!(data.push(
            keyboard("press_key", json!({"key":"Delete"})),
            400,
            470,
            None
        ));
        let draft = data.draft();
        let rows = draft["events"].as_array().unwrap();
        assert_eq!(rows[0]["variants"][0]["step"]["args"]["value"], "a");
        assert_eq!(
            rows[0]["event"]["args"],
            json!({"automation_id":"edit","value":"a"})
        );
        assert_eq!(rows[0]["gapMs"], 150);
        assert_eq!(
            rows.iter()
                .map(|row| row["selected"] == true)
                .collect::<Vec<_>>(),
            [true, true, false, true, false, true, true]
        );
    }

    #[test]
    fn an_edit_does_not_hide_other_commands_or_split_mixed_tracks() {
        let mut data = Data::new();
        for key in [
            keyboard("press_key", json!({"key":"ArrowLeft"})),
            keyboard("key_chord", json!({"key":"A","modifiers":["Ctrl"]})),
            keyboard("key_chord", json!({"key":"C","modifiers":["Ctrl"]})),
            keyboard("key_chord", json!({"key":"V","modifiers":["Alt"]})),
            keyboard(
                "input_track",
                json!({"events":[
                    {"action":"key_down","key":"Ctrl","at_ms":0},
                    {"action":"key_down","key":"V","at_ms":10},
                    {"action":"key_up","key":"V","at_ms":20},
                    {"action":"key_down","key":"S","at_ms":30},
                    {"action":"key_up","key":"S","at_ms":40},
                    {"action":"key_up","key":"Ctrl","at_ms":50}
                ]}),
            ),
        ] {
            assert!(data.push(key, 100, 150, None));
        }
        assert!(fill(
            &mut data,
            &mut None,
            &json!({"rawName":"set_control_value"}),
            json!({"automation_id":"edit","value":"changed"}),
            Change {
                generation: 0,
                focused_since: 0,
                from: 85,
                until: 170
            }
        ));
        assert!(
            data.draft()["events"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["selected"] == true)
        );
    }

    #[test]
    fn a_stale_focus_result_never_releases_an_unverified_key() {
        let mut guard = Typing::default();
        let mut events = vec![json!("accepted"), json!("pending"), json!("not a key")];
        guard.confirm(0, 0);
        guard.stage(0);
        guard.stage(1);
        guard.confirm(0, 1);
        guard.revoke(&mut events);
        guard.confirm(0, 3);
        assert!(!guard.allowed);
        assert_eq!(
            events,
            vec![json!("accepted"), Value::Null, json!("not a key")]
        );
        assert!(ordinary("press_key", &json!({"key":"A"})));
        assert!(!ordinary("press_key", &json!({"key":"F2"})));
        assert!(!ordinary(
            "key_chord",
            &json!({"key":"A","modifiers":["Ctrl"]})
        ));
        assert!(ordinary(
            "input_track",
            &json!({"events":[
                {"action":"key_down","key":"Ctrl"},{"action":"key_down","key":"C"},
                {"action":"key_up","key":"Ctrl"},{"action":"key_down","key":"Comma"}
            ]})
        ));
    }
}
