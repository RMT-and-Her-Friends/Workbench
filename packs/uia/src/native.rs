//! A single MTA call owns the complete UIA session. Never retain a COM element
//! between requests, even if two calls have the same selector.
use crate::controls::{Action, Args, DEPTH, Identity, MAX_FIELD, MAX_TEXT};
use rmt_window::Target;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::*,
    },
    core::BSTR,
};

const STALE: &str = "控件树已改变或无法完整读取，请重新选择控件。";
const LIMIT: usize = 512;
const DISABLED: &str = "控件已禁用或不可见。";
type Element = IUIAutomationElement;
type Result<T> = std::result::Result<T, String>;

fn read<T>(result: windows::core::Result<T>) -> Result<T> {
    result.map_err(|_| STALE.to_owned())
}

// A successful COM navigation call returns a null pointer at the end of a
// branch. windows-rs represents this as Error::empty(). Real errors abort.
fn navigate(result: windows::core::Result<Element>) -> Result<Option<Element>> {
    match result {
        Ok(node) => Ok(Some(node)),
        Err(e) if e.code().0 == 0 => Ok(None),
        Err(_) => Err(STALE.into()),
    }
}

#[allow(non_upper_case_globals)]
fn type_name(id: UIA_CONTROLTYPE_ID) -> String {
    match id {
        UIA_AppBarControlTypeId => "AppBar",
        UIA_ButtonControlTypeId => "Button",
        UIA_CalendarControlTypeId => "Calendar",
        UIA_CheckBoxControlTypeId => "CheckBox",
        UIA_ComboBoxControlTypeId => "ComboBox",
        UIA_CustomControlTypeId => "Custom",
        UIA_DataGridControlTypeId => "DataGrid",
        UIA_DataItemControlTypeId => "DataItem",
        UIA_DocumentControlTypeId => "Document",
        UIA_EditControlTypeId => "Edit",
        UIA_GroupControlTypeId => "Group",
        UIA_HeaderControlTypeId => "Header",
        UIA_HeaderItemControlTypeId => "HeaderItem",
        UIA_HyperlinkControlTypeId => "Hyperlink",
        UIA_ImageControlTypeId => "Image",
        UIA_ListControlTypeId => "List",
        UIA_ListItemControlTypeId => "ListItem",
        UIA_MenuBarControlTypeId => "MenuBar",
        UIA_MenuControlTypeId => "Menu",
        UIA_MenuItemControlTypeId => "MenuItem",
        UIA_PaneControlTypeId => "Pane",
        UIA_ProgressBarControlTypeId => "ProgressBar",
        UIA_RadioButtonControlTypeId => "RadioButton",
        UIA_ScrollBarControlTypeId => "ScrollBar",
        UIA_SemanticZoomControlTypeId => "SemanticZoom",
        UIA_SeparatorControlTypeId => "Separator",
        UIA_SliderControlTypeId => "Slider",
        UIA_SpinnerControlTypeId => "Spinner",
        UIA_SplitButtonControlTypeId => "SplitButton",
        UIA_StatusBarControlTypeId => "StatusBar",
        UIA_TabControlTypeId => "Tab",
        UIA_TabItemControlTypeId => "TabItem",
        UIA_TableControlTypeId => "Table",
        UIA_TextControlTypeId => "Text",
        UIA_ThumbControlTypeId => "Thumb",
        UIA_TitleBarControlTypeId => "TitleBar",
        UIA_ToolBarControlTypeId => "ToolBar",
        UIA_ToolTipControlTypeId => "ToolTip",
        UIA_TreeControlTypeId => "Tree",
        UIA_TreeItemControlTypeId => "TreeItem",
        UIA_WindowControlTypeId => "Window",
        _ => return id.0.to_string(),
    }
    .into()
}

// with_target enters per-monitor DPI awareness, so both APIs use physical pixels.
fn client_origin(target: &Target) -> Option<POINT> {
    target.check_size().ok()?;
    let mut origin = POINT::default();
    unsafe { ClientToScreen(target.hwnd(), &mut origin) }
        .as_bool()
        .then_some(origin)
}

