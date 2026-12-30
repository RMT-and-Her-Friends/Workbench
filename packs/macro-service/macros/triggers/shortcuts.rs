//! Windows supplies non-repeating presses. Only an armed hold or release
//! watches the state of its own key. No input hooks or replay of keystrokes.
use super::{Hotkeys, INVALID, OFFER_TTL, Runs, Scheduler, Source};
use crate::macros::{
    hotkeys::{self, Press},
    window,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Press,
    Release,
    Long(Duration),
    Double(Duration),
    Hold,
    Toggle,
}

#[derive(Clone, PartialEq)]
pub(super) struct Shortcut {
    pub name: String,
    pub window: Option<Value>,
    pub mode: Mode,
}

impl Shortcut {
    pub fn parse(t: &Value) -> Result<Self, String> {
        let name = t["key"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(INVALID)?
            .to_owned();
        let mut window = t.get("window").cloned();
        if let Some(filter) = &mut window {
            window::validate(filter)?;
            // Match the selector's equality rules when detecting duplicates.
            if let Some(title) = filter.as_str() {
                *filter = json!({"title":title});
            } else if let Some(name) = filter["process"].as_str() {
                filter["process"] = Value::String(name.to_lowercase());
            }
        }
        let delay = |default: u64| {
            let ms = t
                .get("thresholdMs")
                .map_or(Some(default), Value::as_u64)
                .filter(|n| (50..=10000).contains(n))
                .ok_or("按键时间需在 50 至 10000 毫秒之间。")?;
            Ok::<_, String>(Duration::from_millis(ms))
        };
        let mode = match t.get("mode").map_or(Some("press"), Value::as_str) {
            Some("press") => Mode::Press,
            Some("release") => Mode::Release,
            Some("longPress") => Mode::Long(delay(500)?),
            Some("doublePress") => Mode::Double(delay(300)?),
            Some("hold") => Mode::Hold,
            Some("toggle") => Mode::Toggle,
            _ => return Err(INVALID.into()),
        };
        Ok(Self { name, window, mode })
    }

    fn matches(&self, front: Option<&Value>) -> bool {
        self.window
            .as_ref()
            .is_none_or(|selector| front.is_some_and(|row| window::matches(selector, row)))
    }
}

#[derive(Default)]
pub(super) struct Gesture {
    pub registered: bool,
    first: Option<Instant>,
    toggle_boundary: Option<u64>,
}

impl Gesture {
    pub(super) fn reset(&mut self) {
        self.first = None;
    }

    fn update(
        &mut self,
        mode: Mode,
        presses: impl Iterator<Item = Instant>,
        now: Instant,
        held: impl FnOnce() -> bool,
    ) -> bool {
        let mut fire = false;
        for at in presses {
            match mode {
                Mode::Double(gap) => {
                    if self
                        .first
                        .is_some_and(|t| at.saturating_duration_since(t) <= gap)
                    {
                        self.first = None;
                        fire = true;
                    } else {
                        self.first = Some(at)
                    }
                }
                Mode::Long(_) | Mode::Release | Mode::Hold => self.first = Some(at),
                Mode::Press => fire = true,
                Mode::Toggle => fire = !fire,
            }
        }
        if let Some(first) = self.first {
            let elapsed = now.saturating_duration_since(first);
            match mode {
                Mode::Double(gap) => {
                    if elapsed > gap {
                        self.first = None;
                    }
                }
                _ if !held() => {
                    self.first = None;
                    fire = mode == Mode::Release;
                }
                Mode::Long(delay) if elapsed >= delay => {
                    self.first = None;
                    fire = true;
                }
                Mode::Hold => {
                    self.first = None;
                    fire = true;
                }
                _ => {}
            }
        }
        fire
    }
}

// No window text is retained in the library as a side effect of matching.
#[cfg(windows)]
fn foreground() -> Option<Value> {
    window::foreground()
}
#[cfg(not(windows))]
fn foreground() -> Option<Value> {
    None
}

#[derive(Default)]
pub(super) struct Shortcuts {
    scoped: bool,
    front: Option<Value>,
    // Associate a control with the successful launch, never with the current
    // occupant of a macro slot. A later manual run must not be stopped by it.
    pending: Option<(String, Shortcut)>,
    active: HashMap<String, (String, String, Shortcut)>,
}

impl Shortcuts {
    pub fn claimed(&mut self, id: &str, t: &Value) -> Result<(), String> {
        self.pending = None;
        if t["kind"] != "hotkey" {
            return Ok(());
        }
        let shortcut = Shortcut::parse(t)?;
        if let Some(selector) = &shortcut.window {
            let row = foreground().ok_or("前台窗口已变化，已跳过触发。")?;
            if !window::matches(selector, &row)
                || self.front.as_ref().is_none_or(|old| old["id"] != row["id"])
            {
                return Err("前台窗口已变化，已跳过触发。".into());
            }
        }
        if shortcut.mode == Mode::Hold && !Hotkeys::held(&shortcut.name) {
            return Err("按键已松开，已取消启动。".into());
        }
        if matches!(shortcut.mode, Mode::Hold | Mode::Toggle) {
            self.pending = Some((id.to_owned(), shortcut));
        }
        Ok(())
    }
    pub fn started(&mut self, owner: &str, job: &str, automatic: bool) {
        if let Some((rule, shortcut)) = self.pending.take()
            && automatic
        {
            self.active
                .insert(job.into(), (owner.into(), rule, shortcut));
        }
    }
    pub fn finished(&mut self, job: &str) {
        self.active.remove(job);
    }
    pub fn releases(&mut self, runs: &Runs, held: impl Fn(&str) -> bool) {
        self.active.retain(|id, (owner, _, shortcut)| {
            if runs
                .by_id
                .get(id)
                .is_none_or(|r| r.owner.as_ref() != Some(owner))
            {
                return false;
            }
            if shortcut.mode == Mode::Hold && !held(&shortcut.name) {
                let _ = runs.control("macro.stop", &json!({"id":id}));
                return false;
            }
            true
        });
    }
}

impl Scheduler {
    pub(super) fn mark_toggle_boundary(&mut self, owner: &str) {
        let tick = hotkeys::tick();
        for w in &mut self.watches {
            if w.binding.owner == owner
                && matches!(&w.binding.source, Source::Hotkey(k) if k.mode == Mode::Toggle)
            {
                w.gesture.toggle_boundary = Some(tick);
            }
        }
    }

