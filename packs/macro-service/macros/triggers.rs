//! Busy macros skip their own triggers without delaying other macros. Normal
//! scheduling owns its hotkeys; the emergency listener runs independently.
mod calendar;
mod period;
mod preferences;
mod shortcuts;
use super::{
    Runs, Stops,
    hotkeys::{Emergency, Hotkeys, STOP},
    key,
};
use crate::{
    macro_engine::{Detector, Probe, Reading},
    mcp::{Monitor, Registry},
};
use calendar::{Calendar, LocalMinute, local_minute};
use period::{Period, wall_ms};
use rmt_runtime::storage;
use serde_json::{Value, json};
use shortcuts::{Gesture, Shortcut, Shortcuts};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const OFFER_TTL: Duration = Duration::from_secs(2);
const MONITOR_LIMIT: usize = 4;
const INVALID: &str = "触发器格式无效，请检查触发方式、编号和时间。";

pub(super) fn skipped(owner: &str, trigger: &str, reason: &str) -> Value {
    if crate::journal::enabled("macro", "info") {
        crate::journal::record(
            "macro",
            "info",
            "",
            &format!("已跳过自动触发，{reason}。"),
            json!({"itemId":owner,"triggerId":trigger}),
        );
    }
    json!({"macroId":owner,"triggerId":trigger,"reason":reason})
}

#[derive(PartialEq)]
enum Source {
    Hotkey(Shortcut),
    Startup,
    Period(Period),
    Interval(Duration),
    Calendar(Calendar),
    Monitor {
        interval: Duration,
        probe: Probe,
        node: Value,
    },
}

#[derive(PartialEq)]
pub(super) struct Binding {
    id: String,
    owner: String,
    source: Source,
}

const NO_DATE: &str = "限定范围内没有匹配日期，请修改日期或停用此规则。";

pub(super) fn check_dates(old: &Value, bindings: &[Binding]) -> Result<(), String> {
    if bindings.iter().any(empty_calendar) {
        let previous = self::bindings(old)?;
        if bindings
            .iter()
            .filter(|b| empty_calendar(b))
            .any(|b| !previous.contains(b))
        {
            return Err(NO_DATE.into());
        }
    }
    Ok(())
}

fn empty_calendar(b: &Binding) -> bool {
    matches!(&b.source, Source::Calendar(plan) if plan.empty())
}

