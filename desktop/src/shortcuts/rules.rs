use super::*;
use crate::engine::Control;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::Emitter;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::strategy::{Command, Kind};
#[derive(Default)]
pub struct Lease {
    cancelled: AtomicBool,
    instance: Mutex<Option<(Arc<Control>, Kind)>>,
    pub finished: AtomicBool,
}
impl Lease {
    fn release(&self) {
        let mut slot = self.instance.lock().unwrap();
        self.cancelled.store(true, Ordering::Release);
        if let Some((control, kind)) = slot.take() {
            match kind {
                Kind::HoldPause => {
                    control.held_pauses.fetch_sub(1, Ordering::AcqRel);
                }
                Kind::HoldResume => {
                    if control.held_resumes.fetch_sub(1, Ordering::AcqRel) == 1 {
                        control.manual.store(true, Ordering::Release)
                    }
                }
                _ => control.stop.store(true, Ordering::Release),
            }
        }
    }
    pub fn attach(&self, control: Arc<Control>, kind: Kind) {
        let mut slot = self.instance.lock().unwrap();
        if self.cancelled() {
            if kind.starts() {
                control.stop.store(true, Ordering::Release)
            }
            return;
        }
        match kind {
            Kind::HoldPause => {
                control.held_pauses.fetch_add(1, Ordering::AcqRel);
            }
            Kind::HoldResume => {
                control.held_resumes.fetch_add(1, Ordering::AcqRel);
                control.manual.store(false, Ordering::Release);
            }
            _ => (),
        }
        *slot = Some((control, kind));
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

pub struct Request {
    pub owner: String,
    pub label: String,
    pub rule: Value,
    pub epoch: u64,
    pub actions: Vec<(Command, Arc<Lease>)>,
}
impl Request {
    pub fn report(&self, app: &tauri::AppHandle, message: &str) {
        let _ = app.emit(
            "rule-result",
            json!({"id":self.owner,"rule":self.rule["id"],"message":message}),
        );
    }
}

// Serialize admission for one rule, without waiting for the macros to finish.
#[derive(Default)]
struct Inbox {
    busy: bool,
    queue: std::collections::VecDeque<Request>,
}
pub fn allowed(doc: &Value, item: &Value) -> bool {
    let mut node = item;
    let items = doc["items"].as_array().unwrap();
    for _ in 0..=items.len() {
        if node["enabled"] == false || node["deleted"] == true {
            return false;
        }
        let Some(parent) = node["parent"].as_str() else {
            return true;
        };
        let Some(folder) = items
            .iter()
            .find(|i| i["id"] == parent && i["kind"] == "folder")
        else {
            return false;
        };
        node = folder
    }
    false
}
pub fn button(name: &str) -> Option<bool> {
    if let Some(gamepad) = name.strip_prefix("Pad.") {
        let mask = crate::pad::mask(gamepad)?;
        return Some(crate::pad::physical().unwrap_or_default() & mask != 0);
    }
    let vk = match name {
        "Mouse.Left" => 1,
        "Mouse.Right" => 2,
        "Mouse.Middle" => 4,
        "Mouse.X1" => 5,
        "Mouse.X2" => 6,
        "Ctrl" => 17,
        "Alt" => 18,
        "Shift" => 16,
        "LeftCtrl" => 162,
        "RightCtrl" => 163,
        "LeftShift" => 160,
        "RightShift" => 161,
        "LeftAlt" => 164,
        "RightAlt" => 165,
        "Space" => 32,
        "Enter" => 13,
        "Tab" => 9,
        x if x.len() == 1 && x.as_bytes()[0].is_ascii_alphanumeric() => {
            x.to_ascii_uppercase().as_bytes()[0] as i32
        }
        x => {
            111 + x
                .strip_prefix('F')?
                .parse::<i32>()
                .ok()
                .filter(|v| (1..=24).contains(v))?
        }
    };
    Some(unsafe { GetAsyncKeyState(vk) } < 0)
}

#[derive(Default)]
struct Stroke {
    distance: u32,
    anchor: Option<(i32, i32)>,
    path: String,
}
impl Stroke {
    fn update(&mut self, p: Option<(i32, i32)>, expected: &str) -> bool {
        let Some((x, y)) = p else {
            let matched = self.anchor.is_some() && !expected.is_empty() && self.path == expected;
            *self = Self::default();
            return matched;
        };
        let (left, top) = *self.anchor.get_or_insert((x, y));
        let (dx, dy) = (x.saturating_sub(left), y.saturating_sub(top));
        if dx.unsigned_abs().max(dy.unsigned_abs())
            >= if self.distance == 0 {
                24
            } else {
                self.distance
            }
        {
            self.anchor = Some((x, y));
            let dir = if dx.unsigned_abs() > dy.unsigned_abs() {
                if dx > 0 { '→' } else { '←' }
            } else if dy > 0 {
                '↓'
            } else {
                '↑'
            };
            if self.path.len() < 27 && !self.path.ends_with(dir) {
                self.path.push(dir)
            }
        }
        false
    }
    fn poll(&mut self, rule: &Value) -> bool {
        use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
        let down = button(rule["button"].as_str().unwrap_or("Mouse.Right")) == Some(true);
        let mut p = POINT::default();
        if down && unsafe { GetCursorPos(&mut p) }.is_err() {
            *self = Self::default();
            return false;
        }
        self.distance = timing(rule, "distance", 24) as u32;
        self.update(
            down.then_some((p.x, p.y)),
            rule["sequence"].as_str().unwrap_or(""),
        )
    }
}

#[derive(Default)]
struct Watch {
    previous: Option<Value>,
    target: Value,
    stroke: Stroke,
    down: Option<bool>,
    since: u64,
    last: Option<u64>,
    next: u64,
    armed: bool,
    once: bool,
    held: HashMap<usize, Arc<Lease>>,
    toggles: HashMap<usize, Arc<Lease>>,
    inbox: Arc<Mutex<Inbox>>,
    pressed: bool,
}
#[derive(PartialEq, Eq, Debug)]
enum Event {
    Start,
    Release,
    Idle,
}
fn timing(rule: &Value, key: &str, default: u64) -> u64 {
    rule[key]
        .as_u64()
        .filter(|n| (1..=60000).contains(n))
        .unwrap_or(default)
}
impl Watch {
    fn changed(&mut self, sample: Value, rising: bool) -> bool {
        let Some(prior) = self.previous.replace(sample.clone()) else {
            return false;
        };
        prior != sample && (!rising || sample == true)
    }
    fn sample(&mut self, r: &Value, now: u64, down: bool) -> Event {
        let action = if r.get("actions").is_some() {
            "press"
        } else {
            r["action"].as_str().unwrap_or("press")
        };
        let gesture = r["gesture"].as_str().unwrap_or("normal");
        let Some(prev) = self.down.replace(down) else {
            return Event::Idle;
        };
        if prev != down {
            if down {
                self.since = now;
                self.armed = gesture != "double"
                    || self
                        .last
                        .is_some_and(|t| now.saturating_sub(t) <= timing(r, "doubleMs", 350));
                self.last = if self.armed { None } else { Some(now) };
                self.next = now
                    + if gesture == "long" {
                        timing(r, "longMs", 500)
                    } else {
                        0
                    };
            } else {
                let valid = self.armed && now >= self.next;
                self.armed = false;
                if std::mem::take(&mut self.pressed)
                    && (r.get("actions").is_some() || matches!(action, "holdResume" | "holdPause"))
                {
                    return Event::Release;
                }
                return match action {
                    "hold" => Event::Release,
                    "release" if valid => Event::Start,
                    _ => Event::Idle,
                };
            }
        }
        if down && self.armed && now >= self.next && action != "release" {
            if gesture == "repeat" && action == "press" {
                self.next = now + timing(r, "repeatMs", 250)
            } else {
                self.armed = false
            }
            self.pressed = true;
            return Event::Start;
        }
        Event::Idle
    }
    fn timer(&mut self, r: &Value, now: u64, boot: bool) -> bool {
        match r["kind"].as_str() {
            Some("startup") => boot,
            Some("once") => {
                let Some(at) = r["at"].as_u64().filter(|v| *v > 0) else {
                    return false;
                };
                if self.once || now < at {
                    return false;
                }
                self.once = true;
                true
            }
            Some("period") => {
                let Some(seconds) = r["interval"]
                    .as_u64()
                    .filter(|n| (1..=31536000).contains(n))
                else {
                    return false;
                };
                if self.next == 0 {
                    self.next = now + seconds * 1000;
                    return false;
                }
                if now < self.next {
                    return false;
                }
                self.next = now + seconds * 1000;
                true
            }
            _ => false,
        }
    }
}
#[derive(Default)]
pub struct Scheduler {
    rules: HashMap<(String, String), (Value, Watch)>,
    loaded: bool,
}
impl Scheduler {
    pub fn refresh(&mut self, doc: &Value) {
        let mut rules = HashMap::new();
        for item in doc["items"].as_array().into_iter().flatten() {
            if item["kind"] != "macro" || !allowed(doc, item) {
                continue;
            }
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            for r in item["rules"].as_array().into_iter().flatten() {
                if r["enabled"] == true && r["id"].is_string() {
                    let key = (id.to_owned(), r["id"].as_str().unwrap().to_owned());
                    let mut watch = Watch::default();
                    if let Some((old, mut prior)) = self.rules.remove(&key) {
                        if old == *r {
                            watch = prior
                        } else {
                            prior.clear()
                        }
                    }
                    if r["front"] == true {
                        watch.target =
                            crate::engine::resolved(doc, id).unwrap_or_default()["target"].clone();
                    }
                    rules.insert(key, (r.clone(), watch));
                }
            }
        }
        for (_, w) in self.rules.values_mut() {
            w.clear()
        }
        self.rules = rules;
    }
    pub fn tick(&mut self, app: &tauri::AppHandle, enabled: bool) {
        let boot = !self.loaded;
        self.loaded = true;
        if !enabled {
            for (r, w) in self.rules.values_mut() {
                if !w.held.is_empty()
                    && !button(r["button"].as_str().unwrap_or_default()).unwrap_or(false)
                {
                    w.release_held();
                }
                w.pressed = !w.held.is_empty();
                w.previous = None;
                w.stroke = Stroke::default();
                w.down = None;
                w.armed = false
            }
            return;
        }
        if self.rules.is_empty() {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut samples = HashMap::new();
        for ((id, _), (r, watch)) in &mut self.rules {
            if observed(r) {
                continue;
            }
            let label = if r["kind"] == "gesture" {
                if !watch.stroke.poll(r) {
                    continue;
                }
                "鼠标手势"
            } else if r["kind"] == "device" {
                let name = r["button"].as_str().unwrap_or_default();
                let Some(down) = *samples.entry(name).or_insert_with(|| button(name)) else {
                    continue;
                };
                if watch.down.is_none() && !down && !watch.held.is_empty() {
                    watch.release_held();
                }
                match watch.sample(r, now, down) {
                    Event::Idle => continue,
                    Event::Release => {
                        submit(app, id, r, watch, &format!("{name} 松开"), true);
                        continue;
                    }
                    Event::Start => (),
                }
                name
            } else {
                if !watch.timer(r, now, boot) {
                    continue;
                }
                match r["kind"].as_str() {
                    Some("once") => {
                        let tag = format!("{}:{}", id, r["id"]);
                        if !app
                            .state::<Data>()
                            .library()
                            .and_then(|db| db.first_fire(&tag, r["at"].as_u64().unwrap()))
                            .unwrap_or(false)
                        {
                            continue;
                        }
                        "单次定时"
                    }
                    Some("startup") => "软件启动",
                    _ => "周期定时",
                }
            };
            fire(app, id, r, watch, label);
        }
    }
}
fn observed(rule: &Value) -> bool {
    matches!(rule["kind"].as_str(), Some("edge" | "event"))
}
// Sampling may capture a window. Never hold the scheduler lock during probes.
pub fn observe(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let keys = app.state::<Keys>();
            let rt = app.state::<Runtime>();
            let epoch = rt.epoch.load(Ordering::Acquire);
            if !keys.enabled() {
                continue;
            }
            let jobs: Vec<_> = keys
                .scheduler
                .lock()
                .unwrap()
                .rules
                .iter()
                .filter(|(_, (r, _))| observed(r))
                .map(|(key, (r, _))| (key.clone(), r.clone()))
                .collect();
            let mappings: Vec<_> = keys
                .mappings
                .lock()
                .unwrap()
                .iter()
                .filter(|m| m.gate.is_some())
                .cloned()
                .collect();
            if jobs.is_empty() && mappings.is_empty() {
                continue;
            }
            let data = app.state::<Data>();
            let Ok(db) = data.library() else { continue };
            let Ok(snapshot) = db.load() else { continue };
            let doc = &snapshot.document;
            for m in mappings {
                if let Err(e) = m.refresh_gate(db, doc) {
                    keys.report(e)
                }
            }
            for (key, rule) in jobs {
                if !keys.enabled() || rt.epoch.load(Ordering::Acquire) != epoch {
                    break;
                }
                let Ok(item) = crate::engine::macro_item(doc, &key.0) else {
                    continue;
                };
                let rising = rule["kind"] == "edge";
                let node = if rising { &rule["guard"] } else { &rule };
                let result = crate::conditions::sample(db, doc, item, node, !rising);
                let mut scheduler = keys.scheduler.lock().unwrap();
                let Some((r, w)) = scheduler.rules.get_mut(&key) else {
                    continue;
                };
                if *r != rule || !keys.enabled() || rt.epoch.load(Ordering::Acquire) != epoch {
                    continue;
                }
                match result {
                    Ok(value) => {
                        if w.changed(value, rising) {
                            fire(
                                &app,
                                &key.0,
                                r,
                                w,
                                if rising {
                                    "条件满足"
                                } else {
                                    "事件变化"
                                },
                            );
                        }
                    }
                    Err(e) => {
                        w.previous = None;
                        keys.report(e)
                    }
                }
            }
        }
    });
}
impl Watch {
    fn release_held(&mut self) -> bool {
        let had = !self.held.is_empty();
        for (_, lease) in self.held.drain() {
            lease.release()
        }
        had
    }
    fn clear(&mut self) {
        self.release_held();
        for (_, lease) in self.toggles.drain() {
            lease.release()
        }
        self.inbox.lock().unwrap().queue.clear();
    }
    fn select(&mut self, commands: Vec<Command>, release: bool) -> Vec<(Command, Arc<Lease>)> {
        let mut result = vec![];
        for (i, cmd) in commands.into_iter().enumerate() {
            if cmd.release != release {
                continue;
            }
            let lease = Arc::new(Lease::default());
            if cmd.kind == Kind::Toggle {
                if let Some(old) = self.toggles.remove(&i)
                    && !old.finished.load(Ordering::Acquire)
                {
                    old.release();
                    continue;
                }
                self.toggles.insert(i, lease.clone());
            }
            if cmd.kind.held() {
                if self
                    .held
                    .get(&i)
                    .is_some_and(|old| !old.finished.load(Ordering::Acquire))
                {
                    continue;
                }
                self.held.insert(i, lease.clone());
            }
            result.push((cmd, lease));
        }
        result
    }
}
fn fire(app: &tauri::AppHandle, id: &str, r: &Value, w: &mut Watch, label: &str) -> String {
    submit(
        app,
        id,
        r,
        w,
        label,
        r.get("actions").is_none() && r["action"] == "release",
    )
}
fn submit(
    app: &tauri::AppHandle,
    id: &str,
    r: &Value,
    w: &mut Watch,
    label: &str,
    release: bool,
) -> String {
    let released = release && w.release_held();
    if !app.state::<Keys>().enabled() {
        return "跳过 · 已暂停触发或正在录制".into();
    }
    let commands = match crate::strategy::expand(id, r) {
        Ok(v) => v,
        Err(e) => {
            app.state::<Keys>().report(e.clone());
            return e;
        }
    };
    if !commands.iter().any(|cmd| cmd.release == release) {
        return if released {
            "已松开".into()
        } else if release {
            "无松开动作".into()
        } else {
            "等待松开".into()
        };
    }
    if r["front"] == true {
        let fg = rmt_window::foreground().unwrap_or_default();
        if !["title", "class", "process"]
            .iter()
            .all(|k| fg[*k].is_string() && fg[*k] == w.target[*k])
        {
            return "跳过 · 目标不在前台".into();
        }
    }
    let actions = w.select(commands, release);
    if actions.is_empty() {
        return "已请求切换停止或本规则已按住".into();
    }
    let req = Request {
        owner: id.into(),
        rule: r.clone(),
        label: label.into(),
        epoch: app.state::<Runtime>().epoch.load(Ordering::Acquire),
        actions,
    };
    let inbox = w.inbox.clone();
    let mut state = inbox.lock().unwrap();
    if state.queue.len() >= 16 {
        for (_, l) in req.actions {
            l.finished.store(true, Ordering::Release)
        }
        return "跳过 · 待处理触发过多".into();
    }
    state.queue.push_back(req);
    if !state.busy {
        state.busy = true;
        drop(state);
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            loop {
                let req = {
                    let mut state = inbox.lock().unwrap();
                    let Some(next) = state.queue.pop_front() else {
                        state.busy = false;
                        break;
                    };
                    next
                };
                if let Err(e) = crate::runtime::execute_strategy(&handle, &req) {
                    for (_, lease) in &req.actions {
                        lease.finished.store(true, Ordering::Release)
                    }
                    req.report(&handle, &format!("跳过 · {e}"));
                    if e != "生效条件未满足" && e != "此宏正在运行" {
                        handle.state::<Keys>().report(e)
                    }
                }
            }
        });
    }
    "已提交 · 检查生效条件".into()
}