#[derive(Serialize)]
struct Bounds {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

fn relative_bounds(rect: RECT, origin: POINT) -> Option<Bounds> {
    (rect.left < rect.right && rect.top < rect.bottom).then(|| Bounds {
        left: i64::from(rect.left) - i64::from(origin.x),
        top: i64::from(rect.top) - i64::from(origin.y),
        right: i64::from(rect.right) - i64::from(origin.x),
        bottom: i64::from(rect.bottom) - i64::from(origin.y),
    })
}

#[derive(Serialize)]
struct Control {
    #[serde(flatten)]
    identity: Identity,
    depth: usize,
    enabled: bool,
    offscreen: bool,
    can_invoke: bool,
    can_set_value: bool,
    can_toggle: bool,
    can_select: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    toggle_state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected: Option<bool>,
}

fn toggle_state(state: ToggleState) -> Result<(&'static str, Option<bool>)> {
    match state.0 {
        0 => Ok(("off", Some(false))),
        1 => Ok(("on", Some(true))),
        2 => Ok(("indeterminate", None)),
        _ => Err(STALE.into()),
    }
}

fn label(s: BSTR) -> Result<String> {
    let s = String::from_utf16(&s).map_err(|_| STALE)?;
    if s.contains('\0') || s.chars().count() > MAX_FIELD {
        return Err("控件标识过长或含有无效字符，无法可靠匹配。".into());
    }
    Ok(s)
}

impl Control {
    fn cached(
        node: &Element,
        depth: usize,
        parent: Option<&Identity>,
        origin: Option<POINT>,
    ) -> Result<Self> {
        unsafe {
            let identity = Identity {
                name: label(read(node.CachedName())?)?,
                automation_id: label(read(node.CachedAutomationId())?)?,
                control_type: type_name(read(node.CachedControlType())?),
                parent_id: parent.map(|p| p.automation_id.clone()).unwrap_or_default(),
                parent_name: parent.map(|p| p.name.clone()).unwrap_or_default(),
            };
            let can_invoke = node
                .GetCachedPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .is_ok();
            let can_set_value = node
                .GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|p| p.CachedIsReadOnly())
                .is_ok_and(|r| !r.as_bool());
            let toggle = node
                .GetCachedPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                .ok();
            let state = toggle
                .as_ref()
                .and_then(|p| p.CachedToggleState().ok())
                .and_then(|s| toggle_state(s).ok());
            let selection = node
                .GetCachedPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                .ok();
            Ok(Self {
                identity,
                depth,
                enabled: read(node.CachedIsEnabled())?.as_bool(),
                offscreen: read(node.CachedIsOffscreen())?.as_bool(),
                can_invoke,
                can_set_value,
                bounds: origin
                    .and_then(|p| relative_bounds(node.CachedBoundingRectangle().ok()?, p)),
                can_toggle: toggle.is_some(),
                can_select: selection.is_some(),
                toggle_state: state.map(|s| s.0),
                checked: state.and_then(|s| s.1),
                selected: selection
                    .and_then(|p| p.CachedIsSelected().ok())
                    .map(|b| b.as_bool()),
            })
        }
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Scan<'a> {
    walker: IUIAutomationTreeWalker,
    cache: IUIAutomationCacheRequest,
    stop: &'a AtomicBool,
    started: Instant,
    selector: Option<&'a Args>,
    origin: Option<POINT>,
    controls: Vec<Control>,
    matched: Option<Element>,
    path: Vec<Identity>,
    matched_path: Option<Vec<Identity>>,
    contains_password: bool,
    visited: usize,
    truncated: bool,
}

impl<'a> Scan<'a> {
    fn new(
        api: &IUIAutomation2,
        stop: &'a AtomicBool,
        selector: Option<&'a Args>,
        origin: Option<POINT>,
    ) -> Result<Self> {
        unsafe {
            let cache = read(api.CreateCacheRequest())?;
            let origin =
                origin.filter(|_| cache.AddProperty(UIA_BoundingRectanglePropertyId).is_ok());
            for property in [
                UIA_NamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_ControlTypePropertyId,
                UIA_IsPasswordPropertyId,
                UIA_IsEnabledPropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_ValueIsReadOnlyPropertyId,
                UIA_SelectionItemIsSelectedPropertyId,
                UIA_ToggleToggleStatePropertyId,
            ] {
                read(cache.AddProperty(property))?;
            }
            for pattern in [
                UIA_InvokePatternId,
                UIA_ValuePatternId,
                UIA_SelectionItemPatternId,
                UIA_TogglePatternId,
            ] {
                read(cache.AddPattern(pattern))?;
            }
            Ok(Self {
                walker: read(api.ControlViewWalker())?,
                cache,
                stop,
                selector,
                origin,
                started: Instant::now(),
                controls: Vec::new(),
                matched: None,
                path: Vec::new(),
                matched_path: None,
                contains_password: false,
                visited: 0,
                truncated: false,
            })
        }
    }

