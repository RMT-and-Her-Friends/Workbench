//! 录制默认只在内存形成候选步骤。持久保存另行确认，不授予回放权限。
pub(crate) mod archive;
#[cfg(test)]
#[path = "../../../conformance/desktop_sandbox.rs"]
mod desktop_sandbox;
mod draft;
mod field;
mod hit;
mod native;
mod observe;
mod track;
use track::Precision;

use super::{Manager, key};
use crate::domain::{Entry, window_session};
use crate::mcp::Registry;
use crate::native::tasks::{Control, Description, Outcome, Progress, Task};
use rmt_window::Target;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 6 * 1024 * 1024;
const STALE: &str = "录制已结束或当前录制已变化。";

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Content {
    click: bool,
    drag: bool,
    wheel: bool,
    movement: bool,
    navigation: bool,
    function: bool,
    shortcut: bool,
    ordinary: bool,
    text: bool,
    switch: bool,
}

impl Content {
    fn mouse(self) -> bool {
        self.click || self.drag || self.wheel || self.movement
    }

    fn keyboard(self) -> bool {
        self.navigation || self.function || self.shortcut || self.ordinary
    }
}

#[derive(Clone, Default)]
struct Snapshot {
    tree: Option<Arc<Value>>,
    frame: Option<Arc<str>>,
    sampled: Option<Instant>,
}

struct PointerStart {
    at: u64,
    previous_ms: u64,
    index: usize,
    generation: u64,
    pause_generation: u64,
    snapshot: Snapshot,
}

struct Data {
    excluded: std::collections::HashSet<String>,
    typing: field::Typing,
    window: Option<Arc<Binding>>,
    started: Instant,
    paused_at: Option<Instant>,
    last_ms: u64,
    events: Vec<Value>,
    // Clock advance and overlap with the preceding row, in milliseconds.
    // Neither depends on keeping the key data erased on revoke.
    timing_ms: Vec<(u64, u64)>,
    // A desktop gesture is emitted on release. Restore its position at
    // press time only after the field observer has finished using indexes.
    gestures: Vec<(std::ops::Range<usize>, u64)>,
    bytes: usize,
    warnings: Vec<String>,
    error: Option<String>,
    snapshot: Snapshot,
    surface_revision: u64,
    generation: u64,
    pause_generation: u64,
}

impl Data {
    fn new() -> Self {
        Self {
            excluded: Default::default(),
            typing: field::Typing::default(),
            window: None,
            started: Instant::now(),
            paused_at: None,
            last_ms: 0,
            events: vec![],
            timing_ms: vec![],
            gestures: vec![],
            bytes: 0,
            warnings: vec![],
            error: None,
            snapshot: Snapshot::default(),
            surface_revision: 0,
            generation: 0,
            pause_generation: 0,
        }
    }

    fn foreground(&self) -> bool {
        self.window
            .as_ref()
            .is_some_and(|w| w.target.recording_foreground())
    }

