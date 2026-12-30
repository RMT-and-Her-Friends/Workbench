//! Non-activating plugin windows. Each gets a private message channel
//! without access to the main WebView IPC bridge.
mod indicator;
use crate::{chrome, geometry::work_area, host};
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tao::{
    dpi::{LogicalSize, PhysicalPosition},
    event_loop::EventLoopWindowTarget,
    platform::windows::{WindowBuilderExtWindows, WindowExtWindows},
    window::{Window, WindowBuilder},
};
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowRect, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow,
    },
};
use wry::{WebContext, WebView, WebViewBuilderExtWindows};

#[derive(Default)]
pub struct Overlays(HashMap<String, Overlay>);

struct Overlay {
    options: Value,
    html: Vec<u8>,
    surface: Option<Surface>,
    data: Value,
    next: Option<Instant>,
}

fn reply(view: &WebView, key: &str, msg: &Value) {
    let key = serde_json::to_string(key).unwrap();
    let _ = view.evaluate_script(&format!("window.rmtSurfaceMessage?.({key},{msg})"));
}

impl Overlays {
    pub fn update(
        &mut self,
        raw: &str,
        target: &EventLoopWindowTarget<host::Event>,
        context: &mut WebContext,
        proxy: &host::Proxy,
        main: &Window,
        view: &WebView,
    ) {
        let Ok(mut request) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        let key = request["key"].as_str().unwrap_or_default().to_owned();
        match request["op"].as_str() {
            Some("showMain") => chrome::show(main),
            Some("dispose") => {
                self.0.remove(&key);
            }
            Some("create") if !key.is_empty() && key.len() <= 100 && self.0.len() < 16 => {
                let Some(html) = request["html"].as_str().filter(|s| s.len() <= 1024 * 1024) else {
                    return;
                };
                self.0.insert(
                    key,
                    Overlay {
                        options: request["options"].clone(),
                        html: html.as_bytes().to_vec(),
                        surface: None,
                        data: Value::Null,
                        next: None,
                    },
                );
            }
            Some("render") => {
                let Some(overlay) = self.0.get_mut(&key) else {
                    return;
                };
                overlay.data = request["data"].take();
                if overlay.data.is_null() {
                    overlay.next = None;
                    if let Some(surface) = overlay.surface.as_mut() {
                        surface.visible(false);
                        if surface.ready {
                            let _ = surface.view.evaluate_script("window.render(null)");
                        }
                    }
                    return;
                }
                if overlay.surface.is_none() {
                    overlay.surface = Surface::new(
                        target,
                        context,
                        proxy.clone(),
                        key.clone(),
                        overlay.html.clone(),
                        &overlay.options,
                    );
                    if overlay.surface.is_none() {
                        reply(view, &key, &serde_json::json!({"error":true}));
                        return;
                    }
                }
                overlay.render(main);
            }
            _ => {}
        }
    }
    pub fn message(&mut self, key: &str, raw: &str, main: &Window, view: &WebView) {
        if let Some(overlay) = self.0.get_mut(key) {
            overlay.message(key, raw, main, view)
        }
    }
    pub fn tick(&mut self, main: &Window) -> Option<Instant> {
        self.0
            .values_mut()
            .filter_map(|overlay| overlay.tick(main))
            .min()
    }
}

