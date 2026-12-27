//! A single MTA call owns the complete UIA session. Never retain a COM element
//! between requests, even if two calls have the same selector.
use crate::controls::{Args, Identity, MAX_FIELD};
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
const DEPTH: usize = 32;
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
    #[serde(skip_serializing_if = "Option::is_none")]
    bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected: Option<bool>,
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
            let checked = node
                .GetCachedPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                .and_then(|p| p.CachedToggleState())
                .ok()
                .and_then(|s| match s.0 {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                });
            let selected = node
                .GetCachedPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                .and_then(|p| p.CachedIsSelected())
                .ok()
                .map(|b| b.as_bool());
            Ok(Self {
                identity,
                depth,
                enabled: read(node.CachedIsEnabled())?.as_bool(),
                offscreen: read(node.CachedIsOffscreen())?.as_bool(),
                can_invoke,
                can_set_value,
                bounds: origin
                    .and_then(|p| relative_bounds(node.CachedBoundingRectangle().ok()?, p)),
                checked,
                selected,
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

    fn children(&mut self, root: &Element, depth: usize, parent: Option<&Identity>) -> Result<()> {
        self.check()?;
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
                if !read(node.CachedIsPassword())?.as_bool() {
                    let item = Control::cached(&node, depth, parent, self.origin)?;
                    let id = &item.identity;
                    let named = !id.automation_id.is_empty() || !id.name.is_empty();
                    let branch = if named { Some(id.clone()) } else { None };
                    if let Some(selector) = self.selector {
                        if selector.matches(id) {
                            if self.matched.is_some() {
                                return Err(
                                    "匹配到多个控件，请补充控件 ID、类型或父级条件。".into()
                                );
                            }
                            self.matched = Some(node.clone());
                            self.controls.push(item);
                        }
                    } else {
                        self.controls.push(item);
                    }
                    self.children(&node, depth + 1, branch.as_ref().or(parent))?;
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
    ) -> Result<()> {
        unsafe {
            if read(node.CurrentIsPassword())?.as_bool()
                || !read(node.CurrentIsEnabled())?.as_bool()
                || read(node.CurrentIsOffscreen())?.as_bool()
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
            for _ in 0..DEPTH {
                self.check()?;
                current = read(self.walker.GetParentElement(&current))?;
                if read(api.CompareElements(&current, root))?.as_bool() {
                    let (parent_id, parent_name) = parent.unwrap_or_default();
                    if id.parent_id == parent_id && id.parent_name == parent_name {
                        return Ok(());
                    }
                    break;
                }
                if read(current.CurrentIsPassword())?.as_bool() {
                    return Err(STALE.into());
                }
                if parent.is_none() {
                    let key = label(read(current.CurrentAutomationId())?)?;
                    let name = label(read(current.CurrentName())?)?;
                    if !key.is_empty() || !name.is_empty() {
                        parent = Some((key, name));
                    }
                }
            }
        }
        Err(STALE.into())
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
        scan.children(&root, 1, None)?;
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
            if scan.origin.is_some() && scan.origin != client_origin(target) {
                return Err(STALE.into());
            }
            let mut result = json!(item);
            result["found"] = json!(true);
            return Ok(result);
        }
        if !item.enabled || item.offscreen {
            return Err(DISABLED.into());
        }
        let ready = || {
            scan.verify(&api, &root, node, item)?;
            target.check_size()?;
            target.verify()?;
            scan.check()
        };
        match tool {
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