    fn check(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        if self.started.elapsed() > Duration::from_secs(12) {
            return Err("读取控件树超时。".into());
        }
        Ok(())
    }

    fn children(&mut self, root: &Element, inside_match: bool) -> Result<()> {
        self.check()?;
        let depth = self.path.len() + 1;
        unsafe {
            let mut next = navigate(
                self.walker
                    .GetFirstChildElementBuildCache(root, &self.cache),
            )?;
            while let Some(node) = next {
                self.check()?;
                if self.visited >= LIMIT || depth > DEPTH {
                    self.truncated = true;
                    break;
                }
                self.visited += 1;
                if read(node.CachedIsPassword())?.as_bool() {
                    // An aggregate TextPattern must not expose a protected child.
                    self.contains_password |= inside_match;
                } else {
                    // Legacy parent constraints skip anonymous containers. The
                    // full path keeps every Control View level, including those.
                    let parent = self
                        .path
                        .iter()
                        .rev()
                        .find(|p| !p.automation_id.is_empty() || !p.name.is_empty());
                    let item = Control::cached(&node, depth, parent, self.origin)?;
                    let branch = item.identity.clone();
                    let mut matched = false;
                    if let Some(selector) = self.selector {
                        if selector.matches(&branch, &self.path) {
                            if self.matched.is_some() {
                                return Err(if selector.scoped() {
                                    "完整层级仍匹配多个控件，请补充各层 ID、名称或类型。"
                                } else {
                                    "匹配到多个控件，请补充控件 ID、类型或完整层级。"
                                }
                                .into());
                            }
                            if selector.scoped() {
                                self.matched_path = Some(self.path.clone());
                            }
                            self.matched = Some(node.clone());
                            self.controls.push(item);
                            matched = true;
                        }
                    } else {
                        self.controls.push(item);
                    }
                    self.path.push(branch);
                    self.children(&node, inside_match || matched)?;
                    self.path.pop();
                    if self.truncated {
                        break;
                    }
                }
                next = navigate(
                    self.walker
                        .GetNextSiblingElementBuildCache(&node, &self.cache),
                )?;
            }
        }
        Ok(())
    }