    fn revoke_typing(&mut self) {
        self.typing.revoke(&mut self.events)
    }
    fn elapsed(&self) -> u64 {
        self.paused_at
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started)
            .as_millis() as u64
    }

    fn warn(&mut self, message: &str) {
        if self.warnings.len() < 10 && !self.warnings.iter().any(|w| w == message) {
            self.warnings.push(message.to_owned());
        }
    }

    fn pointer_start(&self, at: u64) -> PointerStart {
        PointerStart {
            at,
            previous_ms: self.last_ms,
            index: self.events.len(),
            generation: self.generation,
            pause_generation: self.pause_generation,
            snapshot: self.snapshot.clone(),
        }
    }

    fn push_cross_window(&mut self, mut event: Value, start: &PointerStart, end: u64) -> bool {
        // The input plugin can play the complete gesture, but cannot activate
        // a different window midway through it. Preserve the whole proposal.
        let switched = self.events[start.index..]
            .iter()
            .any(|row| row["variants"][0]["source"] == "window");
        let release_gap = end.saturating_sub(self.last_ms);
        if switched {
            let warning = "鼠标按住期间切换了窗口，回放将先完成鼠标操作再激活窗口。请核对后勾选。";
            event["selected"] = json!(false);
            event["note"] = json!(warning);
            self.warn(warning);
            self.last_ms = start.previous_ms;
        }
        if !self.push(event, start.at, end, start.snapshot.frame.as_deref()) {
            return false;
        }
        if switched {
            self.gestures
                .push((start.index..self.events.len(), release_gap));
        }
        true
    }

    fn draft(&mut self) -> Value {
        self.revoke_typing();
        // 一条连续轨迹只能整段排除，拆开可能留下未配对的按下或抬起。
        let mut skipped_control = false;
        for row in &mut self.events {
            if draft::has_control(&row["event"], &self.excluded) {
                *row = Value::Null;
                skipped_control = true;
            }
        }
        if skipped_control {
            self.warn("已排除含急停或全局控制键的按键片段。");
        }
        self.typing.edits.resolve(&mut self.events);
        // A removed key consumed both its preceding gap and its hold time.
        // Carry that time to the next visible event, keeping indexes stable.
        let mut timing = self.timing_ms.drain(..);
        let mut restore = |rows: &mut [Value], mut skipped: u64| {
            for (row, (advance, overlap)) in rows.iter_mut().zip(&mut timing) {
                if row.is_null() {
                    skipped += advance;
                } else if skipped != 0 {
                    // A drag is emitted on release. Time since its press
                    // already belongs to the drag, even if a key was removed.
                    let gap = row["gapMs"].as_u64().unwrap();
                    row["gapMs"] = json!(gap + skipped.saturating_sub(overlap));
                    skipped = 0;
                }
            }
            skipped
        };
        let mut cursor = 0;
        for (range, release_gap) in self.gestures.drain(..) {
            let before = restore(&mut self.events[cursor..range.start], 0);
            cursor = range.end;
            let rows = &mut self.events[range];
            // Both playback choices start at the same preceding event. Only
            // the skipped-gesture timeline needs time lost during the drag.
            let (gesture, inside) = rows.split_last_mut().unwrap();
            let tail = restore(inside, before);
            restore(std::slice::from_mut(gesture), before);
            rows.rotate_right(1);
            // gapMs describes playing the gesture first. If skipped, restore
            // the original gaps and the time from the last event to release.
            let mut gaps = Vec::with_capacity(rows.len());
            for row in &mut rows[1..] {
                if !row.is_null() {
                    gaps.push(std::mem::replace(&mut row["gapMs"], json!(0)));
                }
            }
            gaps.push(json!(release_gap + tail));
            rows[0]["gapsWithoutGestureMs"] = Value::Array(gaps);
        }
        restore(&mut self.events[cursor..], 0);
        self.events.retain(|event| !event.is_null());
        json!({"events":std::mem::take(&mut self.events),"warnings":self.warnings})
    }

    fn push(&mut self, mut event: Value, start: u64, end: u64, frame: Option<&str>) -> bool {
        event["gapMs"] = json!(start.saturating_sub(self.last_ms));
        let advance = end.saturating_sub(self.last_ms);
        let overlap = self.last_ms.saturating_sub(start);
        self.last_ms = end.max(self.last_ms);
        self.bytes += event.to_string().len();
        if self.bytes > MAX_BYTES {
            self.warn("录制已达到容量上限，已停止采集。");
            return false;
        }
        if let Some(image) = frame {
            if self.bytes + image.len() < MAX_BYTES / 2 {
                event["frame"] = json!(image);
                self.bytes += image.len();
            } else {
                self.warn("缩略图已达到内存上限，后续只保留动作。");
            }
        }
        self.timing_ms.push((advance, overlap));
        self.typing
            .edits
            .key(self.events.len(), self.generation, &event, start, end);
        self.events.push(event);
        true
    }
}

struct Binding {
    target: Target,
    window_id: String,
    title: String,
    selector: Value,
}

struct State {
    desktop: bool,
    precise: bool,
    precision: Precision,
    content: Content,
    stop: Arc<AtomicBool>,
    paused: AtomicBool,
    data: Mutex<Data>,
    fixed: Option<Arc<Binding>>,
    session: &'static str,
    tools: Vec<Entry>,
    controls: bool,
    frames: bool,
}

