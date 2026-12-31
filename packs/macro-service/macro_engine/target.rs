//! A single ordered lookup followed by at most one action. Only an explicit
//! miss may advance the chain. Preview and execution share the same resolver.
use super::{
    Action, CallOptions, Engine, Entry, Fault, Map, Node, Run, Step, TargetStep, Value,
    check_values, json, marker, tools,
};
use crate::domain::CallError;
use serde::{Deserialize, Serialize};
use std::{sync::atomic::AtomicBool, time::Duration};

#[derive(Serialize, Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Desktop,
    Foreground,
    Window,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Method {
    Control,
    Image,
    Text,
    Color,
    Plugin,
    Point,
    Relative,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Locator {
    #[serde(rename = "type")]
    method: Method,
    args: Map<String, Value>,
    plugin: Option<String>,
    server: Option<String>,
    raw_name: Option<String>,
    definition: Option<String>,
    #[serde(default)]
    drafts: Map<String, Value>,
    #[serde(skip)]
    detector: Option<usize>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    scope: Scope,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_action: Option<String>,
    #[serde(skip)]
    action: Option<usize>,
    #[serde(skip)]
    invoke: bool,
    window_title: Option<Value>,
    locators: Vec<Locator>,
    #[serde(default)]
    timeout_ms: u64,
    // Never accept execution mode or resolved slots from the library or worker.
    #[serde(skip)]
    preview: bool,
}

impl Engine {
    pub fn preview_target(input: &Value, entries: Vec<Entry>) -> Result<Self, String> {
        let mut target: Target =
            serde_json::from_value(input.clone()).map_err(|_| "请检查定位方式及参数。")?;
        target.preview = true;
        let list = entries.iter().position(|e| {
            e.spec["group"] == "desktop"
                && e.spec["name"] == "list_windows"
                && e.spec["readOnly"] == true
                && e.spec["blocked"] != true
        });
        target
            .validate(&entries, list)
            .map_err(|fault| fault.message)?;
        let node = Node {
            id: "locate".to_owned(),
            caught: false,
            action: Action::Target(target),
            disabled: false,
            breakpoint: false,
            shared_inputs: vec![],
            drafts: Map::new(),
            failure: None,
        };
        Ok(Self::prepared(vec![node], entries, list, None))
    }
}

fn builtin(entries: &[Entry], server: &str, raw: &str, read: bool) -> Result<usize, Fault> {
    let plugin = format!("rmt-{server}");
    entries
        .iter()
        .position(|e| {
            let s = &e.spec;
            s["plugin"] == plugin
                && s["server"] == server
                && s["group"] == server
                && s["rawName"] == raw
                && s["blocked"] != true
                && s.get("flow").is_none()
                && (!read || s["readOnly"] == true)
        })
        .ok_or_else(|| Fault::permission(format!("定位所需的 {raw} 不可用，请检查插件和授权。")))
}

type Point = (i32, i32);
fn integer(v: &Value) -> Result<i32, String> {
    v.as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| "定位坐标无效。".into())
}

impl Locator {
    fn fixed(&self) -> bool {
        matches!(self.method, Method::Point | Method::Relative)
    }

    fn params(&self, window: Option<&str>) -> Map<String, Value> {
        let mut args = self.args.clone();
        if self.method == Method::Plugin {
            return args;
        }
        if self.method == Method::Color {
            let color = args.remove("color");
            args.insert("points".into(), json!([{"dx":0,"dy":0,"color":color}]));
            // Existing color locators used exact matching. The vision tool's
            // own default is different, so preserve zero when omitted.
            args.entry("tolerance").or_insert(json!(0));
        }
        if matches!(self.method, Method::Color | Method::Image) {
            args.insert("max_results".into(), json!(2));
        }
        if let Some(id) = window {
            args.insert("window_id".into(), json!(id));
        } else {
            args.insert("desktop".into(), json!(true));
        }
        args
    }