    // Re-read the actual element and its ancestor chain immediately before
    // dispatch. The provider may have recycled a row during enumeration.
    fn verify(
        &self,
        api: &IUIAutomation2,
        root: &Element,
        node: &Element,
        item: &Control,
        writing: bool,
    ) -> Result<()> {
        unsafe {
            if read(node.CurrentIsPassword())?.as_bool()
                || read(root.CurrentIsPassword())?.as_bool()
            {
                return Err(STALE.into());
            }
            if writing
                && (!read(node.CurrentIsEnabled())?.as_bool()
                    || read(node.CurrentIsOffscreen())?.as_bool())
            {
                return Err(DISABLED.into());
            }
            let id = &item.identity;
            if label(read(node.CurrentAutomationId())?)? != id.automation_id
                || label(read(node.CurrentName())?)? != id.name
                || type_name(read(node.CurrentControlType())?) != id.control_type
            {
                return Err(STALE.into());
            }
            let mut current = node.clone();
            let mut parent = None;
            let mut path = self.matched_path.as_ref().map(|v| v.iter().rev());
            for _ in 0..DEPTH {
                self.check()?;
                current = read(self.walker.GetParentElement(&current))?;
                if read(api.CompareElements(&current, root))?.as_bool() {
                    let (parent_id, parent_name) = parent.unwrap_or_default();
                    if id.parent_id == parent_id
                        && id.parent_name == parent_name
                        && path.is_none_or(|remaining| remaining.len() == 0)
                    {
                        return Ok(());
                    }
                    break;
                }
                if read(current.CurrentIsPassword())?.as_bool() {
                    return Err(STALE.into());
                }
                if parent.is_none() || path.is_some() {
                    let key = label(read(current.CurrentAutomationId())?)?;
                    let name = label(read(current.CurrentName())?)?;
                    if let Some(path) = &mut path {
                        let expected = path.next().ok_or(STALE)?;
                        if expected.automation_id != key
                            || expected.name != name
                            || expected.control_type
                                != type_name(read(current.CurrentControlType())?)
                        {
                            return Err(STALE.into());
                        }
                    }
                    if parent.is_none() && (!key.is_empty() || !name.is_empty()) {
                        parent = Some((key, name));
                    }
                }
            }
        }
        Err(STALE.into())
    }
}

fn content(value: BSTR) -> Result<String> {
    let invalid = "控件内容超过 16384 个字符或包含无效字符。";
    if value.len() > 2 * MAX_TEXT {
        return Err(invalid.into());
    }
    let text = String::from_utf16(&value).map_err(|_| invalid)?;
    if text.contains('\0') || text.chars().count() > MAX_TEXT {
        return Err(invalid.into());
    }
    Ok(text)
}

fn set_state(node: &Element, action: Action, ready: impl Fn() -> Result<()>) -> Result<Value> {
    const UNKNOWN: &str = "操作后未确认目标状态，请检查控件，避免重复切换。";
    unsafe {
        match action {
            Action::Check | Action::Uncheck | Action::Toggle => {
                let p = node
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .map_err(|_| "此控件不支持勾选。")?;
                let desired = match action {
                    Action::Check => Some(true),
                    Action::Uncheck => Some(false),
                    _ => None,
                };
                ready()?;
                let before = toggle_state(read(p.CurrentToggleState())?)?;
                let update = desired.is_none() || before.1 != desired;
                let mut after = before;
                if update {
                    ready()?;
                    p.Toggle().map_err(|_| UNKNOWN)?;
                    ready().map_err(|_| UNKNOWN)?;
                    after = toggle_state(p.CurrentToggleState().map_err(|_| UNKNOWN)?)?;
                    // Never issue another Toggle on an uncertain or tri-state result.
                    if before == after || (desired.is_some() && after.1 != desired) {
                        return Err(UNKNOWN.into());
                    }
                }
                let mut result = json!({"updated":update,"toggle_state":after.0});
                if let Some(checked) = after.1 {
                    result["checked"] = json!(checked);
                }
                Ok(result)
            }
            Action::Select | Action::Deselect => {
                let p = node
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    )
                    .map_err(|_| "此控件不支持选择。")?;
                let selected = matches!(action, Action::Select);
                ready()?;
                let update = read(p.CurrentIsSelected())?.as_bool() != selected;
                if update {
                    ready()?;
                    if selected {
                        p.Select()
                    } else {
                        p.RemoveFromSelection()
                    }
                    .map_err(|_| UNKNOWN)?;
                    ready().map_err(|_| UNKNOWN)?;
                    if p.CurrentIsSelected().map_err(|_| UNKNOWN)?.as_bool() != selected {
                        return Err(UNKNOWN.into());
                    }
                }
                Ok(json!({"updated":update,"selected":selected}))
            }
        }
    }
}