impl State {
    fn data(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn running(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && !self.paused.load(Ordering::Acquire)
    }

    fn active(&self) -> bool {
        self.running() && self.data().foreground()
    }

    fn bind(&self, window: Arc<Binding>) -> bool {
        let mut d = self.data();
        d.window = Some(window.clone());
        if self.content.switch
            && self.fixed.is_none()
            && let Some(tool) = draft::find(&self.tools, "desktop", "focus_window")
            && !self.paused.load(Ordering::Acquire)
            && !self.stop.load(Ordering::Acquire)
        {
            let args = json!({"window_id":{"$window":window.selector}});
            let event = json!({"name":"focus_window","args":args});
            let choice = draft::variant(&tool.spec, args, "window", "激活窗口");
            let at = d.elapsed();
            return d.push(
                json!({"event":event,"variants":[choice],"selected":true}),
                at,
                at,
                None,
            );
        }
        true
    }

    fn stop(&self, reason: Option<String>) {
        self.stop.store(true, Ordering::Release);
        let mut data = self.data();
        data.paused_at.get_or_insert_with(Instant::now);
        data.snapshot = Snapshot::default();
        if reason.is_some() {
            data.error = reason;
        }
    }

    fn pause(&self, paused: bool) {
        if self.stop.load(Ordering::Acquire) || self.paused.swap(paused, Ordering::AcqRel) == paused
        {
            return;
        }
        let mut data = self.data();
        data.generation += 1;
        data.pause_generation += 1;
        data.revoke_typing();
        data.snapshot = Snapshot::default();
        if paused {
            data.paused_at = Some(Instant::now());
        } else if let Some(start) = data.paused_at.take() {
            data.started += start.elapsed();
        }
    }

    fn lost_focus(&self) {
        // Reject stale window samples even after refocus. Desktop plugin
        // sources have no window binding and keep their own cursors.
        let mut data = self.data();
        data.window = None;
        data.generation += 1;
        data.snapshot = Snapshot::default();
        data.revoke_typing();
    }

    fn watch(&self) -> Result<(), String> {
        native::watch(self, || self.lost_focus(), self.capture())
    }

    fn capture(&self) -> impl FnMut(&str, Value) -> bool {
        let mut pointer = None;
        let mut trail = None;
        move |name, mut args| {
            let mut data = self.data();
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            if data.paused_at.is_some() {
                return true;
            }
            let end = data.elapsed();
            // Free motion is grouped in-place. Keep separate fragments when
            // another producer appended an event or the foreground changed.
            let name = if name == "track_move" {
                let time = args["time"].as_u64().unwrap() as u32;
                let mut point = json!({"action":"move","x":args["x"],"y":args["y"],"at_ms":0});
                let count = data.events.len();
                if let Some((index, generation, start)) = trail
                    && count == index
                    && data.generation == generation
                    && end.saturating_sub(data.last_ms) <= 120
                    && time.wrapping_sub(start) <= 10000
                    && let Some(row) = data.events.last_mut()
                    && let Some(events) = row
                        .pointer_mut("/event/args/events")
                        .and_then(Value::as_array_mut)
                    && events.len() < 512
                {
                    point["at_ms"] = json!(time.wrapping_sub(start));
                    let size = point.to_string().len() + 1;
                    let mut bytes = size;
                    events.push(point.clone());
                    // 原事件独立保留，缺少转换工具时仍合并移动点。
                    if let Some(trail) = row
                        .pointer_mut("/variants/0/step/args/events")
                        .and_then(Value::as_array_mut)
                    {
                        trail.push(point);
                        bytes += size;
                    }
                    data.last_ms = end;
                    data.bytes += bytes;
                    if data.bytes >= MAX_BYTES {
                        data.warn("录制已达到容量上限，已停止采集。");
                        return false;
                    }
                    return true;
                }
                trail = Some((count + 1, data.generation, time));
                args = json!({"events":[point]});
                if self.desktop {
                    "screen_track"
                } else {
                    "input_track"
                }
            } else {
                trail = None;
                name
            };
            if name == "pointer_down" {
                pointer = Some(data.pointer_start(end));
                return true;
            }
            if name == "pointer_cancel" {
                pointer = None;
                data.snapshot = Snapshot::default();
                data.surface_revision += 1;
                if self.content.drag {
                    data.warn("智能简化已跳过返回起点附近的拖动。请提高录制精度以保留轨迹。");
                }
                return true;
            }
            let private = field::ordinary(name, &args);
            if private && !data.typing.allowed {
                return true;
            }
            let press = if matches!(name, "click_window" | "drag_mouse")
                || matches!(name, "input_track" | "screen_track")
                    && args["events"][0]["action"] == "button_down"
            {
                let press = pointer.take();
                if let Some(start) = &press
                    && (start.pause_generation != data.pause_generation
                        || !self.desktop && start.generation != data.generation)
                {
                    return true;
                }
                press
            } else {
                None
            };
            let crossing = press
                .as_ref()
                .filter(|start| self.desktop && start.generation != data.generation);
            let mut snapshot = press
                .as_ref()
                .map_or_else(|| data.snapshot.clone(), |start| start.snapshot.clone());
            let at = if matches!(name, "input_track" | "screen_track") {
                let duration = args["events"]
                    .as_array()
                    .and_then(|e| e.last())
                    .and_then(|e| e["at_ms"].as_u64())
                    .unwrap_or(0);
                end.saturating_sub(duration)
            } else if matches!(name, "click_window" | "drag_mouse") {
                press.as_ref().map_or(end, |start| start.at)
            } else {
                end.saturating_sub(args["hold_ms"].as_u64().unwrap_or(0))
            };
            if snapshot
                .sampled
                .is_none_or(|t| t.elapsed() > Duration::from_millis(1100))
            {
                snapshot.tree = None;
            }
            let event = if matches!(name, "input_track" | "screen_track") {
                let binding = data
                    .window
                    .as_ref()
                    .map(|w| (w.title.as_str(), &w.selector));
                if name == "input_track"
                    && !data
                        .window
                        .as_ref()
                        .is_some_and(|w| w.target.recording_foreground())
                {
                    return true;
                }
                let click = draft::simple_click(&args);
                let control = if self.controls && crossing.is_none() {
                    click.and_then(|mut point| {
                        let window = data.window.as_ref()?;
                        if self.desktop {
                            if !window.target.recording_foreground() {
                                return None;
                            }
                            let p = windows::Win32::Foundation::POINT {
                                x: point["x"].as_i64()? as i32,
                                y: point["y"].as_i64()? as i32,
                            };
                            let (x, y) = native::hit(&window.target, p)?;
                            point["x"] = json!(x);
                            point["y"] = json!(y);
                        }
                        Some(draft::input(
                            &self.tools,
                            binding,
                            true,
                            "click_window",
                            point,
                            &snapshot,
                        ))
                    })
                } else {
                    None
                };
                draft::track(
                    &self.tools,
                    name,
                    args,
                    if self.desktop { None } else { binding },
                    control,
                )
            } else if self.desktop && !matches!(name, "press_key" | "key_chord") {
                let point = if self.controls
                    && crossing.is_none()
                    && name == "click_window"
                    && args["button"] == "left"
                {
                    data.window.as_ref().and_then(|w| {
                        if !w.target.recording_foreground() {
                            return None;
                        }
                        let p = windows::Win32::Foundation::POINT {
                            x: args["x"].as_i64()? as i32,
                            y: args["y"].as_i64()? as i32,
                        };
                        native::hit(&w.target, p)
                            .map(|(x, y)| ((w.title.as_str(), &w.selector), x, y))
                    })
                } else {
                    None
                };
                draft::desktop(&self.tools, name, args, point, &snapshot)
            } else if let Some(window) = data.window.as_ref() {
                draft::input(
                    &self.tools,
                    (!self.desktop).then_some((&window.title, &window.selector)),
                    self.controls,
                    name,
                    args,
                    &snapshot,
                )
            } else {
                return true;
            };
            // A new action may have changed the entire client area. A second
            // click before resampling must not invoke the previous button.
            if name != "move_mouse" && trail.is_none() {
                data.snapshot = Snapshot::default();
                data.surface_revision += 1;
            }
            if let Some(start) = crossing {
                return data.push_cross_window(event, start, end);
            }
            let frame = if name == "move_mouse" || trail.is_some() {
                None
            } else {
                snapshot.frame.as_deref()
            };
            let index = data.events.len();
            let accepted = data.push(event, at, end, frame);
            if private && accepted {
                data.typing.stage(index);
            }
            accepted
        }
    }

    fn run(&self, sources: Vec<Entry>) {
        thread::scope(|scope| {
            // Observers can block on an MCP response. Never make input capture
            // wait for a screenshot, UIA provider or third-party plugin.
            let _guard = StopOnExit(&self.stop);
            if self.controls || self.frames {
                scope.spawn(|| observe::sample(self));
            }
            if self.content.text || self.content.ordinary {
                scope.spawn(|| field::sample(self));
            }
            for source in sources {
                scope.spawn(move || observe::poll(self, &source));
            }
            let result = self.watch();
            self.stop(result.err());
        });
    }
}

struct StopOnExit<'a>(&'a AtomicBool);
impl Drop for StopOnExit<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