    pub(super) fn refresh_shortcuts(&mut self, force: bool) -> bool {
        if force {
            self.shortcuts.scoped = !self.paused()
                && self
                    .watches
                    .iter()
                    .any(|w| matches!(&w.binding.source,Source::Hotkey(k) if k.window.is_some()));
        } else if !self.shortcuts.scoped {
            return false;
        }
        let front = self.shortcuts.scoped.then(foreground).flatten();
        self.set_front(front, force)
    }

    fn set_front(&mut self, front: Option<Value>, force: bool) -> bool {
        if !force && front == self.shortcuts.front {
            return false;
        }
        let moved =
            self.shortcuts.front.as_ref().map(|f| &f["id"]) != front.as_ref().map(|f| &f["id"]);
        self.shortcuts.front = front;
        let paused = self.paused();
        let current = self.shortcuts.front.as_ref();
        let mut counts = HashMap::new();
        for w in &self.watches {
            if let Source::Hotkey(k) = &w.binding.source
                && !paused
                && k.matches(current)
            {
                *counts.entry(k.name.clone()).or_insert(0usize) += 1;
            }
        }
        let mut changed = false;
        // Release obsolete keys first. Distinct foreground filters may reuse a
        // shortcut; if several match, leave the key with the application.
        for w in &mut self.watches {
            let Source::Hotkey(k) = &w.binding.source else {
                continue;
            };
            let eligible = !paused && k.matches(current);
            let ambiguous = eligible && counts.get(&k.name) != Some(&1);
            if !eligible || ambiguous || (moved && k.window.is_some()) {
                if w.gesture.registered {
                    self.keys.unregister(&k.name)
                }
                w.gesture = Gesture::default();
                if let Some(offers) = self.offers.get_mut(&w.binding.owner) {
                    offers.retain(|o| o.trigger_id != w.binding.id);
                    if offers.is_empty() {
                        self.offers.remove(&w.binding.owner);
                    }
                }
                let error = ambiguous
                    .then(|| format!("当前窗口同时匹配多条 {} 规则，请缩小窗口范围。", k.name));
                changed |= w.error != error;
                w.error = error;
            }
        }
        for w in &mut self.watches {
            if let Source::Hotkey(k) = &w.binding.source
                && !paused
                && !w.gesture.registered
                && counts.get(&k.name) == Some(&1)
                && k.matches(current)
            {
                let error = self.keys.register(&k.name).err();
                w.gesture.registered = error.is_none();
                changed |= w.error != error;
                w.error = error;
            }
        }
        changed
    }