pub(super) fn run(target: &Target, args: &Args, tool: &str, stop: &AtomicBool) -> Result<Value> {
    unsafe {
        read(CoInitializeEx(None, COINIT_MULTITHREADED).ok())?;
        let _apartment = Apartment;
        let api: IUIAutomation2 = read(CoCreateInstance(
            &CUIAutomation8,
            None,
            CLSCTX_INPROC_SERVER,
        ))?;
        read(api.SetConnectionTimeout(2000))?;
        read(api.SetTransactionTimeout(3000))?;
        let root = read(api.ElementFromHandle(target.hwnd()))?;
        if read(root.CurrentNativeWindowHandle())? != target.hwnd()
            || read(root.CurrentIsPassword())?.as_bool()
        {
            return Err(STALE.into());
        }
        let listing = tool == "list_controls";
        let origin = if listing || tool == "find_control" {
            client_origin(target)
        } else {
            None
        };
        let mut scan = Scan::new(&api, stop, (!listing).then_some(args), origin)?;
        scan.children(&root, false)?;
        scan.check()?;
        target.verify()?;
        if listing {
            if scan.origin.is_some() && scan.origin != client_origin(target) {
                return Err(STALE.into());
            }
            return Ok(json!({"controls":scan.controls,"truncated":scan.truncated}));
        }
        if scan.truncated {
            return Err("控件树不完整，无法确认目标唯一。".into());
        }
        let Some(node) = &scan.matched else {
            return if tool == "find_control" {
                Ok(json!({"found":false}))
            } else {
                Err("未找到匹配控件。".into())
            };
        };
        let item = &scan.controls[0];
        if tool == "find_control" {
            if args.scoped() {
                scan.verify(&api, &root, node, item, false)?;
                target.verify()?;
                scan.check()?;
            }
            if scan.origin.is_some() && scan.origin != client_origin(target) {
                return Err(STALE.into());
            }
            let mut result = json!(item);
            result["found"] = json!(true);
            return Ok(result);
        }
        let writing = tool != "read_control";
        if writing && (!item.enabled || item.offscreen) {
            return Err(DISABLED.into());
        }
        let ready = || {
            scan.verify(&api, &root, node, item, writing)?;
            target.check_size()?;
            target.verify()?;
            scan.check()
        };
        match tool {
            "read_control" => {
                if scan.contains_password {
                    return Err("控件包含密码框，无法读取。".into());
                }
                let (source, text) = if let Ok(p) =
                    node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                {
                    ready()?;
                    ("value", content(read(p.CurrentValue())?)?)
                } else if let Ok(p) =
                    node.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                {
                    ready()?;
                    let range = read(p.DocumentRange())?;
                    (
                        "text",
                        content(read(range.GetText((2 * MAX_TEXT + 1) as i32))?)?,
                    )
                } else {
                    ("name", item.identity.name.clone())
                };
                ready()?;
                let mut result = json!(item);
                result["text"] = json!(text);
                result["source"] = json!(source);
                Ok(result)
            }
            "set_control_state" => set_state(node, args.action.ok_or("缺少状态操作。")?, ready),
            "invoke_control" => {
                let pattern = node
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .map_err(|_| "此控件不支持直接调用。")?;
                ready()?;
                pattern
                    .Invoke()
                    .map_err(|_| "控件调用未确认，请检查目标窗口。")?;
                Ok(json!({"invoked":true}))
            }
            "set_control_value" => {
                let value = BSTR::from(args.value.as_deref().ok_or("缺少填写内容。")?);
                let pattern = node
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .map_err(|_| "此控件不支持填写。")?;
                if read(pattern.CurrentIsReadOnly())?.as_bool() {
                    return Err("控件为只读。".into());
                }
                ready()?;
                pattern
                    .SetValue(&value)
                    .map_err(|_| "填写未确认，请检查目标窗口。")?;
                Ok(json!({"updated":true}))
            }
            _ => Err("未知控件动作。".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_bounded_by_characters_and_mixed_states_are_not_unchecked() {
        assert_eq!(content(BSTR::from("")).unwrap(), "");
        let full = "🐇".repeat(MAX_TEXT);
        assert_eq!(content(BSTR::from(full.as_str())).unwrap(), full);
        assert!(content(BSTR::from("a\0b")).is_err());
        assert!(content(BSTR::from("a".repeat(MAX_TEXT + 1).as_str())).is_err());
        assert_eq!(toggle_state(ToggleState(0)).unwrap(), ("off", Some(false)));
        assert_eq!(toggle_state(ToggleState(1)).unwrap(), ("on", Some(true)));
        assert_eq!(
            toggle_state(ToggleState(2)).unwrap(),
            ("indeterminate", None)
        );
        assert!(toggle_state(ToggleState(3)).is_err());
    }

    #[test]
    fn client_bounds_preserve_signed_physical_pixels_and_skip_empty_rectangles() {
        let origin = POINT { x: -1920, y: -120 };
        let rect = RECT {
            left: -1930,
            top: -91,
            right: -1720,
            bottom: 51,
        };
        assert_eq!(
            json!(relative_bounds(rect, origin)),
            json!({"left":-10,"top":29,"right":200,"bottom":171})
        );
        assert!(relative_bounds(RECT::default(), origin).is_none());
        assert!(
            relative_bounds(
                RECT {
                    right: -2000,
                    ..rect
                },
                origin
            )
            .is_none()
        );
    }
}