#[tauri::command]
pub fn test_rule(
    app: tauri::AppHandle,
    id: String,
    rule: Value,
    release: bool,
) -> Result<String, String> {
    let keys = app.state::<Keys>();
    let mut scheduler = keys.scheduler.lock().map_err(|e| e.to_string())?;
    let key = (
        id.clone(),
        rule["id"].as_str().ok_or("缺少规则")?.to_string(),
    );
    let Some((r, w)) = scheduler.rules.get_mut(&key) else {
        return Ok("跳过 · 规则、宏或上级文件夹已停用".into());
    };
    if rule != *r {
        return Err("规则已更新，请重试".into());
    }
    if release {
        return Ok(submit(&app, &id, r, w, "触发测试 · 松开", true));
    }
    if !keys.enabled() {
        return Ok("跳过 · 已暂停触发或正在录制".into());
    }
    Ok(fire(&app, &id, r, w, "触发测试"))
}
#[tauri::command]
pub fn send_phrase(app: tauri::AppHandle, phrase: String) -> Result<Vec<String>, String> {
    if phrase.trim().is_empty() {
        return Err("请输入触发字串".into());
    }
    let keys = app.state::<Keys>();
    let mut scheduler = keys.scheduler.lock().map_err(|e| e.to_string())?;
    if !keys.enabled() {
        return Err("已暂停触发或正在录制".into());
    }
    let mut result = vec![];
    for ((id, _), (r, w)) in &mut scheduler.rules {
        if r["kind"] == "string" && r["sequence"] == phrase {
            result.push(fire(&app, id, r, w, "字串"))
        }
    }
    Ok(result)
}
#[test]
fn actions_and_schedules() {
    let mut w = Watch::default();
    let r = json!({"gesture":"long","action":"hold"});
    for (at, down, expected) in [
        (0, false, Event::Idle),
        (1, true, Event::Idle),
        (500, true, Event::Idle),
        (501, true, Event::Start),
        (510, false, Event::Release),
    ] {
        assert_eq!(w.sample(&r, at, down), expected)
    }
    for (gesture, action, samples, expected) in [
        (
            "double",
            "press",
            vec![
                (0, false),
                (10, true),
                (20, false),
                (250, true),
                (260, false),
            ],
            vec![250],
        ),
        (
            "double",
            "press",
            vec![
                (0, false),
                (10, true),
                (20, false),
                (370, true),
                (400, false),
            ],
            vec![],
        ),
        (
            "repeat",
            "press",
            vec![
                (0, false),
                (1, true),
                (250, true),
                (251, true),
                (501, true),
                (502, false),
            ],
            vec![1, 251, 501],
        ),
        (
            "normal",
            "release",
            vec![(0, false), (1, true), (2, true), (3, false)],
            vec![3],
        ),
    ] {
        let mut w = Watch::default();
        let r = json!({"gesture":gesture,"action":action});
        let times: Vec<_> = samples
            .into_iter()
            .filter_map(|(at, down)| (w.sample(&r, at, down) == Event::Start).then_some(at))
            .collect();
        assert_eq!(times, expected);
    }
    let mut w = Watch::default();
    let r = json!({"kind":"period","interval":2});
    assert!(!w.timer(&r, 1000, true));
    assert!(w.timer(&r, 3000, false));
    assert!(!w.timer(&r, 3001, false));
    assert!(!w.timer(&json!({"kind":"startup"}), 3002, false));
    assert_eq!(button("Ctrl+Alt+End"), None);
}
#[test]
fn release_before_claim_cancels_only_its_own_run() {
    let lease = Lease::default();
    let old = Arc::new(Control::default());
    let new = Arc::new(Control::default());
    lease.release();
    lease.attach(old.clone(), Kind::Hold);
    assert!(old.stop.load(Ordering::Acquire));
    assert!(!new.stop.load(Ordering::Acquire));
}
#[test]
fn gesture_keeps_turns_ignores_jitter_and_resets() {
    let mut stroke = Stroke::default();
    for point in [(10, 10), (12, 11), (40, 10), (90, 11), (91, 40)] {
        assert!(!stroke.update(Some(point), "→↓"));
    }
    assert!(stroke.update(None, "→↓"));
    assert!(!stroke.update(None, "→↓"));
    assert!(!stroke.update(Some((11, 7)), "→"));
    assert!(!stroke.update(None, "→"));
}

