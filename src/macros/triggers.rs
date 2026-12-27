//! Native scheduling stays on the IPC thread, including the Windows message
//! queue. Busy macros skip their own triggers without delaying other macros.
use super::{Runs, hotkeys::Hotkeys, key};
use crate::{
    macro_engine::Detector,
    mcp::{Monitor, Registry},
};
use rmt_workbench::storage;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const STOP: &str = "Ctrl+Alt+End";
const INVALID: &str = "触发器格式无效，请检查触发方式、编号和时间。";

#[derive(PartialEq)]
enum Source {
    Hotkey(String),
    Interval(Duration),
    Daily(u16),
    Poll {
        interval: Duration,
        rising: bool,
        node: Value,
    },
}

#[derive(PartialEq)]
pub(super) struct Binding {
    id: String,
    owner: String,
    source: Source,
}

fn minute(s: &str) -> Option<u16> {
    let [a, b, b':', c, d] = *s.as_bytes() else {
        return None;
    };
    if ![a, b, c, d].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hour = (a - b'0') * 10 + b - b'0';
    let min = (c - b'0') * 10 + d - b'0';
    (hour < 24 && min < 60).then_some(hour as u16 * 60 + min as u16)
}

// Use local civil time for daily alarms, monotonic time for delays.
fn local_minute() -> Option<(u32, u16)> {
    #[cfg(windows)]
    let (y, m, d, h, min) = {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    };
    #[cfg(unix)]
    let (y, m, d, h, min) = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut t = std::mem::MaybeUninit::<libc::tm>::uninit();
        if libc::localtime_r(&now, t.as_mut_ptr()).is_null() {
            return None;
        }
        let t = t.assume_init();
        (
            t.tm_year + 1900,
            t.tm_mon + 1,
            t.tm_mday,
            t.tm_hour as u16,
            t.tm_min as u16,
        )
    };
    Some((y as u32 * 10000 + m as u32 * 100 + d as u32, h * 60 + min))
}

pub(super) fn bindings(lib: &Value) -> Result<Vec<Binding>, String> {
    let mut result = vec![];
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    for item in lib["items"].as_array().ok_or(INVALID)? {
        let Some(triggers) = item.get("triggers") else {
            continue;
        };
        if item["kind"] != "macro" {
            return Err(INVALID.into());
        }
        for t in triggers.as_array().ok_or(INVALID)? {
            let id = key(&t["id"])?;
            if !ids.insert(id) {
                return Err(INVALID.into());
            }
            let enabled = t["enabled"].as_bool().ok_or(INVALID)?;
            let source = match t["kind"].as_str() {
                Some("hotkey") => {
                    let name = t["key"].as_str().ok_or(INVALID)?;
                    if enabled && (name == STOP || !keys.insert(name)) {
                        return Err(format!("快捷键 {name} 已绑定或保留，请换一个。"));
                    }
                    Source::Hotkey(name.to_owned())
                }
                Some("interval") => {
                    let s = t["seconds"]
                        .as_u64()
                        .filter(|s| (1..=86400).contains(s))
                        .ok_or(INVALID)?;
                    Source::Interval(Duration::from_secs(s))
                }
                Some("daily") => Source::Daily(t["time"].as_str().and_then(minute).ok_or(INVALID)?),
                Some("poll") => {
                    let ms = t["intervalMs"]
                        .as_u64()
                        .filter(|n| (500..=60000).contains(n))
                        .ok_or(INVALID)?;
                    let rising = match t["edge"].as_str() {
                        Some("rising") => true,
                        Some("falling") => false,
                        _ => return Err(INVALID.into()),
                    };
                    if !t["node"]["args"].is_object() || t["node"]["kind"] != "tool" {
                        return Err(INVALID.into());
                    }
                    Source::Poll {
                        interval: Duration::from_millis(ms),
                        rising,
                        node: t["node"].clone(),
                    }
                }
                _ => return Err(INVALID.into()),
            };
            if enabled {
                result.push(Binding {
                    id: id.into(),
                    owner: key(&item["id"])?.into(),
                    source,
                });
            }
        }
    }
    Ok(result)
}