pub(super) fn bindings(lib: &Value) -> Result<Vec<Binding>, String> {
    preferences::commands(lib)?;
    let backup = preferences::backup(lib)?;
    let mut result = vec![];
    let mut ids = HashSet::new();
    for item in lib["items"].as_array().ok_or(INVALID)? {
        if item.get("maxRunSeconds").is_some() {
            if item["kind"] != "macro" {
                return Err(INVALID.into());
            }
            runtime_limit(item)?;
        }
        let mut startup = false;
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
            runtime_limit(t)?;
            let source = match t["kind"].as_str() {
                Some("startup") => {
                    if enabled && startup {
                        return Err("每个宏只能启用一条启动时运行规则。".into());
                    }
                    startup |= enabled;
                    Source::Startup
                }
                Some("hotkey") => {
                    let shortcut = Shortcut::parse(t)?;
                    if enabled && backup == Some(shortcut.name.as_str()) {
                        return Err("此快捷键已设为备用急停键。".into());
                    }
                    if enabled && shortcut.name.eq_ignore_ascii_case(STOP) {
                        return Err(format!("快捷键 {STOP} 保留给紧急停止。"));
                    }
                    Source::Hotkey(shortcut)
                }
                Some("interval") => {
                    let s = t["seconds"]
                        .as_u64()
                        .filter(|s| (1..=86400).contains(s))
                        .ok_or(INVALID)?;
                    if t.get("startAt").is_some() || t.get("endAt").is_some() {
                        Source::Period(Period::parse(t, s)?)
                    } else {
                        Source::Interval(Duration::from_secs(s))
                    }
                }
                Some("daily" | "schedule") => Source::Calendar(Calendar::parse(t).ok_or(INVALID)?),
                Some(kind @ ("poll" | "event")) => {
                    let ms = t["intervalMs"]
                        .as_u64()
                        .filter(|n| (500..=60000).contains(n))
                        .ok_or(INVALID)?;
                    let probe = match (kind, t["edge"].as_str()) {
                        ("poll", Some("rising")) => Probe::Edge { rising: true },
                        ("poll", Some("falling")) => Probe::Edge { rising: false },
                        ("event", _) if t["node"]["args"].get("cursor").is_none() => Probe::Event,
                        _ => return Err(INVALID.into()),
                    };
                    if !t["node"]["args"].is_object() || t["node"]["kind"] != "tool" {
                        return Err(INVALID.into());
                    }
                    Source::Monitor {
                        interval: Duration::from_millis(ms),
                        probe,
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

pub(super) fn runtime_limit(rule: &Value) -> Result<Option<u64>, String> {
    rule.get("maxRunSeconds")
        .map(|value| {
            value
                .as_u64()
                .filter(|s| *s <= 604800)
                .ok_or_else(|| "最长运行时间应为 0 至 604800 秒。".into())
        })
        .transpose()
}

// A script cannot pick a different rule to change the inputs or deadline.
pub(super) fn headless_rule(rules: &Value) -> Result<&Value, String> {
    let mut enabled = rules
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["enabled"] == true);
    match (enabled.next(), enabled.next()) {
        (Some(rule), None)
            if matches!(
                rule["kind"].as_str(),
                Some("interval" | "daily" | "schedule")
            ) =>
        {
            Ok(rule)
        }
        _ => Err("允许无界面脚本启动时，只能启用一条定时或间隔规则。".into()),
    }
}

struct Watch {
    permitted: std::collections::BTreeSet<String>,
    gesture: Gesture,
    planned: Option<u64>,
    monitor: Monitor,
    binding: Binding,
    next: Instant,
    observed: Option<LocalMinute>,
    baseline: Option<(String, Reading)>,
    error: Option<String>,
}

impl Watch {
    fn new(binding: Binding) -> Self {
        let mut watch = Self {
            permitted: Default::default(),
            gesture: Gesture::default(),
            planned: None,
            monitor: Monitor::default(),
            binding,
            next: Instant::now(),
            observed: None,
            baseline: None,
            error: None,
        };
        watch.restart_clock();
        watch
    }

    fn restart_clock(&mut self) {
        self.next = Instant::now();
        match self.binding.source {
            Source::Interval(delay) => self.next += delay,
            Source::Period(ref p) => self.planned = p.after(wall_ms()),
            Source::Calendar(_) => self.observed = self.observed.max(local_minute()),
            _ => {}
        }
    }

    fn expired(&self) -> bool {
        matches!(&self.binding.source, Source::Calendar(plan) if plan.expired(self.observed))
            || (matches!(self.binding.source, Source::Period(_)) && self.planned.is_none())
    }

    fn due(&mut self, now: Instant, local: Option<LocalMinute>, pressed: &[String]) -> bool {
        if self.error.is_some() || now < self.next {
            return false;
        }
        match &self.binding.source {
            Source::Hotkey(_) => pressed.contains(&self.binding.id),
            Source::Period(p) => p.advance(&mut self.planned, wall_ms()),
            Source::Startup => false,
            Source::Interval(delay) => {
                self.next = now + *delay;
                true
            }
            Source::Calendar(plan) => plan.advance(&mut self.observed, local),
            Source::Monitor { .. } => false,
        }
    }

    fn detector(&mut self, registry: &Arc<Registry>) -> Result<Detector, String> {
        let Source::Monitor { node, probe, .. } = &self.binding.source else {
            return Err(INVALID.into());
        };
        let mut entries = registry.monitor_entries(node, &mut self.monitor);
        entries.retain_mut(|e| {
            if e.spec["strict"] == true
                || !self.permitted.contains(&super::access::identity(&e.spec))
            {
                return false;
            }
            e.spec["approval"] = json!(false);
            true
        });
        Detector::new(node, entries, *probe, self.baseline.as_ref())
    }

    fn service(&self) -> Option<(&str, &str)> {
        let Source::Monitor { node, .. } = &self.binding.source else {
            return None;
        };
        // Invalid selectors must still reach detector validation and report an error.
        Some((
            node["plugin"].as_str().unwrap_or_default(),
            node["server"].as_str().unwrap_or_default(),
        ))
    }

    fn observe(&mut self, result: Result<(String, Reading), String>) -> bool {
        let Source::Monitor {
            interval, probe, ..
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
                let fire = self.baseline.as_ref().is_some_and(|(prev, old)| {
                    *prev == source
                        && match (probe, old, &value) {
                            (
                                Probe::Edge { rising },
                                Reading::Condition(a),
                                Reading::Condition(b),
                            ) => a != b && *b == rising,
                            (
                                Probe::Event,
                                Reading::Event { cursor: a, .. },
                                Reading::Event { cursor: b, fired },
                            ) => a != b && *fired,
                            _ => false,
                        }
                });
                self.baseline = Some((source, value));
                fire
            }
        }
    }
}

struct Sample {
    id: String,
    owner: String,
    service: (String, String),
    // A probe overlapping a run may update its baseline, never queue a rerun.
    suppressed: bool,
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<Result<(String, Reading, Instant), String>>,
}

impl Sample {
    fn start(
        watch: &mut Watch,
        suppressed: bool,
        registry: &Arc<Registry>,
    ) -> Result<Self, String> {
        let detector = watch.detector(registry)?;
        let (plugin, server) = watch.service().ok_or(INVALID)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let worker = thread::Builder::new()
            .name("macro-monitor".into())
            .spawn(move || {
                let source = detector.source.clone();
                let value = detector.sample(flag)?;
                Ok((source, value, Instant::now()))
            })
            .map_err(|_| "无法启动监测。")?;
        Ok(Self {
            id: watch.binding.id.clone(),
            owner: watch.binding.owner.clone(),
            service: (plugin.into(), server.into()),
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
    denied: HashMap<String, String>,
    pub(super) automations: serde_json::Map<String, Value>,
    grants: HashMap<String, std::collections::BTreeSet<String>>,
    pub(super) stops: Stops,
    listener: Emergency,
    backup_stop: Option<String>,
    controls: HashMap<String, preferences::Command>,
    control_boundary: u64,
    paused_runs: HashMap<String, Vec<std::sync::Weak<super::RunControl>>>,
    control_errors: HashMap<String, String>,
    keys: Hotkeys,
    shortcuts: Shortcuts,
    pub(super) startup_revision: Option<String>,
    watches: Vec<Watch>,
    calendar_tick: Option<Instant>,
    samples: Vec<Sample>,
    emergency: bool,
    pause_file: Option<std::path::PathBuf>,
    pause_error: bool,
    user_paused: bool,
    recording: bool,
    reservation: Option<Arc<AtomicBool>>,
    offers: HashMap<String, Vec<Offer>>,
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.cancel_samples();
        self.shortcuts.unsubscribe(&mut self.keys);
    }
}

impl Scheduler {
    pub(super) fn reload(&mut self) {
        let user_paused = self.user_paused;
        let pause_file = self.pause_file.take();
        let pause_error = self.pause_error;
        let stops = self.stops.clone();
        *self = Self::default();
        self.stops = stops;
        self.user_paused = user_paused;
        self.pause_file = pause_file;
        self.pause_error = pause_error;
    }

    pub(super) fn paused(&self) -> bool {
        self.user_paused || self.recording || self.reserved()
    }

    pub(super) fn reserved(&self) -> bool {
        self.reservation.is_some()
    }

    // Hold the original request's cancellation flag past its positive reply.
    // A later request cannot release an earlier reservation by mistake.
    pub(super) fn reserve(&mut self, release: Arc<AtomicBool>) -> bool {
        self.release_cancelled();
        if self.reserved() || release.load(Ordering::Acquire) {
            return false;
        }
        let paused = self.paused();
        self.reservation = Some(release);
        self.update_pause(paused, false);
        true
    }

    pub(super) fn release_cancelled(&mut self) -> bool {
        if self
            .reservation
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            self.reservation = None;
            self.update_pause(true, false);
            return true;
        }
        false
    }

    pub fn listening(&self) -> bool {
        self.active() || !self.controls.is_empty()
    }

    pub fn active(&self) -> bool {
        // Even the last one-shot can still start a run until its ticket is
        // claimed or expires. Keep pumping the emergency key in that gap.
        !self.paused()
            && (!self.offers.is_empty()
                || self
                    .watches
                    .iter()
                    .any(|w| !w.expired() && !matches!(w.binding.source, Source::Startup)))
    }

    fn cancel_samples(&self) {
        for s in &self.samples {
            s.cancel.store(true, Ordering::Release);
        }
    }
    pub fn arm(&mut self, running: bool) -> bool {
        let needed = self.active() || running || self.recording;
        if !needed
            || !self.emergency
            || (self.backup_stop.is_some() && self.listener.keys().len() < 2)
        {
            self.emergency = self.listener.set(needed, self.backup_stop.as_deref());
        }
        self.emergency
    }

    pub(super) fn restrict(
        &mut self,
        bindings: &mut Vec<Binding>,
        errors: HashMap<String, String>,
        grants: HashMap<String, std::collections::BTreeSet<String>>,
    ) {
        self.denied.clear();
        bindings.retain(|b| {
            if let Some(reason) = errors.get(&b.owner) {
                self.denied.insert(b.id.clone(), reason.clone());
                return false;
            }
            true
        });
        self.grants = grants;
    }

    pub fn configure(&mut self, bindings: Vec<Binding>, running: bool) {
        let paused = self.paused();
        self.startup_revision = None;
        // Keep the phase and baseline when autosaving unrelated edits.
        let mut previous = std::mem::take(&mut self.watches);
        let mut retained = HashSet::new();
        for binding in bindings {
            let permitted = self.grants.get(&binding.owner).cloned().unwrap_or_default();
            let old = previous
                .iter()
                .position(|w| w.binding == binding && w.permitted == permitted);
            let mut watch = match old {
                Some(i) if !paused => {
                    if self.offers.contains_key(&binding.owner) {
                        retained.insert(binding.id.clone());
                    }
                    previous.swap_remove(i)
                }
                _ => Watch::new(binding),
            };
            watch.permitted = permitted;
            self.watches.push(watch);
        }
        // A permission refresh during dispatch must not consume another
        // owner's offer. Trigger IDs are unique across the whole library.
        self.offers.retain(|_, offers| {
            offers.retain(|o| retained.contains(&o.trigger_id));
            !offers.is_empty()
        });
        self.refresh_shortcuts(true);
        self.calendar_tick = self
            .watches
            .iter()
            .any(|w| matches!(w.binding.source, Source::Calendar(_)) && !w.expired())
            .then(Instant::now);
        for s in &self.samples {
            if previous.iter().any(|w| w.binding.id == s.id) {
                s.cancel.store(true, Ordering::Release);
            }
        }

        self.arm(running);
    }

    pub fn pause(&mut self, paused: bool, running: bool) {
        let was_paused = self.paused();
        self.user_paused = paused;
        self.update_pause(was_paused, running);
    }

    #[cfg(any(windows, test))]
    pub(super) fn set_recording(&mut self, recording: bool, running: bool) {
        let was_paused = self.paused();
        self.recording = recording;
        self.update_pause(was_paused, running);
    }

    pub(super) fn stop_keys(&self) -> &[String] {
        self.listener.keys()
    }

    #[cfg(windows)]
    pub(super) fn recording_controls(&self) -> impl Iterator<Item = &str> {
        std::iter::once(STOP)
            .chain(self.backup_stop.as_deref())
            .chain(self.controls.keys().map(String::as_str))
    }

    fn update_pause(&mut self, was_paused: bool, running: bool) {
        let paused = self.paused();
        if was_paused == paused {
            self.arm(running);
            return;
        }
        self.startup_revision = None;
        self.offers.clear();
        self.cancel_samples();
        for watch in &mut self.watches {
            watch.monitor = Monitor::default();
            watch.error = None;
            watch.baseline = None;
            if !paused {
                watch.restart_clock();
            }
        }
        self.refresh_shortcuts(true);
        self.arm(running);
    }

    // The WebView signals readiness only after both the library and tool
    // catalog are loaded. A reload, edit or resume never rearms startup.
    pub(super) fn ready(&mut self, revision: &str, runs: &Runs, mut emit: impl FnMut(&str, Value)) {
        if self.startup_revision.take().as_deref() != Some(revision) || self.paused() {
            return;
        }
        for w in &self.watches {
            let b = &w.binding;
            if !matches!(b.source, Source::Startup) {
                continue;
            }
            if runs.tasks.instances.available(&b.owner)
                <= self.offers.get(&b.owner).map_or(0, Vec::len)
            {
                emit(
                    "macro.skipped",
                    skipped(&b.owner, &b.id, "同一宏已启动或正在等待启动"),
                );
                continue;
            }
            let id = storage::unique();
            emit(
                "macro.trigger",
                json!({"id":id,"triggerId":b.id,"macroId":b.owner}),
            );
            self.offers.entry(b.owner.clone()).or_default().push(Offer {
                ticket: id,
                trigger_id: b.id.clone(),
                at: Instant::now(),
            });
        }
        self.arm(runs.running());
    }

    pub fn preview(&self, t: &Value) -> Result<Value, String> {
        let plan = Calendar::parse(t).ok_or(INVALID)?;
        let seen = self
            .watches
            .iter()
            .find(|w| {
                t["id"] == w.binding.id
                    && matches!(&w.binding.source, Source::Calendar(old) if *old == plan)
            })
            .and_then(|w| w.observed)
            .max(local_minute());
        Ok(json!({"empty":plan.empty(),"next":plan.next(seen)}))
    }

    pub fn status(&self) -> Value {
        let mut errors = json!(self.denied);
        let mut pending = vec![];
        let mut expired = vec![];
        let mut next = json!({});
        for w in &self.watches {
            if let Source::Calendar(plan) = &w.binding.source
                && let Some(time) = plan.next(w.observed)
            {
                next[&w.binding.id] = json!(time);
            }
            if empty_calendar(&w.binding) {
                errors[&w.binding.id] = json!(NO_DATE);
                expired.push(&w.binding.id);
            } else if w.expired() {
                expired.push(&w.binding.id);
            } else if let Some(message) = &w.error {
                errors[&w.binding.id] = json!(message);
            } else if w.baseline.is_none() && matches!(w.binding.source, Source::Monitor { .. }) {
                pending.push(&w.binding.id);
            }
        }
        json!({"paused":self.paused(),"emergency":self.emergency,"stopKeys":self.stop_keys(),"pauseWriteFailed":self.pause_error,"controlErrors":self.control_errors,"errors":errors,"pending":pending,"expired":expired,"next":next,"automations":self.automations})
    }

    pub(super) fn offered(&self, owner: &str, id: &str) -> bool {
        self.offers
            .get(owner)
            .is_some_and(|offers| offers.iter().any(|o| o.ticket == id))
    }

    pub(super) fn clear_offers(&mut self) {
        self.offers.clear();
    }

    // Called before configure. A replacement grant gets a new clock even
    // when the trigger itself has the exact same schedule.
    pub(super) fn forget_automation(&mut self, owner: &str) {
        self.offers.remove(owner);
        self.watches.retain(|w| w.binding.owner != owner);
        for sample in self.samples.iter().filter(|s| s.owner == owner) {
            sample.cancel.store(true, Ordering::Release);
        }
    }

    fn accept(&mut self, id: &str, owner: &str) -> Option<Offer> {
        let offers = self.offers.get_mut(owner)?;
        let index = offers.iter().position(|o| o.ticket == id)?;
        let offer = offers.remove(index);
        if offers.is_empty() {
            self.offers.remove(owner);
        }
        (offer.at.elapsed() < OFFER_TTL).then_some(offer)
    }

    pub(super) fn discard(&mut self, owner: &str, ticket: &str) {
        self.retain_offers(owner, |offer| offer.ticket != ticket);
    }

    fn retain_offers(&mut self, owner: &str, keep: impl Fn(&Offer) -> bool) {
        if let Some(offers) = self.offers.get_mut(owner) {
            offers.retain(keep);
            if offers.is_empty() {
                self.offers.remove(owner);
            }
        }
    }

    fn expire_offers(&mut self, now: Instant, runs: &Runs) -> bool {
        if self.offers.is_empty() {
            return false;
        }
        self.offers.retain(|_, offers| {
            offers.retain(|offer| now.duration_since(offer.at) < OFFER_TTL);
            !offers.is_empty()
        });
        if self.active() {
            return false;
        }
        self.arm(runs.running());
        true
    }

    // Only a manual run can supply arguments. Tie an automatic run to the
    // actual winning trigger and read its saved values from this revision.
    pub(super) fn prepare<T>(
        &mut self,
        params: &Value,
        owner: &str,
        library: &Value,
        build: impl FnOnce(Option<Value>, Option<u64>) -> Result<T, String>,
    ) -> Result<T, String> {
        let Some(ticket) = params.get("trigger") else {
            return build(
                super::references::manual_args(params, owner, library)?,
                None,
            );
        };
        let offer = self
            .accept(key(ticket)?, owner)
            .ok_or("触发已取消或过期。")?;
        let item = library["items"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == owner))
            .ok_or("触发宏已变更，请重新触发。")?;
        let trigger = item["triggers"]
            .as_array()
            .and_then(|triggers| {
                triggers
                    .iter()
                    .find(|t| t["id"] == offer.trigger_id && t["enabled"] == true)
            })
            .ok_or("触发器已变更，请重新触发。")?;
        let prepared = Self::from_saved_trigger(item, trigger, build)?;
        // A large call tree may take long enough to lose the original
        // foreground window or see a hold released during preflight.
        if offer.at.elapsed() >= OFFER_TTL {
            return Err("触发已取消或过期。".into());
        }
        self.shortcuts.claimed(&offer.trigger_id, trigger)?;
        Ok(prepared)
    }

    pub(super) fn prepare_headless<T>(
        owner: &str,
        library: &Value,
        build: impl FnOnce(Option<Value>, Option<u64>) -> Result<T, String>,
    ) -> Result<T, String> {
        let item = library["items"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == owner))
            .ok_or("归档宏已变更，请重新核对授权。")?;
        Self::from_saved_trigger(item, headless_rule(&item["triggers"])?, build)
    }

    fn from_saved_trigger<T>(
        item: &Value,
        trigger: &Value,
        build: impl FnOnce(Option<Value>, Option<u64>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut args = trigger.get("args").cloned();
        if let Some(link) = trigger.get("linkedPresetId") {
            use super::action::Definition;
            let overrides = match args {
                Some(Value::Object(map)) => map,
                None => Default::default(),
                _ => return Err("触发参数必须为对象。".into()),
            };
            args = Some(Value::Object(Definition::overlay(
                Definition::parse(item)?.as_ref(),
                Some(key(link)?),
                overrides,
            )?));
        }
        build(args, runtime_limit(trigger)?)
    }

    #[cfg(test)]
    fn launch(
        &mut self,
        params: &Value,
        owner: &str,
        library: &Value,
    ) -> Result<(Option<Value>, Option<u64>), String> {
        self.prepare(params, owner, library, |args, seconds| Ok((args, seconds)))
    }

    #[cfg(test)]
    fn arguments(
        &mut self,
        params: &Value,
        owner: &str,
        lib: &Value,
    ) -> Result<Option<Value>, String> {
        self.launch(params, owner, lib).map(|(args, _)| args)
    }

    pub(super) fn started_job(&mut self, owner: &str, id: &str, automatic: bool, available: usize) {
        self.shortcuts.started(owner, id, automatic);
        self.mark_boundary(id);
        self.started(owner, available);
    }

    pub fn started(&mut self, owner: &str, available: usize) {
        if available > 0 {
            if let Some(pending) = self.offers.get_mut(owner) {
                pending.truncate(available);
            }
            return;
        }
        self.offers.remove(owner);
        for sample in &mut self.samples {
            if sample.owner == owner {
                sample.suppressed = true;
            }
        }
    }

    // Event cursors are opaque. Even a run entirely between two probes may
    // have changed the source. Ask for its current cursor immediately, without
    // replaying the busy interval or skipping a whole idle polling interval.
    pub fn finished(&mut self, owner: &str, id: &str) -> bool {
        // A still-queued stop must never become a fresh start after reaping.
        self.mark_boundary(id);
        self.shortcuts.finished(id);
        self.refresh_shortcuts(true);
        if self.paused() {
            return false;
        }
        let mut changed = false;
        for watch in &mut self.watches {
            if watch.binding.owner != owner
                || !matches!(
                    watch.binding.source,
                    Source::Monitor {
                        probe: Probe::Event,
                        ..
                    }
                )
            {
                continue;
            }
            // A sample started before the run ended cannot set this baseline.
            if let Some(s) = self.samples.iter().find(|s| s.id == watch.binding.id) {
                s.cancel.store(true, Ordering::Release);
            }
            changed |= watch.baseline.take().is_some();
            watch.next = Instant::now();
        }
        changed
    }

    // Advance every clock, including those belonging to busy macros. The
    // order in the saved library allocates remaining slots within each owner.
    fn dispatch(
        &mut self,
        now: Instant,
        local: Option<LocalMinute>,
        pressed: &[String],
        edges: &[(usize, Instant)],
        runs: &Runs,
        mut emit: impl FnMut(&str, Value),
    ) {
        let mut changed = false;
        for (i, watch) in self.watches.iter_mut().enumerate() {
            if watch.expired() {
                continue;
            }
            let fire = watch.due(now, local, pressed);
            changed |=
                watch.expired() || (fire && matches!(watch.binding.source, Source::Calendar(_)));
            let at = if fire {
                now
            } else if let Some((_, at)) = edges.iter().find(|(index, _)| *index == i) {
                *at
            } else {
                continue;
            };
            let b = &watch.binding;
            let count = self.offers.get(&b.owner).map_or(0, Vec::len);
            if count >= runs.tasks.instances.available(&b.owner) {
                emit(
                    "macro.skipped",
                    skipped(&b.owner, &b.id, super::instances::FULL),
                );
                continue;
            }
            let id = storage::unique();
            let event = json!({"id":id,"macroId":b.owner,"triggerId":b.id});
            self.offers.entry(b.owner.clone()).or_default().push(Offer {
                ticket: id,
                trigger_id: b.id.clone(),
                at,
            });
            emit("macro.trigger", event);
        }
        if changed {
            self.arm(runs.running());
            emit("macro.triggers", self.status());
        }
    }

    // Reserve at most one monitoring slot per service. A queue of slow or
    // exclusive requests to one plugin must not consume every worker. The
    // registry still enforces the service's policy across all callers.
    fn next_monitor(&self, now: Instant) -> Option<usize> {
        self.watches
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                w.next <= now
                    && w.service().is_some_and(|service| {
                        !self.samples.iter().any(|s| {
                            s.id == w.binding.id
                                || (s.service.0.as_str(), s.service.1.as_str()) == service
                        })
                    })
            })
            .min_by_key(|(_, w)| w.next)
            .map(|(i, _)| i)
    }

    fn start_samples(
        &mut self,
        now: Instant,
        runs: &Runs,
        mut start: impl FnMut(&mut Watch, bool) -> Result<Sample, String>,
    ) -> bool {
        let mut changed = false;
        // Bound startup work per tick even when many detectors fail validation.
        for _ in self.samples.len()..MONITOR_LIMIT {
            let Some(index) = self.next_monitor(now) else {
                break;
            };
            let w = &mut self.watches[index];
            let busy = runs.busy(Some(&w.binding.owner));
            match start(w, busy) {
                Ok(s) => self.samples.push(s),
                Err(message) => {
                    if w.error.as_ref() != Some(&message) {
                        changed = true;
                        crate::journal::record(
                            "macro",
                            "error",
                            "",
                            "触发器监测未能启动",
                            json!({"itemId":w.binding.owner,"triggerId":w.binding.id}),
                        );
                    }
                    w.observe(Err(message));
                }
            }
        }
        changed
    }

    fn collect_samples(
        &mut self,
        now: Instant,
        mut current_source: impl FnMut(&mut Watch) -> Result<String, String>,
    ) -> (Vec<(usize, Instant)>, bool) {
        let mut edges = Vec::new();
        let mut changed = false;
        // Cancelled workers still count towards the cap until they exit.
        for s in self.samples.extract_if(.., |s| s.worker.is_finished()) {
            if s.cancel.load(Ordering::Acquire) {
                continue;
            }
            let Some(i) = self.watches.iter().position(|w| w.binding.id == s.id) else {
                continue;
            };
            let w = &mut self.watches[i];
            let (result, sampled_at) = match s.worker.join() {
                // Never turn an old result (e.g. after sleep) into a fresh ticket.
                Ok(Ok((_, _, at))) if now.duration_since(at) >= OFFER_TTL => {
                    changed |= w.baseline.take().is_some();
                    w.next = now;
                    continue;
                }
                Ok(Ok((source, value, at))) => (Ok((source, value)), at),
                Ok(Err(message)) => (Err(message), now),
                Err(_) => (Err("监测中断。".into()), now),
            };
            let result = result.and_then(|(source, value)| {
                if source != current_source(w)? {
                    return Err("服务连接已变化，正在重新检测。".into());
                }
                Ok((source, value))
            });
            let old = (w.baseline.is_some(), w.error.clone());
            if w.observe(result) && !s.suppressed {
                edges.push((i, sampled_at));
            }
            if old != (w.baseline.is_some(), w.error.clone()) {
                changed = true;
                if w.error.is_some() {
                    crate::journal::record(
                        "macro",
                        "error",
                        "",
                        "触发器监测失败",
                        json!({"itemId":w.binding.owner,"triggerId":w.binding.id}),
                    );
                }
            }
        }
        (edges, changed)
    }

    pub(super) fn skip_pending(&mut self, affected: impl Fn(&str) -> bool) {
        self.offers.retain(|owner, _| !affected(owner));
        for watch in &mut self.watches {
            if affected(&watch.binding.owner) {
                watch.gesture.reset();
            }
        }
        for sample in &mut self.samples {
            sample.suppressed |= affected(&sample.owner);
        }
    }

    pub(super) fn interrupted(&mut self, emergency: bool, runs: &Runs, emit: impl Fn(&str, Value)) {
        // Stops already signalled every live control, even when the host was
        // blocked. Discard scheduling state without stopping later requests.
        self.keys.drain();
        self.skip_pending(|_| true);
        self.startup_revision = None;
        if emergency {
            crate::journal::record("macro", "warn", "", "已紧急停止全部宏", Value::Null);
        }
        if emergency {
            let _ = self.set_user_pause(true, runs.running());
            emit("macro.triggers", self.status());
        }
    }

    // Tickets are consumed by the host in this tick. Older UI packages can
    // still claim them once using their saved revision until they expire.
    pub fn tick(
        &mut self,
        registry: &Arc<Registry>,
        runs: &Runs,
        mut emit: impl FnMut(&str, Value),
    ) {
        self.shortcuts.releases(runs, Hotkeys::held);
        let groups = self.paused_runs.len();
        self.paused_runs.retain(|_, jobs| {
            jobs.retain(|job| job.strong_count() > 0);
            !jobs.is_empty()
        });
        let key_status = self.refresh_shortcuts(groups != self.paused_runs.len());
        let messages = match self.keys.drain_checked() {
            Ok(events) => events,
            Err(_) => {
                self.shortcuts.stop_controlled(runs);
                self.offers.clear();
                for w in &mut self.watches {
                    w.gesture.reset();
                }
                return;
            }
        };
        let changed = self.control_keys(&messages, runs);
        let now = Instant::now();
        if self.expire_offers(now, runs) || key_status || changed {
            emit("macro.triggers", self.status());
        }
        let pressed = self.shortcuts_due(now, &messages, runs, Hotkeys::held);
        if !self.active() {
            return;
        }
        let (edges, mut changed) = self.collect_samples(now, |w| Ok(w.detector(registry)?.source));
        changed |= self.start_samples(now, runs, |w, busy| Sample::start(w, busy, registry));
        if changed {
            emit("macro.triggers", self.status());
        }
        // Read the clock once for the entire batch. Overlapping schedules on
        // the same macro must reach dispatch together, even if edited apart.
        let local = self
            .calendar_tick
            .as_mut()
            .filter(|next| now >= **next)
            .and_then(|next| {
                *next = now + Duration::from_millis(500);
                local_minute()
            });
        self.dispatch(now, local, &pressed, &edges, runs, emit);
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

    fn monitor(id: &str, owner: &str, server: &str) -> Watch {
        let mut w = Watch::new(Binding {
            id: id.into(),
            owner: owner.into(),
            source: Source::Monitor {
                interval: Duration::from_secs(1),
                probe: Probe::Edge { rising: true },
                node: json!({"plugin":"probe","server":server}),
            },
        });
        w.baseline = Some(("v1".into(), Reading::Condition(false)));
        w
    }

    fn reading(
        w: &Watch,
        suppressed: bool,
        at: Instant,
        gate: Option<std::sync::mpsc::Receiver<()>>,
    ) -> Sample {
        let (plugin, server) = w.service().unwrap();
        Sample {
            id: w.binding.id.clone(),
            owner: w.binding.owner.clone(),
            service: (plugin.into(), server.into()),
            suppressed,
            cancel: Arc::new(AtomicBool::new(false)),
            worker: thread::spawn(move || {
                if let Some(gate) = gate {
                    gate.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Ok(("v1".into(), Reading::Condition(true), at))
            }),
        }
    }

    fn completed(samples: &[Sample]) {
        let start = Instant::now();
        while samples.iter().any(|s| !s.worker.is_finished()) {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::yield_now();
        }
    }

    #[test]
    fn replacing_an_automation_discards_its_old_ticket_and_clock_only() {
        let mut s = Scheduler::default();
        let timers = || {
            ["a", "b"]
                .into_iter()
                .map(|id| Binding {
                    id: id.into(),
                    owner: id.into(),
                    source: Source::Interval(Duration::from_secs(60)),
                })
                .collect()
        };
        s.configure(timers(), false);
        let now = Instant::now();
        for w in &mut s.watches {
            w.next = now;
        }
        let mut tickets = vec![];
        s.dispatch(now, None, &[], &[], &Runs::default(), |name, event| {
            assert_eq!(name, "macro.trigger");
            tickets.push(event["id"].as_str().unwrap().to_owned());
        });
        // An overdue timer from the previous grant must not catch up.
        s.watches[0].next = now;
        let other_next = s.watches[1].next;
        s.forget_automation("a");
        s.configure(timers(), false);
        assert!(!s.offered("a", &tickets[0]));
        assert!(s.accept(&tickets[0], "a").is_none());
        assert!(s.offered("b", &tickets[1]));
        assert!(s.accept(&tickets[1], "b").is_some());
        assert_eq!(s.watches[1].next, other_next);
        s.dispatch(now, None, &[], &[], &Runs::default(), |_, _| {
            panic!("replayed")
        });

        s.pause(true, false);
        s.automations
            .insert("a".into(), json!({"blocked":false,"grantId":"new"}));
        s.forget_automation("a");
        s.configure(timers(), false);
        assert_eq!(s.status()["automations"]["a"]["grantId"], "new");
        assert_eq!(s.status()["paused"], true);
        assert!(!s.active());
    }

    #[test]
    fn editing_one_trigger_preserves_other_offers_and_in_flight_edges() {
        let mut scheduler = Scheduler::default();
        let now = Instant::now();
        for owner in ["a", "b"] {
            let watch = monitor(owner, owner, owner);
            scheduler.samples.push(reading(&watch, false, now, None));
            scheduler.watches.push(watch);
            scheduler
                .offers
                .insert(owner.into(), vec![offer(owner, now)]);
        }
        scheduler.skip_pending(|owner| owner == "b");
        assert!(scheduler.offers.contains_key("a"));
        assert!(!scheduler.offers.contains_key("b"));
        completed(&scheduler.samples);
        let (edges, _) = scheduler.collect_samples(now, |_| Ok("v1".into()));
        assert_eq!(edges, [(0, now)]);
    }

    #[test]
    fn slow_service_shares_bounded_slots_fairly_and_other_edges_dispatch_together() {
        let mut s = Scheduler::default();
        s.watches.extend([
            monitor("slow", "a", "ocr"),
            monitor("next", "a", "ocr"),
            monitor("first", "b", "files"),
            monitor("second", "b", "keys"),
            monitor("third", "c", "process"),
            monitor("waiting", "d", "desktop"),
        ]);
        let now = Instant::now();
        let runs = Runs::default();
        let (release, gate) = std::sync::mpsc::channel();
        let mut gate = Some(gate);
        s.start_samples(now, &runs, |w, busy| {
            let wait = if w.binding.id == "slow" {
                gate.take()
            } else {
                None
            };
            Ok(reading(w, busy, now, wait))
        });
        let ids = |s: &Scheduler| s.samples.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s), ["slow", "first", "second", "third"]);
        s.start_samples(now, &runs, |_, _| panic!("exceeded cap"));
        completed(&s.samples[1..]);
        let (edges, changed) = s.collect_samples(now, |_| Ok("v1".into()));
        assert!(!changed);
        assert_eq!(edges.len(), 3);
        let mut fired = vec![];
        let mut skipped = vec![];
        s.dispatch(now, None, &[], &edges, &runs, |event, v| match event {
            "macro.trigger" => fired.push(v["triggerId"].clone()),
            "macro.skipped" => skipped.push(v["triggerId"].clone()),
            _ => panic!("unexpected event {event}"),
        });
        assert_eq!(fired, vec![json!("first"), json!("third")]);
        assert_eq!(skipped, vec![json!("second")]);
        s.start_samples(now, &runs, |w, busy| Ok(reading(w, busy, now, None)));
        assert_eq!(ids(&s), ["slow", "waiting"]);
        release.send(()).unwrap();
        completed(&s.samples);
        assert_eq!(s.collect_samples(now, |_| Ok("v1".into())).0.len(), 2);
        // Even when the first OCR rule is due again, the older rule wins.
        assert_eq!(
            s.next_monitor(Instant::now() + Duration::from_secs(2)),
            Some(1)
        );
    }

    #[test]
    fn reconfiguration_and_pause_cancel_only_affected_samples_without_reentry() {
        let mut s = Scheduler::default();
        s.watches
            .extend([monitor("a", "a", "old"), monitor("b", "b", "same")]);
        s.emergency = true;
        let now = Instant::now();
        s.start_samples(now, &Runs::default(), |w, busy| {
            Ok(reading(w, busy, now, None))
        });
        s.configure(
            vec![
                monitor("b", "b", "same").binding,
                monitor("a", "a", "new").binding,
            ],
            true,
        );
        assert!(s.samples[0].cancel.load(Ordering::Acquire));
        assert!(!s.samples[1].cancel.load(Ordering::Acquire));
        assert_eq!(s.next_monitor(Instant::now()), None);
        completed(&s.samples);
        let (edges, _) = s.collect_samples(now, |_| Ok("v1".into()));
        assert_eq!(edges, [(0, now)]);
        assert!(s.watches[1].baseline.is_none());
        for w in &mut s.watches {
            w.next = now;
        }
        s.start_samples(now, &Runs::default(), |w, busy| {
            Ok(reading(w, busy, now, None))
        });
        s.pause(true, true);
        s.pause(false, true);
        assert_eq!(s.samples.len(), 2);
        assert!(s.samples.iter().all(|s| s.cancel.load(Ordering::Acquire)));
        completed(&s.samples);
        assert!(s.collect_samples(now, |_| panic!("cancelled")).0.is_empty());
        assert_eq!(s.status()["pending"], json!(["b", "a"]));
    }

    #[test]
    fn overlap_staleness_and_connection_changes_are_handled_per_sample() {
        let mut s = Scheduler::default();
        s.watches.extend([
            monitor("a", "busy", "1"),
            monitor("b", "busy", "2"),
            monitor("c", "idle", "3"),
            monitor("d", "idle", "4"),
        ]);
        let now = Instant::now();
        s.start_samples(now, &Runs::default(), |w, busy| {
            let at = if w.binding.id == "c" {
                now - OFFER_TTL
            } else {
                now
            };
            Ok(reading(w, busy, at, None))
        });
        s.started("busy", 0);
        assert!(!s.finished("busy", "job"));
        completed(&s.samples);
        let (edges, changed) = s.collect_samples(now, |w| {
            Ok(if w.binding.id == "d" { "v2" } else { "v1" }.into())
        });
        assert!(changed);
        assert!(edges.is_empty());
        for w in &s.watches[..2] {
            assert_eq!(w.baseline, Some(("v1".into(), Reading::Condition(true))));
        }
        assert!(s.watches[2].baseline.is_none());
        assert_eq!(s.watches[2].next, now);
        assert!(s.watches[3].error.is_some());
    }

    #[test]
    fn interval_timers_do_not_replay_missed_ticks() {
        let mut timer = watch(Source::Interval(Duration::from_secs(5)));
        let now = timer.next;
        assert!(!timer.due(now - Duration::from_millis(1), None, &[]));
        assert!(timer.due(now + Duration::from_secs(17), None, &[]));
        assert!(!timer.due(now + Duration::from_secs(18), None, &[]));
    }

    #[test]
    fn impossible_calendar_can_be_loaded_but_not_newly_armed() {
        let mut lib = json!({"items":[{"kind":"macro","id":"a","triggers":[{"id":"t","kind":"schedule","enabled":true,
          "repeat":"monthly","day":31,"time":"09:00","startDate":"2028-02-01","endDate":"2028-02-28"}]}]});
        let original = bindings(&lib).unwrap();
        assert!(check_dates(&lib, &original).is_ok());
        assert!(check_dates(&json!({"items":[]}), &original).is_err());
        lib["items"][0]["triggers"][0]["enabled"] = json!(false);
        assert!(check_dates(&lib, &original).is_err());
        assert!(check_dates(&lib, &bindings(&lib).unwrap()).is_ok());
    }

    #[test]
    fn overlapping_calendar_slots_emit_one_ticket_and_expire_even_when_busy() {
        let lib = json!({"items":[{"id":"a","kind":"macro","triggers":[
            {"id":"one","enabled":true,"kind":"schedule","repeat":"once","date":"2028-02-29","time":"09:00","args":{"x":1}},
            {"id":"two","enabled":true,"kind":"schedule","repeat":"monthly","day":"last","time":"09:00","endDate":"2028-02-29"},
            {"id":"off","enabled":false,"kind":"daily","time":"09:00"}
        ]}]});
        let date = "2028-02-29".parse().unwrap();
        for busy in [false, true] {
            let mut scheduler = Scheduler::default();
            for binding in bindings(&lib).unwrap() {
                let mut watch = Watch::new(binding);
                watch.observed = Some((date, 539));
                scheduler.watches.push(watch);
            }
            assert_eq!(scheduler.watches.len(), 2);
            assert!(scheduler.active());
            let mut runs = Runs::default();
            scheduler.emergency = true;
            if busy {
                runs.track("busy", Some("a"));
            }
            let mut tickets = vec![];
            let now = Instant::now();
            scheduler.dispatch(now, Some((date, 540)), &[], &[], &runs, |event, value| {
                if event == "macro.trigger" {
                    tickets.push(value["id"].clone());
                }
            });
            assert_eq!(tickets.len(), usize::from(!busy));
            assert_eq!(scheduler.active(), !busy);
            assert_eq!(scheduler.status()["expired"], json!(["one", "two"]));
            if !busy {
                assert_eq!(
                    scheduler
                        .arguments(&json!({"trigger":tickets[0]}), "a", &lib)
                        .unwrap(),
                    Some(json!({"x":1}))
                );
            }
            assert!(!scheduler.active());
            scheduler.dispatch(
                now,
                Some((date, 540)),
                &[],
                &[],
                &Runs::default(),
                |_, _| panic!("replayed"),
            );
        }
    }

    #[test]
    fn last_calendar_ticket_keeps_emergency_armed_until_revoked_or_expired() {
        let plan = Calendar::parse(&json!({
            "kind":"schedule","repeat":"once","date":"2028-02-29","time":"09:00"
        }))
        .unwrap();
        let date = "2028-02-29".parse().unwrap();
        let mut timer = watch(Source::Calendar(plan));
        let runs = Runs::default();
        let mut scheduler = Scheduler::default();
        timer.observed = Some((date, 539));
        scheduler.watches.push(timer);
        scheduler.emergency = true;
        let now = Instant::now();
        scheduler.dispatch(now, Some((date, 540)), &[], &[], &runs, |_, _| {});
        let ticket = scheduler.offers["m"][0].ticket.clone();
        assert!(scheduler.watches[0].expired());
        assert!(scheduler.active() && scheduler.emergency);
        assert!(!scheduler.expire_offers(now + OFFER_TTL - Duration::from_millis(1), &runs));
        scheduler.interrupted(true, &runs, |_, _| {});
        assert!(scheduler.paused() && scheduler.offers.is_empty());
        assert!(!scheduler.emergency);
        assert!(scheduler.accept(&ticket, "m").is_none());

        // No request from the WebView. The scheduler must eventually sleep.
        scheduler.user_paused = false;
        scheduler.emergency = true;
        scheduler
            .offers
            .insert("m".into(), vec![offer("unclaimed", now)]);
        assert!(scheduler.expire_offers(now + OFFER_TTL, &runs));
        assert!(scheduler.offers.is_empty());
        assert!(!scheduler.active() && !scheduler.emergency);
    }

    #[test]
    fn only_a_requested_edge_between_valid_samples_fires() {
        for rising in [true, false] {
            let mut detector = watch(Source::Monitor {
                interval: Duration::from_secs(1),
                probe: Probe::Edge { rising },
                node: Value::Null,
            });
            let sample = |value| Ok(("v1".to_owned(), Reading::Condition(value)));
            assert!(!detector.observe(sample(!rising)));
            assert!(detector.observe(sample(rising)));
            assert!(!detector.observe(sample(rising)));
            assert!(!detector.observe(sample(!rising)));
            assert!(!detector.observe(Err("离线".into())));
            assert!(!detector.observe(sample(rising)));
            assert!(!detector.observe(sample(!rising)));
            assert!(!detector.observe(Ok(("v2".into(), Reading::Condition(rising)))));
        }
    }

    #[test]
    fn event_rules_reserve_the_cursor_and_use_the_monitor_interval_limits() {
        let mut lib = json!({"items":[{"id":"m","kind":"macro","triggers":[
            {"id":"e","kind":"event","enabled":true,"intervalMs":500,
             "node":{"kind":"tool","args":{"topic":"demo"}}}
        ]}]});
        for ms in [499, 500, 60000, 60001] {
            lib["items"][0]["triggers"][0]["intervalMs"] = json!(ms);
            assert_eq!(bindings(&lib).is_ok(), (500..=60000).contains(&ms));
        }
        let rule = &mut lib["items"][0]["triggers"][0];
        rule["intervalMs"] = json!(500);
        rule["node"]["args"]["cursor"] = json!("forged");
        assert!(bindings(&lib).is_err());
    }

    #[test]
    fn event_baselines_skip_duplicates_downtime_and_busy_runs() {
        let mut scheduler = Scheduler::default();
        let mut w = watch(Source::Monitor {
            interval: Duration::from_millis(500),
            probe: Probe::Event,
            node: Value::Null,
        });
        let sample = |source: &str, cursor: &str, fired| {
            Ok((
                source.into(),
                Reading::Event {
                    cursor: cursor.into(),
                    fired,
                },
            ))
        };
        assert!(!w.observe(sample("v1", "1", true)));
        assert!(!w.observe(sample("v1", "2", false)));
        assert!(!w.observe(sample("v1", "2", true)));
        assert!(w.observe(sample("v1", "3", true)));
        assert!(!w.observe(sample("v1", "3", true)));
        assert!(!w.observe(sample("v2", "4", true)));
        assert!(!w.observe(Err("离线".into())));
        assert!(w.baseline.is_none());
        assert!(!w.observe(sample("v2", "5", true)));
        scheduler.watches.push(w);
        scheduler.emergency = true;
        scheduler.pause(true, true);
        scheduler.pause(false, true);
        assert_eq!(scheduler.status()["pending"], json!(["t"]));
        assert!(!scheduler.watches[0].observe(sample("v2", "6", true)));
        assert!(scheduler.watches[0].observe(sample("v2", "7", true)));
        let mut runs = Runs::default();
        runs.track("job", Some("m"));
        scheduler.dispatch(
            Instant::now(),
            None,
            &[],
            &[(0, Instant::now())],
            &runs,
            |name, data| {
                assert_eq!(name, "macro.skipped");
                assert_eq!(data["macroId"], "m");
            },
        );
        assert!(scheduler.offers.is_empty());
        assert!(!scheduler.watches[0].observe(sample("v2", "7", true)));
    }

    #[test]
    fn reaping_a_short_run_rebases_only_its_events_and_discards_inflight_reads() {
        let event = |cursor: &str| {
            Ok((
                "v1".to_owned(),
                Reading::Event {
                    cursor: cursor.into(),
                    fired: true,
                },
            ))
        };
        let interval = Duration::from_secs(2);
        let mut manager = crate::macros::Manager::default();
        let scheduler = &mut manager.triggers;
        scheduler.emergency = true;
        for (id, owner) in [("idle", "m"), ("inflight", "m"), ("other", "n")] {
            let mut w = watch(Source::Monitor {
                interval,
                probe: Probe::Event,
                node: Value::Null,
            });
            w.binding.id = id.to_owned();
            w.binding.owner = owner.to_owned();
            assert!(!w.observe(event("before")));
            scheduler.watches.push(w);
        }
        let mut edge = watch(Source::Monitor {
            interval,
            probe: Probe::Edge { rising: true },
            node: Value::Null,
        });
        assert!(!edge.observe(Ok(("v1".into(), Reading::Condition(false)))));
        scheduler.watches.push(edge);
        let cancelled = Arc::new(AtomicBool::new(false));
        scheduler.samples.push(Sample {
            id: "inflight".into(),
            owner: "m".into(),
            service: ("plugin".into(), "server".into()),
            suppressed: false,
            cancel: cancelled.clone(),
            worker: thread::spawn(move || event("stale").map(|(s, v)| (s, v, Instant::now()))),
        });
        scheduler.started("m", 0);
        assert!(scheduler.samples[0].suppressed);
        manager.runs.track("short", Some("m"));
        while !manager.runs.by_id["short"].thread.is_finished() {
            thread::yield_now();
        }
        manager.reap(|name, status| {
            assert_eq!(name, "macro.triggers");
            assert_eq!(status["pending"], json!(["idle", "inflight"]));
        });
        assert!(cancelled.load(Ordering::Acquire));
        let watches = &mut manager.triggers.watches;
        for w in &mut watches[..2] {
            assert!(w.next <= Instant::now());
            assert!(w.baseline.is_none());
            assert!(!w.observe(event("during")));
            assert!(!w.observe(event("during")));
            assert!(w.observe(event("after")));
        }
        assert!(watches[2].observe(event("after")));
        assert!(watches[3].observe(Ok(("v1".into(), Reading::Condition(true)))));
    }

    #[test]
    fn duplicate_hotkeys_are_allowed_but_reserved_keys_and_unsafe_delays_are_rejected() {
        let mut lib = json!({"items":[{"id":"a","kind":"macro","triggers":[
            {"id":"t1","enabled":true,"kind":"hotkey","key":"F8"}]},
            {"id":"b","kind":"macro","triggers":[
            {"id":"t2","enabled":false,"kind":"hotkey","key":"F8"}]}]});
        assert_eq!(bindings(&lib).unwrap().len(), 1);
        lib["items"][1]["triggers"][0]["enabled"] = json!(true);
        assert_eq!(bindings(&lib).unwrap().len(), 2);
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
    fn separate_tickets_for_one_macro_keep_their_own_origin_and_slot() {
        let mut scheduler = Scheduler::default();
        let runs = Runs::default();
        let lib = json!({"items":[{"id":"a","kind":"macro","maxInstances":2,"triggers":[
            {"id":"first","kind":"interval","enabled":true,"seconds":1},
            {"id":"second","kind":"interval","enabled":true,"seconds":1},
            {"id":"third","kind":"interval","enabled":true,"seconds":1}
        ]}]});
        runs.tasks.instances.configure(&lib);
        scheduler.watches = bindings(&lib)
            .unwrap()
            .into_iter()
            .map(Watch::new)
            .collect();
        let mut tickets = vec![];
        let mut skipped = vec![];
        let now = Instant::now() + Duration::from_secs(2);
        scheduler.dispatch(now, None, &[], &[], &runs, |event, row| match event {
            "macro.trigger" => tickets.push(row["id"].as_str().unwrap().to_owned()),
            "macro.skipped" => skipped.push(row["triggerId"].clone()),
            _ => panic!("unexpected event {event}"),
        });
        assert_eq!(skipped, vec![json!("third")]);
        assert_eq!(tickets.len(), 2);
        assert_eq!(
            scheduler.accept(&tickets[0], "a").unwrap().trigger_id,
            "first"
        );
        let _first = runs.tasks.instances.acquire("a").unwrap();
        scheduler.started_job("a", "job", true, runs.tasks.instances.available("a"));
        assert!(scheduler.accept(&tickets[0], "a").is_none());
        assert_eq!(
            scheduler.accept(&tickets[1], "a").unwrap().trigger_id,
            "second"
        );
        assert!(scheduler.offers.is_empty());
    }

    #[test]
    fn simultaneous_triggers_use_user_order_without_catching_up() {
        let mut s = Scheduler::default();
        let interval = Duration::from_secs(2);
        for name in ["a", "b"] {
            let mut timer = watch(Source::Interval(interval));
            timer.binding.id = name.into();
            timer.binding.owner = name.into();
            s.watches.push(timer);
        }
        let mut key = watch(Source::Hotkey(
            Shortcut::parse(&json!({"key":"Q"})).unwrap(),
        ));
        key.binding.owner = "a".into();
        s.watches.push(key);
        let mut runs = Runs::default();
        runs.track("picker", None);
        let now = Instant::now() + interval;
        let mut events = Vec::new();
        let mut initial_skips = vec![];
        s.dispatch(now, None, &["t".into()], &[], &runs, |name, e| {
            if name == "macro.skipped" {
                initial_skips.push(e);
            } else {
                events.push(e);
            }
        });
        assert_eq!(initial_skips.len(), 1);
        assert_eq!(initial_skips[0]["triggerId"], "t");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["macroId"], "a");
        assert_eq!(events[0]["triggerId"], "a");
        assert_eq!(events[1]["macroId"], "b");
        let ticket = |i: usize| events[i]["id"].as_str().unwrap();
        assert!(s.accept(ticket(0), "b").is_none());
        assert_eq!(s.accept(ticket(1), "b").unwrap().trigger_id, "b");
        let library = json!({"items":[{"id":"a","triggers":[
            {"id":"a","enabled":true,"args":{"x":1}},
            {"id":"t","enabled":true,"args":{"x":2}}
        ]}]});
        let forged = json!({"trigger":ticket(0),"triggerId":"t","args":{"x":3}});
        assert_eq!(
            s.arguments(&forged, "a", &library).unwrap(),
            Some(json!({"x":1}))
        );
        assert!(s.arguments(&forged, "a", &library).is_err());
        assert_eq!(
            s.arguments(&json!({"args":{"x":4}}), "a", &library)
                .unwrap(),
            Some(json!({"x":4}))
        );

        runs.track("job", Some("a"));
        let mut next = Vec::new();
        let mut skipped = vec![];
        s.dispatch(
            now + interval,
            None,
            &["t".into()],
            &[],
            &runs,
            |name, e| match name {
                "macro.skipped" => skipped.push(e),
                "macro.trigger" => next.push(e),
                _ => panic!("unexpected {name}"),
            },
        );
        assert_eq!(skipped.len(), 2);
        assert!(skipped.iter().all(
            |event| event["macroId"] == "a" && event["reason"] == super::super::instances::FULL
        ));
        assert_eq!(next.len(), 1);
        assert_eq!(next[0]["macroId"], "b");
        drop(runs);
        s.dispatch(now + interval, None, &[], &[], &Runs::default(), |_, _| {
            panic!("replayed")
        });
    }

    #[test]
    fn headless_start_uses_only_the_approved_timer_preset_overrides_and_limit() {
        let mut library = json!({"items":[{"id":"m","kind":"macro","action":{"enabled":false,
            "inputs":[{"name":"x","type":"number"},{"name":"y","type":"boolean"}],
            "presets":[{"id":"p","name":"常用","args":{"x":5,"y":true}}]},
            "triggers":[{"id":"t","kind":"daily","enabled":true,"maxRunSeconds":12,
                "linkedPresetId":"p","args":{"y":false}},{"id":"other","kind":"interval","enabled":false}]}]});
        let prepare =
            |lib: &Value| Scheduler::prepare_headless("m", lib, |args, limit| Ok((args, limit)));
        assert_eq!(
            prepare(&library).unwrap(),
            (Some(json!({"x":5,"y":false})), Some(12))
        );
        let timer = &mut library["items"][0]["triggers"][0];
        timer["kind"] = json!("startup");
        assert!(prepare(&library).is_err());
        library["items"][0]["triggers"][0]["enabled"] = json!(false);
        assert!(prepare(&library).is_err());
    }

    #[test]
    fn linked_preset_trigger_uses_saved_identity_and_overrides_only() {
        let mut scheduler = Scheduler::default();
        let mut lib = json!({"items":[{"id":"m","kind":"macro","action":{"enabled":false,
          "inputs":[{"name":"x","type":"number"},{"name":"y","type":"boolean"}],
          "presets":[{"id":"p","name":"常用","args":{"x":5,"y":true}}]},
          "triggers":[{"id":"t","enabled":true,"linkedPresetId":"p","args":{"y":false}}]}]});
        let mut launch = |library: &Value| {
            scheduler
                .offers
                .insert("m".into(), vec![offer("ticket", Instant::now())]);
            scheduler.arguments(&json!({"trigger":"ticket","args":{"x":99}}), "m", library)
        };
        assert_eq!(launch(&lib).unwrap(), Some(json!({"x":5,"y":false})));
        lib["items"][0]["action"]["presets"][0]["id"] = json!("other");
        assert!(launch(&lib).is_err());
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
                .insert("m".into(), vec![offer("ticket", Instant::now())]);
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
            .insert("a".into(), vec![offer("old", now - Duration::from_secs(3))]);
        assert!(s.accept("old", "a").is_none());
        s.offers.insert("a".into(), vec![offer("new", now)]);
        assert!(s.accept("old", "a").is_none());
        assert!(s.accept("new", "a").is_some());
        s.offers.insert("a".into(), vec![offer("first", now)]);
        s.offers.insert("b".into(), vec![offer("second", now)]);
        s.started("a", 0);
        assert!(s.accept("first", "a").is_none());
        assert!(s.accept("second", "b").is_some());
        s.offers.insert("a".into(), vec![offer("third", now)]);
        s.configure(vec![], false);
        assert!(s.accept("third", "a").is_none());
    }

    #[test]
    fn busy_startup_records_a_skip_without_creating_an_offer() {
        let mut scheduler = Scheduler::default();
        scheduler.watches.push(watch(Source::Startup));
        scheduler.startup_revision = Some("revision".into());
        let mut runs = Runs::default();
        runs.track("busy", Some("m"));
        let mut events = Vec::new();
        scheduler.ready("revision", &runs, |name, data| {
            events.push((name.to_owned(), data))
        });
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "macro.skipped");
        assert_eq!(events[0].1["triggerId"], "t");
        assert!(scheduler.offers.is_empty());
    }

    #[test]
    fn startup_is_once_per_session_and_takes_only_the_saved_trigger_limit() {
        let lib = json!({"items":[{"kind":"macro","id":"m","maxRunSeconds":7,
            "triggers":[{"kind":"startup","id":"on","enabled":true,"maxRunSeconds":0}]}]});
        let mut scheduler = Scheduler::default();
        scheduler.watches = bindings(&lib)
            .unwrap()
            .into_iter()
            .map(Watch::new)
            .collect();
        assert!(!scheduler.active());
        scheduler.startup_revision = Some("revision".into());
        let runs = Runs::default();
        let mut ticket = Value::Null;
        scheduler.ready("revision", &runs, |_, data| ticket = data["id"].clone());
        assert!(ticket.is_string());
        let params = json!({"maxRunSeconds":123,"trigger":ticket});
        assert_eq!(
            scheduler.launch(&params, "m", &lib).unwrap(),
            (None, Some(0))
        );
        assert!(scheduler.launch(&params, "m", &lib).is_err());
        assert_eq!(
            scheduler
                .launch(&json!({"maxRunSeconds":23}), "m", &lib)
                .unwrap(),
            (None, None)
        );
        scheduler.ready("revision", &runs, |_, _| panic!("startup replayed"));
        scheduler.pause(true, false);
        scheduler.pause(false, false);
        scheduler.ready("revision", &runs, |_, _| panic!("startup on resume"));
        assert!(!scheduler.active());
        let mut invalid = lib.clone();
        invalid["items"][0]["triggers"][0]["maxRunSeconds"] = json!(-1);
        assert!(bindings(&invalid).is_err());
        let mut invalid = lib;
        invalid["items"][0]["maxRunSeconds"] = json!(604801);
        assert!(bindings(&invalid).is_err());
    }

    #[test]
    fn reservation_suspends_scheduling_until_its_own_release_and_preserves_user_pause() {
        for paused in [false, true] {
            let mut scheduler = Scheduler::default();
            scheduler.configure(
                vec![watch(Source::Interval(Duration::from_secs(1))).binding],
                false,
            );
            scheduler.pause(paused, false);
            let first = Arc::new(AtomicBool::new(false));
            let second = Arc::new(AtomicBool::new(false));
            assert!(scheduler.reserve(first.clone()));
            assert!(!scheduler.active());
            assert!(!scheduler.reserve(second.clone()));
            second.store(true, Ordering::Release);
            assert!(!scheduler.release_cancelled());
            assert!(!scheduler.active());
            first.store(true, Ordering::Release);
            assert!(scheduler.release_cancelled());
            assert_eq!(scheduler.active(), !paused);
            assert!(!scheduler.reserve(first));
            assert!(!scheduler.reserved());
        }
    }

    #[test]
    fn recording_pause_ends_with_the_recorder_but_user_pause_survives() {
        let timer = || watch(Source::Interval(Duration::from_secs(1))).binding;
        for reload in [false, true] {
            for (before, during) in [(false, false), (true, false), (false, true)] {
                let mut scheduler = Scheduler::default();
                scheduler.configure(vec![timer()], false);
                scheduler.pause(before, false);
                scheduler.set_recording(true, false);
                scheduler.configure(vec![timer()], false);
                assert!(!scheduler.active());
                if during {
                    // An emergency stop while recording must outlive the recorder.
                    scheduler.pause(true, false);
                }
                if reload {
                    scheduler.reload();
                    scheduler.configure(vec![timer()], false);
                } else {
                    scheduler.set_recording(false, false);
                }
                assert_eq!(scheduler.paused(), before || during);
                assert_eq!(scheduler.active(), !before && !during);
            }
        }
    }

    #[test]
    fn reload_preserves_user_pause_but_discards_pending_trigger_work() {
        for emergency in [false, true] {
            let mut manager = crate::macros::Manager::default();
            let timer = || watch(Source::Interval(Duration::from_secs(1))).binding;
            manager.triggers.configure(vec![timer()], false);
            if emergency {
                manager.triggers.interrupted(true, &manager.runs, |_, _| {});
            } else {
                manager.triggers.pause(true, false);
            }
            assert_eq!(manager.triggers.status()["paused"], true);
            manager.reload("next");
            manager.triggers.configure(vec![timer()], false);
            assert_eq!(manager.triggers.status()["paused"], true);
            assert!(!manager.triggers.active());
            manager.triggers.pause(false, false);
            assert!(manager.triggers.active());
            manager
                .triggers
                .offers
                .insert("m".into(), vec![offer("old", Instant::now())]);
            manager.reload("last");
            assert!(manager.triggers.offers.is_empty());
            assert!(manager.triggers.watches.is_empty());
            manager.triggers.configure(vec![timer()], false);
            assert!(manager.triggers.active());
        }
    }

    #[test]
    fn queued_resumes_cannot_undo_a_later_emergency() {
        use crate::inbox::Inbox;
        use std::sync::mpsc;

        let dir = std::env::temp_dir().join(storage::unique());
        std::fs::create_dir(&dir).unwrap();
        let root = dunce::canonicalize(&dir).unwrap();
        let registry = Arc::new(Registry::open(&root));
        let stops = Stops::default();
        let mut manager = super::super::Manager::new(
            stops.clone(),
            "a".repeat(64),
            "b".repeat(64),
            Default::default(),
        );
        manager
            .triggers
            .watches
            .push(watch(Source::Interval(Duration::from_secs(30))));
        manager.triggers.user_paused = true;
        let cancelled = manager.runs.track("manual", Some("other"));
        let (release, wait) = mpsc::channel::<()>();
        let run = manager.runs.by_id.get_mut("manual").unwrap();
        run.thread = thread::spawn(move || {
            let _ = wait.recv();
        });
        let ticket = stops.reserve("", "manual", Some("other")).unwrap();
        stops
            .activate(ticket, "manual", &run.control, false)
            .unwrap();

        let (tx, rx) = mpsc::sync_channel(3);
        let inbox = Inbox::new(stops.clone());
        let resume = || {
            let raw = r#"{"epoch":"","id":1,"method":"macro.pauseTriggers","params":{"paused":false,"emergencyVersion":2}}"#;
            assert!(
                inbox
                    .dispatch(&tx, &serde_json::from_str(raw).unwrap(), Default::default())
                    .is_none()
            );
        };
        resume();
        stops.emergency();
        assert!(cancelled.load(Ordering::Acquire));
        resume();
        stops.emergency();
        resume();
        stops.stop_all("").unwrap();
        for expected in [true, true, false] {
            let message = manager.receive(&rx, &registry, |_, _| {}).unwrap();
            assert!(manager.triggers.paused());
            let request = message.request().unwrap();
            let status = manager
                .handle(
                    &root,
                    &registry,
                    (&request.method, &request.params, message.scope.as_deref()),
                    message.start,
                    |_, _| true,
                )
                .unwrap();
            assert_eq!(status["paused"], expected);
            assert_eq!(manager.triggers.active(), !expected);
        }
        stops.stop_all("").unwrap();
        manager.interrupted(|_, _| {});
        assert!(!manager.triggers.paused());
        manager.triggers.pause(true, true);
        stops.stop_all("").unwrap();
        manager.interrupted(|_, _| {});
        assert!(manager.triggers.paused());
        drop(release);
        drop(manager);
        std::fs::remove_dir_all(dir).unwrap();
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
        s.offers
            .insert("c".into(), vec![offer("third", Instant::now())]);
        s.offers
            .insert("d".into(), vec![offer("fourth", Instant::now())]);
        runs.stop_all();
        s.interrupted(true, &runs, |name, status| {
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