// 只为主动请求回执的工作区暂存一份结果。重取不得延长保留期，也不能发起采集。
pub(crate) struct Delivery {
    nonce: String,
    owner: String,
    id: String,
    receipt: String,
    created: Instant,
    draft: Value,
}
impl Delivery {
    pub(super) fn remaining(&self) -> Duration {
        Duration::from_secs(60).saturating_sub(self.created.elapsed())
    }
    fn matches(&self, params: &Value) -> bool {
        !self.remaining().is_zero() && params["id"] == self.id && params["receipt"] == self.receipt
    }
}

pub(super) struct Session {
    owner: String,
    receipt: Option<String>,
    id: String,
    state: Arc<State>,
    worker: JoinHandle<()>,
    heartbeat: Instant,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
    }
}

impl Session {
    pub(super) fn exclude_controls(&self, scheduler: &super::triggers::Scheduler) {
        self.state
            .data()
            .excluded
            .extend(scheduler.recording_controls().map(str::to_owned));
    }

    fn start(
        params: &Value,
        tools: Vec<Entry>,
        owner: &str,
        session: &'static str,
        admit: impl FnOnce(&Arc<AtomicBool>) -> Result<Option<Task>, String>,
    ) -> Result<Self, String> {
        let id = key(&params["id"])?.to_owned();
        let receipt = params.get("receipt").map(key).transpose()?;
        if receipt.is_some_and(|token| !(16..=128).contains(&token.len()) || token == id) {
            return Err("草稿回执无效。".into());
        }
        let window_id = params["windowId"]
            .as_str()
            .ok_or("请先选择目标窗口。")?
            .to_owned();
        let desktop = window_id == "desktop";
        let fixed = if desktop {
            None
        } else if window_id == "foreground" {
            if draft::find(&tools, "desktop", "list_windows").is_none() {
                return Err("请启用列出窗口工具。".into());
            }
            None
        } else {
            let selector = params.get("selector").unwrap_or(&params["title"]);
            let target = rmt_window::recording_target(
                &window_id,
                session,
                &AtomicBool::new(false),
                selector,
            )?;
            let title = target.recording_title();
            if title.trim().is_empty() || title != params["title"] {
                return Err("目标窗口已变化，请重新选择。".into());
            }
            Some(Arc::new(Binding {
                target,
                window_id,
                title,
                selector: selector.clone(),
            }))
        };
        let content: Content =
            serde_json::from_value(params["content"].clone()).map_err(|_| "录制内容无效。")?;
        let precision = params
            .get("precision")
            .cloned()
            .map(serde_json::from_value::<Precision>)
            .transpose()
            .map_err(|_| "录制精度无效。")?
            .unwrap_or_default();
        if precision != Precision::Smart
            && ((content.keyboard() || !desktop && content.mouse())
                && draft::find(&tools, "input", "input_track").is_none()
                || desktop
                    && content.mouse()
                    && draft::find(&tools, "input", "screen_track").is_none())
        {
            return Err("轨迹工具不可用，请启用键鼠输入插件或选用智能简化。".into());
        }
        if precision == Precision::Smart
            && desktop
            && content.mouse()
            && draft::find(&tools, "input", "screen_mouse").is_none()
        {
            return Err("请启用屏幕鼠标工具。".into());
        }
        let controls = content.click && params["controls"] == true;
        let frames = params["frames"] == true;
        let options = observe::options(&tools);
        if controls && options["controls"] != true
            || frames && options["frames"] != true
            || content.text && options["text"] != true
        {
            return Err("录制所需工具不可用，请重新打开录制。".into());
        }
        let sources = observe::sources(&tools, &params["sources"])?;
        let switches = fixed.is_none() && content.switch && options["switch"] == true;
        if !content.keyboard()
            && !content.mouse()
            && !content.text
            && !switches
            && sources.is_empty()
        {
            return Err("请至少选择一项录制内容或插件事件源。".into());
        }
        let state = Arc::new(State {
            desktop,
            precise: params["precise"] == true,
            precision,
            content,
            stop: Arc::new(AtomicBool::new(false)),
            paused: AtomicBool::new(false),
            fixed,
            session,
            tools,
            controls,
            frames,
            data: Mutex::new(Data::new()),
        });
        // 启动任何观察线程前，宿主必须确认持续提示。任务由采集线程持有到观察者全部退出。
        let task = admit(&state.stop)?;
        let worker_state = state.clone();
        let worker = thread::Builder::new()
            .name("macro-recorder".into())
            .spawn(move || {
                if !worker_state.stop.load(Ordering::Acquire) {
                    worker_state.run(sources);
                }
                if let Some(task) = task {
                    let error = worker_state.data().error.clone();
                    if task.stop_requested() {
                        task.finish(Outcome::Stopped, "录制已停止");
                    } else if error.is_some() {
                        task.finish(Outcome::Error, "录制中断，请核对草稿");
                    } else {
                        task.finish(Outcome::Success, "采集已结束");
                    }
                }
            })
            .map_err(|_| "无法启动录制。")?;
        Ok(Self {
            owner: owner.to_owned(),
            receipt: receipt.map(str::to_owned),
            id,
            state,
            worker,
            heartbeat: Instant::now(),
        })
    }