#[test]
fn configured_gestures_and_edges() {
    let mut w = Watch::default();
    let rule = json!({"gesture":"long","longMs":800,"action":"hold"});
    for (t, down, event) in [
        (0, false, Event::Idle),
        (1, true, Event::Idle),
        (501, true, Event::Idle),
        (801, true, Event::Start),
        (802, false, Event::Release),
    ] {
        assert_eq!(w.sample(&rule, t, down), event);
    }
    let rule = json!({"gesture":"double","doubleMs":600,"action":"press"});
    assert_eq!(w.sample(&rule, 900, true), Event::Idle);
    assert_eq!(w.sample(&rule, 910, false), Event::Idle);
    assert_eq!(w.sample(&rule, 1450, true), Event::Start);
    let mut w = Watch::default();
    let rule = json!({"gesture":"repeat","repeatMs":50,"action":"press"});
    w.sample(&rule, 0, false);
    assert_eq!(w.sample(&rule, 1, true), Event::Start);
    assert_eq!(w.sample(&rule, 51, true), Event::Start);
    assert!(!w.changed(json!(true), true));
    assert!(!w.changed(json!(false), true));
    assert!(w.changed(json!(true), true));
    assert!(!w.changed(json!(true), true));
    assert!(w.changed(json!(false), false));
    let mut stroke = Stroke {
        distance: 60,
        ..Default::default()
    };
    stroke.update(Some((0, 0)), "→");
    stroke.update(Some((35, 0)), "→");
    assert!(!stroke.update(None, "→"));
}