    fn prepare(&mut self, entries: &[Entry], desktop: bool) -> Result<(), Fault> {
        let bad = "请检查定位方式和参数。";
        if !self.drafts.is_empty() {
            return Err(bad.into());
        }
        let only = |names: &[&str]| self.args.keys().all(|k| names.contains(&k.as_str()));
        let text = |key: &str| {
            self.args
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty())
        };
        let method = self.method;
        self.detector = match method {
            Method::Point | Method::Relative if only(&["x", "y"]) && self.args.len() == 2 => {
                for v in self.args.values() {
                    if method == Method::Relative {
                        if !v.as_f64().is_some_and(|p| (0.0..=100.0).contains(&p)) {
                            return Err("相对坐标应在 0% 到 100% 之间。".into());
                        }
                    } else if integer(v)? < 0 && !desktop {
                        return Err("窗口坐标不能为负数。".into());
                    }
                }
                None
            }
            Method::Control
                if !desktop
                    && only(&[
                        "automation_id",
                        "name",
                        "control_type",
                        "parent_name",
                        "parent_id",
                        "ancestors",
                    ])
                    && (text("name") || text("automation_id")) =>
            {
                Some(builtin(entries, "uia", "find_control", true)?)
            }
            Method::Image
                if only(&[
                    "template_path",
                    "region",
                    "tolerance",
                    "similarity",
                    "grayscale",
                    "scales",
                ]) && text("template_path") =>
            {
                let name = if self.args.contains_key("scales") {
                    "find_scaled_image"
                } else {
                    "find_image"
                };
                Some(builtin(entries, "vision", name, true)?)
            }
            Method::Text
                if only(&["text", "region", "language", "case_sensitive", "regex"])
                    && text("text") =>
            {
                Some(builtin(entries, "ocr", "find_text", true)?)
            }
            Method::Color
                if only(&["color", "region", "tolerance"])
                    && self
                        .args
                        .get("color")
                        .and_then(Value::as_str)
                        .and_then(|s| s.strip_prefix('#'))
                        .is_some_and(|s| {
                            s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())
                        }) =>
            {
                Some(builtin(entries, "vision", "find_color_pattern", true)?)
            }
            Method::Plugin => {
                let space = if desktop { "screen" } else { "client" };
                Some(
                    entries
                        .iter()
                        .position(|e| {
                            let s = &e.spec;
                            s["group"] == "external"
                                && s["readOnly"] == true
                                && s["localOnly"] == true
                                && s["blocked"] != true
                                && s["macro"]["macro"] == true
                                && s["macro"]["locator"]["space"] == space
                                && s.get("flow").is_none()
                                && self
                                    .definition
                                    .as_deref()
                                    .is_some_and(|d| crate::mcp::current_definition(s, d))
                                && [&s["plugin"], &s["server"], &s["rawName"]]
                                    .into_iter()
                                    .zip([&self.plugin, &self.server, &self.raw_name])
                                    .all(|(actual, expected)| {
                                        expected.as_ref().is_some_and(|v| actual == v)
                                    })
                        })
                        .ok_or_else(|| {
                            Fault::permission("定位插件不可用或定义已改变，请重新选择。")
                        })?,
                )
            }
            _ => return Err(bad.into()),
        };
        if let Some(index) = self.detector {
            let schema = &entries[index].spec["parameters"];
            let mut args = self.params((!desktop).then_some("window"));
            tools::check_fields(schema, &args, None).map_err(|_| bad)?;
            check_values(schema, &mut args, false)?;
            if matches!(method, Method::Image | Method::Text | Method::Color) {
                self.check_search()?;
            }
        }
        Ok(())
    }

    // Reject malformed search bounds while preparing the whole chain, before
    // an earlier locator could click or an invalid fallback could be saved.
    fn check_search(&self) -> Result<(), String> {
        if self.args.get("scales").is_some_and(|scales| {
            !scales.as_array().is_some_and(|values| {
                (1..=8).contains(&values.len())
                    && values
                        .iter()
                        .all(|s| s.as_f64().is_some_and(|v| (0.25..=4.0).contains(&v)))
            })
        }) {
            return Err("请填写 1 至 8 个缩放倍率，每个倍率应在 0.25 至 4 之间。".into());
        }
        if let Some(region) = self.args.get("region") {
            let valid = region.as_object().is_some_and(|r| r.len() == 4)
                && ["x", "y", "width", "height"].iter().all(|&key| {
                    region[key].as_u64().is_some_and(|v| {
                        u32::try_from(v).is_ok() && (v > 0 || matches!(key, "x" | "y"))
                    })
                });
            if !valid {
                return Err("搜索区域需要非负整数起点和正整数宽高。".into());
            }
        }
        if self
            .args
            .get("tolerance")
            .is_some_and(|v| !v.as_u64().is_some_and(|n| n <= 255))
        {
            return Err("色差容许值应为 0 到 255 的整数。".into());
        }
        if self
            .args
            .get("similarity")
            .is_some_and(|v| !v.as_f64().is_some_and(|n| n > 0. && n <= 1.))
        {
            return Err("最低匹配比例应大于 0 且不超过 1。".into());
        }
        if self.args.get("language").is_some_and(|v| {
            !v.as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 64)
        }) {
            return Err("请填写有效的 OCR 语言标记，或留空使用默认语言。".into());
        }
        if self
            .args
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|s| s.chars().count() > 256)
        {
            return Err("查找文字最多允许 256 个字符。".into());
        }
        Ok(())
    }

    fn label(&self) -> &'static str {
        match self.method {
            Method::Control => "控件",
            Method::Image => "图片",
            Method::Text => "文字",
            Method::Color => "颜色",
            Method::Point => "坐标",
            Method::Relative => "相对坐标",
            Method::Plugin => "插件",
        }
    }
}

// Client coordinates are relative to (0,0). Desktop coordinates include the
// actual virtual-screen origin, which may be negative on either axis.
#[derive(Clone, Copy)]
struct Area {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}
impl Area {
    fn resolve(&self, l: &Locator) -> Result<Point, String> {
        let axis = |key: &str, start: i32, size: i32| -> Result<i32, String> {
            let value = &l.args[key];
            if l.method == Method::Relative {
                Ok(start
                    + ((size - 1) as f64 * value.as_f64().ok_or("百分比无效。")? / 100.).round()
                        as i32)
            } else {
                integer(value)
            }
        };
        Ok((
            axis("x", self.left, self.width)?,
            axis("y", self.top, self.height)?,
        ))
    }
    fn check(&self, (x, y): Point) -> Result<(), String> {
        if (0..self.width).contains(&x.saturating_sub(self.left))
            && (0..self.height).contains(&y.saturating_sub(self.top))
        {
            Ok(())
        } else {
            Err("定位结果超出目标范围。".into())
        }
    }
}