    pub(super) fn shortcuts_due(
        &mut self,
        now: Instant,
        presses: &[Press],
        runs: &Runs,
        held: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let mut due = vec![];
        for w in &mut self.watches {
            let Source::Hotkey(k) = &w.binding.source else {
                continue;
            };
            if !w.gesture.registered {
                continue;
            }
            let owner = &w.binding.owner;
            let id = &w.binding.id;
            // Hotkeys::drain already rejects retired registration IDs. An
            // event on a run boundary cannot safely target either instance.
            let boundary = w.gesture.toggle_boundary;
            let mut presses = presses
                .iter()
                .filter(|p| p.key == k.name && boundary.is_none_or(|tick| p.tick > tick));
            if k.mode == Mode::Toggle
                && let Some((job, _)) =
                    self.shortcuts
                        .active
                        .iter()
                        .find(|(_, (original_owner, trigger, original))| {
                            original_owner == owner && trigger == id && original == k
                        })
            {
                // Every press while this instance owns the key means stop.
                // Coalesce duplicates, including batches straddling the TTL.
                if presses.next().is_some()
                    && runs
                        .by_id
                        .get(job)
                        .is_some_and(|run| run.owner.as_ref() == Some(owner))
                {
                    let _ = runs.control("macro.stop", &json!({"id":job}));
                }
                continue;
            }
            let events = presses
                .filter(|p| now.duration_since(p.at) < OFFER_TTL)
                .map(|p| p.at);
            let fire = w.gesture.update(k.mode, events, now, || held(&k.name));
            if matches!(k.mode, Mode::Toggle | Mode::Hold) {
                let pending = self
                    .offers
                    .get(owner)
                    .is_some_and(|list| list.iter().any(|o| o.trigger_id == *id));
                if pending
                    && ((k.mode == Mode::Toggle && fire)
                        || (k.mode == Mode::Hold && !held(&k.name)))
                {
                    if let Some(offers) = self.offers.get_mut(owner) {
                        offers.retain(|o| o.trigger_id != *id);
                        if offers.is_empty() {
                            self.offers.remove(owner);
                        }
                    }
                    continue;
                }
                if k.mode == Mode::Hold
                    && fire
                    && let Some((job, _)) = self.shortcuts.active.iter().find(
                        |(_, (original_owner, trigger, original))| {
                            original_owner == owner && trigger == id && original == k
                        },
                    )
                {
                    let _ = runs.control("macro.stop", &json!({"id":job}));
                    let job = job.clone();
                    self.shortcuts.active.remove(&job);
                    continue;
                }
            }
            if fire {
                due.push(id.clone());
            }
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Watch, bindings};
    use super::*;
    use std::sync::atomic::Ordering;

    fn rule(mode: &str) -> Value {
        json!({"id":"t","kind":"hotkey","key":"F15","mode":mode,"enabled":true})
    }
    fn scheduler(mode: &str) -> Scheduler {
        let mut s = Scheduler::default();
        let library = json!({"items":[{"id":"m","kind":"macro","triggers":[rule(mode)]}]});
        s.watches = bindings(&library)
            .unwrap()
            .into_iter()
            .map(Watch::new)
            .collect();
        s.watches[0].gesture.registered = true;
        s
    }
    fn press(at: Instant) -> Press {
        Press {
            at,
            tick: hotkeys::tick() + 1,
            key: "F15".into(),
        }
    }

    #[test]
    fn equivalent_window_filters_can_use_different_gestures_on_a_shared_key() {
        for (a, b) in [
            (json!("文档"), json!({"title":"文档"})),
            (json!({"process":"A.EXE"}), json!({"process":"a.exe"})),
        ] {
            let mut first = rule("press");
            first["window"] = a;
            let mut second = rule("release");
            second["id"] = json!("other");
            second["window"] = b;
            let lib = json!({"items":[{"kind":"macro","id":"m","triggers":[first,second]}]});
            assert_eq!(bindings(&lib).unwrap().len(), 2);
        }
    }

    #[test]
    fn long_press_requires_continuous_hold_and_fires_once() {
        let s = &mut scheduler("longPress");
        let start = Instant::now();
        let runs = Runs::default();
        assert!(
            s.shortcuts_due(start, &[press(start)], &runs, |_| true)
                .is_empty()
        );
        let tick = |ms| start + Duration::from_millis(ms);
        assert!(s.shortcuts_due(tick(400), &[], &runs, |_| false).is_empty());
        assert!(
            s.shortcuts_due(tick(600), &[press(tick(600))], &runs, |_| true)
                .is_empty()
        );
        assert_eq!(s.shortcuts_due(tick(1100), &[], &runs, |_| true), ["t"]);
        assert!(s.shortcuts_due(tick(1800), &[], &runs, |_| true).is_empty());
    }

    #[test]
    fn timed_presses_use_event_time_and_release_is_one_shot() {
        let now = Instant::now();
        let t = |ms| now + Duration::from_millis(ms);
        let mut s = scheduler("doublePress");
        let runs = Runs::default();
        assert!(
            s.shortcuts_due(t(500), &[press(now), press(t(305))], &runs, |_| false)
                .is_empty()
        );
        assert_eq!(
            s.shortcuts_due(t(550), &[press(t(550))], &runs, |_| true),
            ["t"]
        );
        let mut s = scheduler("release");
        assert!(
            s.shortcuts_due(now, &[press(now)], &runs, |_| true)
                .is_empty()
        );
        assert_eq!(s.shortcuts_due(t(15), &[], &runs, |_| false), ["t"]);
        assert!(s.shortcuts_due(t(30), &[], &runs, |_| false).is_empty());
        assert_eq!(
            s.shortcuts_due(t(55), &[press(t(51))], &runs, |_| false),
            ["t"]
        );
    }

    #[test]
    fn delayed_toggle_stops_the_same_instance_once_and_never_replays_a_start() {
        let mut s = scheduler("toggle");
        let mut runs = Runs::default();
        let now = Instant::now();
        let late = now + Duration::from_secs(3);
        let event = |at, tick| Press { tick, ..press(at) };
        assert!(
            s.shortcuts_due(late, &[press(now)], &runs, |_| true)
                .is_empty()
        );
        assert!(
            s.shortcuts_due(now, &[press(now), press(now)], &runs, |_| true)
                .is_empty()
        );

        let started = runs.track("job", Some("m"));
        s.shortcuts.claimed("t", &rule("toggle")).unwrap();
        s.started_job("m", "job", true, 0);
        s.watches[0].gesture.toggle_boundary = Some(100);
        assert!(
            s.shortcuts_due(late, &[event(now, 101)], &runs, |_| true)
                .is_empty()
        );
        assert!(started.load(Ordering::Acquire));
        assert!(
            s.shortcuts_due(late, &[event(late, 102)], &runs, |_| true)
                .is_empty()
        );

        s.finished("m", "job");
        runs.by_id.remove("job");
        s.watches[0].gesture.toggle_boundary = Some(103);
        assert!(
            s.shortcuts_due(late, &[event(late, 102)], &runs, |_| true)
                .is_empty()
        );
        assert_eq!(
            s.shortcuts_due(late, &[event(late, 104)], &runs, |_| true),
            ["t"]
        );
    }

    #[test]
    fn queued_toggle_cannot_cross_a_natural_exit_or_stop_a_replacement() {
        let mut s = scheduler("toggle");
        let mut runs = Runs::default();
        let now = Instant::now();
        let late = now + Duration::from_secs(3);
        let event = |at, tick| Press { tick, ..press(at) };
        runs.track("job", Some("m"));
        s.shortcuts.claimed("t", &rule("toggle")).unwrap();
        s.started_job("m", "job", true, 0);
        runs.by_id["job"].control.finish(&mut Ok(None));
        s.finished("m", "job");
        runs.by_id.remove("job");
        let end = s.watches[0].gesture.toggle_boundary.unwrap();
        assert!(
            s.shortcuts_due(now, &[event(now, end)], &runs, |_| true)
                .is_empty()
        );
        assert!(
            s.shortcuts_due(late, &[event(now, end)], &runs, |_| true)
                .is_empty()
        );

        // Even reusing the same job ID and shortcut cannot transfer a stop.
        let replacement = runs.track("job", Some("m"));
        s.shortcuts.claimed("t", &rule("toggle")).unwrap();
        s.started_job("m", "job", true, 0);
        let start = s.watches[0].gesture.toggle_boundary.unwrap();
        let stale = [event(now, end), event(late, start)];
        assert!(s.shortcuts_due(late, &stale, &runs, |_| true).is_empty());
        assert!(!replacement.load(Ordering::Acquire));
        let repeated = [event(now, start + 1), event(late, start + 2)];
        assert!(s.shortcuts_due(late, &repeated, &runs, |_| true).is_empty());
        assert!(replacement.load(Ordering::Acquire));
    }

    #[test]
    fn stop_is_bound_to_the_instance_launched_by_the_same_rule() {
        let now = Instant::now();
        for mode in ["toggle", "hold"] {
            let mut s = scheduler(mode);
            let mut runs = Runs::default();
            let started = runs.track("job", Some("m"));
            let other = runs.track("other", Some("unrelated"));
            s.shortcuts.pending = Some(("t".into(), Shortcut::parse(&rule(mode)).unwrap()));
            s.started_job("m", "job", true, 0);
            s.shortcuts.releases(&runs, |_| true);
            assert!(!started.load(Ordering::Acquire));
            if mode == "toggle" {
                assert!(
                    s.shortcuts_due(now, &[press(now)], &runs, |_| true)
                        .is_empty()
                );
            } else {
                s.shortcuts.releases(&runs, |_| false);
            }
            assert!(started.load(Ordering::Acquire));
            assert!(!other.load(Ordering::Acquire));
            s.finished("m", "job");
            runs.by_id.remove("job");
            let manual = runs.track("new", Some("m"));
            s.started_job("m", "new", false, 0);
            s.shortcuts.releases(&runs, |_| false);
            s.shortcuts_due(now, &[press(now)], &runs, |_| true);
            assert!(!manual.load(Ordering::Acquire));
        }
    }

    #[test]
    fn release_or_toggle_after_a_successful_parent_return_keeps_children_alive() {
        for mode in ["hold", "toggle"] {
            let mut s = scheduler(mode);
            let mut runs = Runs::default();
            runs.track("job", Some("m"));
            let child = crate::macros::tasks::tests::register(&runs.tasks, "child", &["job"]);
            s.shortcuts.pending = Some(("t".into(), Shortcut::parse(&rule(mode)).unwrap()));
            s.started_job("m", "job", true, 0);
            let end = runs.by_id["job"].control.finish(&mut Ok(None));
            assert_eq!(end, crate::macros::End::Exited);
            // The host has not yet reaped the worker, so the shortcut
            // still refers to the completed job when the event arrives.
            if mode == "hold" {
                s.shortcuts.releases(&runs, |_| false);
            } else {
                let now = Instant::now();
                assert!(
                    s.shortcuts_due(now, &[press(now)], &runs, |_| true)
                        .is_empty()
                );
            }
            assert!(!child.load(Ordering::Acquire), "{mode}");
            runs.stop_all();
            assert!(child.load(Ordering::Acquire));
        }
    }

    #[test]
    fn releasing_before_the_offer_is_claimed_cancels_the_ticket() {
        for mode in ["hold", "toggle"] {
            let mut s = scheduler(mode);
            let runs = Runs::default();
            let now = Instant::now();
            let keys = s.shortcuts_due(now, &[press(now)], &runs, |_| true);
            s.dispatch(now, None, &keys, &[], &runs, |_, _| {});
            assert!(s.offers.contains_key("m"));
            let events = if mode == "toggle" {
                vec![press(now)]
            } else {
                vec![]
            };
            assert!(s.shortcuts_due(now, &events, &runs, |_| false).is_empty());
            assert!(s.offers.is_empty());
        }
    }

    #[test]
    fn overlapping_window_rules_suspend_the_key_instead_of_choosing_a_macro() {
        let mut first = rule("press");
        first["window"] = json!({"process":"Notes.exe"});
        let mut second = rule("press");
        second["id"] = json!("other");
        second["window"] = json!({"class":"Edit","titleContains":"文档"});
        let lib = json!({"items":[{"kind":"macro","id":"m","triggers":[first,second]}]});
        let mut s = Scheduler::default();
        s.watches = bindings(&lib)
            .unwrap()
            .into_iter()
            .map(Watch::new)
            .collect();
        assert!(s.set_front(
            Some(json!({"id":"1","process":"notes.exe","class":"Edit","title":"文档 1"})),
            false
        ));
        assert!(
            s.watches
                .iter()
                .all(|w| w.error.is_some() && !w.gesture.registered)
        );
        assert!(s.set_front(None, false));
        assert!(
            s.watches
                .iter()
                .all(|w| w.error.is_none() && !w.gesture.registered)
        );
        assert!(Shortcut::parse(&json!({"key":"A","mode":"longPress","thresholdMs":0})).is_err());
        assert!(Shortcut::parse(&json!({"key":"A","window":{}})).is_err());
        assert!(Shortcut::parse(&json!({"key":"A","mode":"unknown"})).is_err());
    }
}