struct Watch {
    monitor: Monitor,
    binding: Binding,
    next: Instant,
    last_day: Option<u32>,
    baseline: Option<(String, bool)>,
    error: Option<String>,
}

impl Watch {
    fn new(binding: Binding) -> Self {
        let mut next = Instant::now();
        let mut last_day = None;
        match binding.source {
            Source::Interval(delay) => next += delay,
            // Enabling/restarting within the target minute isn't a clock tick.
            Source::Daily(target) => {
                last_day = local_minute()
                    .filter(|&(_, m)| m >= target)
                    .map(|(day, _)| day);
            }
            _ => {}
        }
        Self {
            monitor: Monitor::default(),
            binding,
            next,
            last_day,
            baseline: None,
            error: None,
        }
    }

    fn due(&mut self, now: Instant, pressed: &[String]) -> bool {
        if self.error.is_some() || now < self.next {
            return false;
        }
        match &self.binding.source {
            Source::Hotkey(key) => pressed.contains(key),
            Source::Interval(delay) => {
                self.next = now + *delay;
                true
            }
            Source::Daily(target) => {
                self.next = now + Duration::from_millis(500);
                self.daily(local_minute(), *target)
            }
            Source::Poll { .. } => false,
        }
    }

    fn daily(&mut self, time: Option<(u32, u16)>, target: u16) -> bool {
        let Some((day, minute)) = time else {
            return false;
        };
        if minute != target || self.last_day == Some(day) {
            return false;
        }
        self.last_day = Some(day);
        true
    }

    fn observe(&mut self, result: Result<(String, bool), String>) -> bool {
        let Source::Poll {
            interval, rising, ..
        } = self.binding.source
        else {
            return false;
        };
        self.next = Instant::now() + interval;
        match result {
            Err(message) => {
                self.monitor = Monitor::default();
                self.error = Some(message);
                self.baseline = None;
                false
            }
            Ok((source, value)) => {
                self.error = None;
                let fire = self
                    .baseline
                    .as_ref()
                    .is_some_and(|(prev, old)| *prev == source && *old != value && value == rising);
                self.baseline = Some((source, value));
                fire
            }
        }
    }
}

struct Sample {
    id: String,
    // A probe overlapping a run may update its baseline, never queue a rerun.
    suppressed: bool,
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<Result<(String, bool), String>>,
}

impl Sample {
    fn start(
        id: String,
        suppressed: bool,
        node: &Value,
        registry: &Arc<Registry>,
        monitor: &mut Monitor,
    ) -> Result<Self, String> {
        let detector = Detector::new(node, registry.monitor_entries(node, monitor))?;
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let worker = thread::Builder::new()
            .name("macro-monitor".into())
            .spawn(move || {
                let source = detector.source.clone();
                let value = detector.sample(flag)?;
                Ok((source, value))
            })
            .map_err(|_| "无法启动条件监测。")?;
        Ok(Self {
            id,
            suppressed,
            cancel,
            worker,
        })
    }
}

struct Offer {
    ticket: String,
    trigger_id: String,
    at: Instant,
}

#[derive(Default)]
pub(super) struct Scheduler {
    keys: Hotkeys,
    watches: Vec<Watch>,
    sample: Option<Sample>,
    emergency: bool,
    pub paused: bool,
    offers: HashMap<String, Offer>,
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.cancel_sample();
    }
}

impl Scheduler {
    pub fn active(&self) -> bool {
        !self.paused && !self.watches.is_empty()
    }

    #[cfg(windows)]
    pub(super) fn recording_stop(&self) -> bool {
        self.keys.drain().iter().any(|key| key == STOP)
    }
    fn cancel_sample(&self) {
        if let Some(s) = &self.sample {
            s.cancel.store(true, Ordering::Release);
        }
    }
    pub fn arm(&mut self, running: bool) -> bool {
        let needed = self.active() || running;
        if needed && !self.emergency {
            self.emergency = self.keys.register(STOP).is_ok();
        } else if !needed && self.emergency {
            self.keys.unregister(STOP);
            self.emergency = false;
        }
        self.emergency
    }