fn matched(method: Method, value: &Value) -> Result<Option<Point>, String> {
    let invalid = "定位工具没有返回有效的匹配结果。";
    if value["truncated"] == true {
        return Err("结果已截断，无法确认唯一目标。".into());
    }
    match value["found"].as_bool() {
        Some(false) if value["matches"].as_array().is_none_or(Vec::is_empty) => return Ok(None),
        Some(true) => {}
        _ => return Err(invalid.into()),
    }
    if method == Method::Control {
        if value["enabled"] != true || value["offscreen"] != false || value["can_invoke"] != true {
            return Err("已找到控件，但该控件不可见、已禁用或无法调用。".into());
        }
        let bounds = &value["bounds"];
        let middle = |a: &str, b: &str| -> Result<i32, String> {
            let (a, b) = (integer(&bounds[a])?, integer(&bounds[b])?);
            if b <= a {
                return Err(invalid.into());
            }
            Ok(a.midpoint(b))
        };
        return Ok(Some((middle("left", "right")?, middle("top", "bottom")?)));
    }
    let hit = if method == Method::Plugin && value.get("matches").is_none() {
        value
    } else {
        match value["matches"].as_array().ok_or(invalid)?.as_slice() {
            [hit] => hit,
            [] => return Err(invalid.into()),
            _ => return Err("找到多个匹配位置，请换用更明确的定位方式。".into()),
        }
    };
    Ok(Some((
        integer(&hit["center_x"])?,
        integer(&hit["center_y"])?,
    )))
}