    fn status(&self, stop_keys: &[String]) -> Value {
        let foreground = self.state.desktop || self.state.active();
        let data = self.state.data();
        json!({"count":data.events.len(),"title":data.window.as_ref().map(|w| &w.title),"elapsedMs":data.elapsed(),"paused":self.state.paused.load(Ordering::Acquire),
            "foreground":foreground,"stopping":self.state.stop.load(Ordering::Acquire),"done":self.worker.is_finished(),
            "error":data.error,"emergency":!stop_keys.is_empty(),"stopKeys":stop_keys})
    }
}

impl Manager {
    pub(crate) fn interrupt_recording(&mut self, emergency: bool) {
        if let Some(session) = &mut self.recording {
            if emergency {
                self.triggers.pause(true, self.runs.running());
            }
            session.state.stop(Some(
                if emergency {
                    "已急停，触发器仍暂停。"
                } else {
                    "窗口已关闭，录制已停止。"
                }
                .into(),
            ));
        }
    }
    fn end_recording(&mut self) -> Result<Session, String> {
        let session = self.recording.take().ok_or(STALE)?;
        self.triggers.stops.recording(None);
        session.state.stop(None);
        self.triggers.set_recording(false, self.runs.running());
        Ok(session)
    }

    pub(super) fn record_tick(&mut self, emit: impl Fn(&str, Value)) {
        if self
            .recorded
            .as_ref()
            .is_some_and(|d| d.remaining().is_zero())
        {
            self.recorded = None;
        }
        // A disconnected WebView must not leave a recorder behind.
        if self
            .recording
            .as_ref()
            .is_some_and(|s| s.heartbeat.elapsed() > Duration::from_secs(15))
        {
            let _ = self.end_recording();
            emit("macro.triggers", self.triggers.status());
        }
    }