#[test]
fn hold_effects_are_scoped_and_idempotent() {
    let old = Arc::new(Control::default());
    let other = Arc::new(Control::default());
    old.manual.store(true, Ordering::Release);
    let a = Lease::default();
    let b = Lease::default();
    a.attach(old.clone(), Kind::HoldPause);
    b.attach(old.clone(), Kind::HoldPause);
    a.release();
    a.release();
    assert_eq!(old.held_pauses.load(Ordering::Acquire), 1);
    b.release();
    assert!(old.manual.load(Ordering::Acquire));
    let resume = Lease::default();
    resume.attach(old.clone(), Kind::HoldResume);
    assert!(!old.manual.load(Ordering::Acquire));
    resume.release();
    assert!(old.manual.load(Ordering::Acquire));
    assert!(!other.manual.load(Ordering::Acquire));
    let early = Lease::default();
    early.release();
    early.attach(other.clone(), Kind::HoldPause);
    assert_eq!(other.held_pauses.load(Ordering::Acquire), 0);
}
#[test]
fn press_and_release_select_separate_targets() {
    let r = json!({"kind":"device","actions":[{"kind":"hold","target":"a"},{"kind":"press","release":true,"target":"b"}]});
    let mut w = Watch::default();
    w.sample(&r, 0, false);
    assert_eq!(w.sample(&r, 1, true), Event::Start);
    let cmds = crate::strategy::expand("owner", &r).unwrap();
    let down = w.select(cmds.clone(), false);
    assert_eq!(down.len(), 1);
    assert_eq!(down[0].0.target, "a");
    let old = Arc::new(Control::default());
    down[0].1.attach(old.clone(), Kind::Hold);
    assert!(w.select(cmds.clone(), false).is_empty());
    assert_eq!(w.sample(&r, 2, false), Event::Release);
    assert!(w.release_held());
    assert!(old.stop.load(Ordering::Acquire));
    let up = w.select(cmds, true);
    assert_eq!(up.len(), 1);
    assert_eq!(up[0].0.target, "b");
    assert_eq!(w.sample(&r, 3, false), Event::Idle);
}
