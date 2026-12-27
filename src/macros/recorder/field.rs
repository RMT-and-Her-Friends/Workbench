//! An opt-in, local observation of the selected window's focused editor.
//! No field values are added to list_controls, plugin callbacks or chat tools.
use super::{State, draft};
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, thread, time::Duration};
use windows::Win32::{System::Com::*, UI::Accessibility::*};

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
    let mut last = None;
    while !state.stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(85));
        if !state.active() {
            state.editing.store(true, Ordering::Release);
            previous = None;
            continue;
        }
        let (generation, window) = {
            let data = state.data();
            (data.generation, data.window.clone())
        };
        let Some(window) = window else { continue };
        let focus = focused(&api, state, &window);
        if !state.active() || state.data().generation != generation {
            previous = None;
            continue;
        }
        state
            .editing
            .store(!matches!(focus, Some(Focus::Other)), Ordering::Release);
        let Some(Focus::Edit(selector, text)) = focus else {
            previous = None;
            continue;
        };
        let prior = previous.replace((generation, selector.clone(), text.clone()));
        let Some((_, _, before)) = prior.filter(|(g, s, _)| *g == generation && s == &selector)
        else {
            last = None;
            continue;
        };
        if text == before {
            continue;
        }
        let mut data = state.data();
        if generation != data.generation
            || !window.target.recording_foreground()
            || data.paused_at.is_some()
        {
            continue;
        }
        let mut args = selector;
        let Some(tool) = draft::find(&state.tools, "uia", "set_control_value") else {
            return;
        };
        args["window_id"] = json!({"$window":window.title});
        args["value"] = json!(text);
        let choice = draft::variant(&tool.spec, args, "text", "填写控件");
        let event = json!({"variants":[choice],"selected":true,"note":""});
        let now = data.elapsed();
        // Consecutive changes to the same editor form one editable step.
        if last == Some(data.events.len()) {
            let row = data.events.last_mut().unwrap();
            let old = row.to_string().len();
            let mut updated = event;
            updated["gapMs"] = row["gapMs"].clone();
            let size = updated.to_string().len();
            if data.bytes.saturating_sub(old) + size > super::MAX_BYTES {
                data.warn("录制已达到容量上限，已停止采集。");
                state.stop.store(true, Ordering::Release);
                return;
            }
            *data.events.last_mut().unwrap() = updated;
            data.bytes = data.bytes.saturating_sub(old) + size;
            data.last_ms = now;
        } else if !data.push(event, now, now, None) {
            state.stop.store(true, Ordering::Release);
            return;
        }
        last = Some(data.events.len());
    }
}