    pub(super) fn record(
        &mut self,
        registry: &Arc<Registry>,
        params: &Value,
        owner: &str,
        emit: impl Fn(&str, Value) -> bool,
    ) -> Result<Value, String> {
        let op = params["op"].as_str().ok_or(STALE)?;
        if op == "options" {
            let mut options = observe::options(&registry.recording_entries());
            options["draftReceipt"] = json!(true);
            return Ok(options);
        }
        if op == "start" {
            if self.recording.is_some() || self.runs.busy(None) {
                return Err("请先结束当前录制或窗口选择。".into());
            }
            let client = match self.runs.tasks.admission {
                super::tasks::Admission::Connected(client) => client.require_indicator()?,
                #[cfg(test)]
                super::tasks::Admission::Local => return Err("录制需要持续提示。".into()),
            };
            let stops = &self.triggers.stops;
            let session = Session::start(
                params,
                registry.recording_entries(),
                owner,
                window_session()?,
                |stop| {
                    stops.recording(Some(stop));
                    if !stops.can_resume(params["emergencyVersion"].as_u64()) {
                        return Err("已急停，请重新发起录制。".into());
                    }
                    let signal = stop.clone();
                    let id = rmt_runtime::token().map_err(|_| "无法创建录制任务。")?;
                    let task = client.admit(
                        &id,
                        Description::new("宏录制", "录制"),
                        stop,
                        Duration::from_secs(5),
                        move |action| {
                            if action == Control::Stop {
                                signal.store(true, Ordering::Release)
                            }
                        },
                    )?;
                    if stop.load(Ordering::Acquire)
                        || !task.update(Progress {
                            stage: Some("正在录制"),
                            ..Default::default()
                        })
                    {
                        task.finish(Outcome::Stopped, "录制未开始");
                        return Err("录制已取消或持续提示不可用。".into());
                    }
                    Ok(Some(task))
                },
            )?;
            session.exclude_controls(&self.triggers);
            self.triggers.set_recording(true, self.runs.running());
            let status = session.status(self.triggers.stop_keys());
            self.recorded = None;
            self.recording = Some(session);
            emit("macro.triggers", self.triggers.status());
            return Ok(status);
        }
        if self.recording.is_none()
            && let Some(d) = &self.recorded
            && d.owner == owner
            && d.matches(params)
        {
            match op {
                "draft" => return Ok(d.draft.clone()),
                "discard" => {
                    self.recorded = None;
                    return Ok(Value::Null);
                }
                _ => return Err(STALE.into()),
            }
        }
        if op == "discard" && self.recording.is_none() {
            return Ok(Value::Null);
        }
        let session = self
            .recording
            .as_mut()
            .filter(|s| s.owner == owner && s.id == params["id"])
            .ok_or(STALE)?;
        if matches!(op, "draft" | "discard")
            && session.receipt.as_deref() != params["receipt"].as_str()
        {
            return Err(STALE.into());
        }
        session.heartbeat = Instant::now();
        match op {
            "pause" => session
                .state
                .pause(params["paused"].as_bool().ok_or(STALE)?),
            "stop" => session.state.stop(None),
            "status" => {}
            "draft" | "discard" => {
                if op == "draft" && !session.worker.is_finished() {
                    return Err("录制尚未结束。".into());
                }
                let session = self.end_recording()?;
                emit("macro.triggers", self.triggers.status());
                if op == "discard" {
                    return Ok(Value::Null);
                }
                let draft = session.state.data().draft();
                if let Some(receipt) = session.receipt.as_deref() {
                    self.recorded = Some(Arc::new(Delivery {
                        nonce: rmt_runtime::storage::unique(),
                        owner: session.owner.clone(),
                        id: session.id.clone(),
                        receipt: receipt.to_owned(),
                        created: Instant::now(),
                        draft: draft.clone(),
                    }));
                }
                return Ok(draft);
            }
            _ => return Err(STALE.into()),
        }
        Ok(session.status(self.triggers.stop_keys()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_receipt_alone_does_not_authenticate_a_page() {
        let root = std::env::temp_dir().join(rmt_runtime::storage::unique());
        std::fs::create_dir(&root).unwrap();
        let registry = Arc::new(Registry::open(&root));
        let mut manager = Manager::default();
        let owner = "a".repeat(64);
        manager.recorded = Some(Arc::new(Delivery {
            nonce: "test".into(),
            owner: owner.clone(),
            id: "sample".into(),
            receipt: "0123456789abcdef".into(),
            created: Instant::now(),
            draft: json!({"events":[{"event":{"name":"press_key"}}],"warnings":[]}),
        }));
        let request =
            json!({"op":"draft","id":"sample","receipt":"0123456789abcdef","callerScope":owner});
        let result = manager.handle(
            &root,
            &registry,
            ("macro.record", &request, None),
            None,
            |_, _| true,
        );
        let wrong = "b".repeat(64);
        assert!(
            manager
                .handle(
                    &root,
                    &registry,
                    ("macro.record", &request, Some(&wrong)),
                    None,
                    |_, _| true
                )
                .is_err()
        );
        let mut discard = request.clone();
        discard["op"] = json!("discard");
        let _ = manager.handle(
            &root,
            &registry,
            ("macro.record", &discard, Some(&wrong)),
            None,
            |_, _| true,
        );
        assert!(
            manager
                .handle(
                    &root,
                    &registry,
                    ("macro.record", &request, Some(&owner)),
                    None,
                    |_, _| true
                )
                .is_ok()
        );
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err(), "请求参数不能代替宿主提供的页面作用域");
    }

    #[test]
    fn draft_receipt_cannot_extend_expiry_or_survive_reload() {
        let mut manager = Manager::default();
        let request = json!({"id":"sample","receipt":"0123456789abcdef"});
        let original = Instant::now();
        let delivery = |created| Delivery {
            nonce: "test".into(),
            owner: "a".repeat(64),
            id: "sample".into(),
            receipt: "0123456789abcdef".into(),
            created,
            draft: json!({"events":[{"event":{"name":"press_key"}}]}),
        };
        let current = delivery(original);
        assert!(current.matches(&request));
        assert_eq!(current.created, original);
        manager.recorded = Some(Arc::new(current));
        manager.reload("new");
        assert!(manager.recorded.is_none());
        let expired = delivery(original - Duration::from_secs(61));
        assert!(!expired.matches(&request));
        manager.recorded = Some(Arc::new(expired));
        manager.record_tick(|_, _| panic!("过期回执不能恢复采集"));
        assert!(manager.recorded.is_none());
    }

    #[test]
    fn concurrent_recording_requires_an_indicator_before_capture() {
        let root = std::env::temp_dir().join(rmt_runtime::storage::unique());
        std::fs::create_dir(&root).unwrap();
        let registry = Arc::new(Registry::open(&root));
        let mut manager = Manager::default();
        let existing = manager.runs.track("running", Some("a"));
        // 本地测试没有提示能力，也不提供可采集的窗口或事件。
        let request = json!({"op":"start","id":"session"});
        let failure = manager
            .record(&registry, &request, "owner", |_, _| true)
            .unwrap_err();
        assert!(failure.contains("持续提示"), "{failure}");
        assert!(manager.recording.is_none());
        assert!(!existing.load(Ordering::Acquire));
        let picker = manager.runs.track("picker", None);
        let failure = manager
            .record(&registry, &request, "owner", |_, _| true)
            .unwrap_err();
        assert!(failure.contains("窗口选择"), "{failure}");
        assert!(!picker.load(Ordering::Acquire));
        drop(manager);
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recorder_omits_configured_controls_and_preserves_the_next_interval() {
        let mut data = Data::new();
        let mut scheduler = super::super::triggers::Scheduler::default();
        scheduler.update_backup(
            &json!({"settings":{"backupStop":"Ctrl+F7","stopRunsKey":"Alt+Esc"}}),
            false,
        );
        data.excluded
            .extend(scheduler.recording_controls().map(str::to_owned));
        let backup = json!({"key":"F7","modifiers":["Ctrl"]});
        let track = json!({"events":[{"action":"key_down","key":"Alt"},
            {"action":"key_down","key":"Escape"},{"action":"key_up","key":"Escape"},
            {"action":"key_up","key":"Alt"}]});
        for (name, args, at) in [
            ("key_chord", backup, 25),
            ("input_track", track, 50),
            ("press_key", json!({"key":"F7"}), 75),
        ] {
            data.push(
                draft::input(&[], None, false, name, args, &Snapshot::default()),
                at,
                at,
                None,
            );
        }
        let draft = data.draft();
        assert_eq!(draft["events"].as_array().unwrap().len(), 1);
        assert_eq!(draft["events"][0]["event"]["args"]["key"], "F7");
        assert_eq!(draft["events"][0]["gapMs"], 75);
    }

    #[test]
    fn desktop_drag_precedes_mid_gesture_focus_and_does_not_repeat_elapsed_time() {
        let focus = |title| json!({"variants":[{"source":"window","label":title}],"selected":true});
        for name in ["screen_mouse", "screen_track"] {
            let mut data = Data::new();
            data.push(focus("A"), 100, 100, None);
            let press = data.pointer_start(150);
            data.generation += 1;
            data.push(focus("B"), 210, 210, None);
            let gesture =
                json!({"variants":[{"source":"screen","step":{"rawName":name}}],"selected":true});
            assert!(data.push_cross_window(gesture.clone(), &press, 350));
            data.push(focus("C"), 370, 370, None);
            let draft = data.draft();
            let rows = &draft["events"];
            assert_eq!(rows[0]["variants"][0]["label"], "A");
            assert_eq!(rows[1]["variants"], gesture["variants"]);
            assert_eq!(rows[1]["gapMs"], 50);
            assert_eq!(rows[1]["gapsWithoutGestureMs"], json!([110, 140]));
            assert_eq!(rows[1]["selected"], false);
            assert!(rows[1]["note"].as_str().unwrap().contains("核对"));
            assert_eq!(rows[2]["variants"][0]["label"], "B");
            assert_eq!(rows[2]["gapMs"], 0);
            assert_eq!(rows[3]["gapMs"], 20);
        }
    }

    #[test]
    fn desktop_drag_restores_multiple_gaps_after_private_rows_are_removed() {
        let mut data = Data::new();
        let focus = json!({"variants":[{"source":"window"}],"selected":true});
        let private = json!({"key":"private-key","selected":true});
        data.push(focus.clone(), 100, 100, None);
        let press = data.pointer_start(150);
        data.push(private.clone(), 180, 200, None);
        data.typing.stage(1);
        data.revoke_typing();
        data.push(focus.clone(), 210, 210, None);
        data.push(private.clone(), 215, 230, None);
        data.typing.stage(3);
        data.push(private.clone(), 235, 245, None);
        data.typing.stage(4);
        data.push(focus, 260, 260, None);
        data.push(private, 270, 320, None);
        data.typing.stage(6);
        assert!(data.push_cross_window(json!({"selected":true}), &press, 350));
        let draft = data.draft();
        let rows = draft["events"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert!(!draft.to_string().contains("private-key"));
        assert_eq!(rows[1]["gapMs"], 50);
        assert_eq!(rows[1]["gapsWithoutGestureMs"], json!([110, 50, 90]));
        assert_eq!(rows[2]["gapMs"], 0);
        assert_eq!(rows[3]["gapMs"], 0);
    }

    #[test]
    fn removed_keys_before_and_after_a_drag_keep_both_timelines() {
        let mut data = Data::new();
        let focus = json!({"variants":[{"source":"window"}],"selected":true});
        data.push(focus.clone(), 100, 100, None);
        data.push(json!({"key":"A"}), 110, 130, None);
        data.typing.stage(1);
        let press = data.pointer_start(150);
        data.revoke_typing();
        data.push(focus.clone(), 210, 210, None);
        assert!(data.push_cross_window(json!({"selected":true}), &press, 350));
        data.push(json!({"key":"B"}), 355, 365, None);
        data.typing.stage(4);
        data.push(focus, 370, 370, None);
        let draft = data.draft();
        let rows = draft["events"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1]["gapMs"], 50);
        assert_eq!(rows[1]["gapsWithoutGestureMs"], json!([110, 140]));
        assert_eq!(rows[2]["gapMs"], 0);
        assert_eq!(rows[3]["gapMs"], 20);
    }

    #[test]
    fn removed_keys_during_a_drag_do_not_extend_the_wait_before_press() {
        for press_ms in [100, 150, 190] {
            let mut data = Data::new();
            data.push(json!({"name":"A"}), 100, 100, None);
            let press = data.pointer_start(press_ms);
            data.push(json!({"key":"private"}), 180, 200, None);
            data.typing.stage(1);
            data.generation += 1;
            data.revoke_typing();
            let drag = json!({"selected":true,"duration_ms":350-press_ms});
            assert!(data.push_cross_window(drag, &press, 350));
            data.push(json!({"name":"C"}), 370, 370, None);
            let draft = data.draft();
            let rows = draft["events"].as_array().unwrap();
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[1]["gapMs"], press_ms - 100);
            assert_eq!(rows[1]["duration_ms"], 350 - press_ms);
            assert_eq!(rows[2]["gapMs"], 20);
            assert!(!draft.to_string().contains("private"));
        }
    }

    #[test]
    fn desktop_drag_without_window_actions_keeps_its_coordinates_and_selection() {
        let mut data = Data::new();
        let press = data.pointer_start(40);
        data.generation += 1;
        let row = json!({"variants":[{"source":"screen","step":{"args":{"x":-8,"to_x":30}}}],"selected":true});
        assert!(data.push_cross_window(row.clone(), &press, 210));
        let draft = data.draft();
        assert_eq!(draft["events"][0]["variants"], row["variants"]);
        assert_eq!(draft["events"][0]["selected"], true);
        assert_eq!(draft["events"][0]["gapMs"], 40);
        assert!(draft["events"][0].get("gapsWithoutGestureMs").is_none());
        assert_eq!(draft["warnings"], json!([]));
    }
}