#[cfg(windows)]
fn geometry(window: Option<&str>, run: &Run<'_>) -> Result<(Area, Point), String> {
    use windows::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{
            GetClientRect, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    };
    let _dpi = rmt_window::PixelContext::enter()?;
    if let Some(id) = window {
        let target = rmt_window::locate_target(id, crate::domain::window_session()?, run.stop)?;
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        unsafe {
            GetClientRect(target.hwnd(), &mut rect).map_err(|_| "无法读取客户区。")?;
            if !ClientToScreen(target.hwnd(), &mut origin).as_bool() {
                return Err("无法确定窗口位置。".into());
            }
        }
        Ok((
            Area {
                left: 0,
                top: 0,
                width: rect.right,
                height: rect.bottom,
            },
            (origin.x, origin.y),
        ))
    } else {
        let area = unsafe {
            Area {
                left: GetSystemMetrics(SM_XVIRTUALSCREEN),
                top: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        };
        Ok((area, (0, 0)))
    }
}

#[cfg(not(windows))]
fn geometry(_: Option<&str>, _: &Run<'_>) -> Result<(Area, Point), String> {
    Err("定位点击仅支持 Windows。".into())
}

#[cfg(windows)]
use rmt_window::desktop_click_target;
#[cfg(not(windows))]
fn desktop_click_target(_: i32, _: i32) -> Result<String, String> {
    Err("定位点击仅支持 Windows。".into())
}

// 先为整条链确定一个执行动作。原有同类定位链保持原行为，混合链需明确选择。
pub(crate) fn target_action(
    desktop: bool,
    choice: Option<&str>,
    controls: impl Iterator<Item = bool>,
) -> Result<(&'static str, &'static str), String> {
    let (mut control, mut other) = (false, false);
    for is_control in controls {
        control |= is_control;
        other |= !is_control;
    }
    let click = if desktop {
        ("input", "screen_mouse")
    } else {
        ("input", "click_window")
    };
    match choice {
        None if control && other => Err("控件与其他定位混用时，请明确选择按坐标点击。".into()),
        Some("click") => Ok(click),
        None if !control => Ok(click),
        None | Some("invoke") if control && !other && !desktop => Ok(("uia", "invoke_control")),
        _ => Err("执行方式与定位范围或备用定位不兼容。".into()),
    }
}

impl Target {
    pub(super) fn validate(&mut self, entries: &[Entry], list: Option<usize>) -> Result<(), Fault> {
        if self.scope == Scope::Window {
            rmt_window::validate(self.window_title.as_ref().ok_or("请先选择窗口。")?)?;
            list.ok_or_else(|| Fault::permission("请启用列出窗口工具。"))?;
        }
        if self.locators.is_empty() || self.timeout_ms > 60000 {
            return Err("请检查定位方式和等待时间。".into());
        }
        let len = self.locators.len();
        for (i, locator) in self.locators.iter_mut().enumerate() {
            if locator.fixed() && i + 1 != len {
                return Err("坐标仅能作为最后一种定位方式。".into());
            }
            locator.prepare(entries, self.scope == Scope::Desktop)?;
        }
        if !self.preview {
            let (server, raw) = target_action(
                self.scope == Scope::Desktop,
                self.target_action.as_deref(),
                self.locators.iter().map(|l| l.method == Method::Control),
            )?;
            self.action = Some(builtin(entries, server, raw, false)?);
            self.invoke = server == "uia";
        }
        Ok(())
    }

    fn locate(
        &self,
        run: &mut Run<'_>,
        window: Option<&str>,
        area: &Area,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<(usize, Point), Fault> {
        let start = run.tools.now();
        let budget = Duration::from_millis(self.timeout_ms);
        loop {
            for (i, l) in self.locators.iter().enumerate() {
                run.tools.check()?;
                if let Some(slot) = l.detector {
                    let mut options = CallOptions::default();
                    if !self.preview && !self.invoke {
                        options.target = TargetStep::Lookup;
                    }
                    let result = run.call(slot, Ok(l.params(window)), None, options, emit)?;
                    if let Some(point) = matched(l.method, &result)? {
                        return Ok((i, point));
                    }
                } else if i == 0 || run.tools.now().duration_since(start) >= budget {
                    return Ok((i, area.resolve(l)?));
                }
            }
            let left = budget.saturating_sub(run.tools.now().duration_since(start));
            if left.is_zero() {
                return Err("没有找到匹配的目标，未点击。".into());
            }
            run.tools.delay(left.min(Duration::from_millis(500)))?;
        }
    }

    pub(super) fn execute(
        &self,
        run: &mut Run<'_>,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        let result = self.resolve_and_act(run, emit);
        if let Err(fault) = &result
            && !fault.is_fatal()
        {
            run.seq += 1;
            Step::new(run.seq, 1, "locate", emit).show("error", &fault.message)?;
        }
        result
    }

    fn resolve_and_act(
        &self,
        run: &mut Run<'_>,
        emit: &dyn Fn(Value) -> bool,
    ) -> Result<Value, Fault> {
        let foreground;
        let listing;
        let window = match self.scope {
            Scope::Desktop => None,
            Scope::Foreground => {
                foreground = run.tools.foreground_window()?;
                Some(foreground.id())
            }
            Scope::Window => {
                listing = run.list_windows(0, emit)?;
                Some(rmt_window::unique_id(
                    &listing,
                    self.window_title.as_ref().ok_or("请先选择窗口。")?,
                )?)
            }
        };
        // Unit tests of repair and retry use a stable, synthetic desktop.
        // The real desktop can have no foreground window in a CI session.
        #[cfg(test)]
        if window.is_none()
            && let Some(stamp) = run.desktop_fixture
        {
            let area = Area {
                left: 0,
                top: 0,
                width: 800,
                height: 600,
            };
            return self.act_in_area(run, None, area, emit, |_, _| Ok(stamp.into()));
        }
        let (area, _) = geometry(window, run)?;
        #[cfg(windows)]
        let stop = run.stop;
        self.act_in_area(run, window, area, emit, |x, y| {
            #[cfg(windows)]
            if let Some(id) = window {
                // The authenticated ID includes identity and client dimensions.
                // Release the window guard before calling any detector.
                rmt_window::locate_target(id, crate::domain::window_session()?, stop)?;
                return Ok(id.to_owned());
            }
            desktop_click_target(x, y)
        })
    }

    fn act_in_area(
        &self,
        run: &mut Run<'_>,
        window: Option<&str>,
        area: Area,
        emit: &dyn Fn(Value) -> bool,
        inspect: impl Fn(i32, i32) -> Result<String, String>,
    ) -> Result<Value, Fault> {
        let (index, point) = self.locate(run, window, &area, emit)?;
        area.check(point)?;
        let l = &self.locators[index];
        let (x, y) = point;
        let stamp = if self.preview {
            None
        } else if self.scope == Scope::Desktop {
            Some(inspect(x, y)?)
        } else if l.detector.is_some() && !self.invoke {
            Some(window.ok_or("窗口绑定失效。")?.to_owned())
        } else {
            None
        };
        run.tools.check()?;
        let label = format!(
            "{}{} · ({x}, {y})",
            if index == 0 {
                String::new()
            } else {
                format!("备用 {index} · ")
            },
            l.label()
        );
        run.seq += 1;
        let step = Step::new(run.seq, 1, "locate", emit);
        if self.preview {
            let (_, offset) = geometry(window, run)?;
            marker::highlight(x.saturating_add(offset.0), y.saturating_add(offset.1))?;
            step.emit("success", &label, json!({"located":label}))?;
        } else {
            step.show("success", &label)?;
            let args = if self.invoke {
                l.params(window)
            } else if let Some(id) = window {
                Map::from_iter([
                    ("window_id".into(), json!(id)),
                    ("x".into(), json!(x)),
                    ("y".into(), json!(y)),
                    ("mode".into(), json!("foreground")),
                ])
            } else {
                Map::from_iter([
                    ("action".into(), json!("click")),
                    ("x".into(), json!(x)),
                    ("y".into(), json!(y)),
                ])
            };
            // Only re-read the exact approved detector, never the chain,
            // a fallback or a write. The registry still checks its binding,
            // cancellation and current permission on the second read.
            let detector = l.detector.map(|slot| &run.entries[slot]);
            let verify = |stop: &AtomicBool| -> Result<String, CallError> {
                let changed = "点击目标、位置或前台窗口已变化，未点击。";
                let expected = stamp.as_ref().ok_or(CallError::Changed)?;
                if inspect(x, y)? != *expected {
                    return Err(changed.into());
                }
                if let Some(entry) = detector {
                    if entry.spec["readOnly"] != true
                        || !matches!(
                            entry.spec["group"].as_str(),
                            Some("vision" | "ocr" | "external" | "uia")
                        )
                    {
                        return Err(CallError::Changed);
                    }
                    let mut args = l.params(window);
                    check_values(&entry.spec["parameters"], &mut args, false)?;
                    let result = entry.call(args, stop)?;
                    if matched(l.method, &result)? != Some(point) || inspect(x, y)? != *expected {
                        return Err(changed.into());
                    }
                }
                Ok(expected.clone())
            };
            let mut options = CallOptions::default();
            if stamp.is_some() {
                options.target = TargetStep::Click(&verify);
            }
            run.call(
                self.action.ok_or("点击工具不可用。")?,
                Ok(args),
                if self.scope == Scope::Window {
                    self.window_title.as_ref()
                } else {
                    None
                },
                options,
                emit,
            )?;
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool_executor::Grants;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    const DESKTOP: Area = Area {
        left: -1200,
        top: -50,
        width: 3200,
        height: 1400,
    };

    fn point(x: f64, y: f64) -> Value {
        json!({"type":"relative","args":{"x":x,"y":y}})
    }
    fn extension() -> Value {
        json!({"type":"plugin","plugin":"demo","server":"demo/test","rawName":"seek",
            "definition":"v2:seek","args":{"key":"icon"}})
    }
    fn entry(f: impl Fn() -> Value + Send + Sync + 'static) -> Entry {
        Entry {
            spec: json!({"name":"demo_seek","plugin":"demo","server":"demo/test","group":"external","rawName":"seek",
            "definition":"v1","macroDefinition":"v2:seek",
            "readOnly":true,"localOnly":true,"macro":{"macro":true,"locator":{"space":"screen"}},"parameters":{"type":"object"}}),
            remember: None,
            invoke: Arc::new(move |args, dispatch| {
                assert!(dispatch.before_click.is_none());
                assert_eq!(json!(args), json!({"key":"icon"}));
                Ok(f())
            }),
        }
    }
    fn test_preview(engine: Engine) -> Result<(usize, Point), Fault> {
        let grants = Grants::default();
        let mut run = engine.session(&|_| true, &grants, &engine.cancelled);
        let Action::Target(t) = &engine.nodes[0].action else {
            unreachable!()
        };
        assert!(t.action.is_none());
        t.locate(&mut run, None, &DESKTOP, &|_| true)
    }
    #[test]
    fn desktop_dispatch_rechecks_only_the_approved_match_without_reprompting_or_falling_back() {
        use std::cell::Cell;
        let hit = json!({"found":true,"center_x":-30,"center_y":7});
        for (change, second, expected_reads, expected_clicks) in [
            ("stable", hit.clone(), 2, 1),
            ("approval", hit.clone(), 1, 0),
            ("queue", hit.clone(), 1, 0),
            ("during_lookup", hit.clone(), 2, 0),
            ("revoked", hit.clone(), 2, 0),
            ("missing", json!({"found":false}), 2, 0),
            (
                "moved",
                json!({"found":true,"center_x":5,"center_y":7}),
                2,
                0,
            ),
            ("ambiguous", json!({"found":true,"matches":[hit,hit]}), 2, 0),
            ("truncated", json!({"found":true,"truncated":true}), 2, 0),
        ] {
            let changed = Arc::new(AtomicBool::new(false));
            let reads = Arc::new(AtomicU32::new(0));
            let clicks = Arc::new(AtomicU32::new(0));
            let mut locator = entry({
                let (changed, reads, hit) = (changed.clone(), reads.clone(), hit.clone());
                move || {
                    if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                        hit.clone()
                    } else {
                        if change == "during_lookup" {
                            changed.store(true, Ordering::SeqCst);
                        }
                        second.clone()
                    }
                }
            });
            locator.spec["approval"] = json!(true);
            if change == "revoked" {
                let invoke = locator.invoke;
                let reads = reads.clone();
                locator.invoke = Arc::new(move |args, dispatch| {
                    if reads.load(Ordering::SeqCst) > 0 {
                        reads.fetch_add(1, Ordering::SeqCst);
                        return Err(CallError::Changed);
                    }
                    invoke(args, dispatch)
                });
            }
            let mut input = search("input", "screen_mouse");
            input.spec["approval"] = json!(true);
            input.spec["readOnly"] = json!(false);
            input.invoke = Arc::new({
                let (changed, clicks) = (changed.clone(), clicks.clone());
                move |args, dispatch| {
                    assert_eq!(json!(args), json!({"action":"click","x":-30,"y":7}));
                    if change == "queue" {
                        changed.store(true, Ordering::SeqCst);
                    }
                    let stamp =
                        dispatch.before_click.expect("missing desktop guard")(dispatch.cancelled)?;
                    assert_eq!(stamp, "initial");
                    clicks.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({}))
                }
            });
            let target = json!({"kind":"target","id":"t","scope":"desktop",
                "locators":[extension(),point(50.,50.)]});
            let engine = Engine::new(&json!([target]), vec![locator, input]).unwrap();
            let Action::Target(target) = &engine.nodes[0].action else {
                unreachable!()
            };
            let grants = Grants::default();
            let prompts = Cell::new(0);
            let report = |event: Value| {
                if event["step"]["state"] == "approval" {
                    prompts.set(prompts.get() + 1);
                    if event["step"]["name"] == "screen_mouse" {
                        if change == "approval" {
                            changed.store(true, Ordering::SeqCst);
                        }
                    } else {
                        assert!(event["preview"].as_str().unwrap().contains("再查一次"));
                    }
                    engine
                        .approval
                        .decide(event["ticket"].as_str().unwrap(), "once")
                        .unwrap();
                }
                true
            };
            let mut run = engine.session(&report, &grants, &engine.cancelled);
            let result = target.act_in_area(&mut run, None, DESKTOP, &report, |x, y| {
                assert_eq!((x, y), (-30, 7));
                Ok(if changed.load(Ordering::SeqCst) {
                    "changed"
                } else {
                    "initial"
                }
                .into())
            });
            assert_eq!(result.is_ok(), expected_clicks == 1, "{change}: {result:?}");
            if change == "revoked" {
                assert!(result.unwrap_err().is_fatal());
            }
            assert_eq!(prompts.get(), 2, "{change}");
            assert_eq!(reads.load(Ordering::SeqCst), expected_reads, "{change}");
            assert_eq!(clicks.load(Ordering::SeqCst), expected_clicks, "{change}");
        }
    }
    fn search(server: &str, raw: &str) -> Entry {
        let mut e = entry(|| panic!("preview must not call a tool during preparation"));
        e.spec = json!({"name":raw,"plugin":format!("rmt-{server}"),"server":server,"group":server,
        "rawName":raw,"readOnly":true,"parameters":{"type":"object","properties":{
            "regex":{"type":"boolean"},"case_sensitive":{"type":"boolean"},"grayscale":{"type":"boolean"}
        }}});
        e
    }

    #[test]
    fn window_clicks_recheck_the_same_detector_after_approval_without_fallback() {
        let hit = json!({"center_x":30,"center_y":7});
        let found = json!({"found":true,"matches":[hit]});
        let mut plugin = entry(|| unreachable!());
        plugin.spec["macro"]["locator"]["space"] = json!("client");
        for (scope, locator, mut detector, second, stable) in [
            (
                "foreground",
                extension(),
                plugin.clone(),
                found.clone(),
                true,
            ),
            (
                "window",
                extension(),
                plugin,
                json!({"found":true,"matches":[hit,hit]}),
                false,
            ),
            (
                "window",
                json!({"type":"image","args":{"template_path":"C:/test.png"}}),
                search("vision", "find_image"),
                found.clone(),
                true,
            ),
            (
                "foreground",
                json!({"type":"text","args":{"text":"保存"}}),
                search("ocr", "find_text"),
                json!({"found":false}),
                false,
            ),
            (
                "window",
                json!({"type":"color","args":{"color":"#112233"}}),
                search("vision", "find_color_pattern"),
                json!({"found":true,"matches":[{"center_x":31,"center_y":7}]}),
                false,
            ),
        ] {
            let mut list = search("desktop", "list_windows");
            list.invoke =
                Arc::new(|_, _| Ok(json!({"windows":[{"window_id":"fixed","title":"目标"}]})));
            let reads = Arc::new(std::sync::Mutex::new(Vec::new()));
            let clicks = Arc::new(AtomicU32::new(0));
            let approved = Arc::new(AtomicBool::new(false));
            let external = detector.spec["group"] == "external";
            detector.spec["approval"] = json!(true);
            detector.invoke = Arc::new({
                let (reads, found, approved) = (reads.clone(), found.clone(), approved.clone());
                move |args, dispatch| {
                    assert!(dispatch.before_click.is_none());
                    reads.lock().unwrap().push(json!(args));
                    Ok(if approved.load(Ordering::SeqCst) {
                        second.clone()
                    } else {
                        found.clone()
                    })
                }
            });
            let mut input = search("input", "click_window");
            input.spec["approval"] = json!(true);
            input.spec["readOnly"] = json!(false);
            input.invoke = Arc::new({
                let clicks = clicks.clone();
                move |args, dispatch| {
                    assert_eq!(
                        json!(args),
                        json!({"window_id":"fixed","mode":"foreground","x":30,"y":7})
                    );
                    assert_eq!(dispatch.selector.is_some(), scope == "window");
                    let id = dispatch.before_click.unwrap()(dispatch.cancelled)?;
                    assert_eq!(id, "fixed");
                    clicks.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({}))
                }
            });
            let target = json!({"kind":"target","id":"t","scope":scope,"windowTitle":"目标",
                "locators":[locator,point(50.,50.)]});
            let engine = Engine::new(&json!([target]), vec![list, detector, input]).unwrap();
            let Action::Target(target) = &engine.nodes[0].action else {
                unreachable!()
            };
            let report = |event: Value| {
                if event["step"]["state"] == "approval" {
                    if event["step"]["name"] == "click_window" {
                        assert!(!approved.swap(true, Ordering::SeqCst));
                    } else {
                        assert!(event["preview"].as_str().unwrap().contains("再查一次"));
                    }
                    engine
                        .approval
                        .decide(event["ticket"].as_str().unwrap(), "once")
                        .unwrap();
                }
                true
            };
            let grants = Grants::default();
            let mut run = engine.session(&report, &grants, &engine.cancelled);
            run.list_windows(0, &report).unwrap();
            let area = Area {
                left: 0,
                top: 0,
                width: 100,
                height: 100,
            };
            let result = target.act_in_area(&mut run, Some("fixed"), area, &report, |_, _| {
                Ok("fixed".into())
            });
            assert_eq!(result.is_ok(), stable, "{scope}: {result:?}");
            assert_eq!(clicks.load(Ordering::SeqCst), u32::from(stable));
            let reads = reads.lock().unwrap();
            assert_eq!(reads.len(), 2);
            assert_eq!(reads[0], reads[1]);
            if external {
                assert_eq!(reads[0], json!({"key":"icon"}));
            } else {
                assert_eq!(reads[0]["window_id"], "fixed");
                assert!(reads[0].get("desktop").is_none());
            }
        }
    }
    #[test]
    fn control_and_fallback_use_one_reviewed_pointer_action() {
        let hit = json!({"found":true,"enabled":true,"offscreen":false,"can_invoke":true,
        "bounds":{"left":20,"right":40,"top":4,"bottom":10}});
        for found in [true, false] {
            let mut detector = search("uia", "find_control");
            let result = if found {
                hit.clone()
            } else {
                json!({"found":false})
            };
            detector.invoke = Arc::new(move |_, _| Ok(result.clone()));
            let mut input = search("input", "click_window");
            input.spec["readOnly"] = json!(false);
            let clicks = Arc::new(AtomicU32::new(0));
            input.invoke = Arc::new({
                let clicks = clicks.clone();
                move |args, dispatch| {
                    let (x, y) = if found { (30, 7) } else { (42, 24) };
                    assert_eq!(
                        json!(args),
                        json!({"window_id":"fixed","mode":"foreground","x":x,"y":y})
                    );
                    if found {
                        assert_eq!(dispatch.before_click.unwrap()(dispatch.cancelled)?, "fixed");
                    }
                    clicks.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({}))
                }
            });
            let step = json!({"kind":"target","scope":"foreground","id":"t","targetAction":"click",
                "locators":[{"type":"control","args":{"name":"保存"}},{"type":"point","args":{"x":42,"y":24}}]});
            let mut list = search("desktop", "list_windows");
            list.invoke =
                Arc::new(|_, _| Ok(json!({"windows":[{"window_id":"fixed","title":"目标"}]})));
            let engine = Engine::new(&json!([step]), vec![list, detector, input]).unwrap();
            let Action::Target(target) = &engine.nodes[0].action else {
                unreachable!()
            };
            let grants = Grants::default();
            let mut run = engine.session(&|_| true, &grants, &engine.cancelled);
            run.list_windows(0, &|_| true).unwrap();
            target
                .act_in_area(
                    &mut run,
                    Some("fixed"),
                    Area {
                        left: 0,
                        top: 0,
                        width: 100,
                        height: 100,
                    },
                    &|_| true,
                    |_, _| Ok("fixed".into()),
                )
                .unwrap();
            assert_eq!(clicks.load(Ordering::SeqCst), 1);
        }
    }
    fn preview_search(kind: &str, args: Value, window: Option<&str>) -> Result<Value, String> {
        let target = json!({"scope":if window.is_some(){"foreground"}else{"desktop"},
            "locators":[{"type":kind,"args":args}]});
        let engine = Engine::preview_target(
            &target,
            vec![
                search("vision", "find_image"),
                search("vision", "find_color_pattern"),
                search("ocr", "find_text"),
            ],
        )?;
        let Action::Target(t) = &engine.nodes[0].action else {
            unreachable!()
        };
        assert!(t.action.is_none());
        Ok(Value::Object(t.locators[0].params(window)))
    }
    #[test]
    fn control_paths_pass_through_without_changing_window_or_action_permissions() {
        let path = json!([{"name":"订单"},{"control_type":"Pane"}]);
        let mut args = json!({"name":"保存","ancestors":path});
        let locator = |args: &Value| {
            serde_json::from_value::<Target>(
                json!({"scope":"foreground","locators":[{"type":"control","args":args}]}),
            )
            .unwrap()
        };
        let mut detector = search("uia", "find_control");
        detector.spec["parameters"]["properties"]["ancestors"] = json!({"type":"array"});
        let mut entries = vec![detector];
        assert!(
            locator(&args)
                .validate(&entries, None)
                .unwrap_err()
                .is_fatal()
        );
        let mut action = search("uia", "invoke_control");
        action.spec["readOnly"] = json!(false);
        entries.push(action);
        let mut control = locator(&args);
        control.validate(&entries, None).unwrap();
        assert_eq!(control.action, Some(1));
        assert_eq!(
            json!(control.locators[0].params(Some("bound"))),
            json!({"name":"保存","ancestors":path,"window_id":"bound"})
        );
        control.scope = Scope::Desktop;
        assert!(control.validate(&entries, None).is_err());
        args["ancestors"] = Value::Null;
        assert!(
            !locator(&args).locators[0]
                .prepare(&entries, false)
                .unwrap_err()
                .is_fatal()
        );
        args["ancestors"] = path;
        args["window_id"] = json!("spoofed");
        assert!(locator(&args).locators[0].prepare(&entries, false).is_err());
    }
    #[test]
    fn scaled_image_locators_require_explicit_scales_and_their_own_grant() {
        let target =
            |args: Value| json!({"scope":"desktop","locators":[{"type":"image","args":args}]});
        let image = || search("vision", "find_image");
        let scaled = || search("vision", "find_scaled_image");
        let flat = target(json!({"template_path":"C:/test.png"}));
        let explicit = target(json!({"template_path":"C:/test.png","scales":[0.75,1,1.25]}));
        assert!(Engine::preview_target(&flat, vec![scaled()]).is_err());
        assert!(Engine::preview_target(&explicit, vec![image()]).is_err());
        let engine = Engine::preview_target(&explicit, vec![image(), scaled()]).unwrap();
        let Action::Target(t) = &engine.nodes[0].action else {
            unreachable!()
        };
        assert_eq!(t.locators[0].detector, Some(1));
        assert_eq!(
            json!(t.locators[0].params(None)),
            json!({"template_path":"C:/test.png","scales":[0.75,1,1.25],"desktop":true,"max_results":2})
        );
        for scales in [
            Value::Null,
            json!([]),
            json!([0.249]),
            json!([4.1]),
            json!(["1"]),
            json!([1, 1, 1, 1, 1, 1, 1, 1, 1]),
        ] {
            assert!(
                Engine::preview_target(
                    &target(json!({"template_path":"C:/test.png","scales":scales})),
                    vec![scaled()]
                )
                .is_err()
            );
        }
    }
    #[test]
    fn search_options_preserve_the_host_owned_source_and_unique_match_requirement() {
        let region = json!({"x":0,"y":5,"width":400,"height":60});
        let image = json!({"template_path":"C:/test.png","region":region,"tolerance":25,"similarity":0.95,"grayscale":true});
        let mut expected = image.clone();
        expected["window_id"] = json!("selected");
        expected["max_results"] = json!(2);
        assert_eq!(
            preview_search("image", image, Some("selected")).unwrap(),
            expected
        );
        let color = json!({"color":"#AF0673","region":region,"tolerance":5});
        assert_eq!(
            preview_search("color", color, None).unwrap(),
            json!({"desktop":true,"max_results":2,
            "points":[{"dx":0,"dy":0,"color":"#AF0673"}],"tolerance":5,"region":region})
        );
        assert_eq!(
            preview_search("color", json!({"color":"#ABCDEF"}), None).unwrap()["tolerance"],
            0
        );
        let text = json!({"text":"^OK$","region":region,"language":"en-US","case_sensitive":true,"regex":true});
        let mut expected = text.clone();
        expected["desktop"] = json!(true);
        assert_eq!(preview_search("text", text, None).unwrap(), expected);
        for method in [Method::Text, Method::Color, Method::Image] {
            let hit = json!({"center_x":2,"center_y":7});
            assert!(matched(method, &json!({"found":true,"matches":[hit,hit]})).is_err());
            assert!(
                matched(
                    method,
                    &json!({"found":true,"matches":[hit],"truncated":true})
                )
                .is_err()
            );
        }
    }
    #[test]
    fn search_options_reject_injected_sources_and_invalid_bounds_before_execution() {
        for (kind, base) in [
            ("image", json!({"template_path":"C:/test.png"})),
            ("text", json!({"text":"ok"})),
            ("color", json!({"color":"#112233"})),
        ] {
            for (key, value) in [
                ("window_id", json!("wrong")),
                ("desktop", json!(true)),
                ("path", json!("C:/wrong.png")),
                ("points", json!([])),
                ("max_results", json!(1)),
                ("region", json!({"x":0})),
                ("region", json!({"x":-1,"y":0,"width":4,"height":5})),
                ("region", json!({"x":0,"y":0,"width":0,"height":5})),
                (
                    "region",
                    json!({"x":0,"y":0,"width":3,"height":5,"path":"extra"}),
                ),
            ] {
                let mut args = base.clone();
                args[key] = value;
                assert!(preview_search(kind, args, None).is_err(), "{kind} {key}");
            }
        }
        for args in [
            json!({"similarity":0}),
            json!({"similarity":1.2}),
            json!({"tolerance":-1}),
            json!({"tolerance":256}),
            json!({"grayscale":"yes"}),
            json!({"regex":true}),
        ] {
            let mut args = args;
            args["template_path"] = json!("C:/test.png");
            assert!(preview_search("image", args, None).is_err());
        }
        assert!(preview_search("text", json!({"text":"ok","language":" "}), None).is_err());
        assert!(preview_search("text", json!({"text":"ok","regex":{"$var":"x"}}), None).is_err());
    }
    #[test]
    fn percentages_include_the_first_and_last_pixel_on_negative_screens() {
        for (p, expected) in [(0., (-1200, -50)), (50., (400, 650)), (100., (1999, 1349))] {
            let t = json!({"scope":"desktop","locators":[point(p,p)]});
            assert_eq!(
                test_preview(Engine::preview_target(&t, vec![]).unwrap()).unwrap(),
                (0, expected)
            );
        }
        assert!(DESKTOP.check((-1201, 0)).is_err());
        assert!(DESKTOP.check((2000, 0)).is_err());
    }
    #[test]
    fn only_explicit_misses_allow_fallback() {
        let t = json!({"scope":"desktop","locators":[extension(),point(50.,50.)]});
        let result = |value: Value| {
            test_preview(Engine::preview_target(&t, vec![entry(move || value.clone())]).unwrap())
        };
        assert_eq!(result(json!({"found":false})).unwrap(), (1, (400, 650)));
        assert_eq!(
            result(json!({"found":true,"center_x":-30,"center_y":7})).unwrap(),
            (0, (-30, 7))
        );
        for invalid in [
            json!({}),
            json!({"found":true}),
            json!({"found":true,"matches":[{},{}]}),
            json!({"found":false,"truncated":true}),
            json!({"found":false,"matches":[{}]}),
        ] {
            assert!(result(invalid).is_err());
        }
    }
    #[test]
    fn waiting_rechecks_before_using_a_fixed_point() {
        let count = AtomicU32::new(0);
        let tool = entry(move || {
            if count.fetch_add(1, Ordering::Relaxed) == 0 {
                json!({"found":false})
            } else {
                json!({"found":true,"center_x":42,"center_y":20})
            }
        });
        let t = json!({"scope":"desktop","timeoutMs":750,"locators":[extension(),point(50.,50.)]});
        assert_eq!(
            test_preview(Engine::preview_target(&t, vec![tool]).unwrap()).unwrap(),
            (0, (42, 20))
        );
    }
    #[test]
    fn require_declared_local_read_only_locator_and_correct_coordinates() {
        let t = json!({"scope":"desktop","locators":[extension()]});
        for (path, bad) in [
            ("/readOnly", json!(false)),
            ("/localOnly", json!(false)),
            ("/macroDefinition", json!("v2:changed")),
            ("/macro/locator/space", json!("client")),
            ("/macro/macro", json!(false)),
        ] {
            let mut e = entry(|| panic!());
            *e.spec.pointer_mut(path).unwrap() = bad;
            assert!(Engine::preview_target(&t, vec![e]).is_err());
        }
        for rows in [
            vec![point(-1., 0.)],
            vec![point(10., 0.), extension()],
            vec![point(1., 101.)],
            vec![],
        ] {
            assert!(
                Engine::preview_target(&json!({"scope":"desktop","locators":rows}), vec![])
                    .is_err()
            );
        }
    }
    #[test]
    fn library_cannot_select_preview_mode_or_forge_a_write_slot() {
        let input = json!({"scope":"desktop","kind":"target","id":"a","preview":true,"locators":[
            {"type":"point","args":{"x":1,"y":2},"action":0}]});
        assert!(Engine::new(&json!([input]), vec![entry(|| panic!())]).is_err());
        assert!(Engine::preview_target(&input, vec![]).is_ok());
    }
}