    pub fn configure(&mut self, bindings: Vec<Binding>, running: bool) {
        self.offers.clear();
        // Keep the phase and baseline when autosaving unrelated edits.
        let mut previous = std::mem::take(&mut self.watches);
        for watch in &previous {
            if let Source::Hotkey(name) = &watch.binding.source
                && (self.paused || !bindings.contains(&watch.binding))
            {
                self.keys.unregister(name);
            }
        }
        for binding in bindings {
            let old = previous.iter().position(|w| w.binding == binding);
            let mut watch = match old {
                Some(i) if !self.paused => previous.swap_remove(i),
                _ => Watch::new(binding),
            };
            if !self.paused
                && let Source::Hotkey(name) = &watch.binding.source
                && (old.is_none() || watch.error.is_some())
            {
                watch.error = self.keys.register(name).err();
            }
            self.watches.push(watch);
        }
        if self
            .sample
            .as_ref()
            .is_some_and(|s| previous.iter().any(|w| w.binding.id == s.id))
        {
            self.cancel_sample();
        }
        if self.watches.is_empty() {
            self.paused = false;
        }
        self.arm(running);
    }

    pub fn pause(&mut self, paused: bool, running: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        self.offers.clear();
        self.cancel_sample();
        for watch in &mut self.watches {
            watch.monitor = Monitor::default();
            watch.error = None;
            watch.baseline = None;
            if let Source::Hotkey(name) = &watch.binding.source {
                if paused {
                    self.keys.unregister(name);
                } else {
                    watch.error = self.keys.register(name).err();
                }
            }
            if !paused {
                watch.next = Instant::now();
                match watch.binding.source {
                    Source::Interval(delay) => watch.next += delay,
                    Source::Daily(target) => {
                        if let Some((day, m)) = local_minute()
                            && m >= target
                        {
                            watch.last_day = Some(day);
                        }
                    }
                    _ => {}
                }
            }
        }
        self.arm(running);
    }

    pub fn status(&self) -> Value {
        let mut errors = json!({});
        let mut pending = vec![];
        for w in &self.watches {
            if let Some(message) = &w.error {
                errors[&w.binding.id] = json!(message);
            } else if w.baseline.is_none() && matches!(w.binding.source, Source::Poll { .. }) {
                pending.push(&w.binding.id);
            }
        }
        json!({"paused":self.paused,"emergency":self.emergency,"errors":errors,"pending":pending})
    }

    fn accept(&mut self, id: &str, owner: &str) -> Option<String> {
        if self.offers.get(owner)?.ticket != id {
            return None;
        }
        let offer = self.offers.remove(owner)?;
        (offer.at.elapsed() < Duration::from_secs(2)).then_some(offer.trigger_id)
    }