struct Surface {
    view: WebView,
    window: Window,
    ready: bool,
    visible: bool,
    height: f64,
    width: f64,
}
impl Surface {
    fn new(
        target: &EventLoopWindowTarget<host::Event>,
        context: &mut WebContext,
        proxy: host::Proxy,
        key: String,
        html: Vec<u8>,
        options: &Value,
    ) -> Option<Self> {
        let width = options["width"].as_u64().unwrap_or(320).clamp(64, 1280) as f64;
        let height = options["height"].as_u64().unwrap_or(80).clamp(32, 720) as f64;
        let window = WindowBuilder::new()
            .with_title(options["title"].as_str().unwrap_or("Workbench"))
            .with_decorations(false)
            .with_visible(false)
            .with_resizable(false)
            .with_focused(false)
            .with_focusable(false)
            .with_skip_taskbar(true)
            .with_always_on_top(true)
            .with_transparent(true)
            .with_inner_size(LogicalSize::new(width, height))
            .build(target)
            .ok()?;
        let view = chrome::webview(context)
            .with_custom_protocol("overlay".into(), move |_, _| {
                wry::http::Response::builder()
                    .header("Content-Type", "text/html; charset=utf-8")
                    .header("Cache-Control", "no-store")
                    .header("Content-Security-Policy","default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
                    .body(std::borrow::Cow::Owned(html.clone()))
                    .unwrap()
            })
            .with_url("overlay://localhost/index.html")
            .with_transparent(true)
            .with_focused(false)
            .with_browser_accelerator_keys(false)
            .with_navigation_handler(|url| {
                url == "overlay://localhost/index.html"
                    || url == "http://overlay.localhost/index.html"
            })
            .with_ipc_handler(move |req| {
                let body = req.into_body();
                if body.len() <= 2048 {
                    let _ = proxy.send_event(host::Event::SurfaceMessage(key.clone(),body));
                }
            })
            .build(&window)
            .ok()?;
        Some(Self {
            window,
            view,
            ready: false,
            visible: false,
            height,
            width,
        })
    }

    fn visible(&mut self, show: bool) {
        if show == self.visible {
            return;
        }
        self.visible = show;
        let hwnd = HWND(self.window.hwnd() as _);
        // Never transfer keyboard focus on visibility changes.
        unsafe {
            let _ = ShowWindow(hwnd, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }

    fn place(&self, main: &Window, position: &str, hide_fullscreen: bool) -> bool {
        let Some(screen) = main.current_monitor().or_else(|| main.primary_monitor()) else {
            return false;
        };
        if hide_fullscreen {
            let mut rect = RECT::default();
            let origin = screen.position();
            let size = screen.size();
            // Compare the foreground bounds with the whole monitor, not its
            // work area. Ordinary maximized windows leave room for the tray.
            let foreground = unsafe { GetForegroundWindow() };
            if !foreground.is_invalid()
                && foreground != HWND(self.window.hwnd() as _)
                && unsafe { GetWindowRect(foreground, &mut rect) }.is_ok()
                && rect.left <= origin.x
                && rect.top <= origin.y
                && rect.right >= origin.x + size.width as i32
                && rect.bottom >= origin.y + size.height as i32
            {
                return false;
            }
        }
        let (left, top, right, bottom) = work_area(&screen);
        let scale = screen.scale_factor();
        let (w, h, pad) = (self.width * scale, self.height * scale, 16. * scale);
        let x = match position {
            "left" => left + pad,
            "right" | "bottom" => right - w - pad,
            _ => (left + right - w) / 2.,
        }
        .clamp(left, (right - w).max(left));
        let y = if position == "bottom" {
            (bottom - h - pad).max(top)
        } else {
            top + pad
        };
        let point = PhysicalPosition::new(x.round() as i32, y.round() as i32);
        if self.window.outer_position().ok() != Some(point) {
            self.window.set_outer_position(point);
        }
        true
    }
}

impl Overlay {
    fn render(&mut self, main: &Window) {
        if let Some(surface) = self.surface.as_mut()
            && surface.ready
            && !self.data.is_null()
        {
            let _ = surface
                .view
                .evaluate_script(&format!("window.render({})", self.data));
            self.next = Some(Instant::now());
            self.tick(main);
        }
    }

    fn message(&mut self, key: &str, raw: &str, main: &Window, view: &WebView) {
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        if raw == "ready" {
            surface.ready = true;
            self.render(main);
            return;
        }
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        if let Some(h) = msg["height"].as_u64() {
            let height = h.clamp(32, 720) as f64;
            if surface.height != height {
                surface.height = height;
                surface
                    .window
                    .set_inner_size(LogicalSize::new(surface.width, height));
                self.next = Some(Instant::now());
            }
            return;
        }
        if surface.visible {
            reply(view, key, &msg)
        }
    }

    pub fn tick(&mut self, main: &Window) -> Option<Instant> {
        let next = self.next?;
        if next > Instant::now() {
            return Some(next);
        }
        let surface = self.surface.as_mut()?;
        if self.data.is_null() {
            self.next = None;
            return None;
        }
        let visible = surface.place(
            main,
            self.data["position"].as_str().unwrap_or("center"),
            self.data["fullscreen"] != false,
        );
        surface.visible(visible);
        self.next = Some(Instant::now() + Duration::from_millis(750));
        self.next
    }
}

// The host owns this subscription and the private WebView, even while the
// layout page is absent. Only signed-off module bytes from Registry are used.
#[derive(Default)]
pub struct TaskWindows {
    live: HashMap<String, TaskWindow>,
    preferences: HashMap<String, Value>,
}
struct TaskWindow {
    surface: Surface,
    stamp: String,
    activation: String,
    indicator: Option<indicator::Indicator>,
    control: bool,
    subscription: Option<Value>,
    placement: Option<Value>,
    dirty: bool,
    next: Option<Instant>,
}
impl TaskWindows {
    pub fn sync(
        &mut self,
        list: Vec<Value>,
        target: &EventLoopWindowTarget<host::Event>,
        context: &mut WebContext,
        proxy: &host::Proxy,
        inbox: &host::inbox::Inbox,
    ) {
        self.live.retain(|key, w| {
            let keep = list.iter().any(|m| m["activation"] == w.activation);
            if !keep && let Some(probe) = &mut w.indicator {
                probe.withdraw(key, inbox);
            }
            keep
        });
        for m in list {
            let (Some(stamp), Some(activation)) = (m["stamp"].as_str(), m["activation"].as_str())
            else {
                continue;
            };
            if self.live.values().any(|w| w.activation == activation) {
                continue;
            }
            let key = format!("feed:{}", rmt_workbench::storage::unique());
            if let Some(surface) = Surface::new(
                target,
                context,
                proxy.clone(),
                key.clone(),
                m["html"].as_str().unwrap_or_default().as_bytes().to_vec(),
                &m["options"],
            ) {
                self.live.insert(
                    key,
                    TaskWindow {
                        surface,
                        stamp: stamp.into(),
                        activation: activation.into(),
                        indicator: (m["indicator"] == true).then(indicator::Indicator::default),
                        control: m["control"] == true,
                        subscription: None,
                        placement: None,
                        dirty: true,
                        next: None,
                    },
                );
            }
        }
    }
    pub fn configure(&mut self, raw: &str) -> bool {
        let Ok(v) = serde_json::from_str::<Value>(raw) else {
            return false;
        };
        if v["op"] != "taskPreferences" {
            return v["key"].as_str().is_some_and(|k| k.starts_with("feed:"));
        }
        if raw.len() > 16384 {
            return true;
        }
        let Some(stamp) = v["stamp"].as_str() else {
            return true;
        };
        if self.preferences.len() >= 64 && !self.preferences.contains_key(stamp) {
            return true;
        }
        if let Some(w) = self.live.values_mut().find(|w| w.stamp == stamp) {
            w.dirty = true;
        }
        self.preferences.insert(stamp.into(), v["data"].clone());
        true
    }
    pub fn message(
        &mut self,
        key: &str,
        raw: &str,
        main: &Window,
        view: &WebView,
        inbox: &host::inbox::Inbox,
    ) -> bool {
        let Some(w) = self.live.get_mut(key) else {
            return key.starts_with("feed:");
        };
        if !inbox.task_window_active(&w.activation) {
            return true;
        }
        if raw == "ready" {
            if let Some(probe) = &mut w.indicator {
                probe.withdraw(key, inbox);
            }
            w.surface.ready = true;
            w.dirty = true;
            return true;
        }
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            return true;
        };
        if msg.get("indicator").is_some() {
            if let Some(probe) = &mut w.indicator {
                probe.answer(key, &w.surface, &msg, inbox);
            }
        } else if let Some(h) = msg["height"].as_u64() {
            let height = h.clamp(32, 720) as f64;
            if height != w.surface.height {
                w.surface.height = height;
                w.surface
                    .window
                    .set_inner_size(LogicalSize::new(w.surface.width, height));
                w.next = Some(Instant::now());
            }
        } else if let Some(show) = msg["visible"].as_bool() {
            w.placement = show.then_some(msg);
            if !show {
                if let Some(probe) = &mut w.indicator {
                    probe.withdraw(key, inbox);
                }
                w.surface.visible(false)
            }
            w.next = show.then(Instant::now);
        } else if w.surface.visible
            && let Some(snapshot) = &w.subscription
        {
            let row = |r: &&Value| r["id"] == msg["id"];
            let active = snapshot["active"].as_array().unwrap().iter().find(row);
            if msg["action"] == "open" {
                if self
                    .preferences
                    .get(&w.stamp)
                    .is_some_and(|v| v["canOpen"] == true)
                    && (active.is_some()
                        || snapshot["recent"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|r| row(&r)))
                {
                    chrome::show(main);
                    let _ = view.evaluate_script(&format!("window.rmtShowTasks?.({})", msg["id"]));
                }
            } else if w.control
                && let Some(t) = active
                && msg["revision"] == t["revision"]
                && (t["native"] == true || t["external"] == true)
            {
                inbox.control(serde_json::json!({"source":t["source"],"id":t["id"],"revision":t["revision"],"action":msg["action"]}));
            } else if w.control
                && let Some(t) = active
                && msg["revision"] == t["revision"]
            {
                // Page-only executors still own their callbacks.
                let _ = view.evaluate_script(&format!(
                    "window.rmtTaskControl?.({},{},{})",
                    t["id"], t["revision"], msg["action"]
                ));
            }
        }
        true
    }
    pub fn tick(&mut self, main: &Window, inbox: &host::inbox::Inbox) -> Option<Instant> {
        let now = Instant::now();
        self.live
            .iter_mut()
            .filter_map(|(key, w)| {
                if !inbox.task_window_active(&w.activation) {
                    if let Some(probe) = &mut w.indicator {
                        probe.withdraw(key, inbox);
                    }
                    w.surface.visible(false);
                    return None;
                }
                if !w.surface.ready {
                    return None;
                }
                if let Some(next) = inbox.summary(
                    w.subscription.as_ref().and_then(|v| v["revision"].as_u64()),
                    w.control,
                ) {
                    w.subscription = Some(next);
                    w.dirty = true;
                }
                if w.dirty
                    && let Some(snapshot) = &w.subscription
                {
                    let config = self.preferences.get(&w.stamp).unwrap_or(&Value::Null);
                    if w.surface
                        .view
                        .evaluate_script(&format!("window.onTasks({snapshot},{config})"))
                        .is_ok()
                    {
                        w.dirty = false;
                    }
                }
                if let Some(data) = &w.placement
                    && w.next.is_some_and(|t| t <= now)
                {
                    let visible = w.surface.place(
                        main,
                        data["position"].as_str().unwrap_or("center"),
                        data["fullscreen"] != false,
                    );
                    w.surface.visible(visible);
                    w.next = Some(now + Duration::from_millis(750));
                }
                let poll = w.indicator.as_mut().and_then(|probe| {
                    probe.poll(key, &w.surface, w.subscription.as_ref(), inbox, now)
                });
                w.next.into_iter().chain(poll).min()
            })
            .min()
    }
}