    // Only a manual run can supply arguments. Tie an automatic run to the
    // actual winning trigger and read its saved values from this revision.
    pub(super) fn arguments(
        &mut self,
        params: &Value,
        owner: &str,
        library: &Value,
    ) -> Result<Option<Value>, String> {
        let Some(ticket) = params.get("trigger") else {
            return Ok(params.get("args").cloned());
        };
        let id = self
            .accept(key(ticket)?, owner)
            .ok_or("触发已取消或过期。")?;
        let trigger = library["items"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == owner))
            .and_then(|item| item["triggers"].as_array())
            .and_then(|triggers| {
                triggers
                    .iter()
                    .find(|t| t["id"] == id && t["enabled"] == true)
            })
            .ok_or("触发器已变更，请重新触发。")?;
        Ok(trigger.get("args").cloned())
    }

    pub fn started(&mut self, owner: &str) {
        // A manual start supersedes any outstanding offer for this macro.
        self.offers.remove(owner);
        if let Some(sample) = &mut self.sample
            && self
                .watches
                .iter()
                .any(|w| w.binding.id == sample.id && w.binding.owner == owner)
        {
            sample.suppressed = true;
        }
    }

    // Advance every clock, including those belonging to busy macros. Prefer
    // the hotkey when several sources on one macro coincide.
    fn dispatch(
        &mut self,
        now: Instant,
        pressed: &[String],
        edge: Option<usize>,
        runs: &Runs,
        mut emit: impl FnMut(&str, Value),
    ) {
        let mut slots = HashMap::new();
        let mut due = Vec::new();
        for (i, watch) in self.watches.iter_mut().enumerate() {
            if !watch.due(now, pressed) && edge != Some(i) {
                continue;
            }
            let b = &watch.binding;
            if runs.busy(Some(&b.owner)) {
                continue;
            }
            let slot = *slots.entry(&b.owner).or_insert(due.len());
            if slot == due.len() {
                due.push(b);
            } else if matches!(b.source, Source::Hotkey(_)) {
                due[slot] = b;
            }
        }
        for b in due {
            let id = storage::unique();
            let event = json!({"id":id,"macroId":b.owner,"triggerId":b.id});
            self.offers.insert(
                b.owner.clone(),
                Offer {
                    ticket: id,
                    trigger_id: b.id.clone(),
                    at: now,
                },
            );
            emit("macro.trigger", event);
        }
    }

    fn emergency_stop(&mut self, runs: &Runs, emit: impl Fn(&str, Value)) {
        crate::journal::record("macro", "warn", "", "已紧急停止全部宏", Value::Null);
        runs.stop_all();
        if self.active() {
            self.pause(true, runs.running());
            emit("macro.triggers", self.status());
        }
    }

    // The UI submits a normal run using its saved revision. A short-lived,
    // one-use ticket prevents delayed WebView messages from replaying a trigger.
    pub fn tick(&mut self, registry: &Arc<Registry>, runs: &Runs, emit: impl Fn(&str, Value)) {
        let pressed = self.keys.drain();
        if pressed.iter().any(|k| k == STOP) {
            self.emergency_stop(runs, emit);
            return;
        }
        if !self.active() {
            return;
        }
        let now = Instant::now();
        let mut edge = None;
        if let Some(s) = self.sample.take_if(|s| s.worker.is_finished())
            && !s.cancel.load(Ordering::Acquire)
            && let Some(i) = self.watches.iter().position(|w| w.binding.id == s.id)
        {
            let w = &mut self.watches[i];
            let result = s
                .worker
                .join()
                .unwrap_or_else(|_| Err("监测中断。".into()))
                .and_then(|(source, value)| {
                    // A reload or permission change during a call discards its result.
                    let Source::Poll { node, .. } = &w.binding.source else {
                        return Err(INVALID.into());
                    };
                    let current =
                        Detector::new(node, registry.monitor_entries(node, &mut w.monitor))?;
                    if source != current.source {
                        return Err("服务连接已变化，正在重新检测。".into());
                    }
                    Ok((source, value))
                });
            let old = (w.baseline.is_some(), w.error.clone());
            if w.observe(result) && !s.suppressed {
                edge = Some(i);
            }
            if old != (w.baseline.is_some(), w.error.clone()) {
                if w.error.is_some() {
                    crate::journal::record(
                        "macro",
                        "error",
                        "",
                        "条件监测失败",
                        json!({"macroId":w.binding.owner,"triggerId":w.binding.id}),
                    );
                }
                emit("macro.triggers", self.status());
            }
        }
        // Serialize scheduled probes. A slow OCR call never blocks hotkeys or
        // starts another request for the same target while it is outstanding.
        if self.sample.is_none()
            && let Some(w) = self
                .watches
                .iter_mut()
                .filter(|w| w.next <= now && matches!(w.binding.source, Source::Poll { .. }))
                .min_by_key(|w| w.next)
            && let Source::Poll { node, .. } = &w.binding.source
        {
            match Sample::start(
                w.binding.id.clone(),
                runs.busy(Some(&w.binding.owner)),
                node,
                registry,
                &mut w.monitor,
            ) {
                Ok(s) => self.sample = Some(s),
                Err(message) => {
                    let changed = w.error.as_ref() != Some(&message);
                    w.observe(Err(message));
                    if changed {
                        crate::journal::record(
                            "macro",
                            "error",
                            "",
                            "条件监测未能启动",
                            json!({"macroId":w.binding.owner,"triggerId":w.binding.id}),
                        );
                        emit("macro.triggers", self.status());
                    }
                }
            }
        }
        self.dispatch(now, &pressed, edge, runs, emit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(ticket: &str, at: Instant) -> Offer {
        Offer {
            ticket: ticket.into(),
            trigger_id: "t".into(),
            at,
        }
    }

    fn watch(source: Source) -> Watch {
        Watch::new(Binding {
            id: "t".into(),
            owner: "m".into(),
            source,
        })
    }

    #[test]
    fn timers_do_not_replay_missed_ticks_or_repeat_within_a_day() {
        let mut timer = watch(Source::Interval(Duration::from_secs(5)));
        let now = timer.next;
        assert!(!timer.due(now - Duration::from_millis(1), &[]));
        assert!(timer.due(now + Duration::from_secs(17), &[]));
        assert!(!timer.due(now + Duration::from_secs(18), &[]));
        assert_eq!(minute("23:59"), Some(1439));
        assert_eq!(minute("00:00"), Some(0));
        for bad in ["9:30", "24:00", "11:60", "11:0x", "23:10:00"] {
            assert_eq!(minute(bad), None);
        }
        let mut alarm = watch(Source::Daily(7));
        alarm.last_day = None;
        assert!(!alarm.daily(Some((20270101, 6)), 7));
        assert!(alarm.daily(Some((20270101, 7)), 7));
        assert!(!alarm.daily(Some((20270101, 7)), 7));
        assert!(!alarm.daily(Some((20270102, 8)), 7));
        assert!(alarm.daily(Some((20270103, 7)), 7));
    }

    #[test]
    fn only_a_requested_edge_between_valid_samples_fires() {
        for rising in [true, false] {
            let mut detector = watch(Source::Poll {
                interval: Duration::from_secs(1),
                rising,
                node: Value::Null,
            });
            let sample = |value| Ok(("v1".to_owned(), value));
            assert!(!detector.observe(sample(!rising)));
            assert!(detector.observe(sample(rising)));
            assert!(!detector.observe(sample(rising)));
            assert!(!detector.observe(sample(!rising)));
            assert!(!detector.observe(Err("离线".into())));
            assert!(!detector.observe(sample(rising)));
            assert!(!detector.observe(sample(!rising)));
            assert!(!detector.observe(Ok(("v2".into(), rising))));
        }
    }

    #[test]
    fn duplicate_enabled_hotkeys_reserved_keys_and_unsafe_delays_are_rejected() {
        let mut lib = json!({"items":[{"id":"a","kind":"macro","triggers":[
            {"id":"t1","enabled":true,"kind":"hotkey","key":"F8"}]},
            {"id":"b","kind":"macro","triggers":[
            {"id":"t2","enabled":false,"kind":"hotkey","key":"F8"}]}]});
        assert_eq!(bindings(&lib).unwrap().len(), 1);
        lib["items"][1]["triggers"][0]["enabled"] = json!(true);
        assert!(bindings(&lib).is_err());
        lib["items"][1]["triggers"][0]["key"] = json!(STOP);
        assert!(bindings(&lib).is_err());
        for delay in [0, 86401] {
            lib["items"][1]["triggers"][0] =
                json!({"id":"t2","enabled":true,"kind":"interval","seconds":delay});
            assert!(bindings(&lib).is_err());
        }
        lib["items"][1]["triggers"][0] = json!({"id":"t2","enabled":true,"kind":"poll",
            "edge":"rising","intervalMs":1,"node":{"kind":"tool","args":{}}});
        assert!(bindings(&lib).is_err());
    }

    #[test]
    fn simultaneous_triggers_fire_once_per_free_macro_without_catching_up() {
        let mut s = Scheduler::default();
        let interval = Duration::from_secs(2);
        for name in ["a", "b"] {
            let mut timer = watch(Source::Interval(interval));
            timer.binding.id = name.into();
            timer.binding.owner = name.into();
            s.watches.push(timer);
        }
        let mut key = watch(Source::Hotkey("Q".into()));
        key.binding.owner = "a".into();
        s.watches.push(key);
        let mut runs = Runs::default();
        runs.track("picker", None);
        let now = Instant::now() + interval;
        let mut events = Vec::new();
        s.dispatch(now, &["Q".into()], None, &runs, |_, e| events.push(e));
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["macroId"], "a");
        assert_eq!(events[0]["triggerId"], "t");
        assert_eq!(events[1]["macroId"], "b");
        let ticket = |i: usize| events[i]["id"].as_str().unwrap();
        assert!(s.accept(ticket(0), "b").is_none());
        assert_eq!(s.accept(ticket(1), "b").as_deref(), Some("b"));
        let library = json!({"items":[{"id":"a","triggers":[
            {"id":"a","enabled":true,"args":{"x":1}},
            {"id":"t","enabled":true,"args":{"x":2}}
        ]}]});
        let forged = json!({"trigger":ticket(0),"triggerId":"a","args":{"x":3}});
        assert_eq!(
            s.arguments(&forged, "a", &library).unwrap(),
            Some(json!({"x":2}))
        );
        assert!(s.arguments(&forged, "a", &library).is_err());
        assert_eq!(
            s.arguments(&json!({"args":{"x":4}}), "a", &library)
                .unwrap(),
            Some(json!({"x":4}))
        );

        runs.track("job", Some("a"));
        let mut next = Vec::new();
        s.dispatch(now + interval, &["Q".into()], None, &runs, |_, e| {
            next.push(e)
        });
        assert_eq!(next.len(), 1);
        assert_eq!(next[0]["macroId"], "b");
        drop(runs);
        s.dispatch(now + interval, &[], None, &Runs::default(), |_, _| {
            panic!("replayed")
        });
    }

    #[test]
    fn an_automatic_run_cannot_supply_missing_required_arguments_from_the_request() {
        let mut scheduler = Scheduler::default();
        let mut library = json!({"items":[{"kind":"macro","id":"m",
            "action":{"enabled":false,"inputs":[{"name":"x","type":"number","required":true}]},
            "triggers":[{"id":"t","enabled":true}],
            "steps":[{"id":"r","kind":"return","value":{"$var":"参数.x"}}]
        }]});
        let params = json!({"trigger":"ticket","args":{"x":77}});
        let mut start = |lib: &Value| {
            scheduler
                .offers
                .insert("m".into(), offer("ticket", Instant::now()));
            let args = scheduler.arguments(&params, "m", lib)?;
            crate::macro_engine::Engine::from_target(lib, "m", vec![], args)?.run(|_| true)
        };
        assert!(start(&library).unwrap_err().contains("必填"));
        library["items"][0]["triggers"][0]["args"] = json!({"x":0});
        assert_eq!(start(&library).unwrap(), Some(json!(0)));
        library["items"][0]["triggers"][0]["enabled"] = json!(false);
        assert!(start(&library).is_err());
    }

    #[test]
    fn expired_superseded_and_reconfigured_offers_cannot_start_a_macro() {
        let mut s = Scheduler::default();
        let now = Instant::now();
        s.offers
            .insert("a".into(), offer("old", now - Duration::from_secs(3)));
        assert!(s.accept("old", "a").is_none());
        s.offers.insert("a".into(), offer("new", now));
        assert!(s.accept("old", "a").is_none());
        assert!(s.accept("new", "a").is_some());
        s.offers.insert("a".into(), offer("first", now));
        s.offers.insert("b".into(), offer("second", now));
        s.started("a");
        assert!(s.accept("first", "a").is_none());
        assert!(s.accept("second", "b").is_some());
        s.offers.insert("a".into(), offer("third", now));
        s.configure(vec![], false);
        assert!(s.accept("third", "a").is_none());
    }

    #[test]
    fn emergency_cancels_every_run_and_revokes_all_tickets_until_resume() {
        let mut runs = Runs::default();
        let a = runs.track("job1", Some("a"));
        let b = runs.track("job2", Some("b"));
        let mut s = Scheduler::default();
        s.watches
            .push(watch(Source::Interval(Duration::from_secs(1))));
        s.emergency = true;
        s.offers.insert("c".into(), offer("third", Instant::now()));
        s.offers.insert("d".into(), offer("fourth", Instant::now()));
        s.emergency_stop(&runs, |name, status| {
            assert_eq!(name, "macro.triggers");
            assert_eq!(status["paused"], true);
        });
        assert!(a.load(Ordering::Acquire));
        assert!(b.load(Ordering::Acquire));
        assert!(!s.active());
        assert!(s.offers.is_empty());
        s.pause(false, true);
        assert!(s.active());
        assert!(s.accept("third", "c").is_none());
        assert!(s.accept("fourth", "d").is_none());
    }
}
