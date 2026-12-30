//! Responsiveness, transport ownership and write outcomes are independent.
//! A slow operation only schedules a read-only probe. Two unanswered probes
//! on the same connection, without an intervening reply, fence new work.
use super::*;
use std::collections::VecDeque;

const DIAGNOSTIC_TTL: Duration = Duration::from_secs(300);
const OUTCOME_TTL: Duration = Duration::from_secs(30 * 60);
const RETRY_PROBE: Duration = Duration::from_secs(3);
const MAX_RECEIPTS: usize = 128;

#[derive(Default)]
struct Pulse {
    last: Option<Instant>,
    sequence: u64,
    timeout: Option<(&'static str, Instant)>,
    probe_after: Option<Instant>,
    missed: u8,
    failure: Option<&'static str>,
}

impl Pulse {
    fn responded(&mut self, now: Instant) {
        self.sequence = self.sequence.wrapping_add(1);
        self.last = Some(now);
        self.missed = 0;
        self.probe_after = None;
    }
    fn timeout(&mut self, kind: &'static str, now: Instant) {
        self.timeout = Some((kind, now));
        self.probe_after.get_or_insert(now);
    }
    fn missed(&mut self, seq: u64, now: Instant) {
        if self.sequence != seq {
            return;
        }
        self.missed = self.missed.saturating_add(1);
        self.probe_after = Some(if self.missed >= 2 {
            now + RETRY_PROBE
        } else {
            now
        });
    }
}

#[derive(Default)]
struct Outstanding {
    writes: VecDeque<(Option<String>, Instant)>,
    overflow: Option<Instant>,
}
impl Outstanding {
    fn prune(&mut self, now: Instant) {
        self.writes
            .retain(|(_, t)| now.duration_since(*t) < OUTCOME_TTL);
        self.overflow = self
            .overflow
            .filter(|t| now.duration_since(*t) < OUTCOME_TTL);
    }
    fn unknown(&mut self, id: Option<String>, now: Instant) {
        self.prune(now);
        if id.is_some() {
            self.writes.retain(|(key, _)| key != &id);
        }
        if self.writes.len() == MAX_RECEIPTS {
            self.overflow = Some(now);
            self.writes.pop_front();
        }
        self.writes.push_back((id, now));
    }
}

// A connection can be closed before its last write gets a result. Keep
// only bounded outcome counts/IDs for the installation and contract. No
// handshake, endpoint or recovery ticket is transferred with them.
#[derive(PartialEq, Eq, Hash)]
struct Owner {
    package: String,
    stamp: String,
    service: String,
    version: u64,
}
impl From<&Provider> for Owner {
    fn from(provider: &Provider) -> Self {
        Self {
            package: provider.activation.name.clone(),
            stamp: provider.activation.stamp.clone(),
            service: provider.id.clone(),
            version: provider.version,
        }
    }
}

#[derive(Default)]
pub(super) struct Outcomes(HashMap<Owner, Arc<Mutex<Outstanding>>>);
impl Outcomes {
    pub fn connect(&mut self, provider: &Provider) -> Monitor {
        let outstanding = self.0.entry(provider.into()).or_default().clone();
        Monitor::new(&provider.activation, outstanding)
    }

    pub fn prune(&mut self, now: Instant) {
        self.0.retain(|_, record| {
            let mut pending = record.lock().unwrap();
            pending.prune(now);
            Arc::strong_count(record) > 1
                || !pending.writes.is_empty()
                || pending.overflow.is_some()
        });
    }

    pub fn dormant(&self, provider: &Provider, blocked: bool) -> Value {
        let phase = if blocked { "unconfirmed" } else { "dormant" };
        let mut health = json!({"phase":phase,"status":phase});
        if let Some(record) = self.0.get(&provider.into()) {
            let mut pending = record.lock().unwrap();
            pending.prune(Instant::now());
            health["unknownWrites"] = json!(pending.writes.len());
            health["moreUnknown"] = json!(pending.overflow.is_some());
        }
        health
    }
}

#[derive(Default)]
struct Errors {
    lines: VecDeque<(Instant, &'static str)>,
}
impl Errors {
    fn category(raw: &[u8]) -> &'static str {
        // Only fixed labels cross the boundary. Do not retain excerpts,
        // paths, terminal escapes, exception text, tokens or request bodies.
        let text = String::from_utf8_lossy(raw);
        for (pattern, label) in [
            ("MODULE_NOT_FOUND", "运行时模块缺失"),
            ("ENOENT", "文件缺失"),
            ("EACCES", "无法访问文件"),
            ("SyntaxError", "脚本语法错误"),
            ("panicked", "服务异常退出"),
            ("Unsupported", "运行时不支持"),
        ] {
            if text.contains(pattern) {
                return label;
            }
        }
        "服务输出了诊断信息"
    }
    fn record(&mut self, raw: &[u8], now: Instant) {
        let label = Self::category(raw);
        if let Some((at, last)) = self.lines.back_mut()
            && *last == label
        {
            *at = now;
            return;
        }
        if self.lines.len() >= 8 {
            self.lines.pop_front();
        }
        self.lines.push_back((now, label));
    }
    fn view(&mut self, now: Instant) -> Vec<&'static str> {
        self.lines
            .retain(|(at, _)| now.duration_since(*at) < DIAGNOSTIC_TTL);
        self.lines.iter().map(|(_, label)| *label).collect()
    }
}

#[derive(Clone, Default)]
pub(super) struct Diagnostics(Arc<Mutex<Errors>>);
impl Diagnostics {
    pub fn drain(&self, mut stream: impl Read) {
        let mut buf = [0u8; 8192];
        let mut line = Vec::with_capacity(256);
        loop {
            let count = match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            for part in buf[..count].split_inclusive(|ch| *ch == b'\n') {
                line.extend_from_slice(&part[..part.len().min(256 - line.len())]);
                if part.last() == Some(&b'\n') {
                    self.0.lock().unwrap().record(&line, Instant::now());
                    line.clear();
                }
            }
        }
        if !line.is_empty() {
            self.0.lock().unwrap().record(&line, Instant::now());
        }
    }
}

pub(super) struct Monitor {
    pub registration: std::sync::OnceLock<Result<rmt_service_contract::Registration, String>>,
    pub instance: String,
    pub activation: Activation,
    pub unconfirmed: AtomicBool,
    pulse: Mutex<Pulse>,
    pub(super) diagnostics: Diagnostics,
    outstanding: Arc<Mutex<Outstanding>>,
}

impl Monitor {
    fn new(activation: &Activation, outstanding: Arc<Mutex<Outstanding>>) -> Self {
        Self {
            registration: Default::default(),
            instance: rmt_workbench::storage::unique(),
            activation: activation.clone(),
            unconfirmed: AtomicBool::new(false),
            pulse: Mutex::default(),
            diagnostics: Diagnostics::default(),
            outstanding,
        }
    }
    pub fn rejection(&self) -> Option<&str> {
        self.registration.get()?.as_ref().err().map(String::as_str)
    }
    pub fn registered(&self) -> Option<&rmt_service_contract::Registration> {
        self.registration.get()?.as_ref().ok()
    }
    pub fn failed(&self, reason: &'static str) {
        self.pulse.lock().unwrap().failure.get_or_insert(reason);
    }
    pub fn responded(&self) {
        self.pulse.lock().unwrap().responded(Instant::now());
    }
    pub fn timeout(&self, kind: &'static str) {
        self.pulse.lock().unwrap().timeout(kind, Instant::now());
    }
    pub fn due(&self) -> Option<u64> {
        let pulse = self.pulse.lock().unwrap();
        pulse
            .probe_after
            .filter(|t| Instant::now() >= *t)
            .map(|_| pulse.sequence)
    }
    pub fn missed(&self, seq: u64) {
        self.pulse.lock().unwrap().missed(seq, Instant::now());
    }
    pub fn frozen(&self) -> bool {
        self.pulse.lock().unwrap().missed >= 2
    }
    pub fn uncertain(&self, id: Option<String>) {
        self.outstanding.lock().unwrap().unknown(id, Instant::now());
    }
    pub fn resolved(&self, id: &str) {
        self.outstanding
            .lock()
            .unwrap()
            .writes
            .retain(|(key, _)| key.as_deref() != Some(id));
    }
    pub fn view(&self, phase: &str, pending: usize, runs: usize) -> Value {
        let now = Instant::now();
        let pulse = self.pulse.lock().unwrap();
        let mut writes = self.outstanding.lock().unwrap();
        writes.prune(now);
        let phase = if self.unconfirmed.load(Ordering::Acquire) {
            "unconfirmed"
        } else {
            phase
        };
        let status = match phase {
            "online" if pulse.missed >= 2 => "unresponsive",
            "online" if pulse.probe_after.is_some() => "checking",
            "online" if pending + runs > 0 => "busy",
            "online" => "available",
            other => other,
        };
        let age = |t| now.saturating_duration_since(t).as_millis() as u64;
        json!({"instance":self.instance,"phase":phase,"status":status,"calls":pending,"runs":runs,
            "lastResponseMs":pulse.last.map(age),"missedProbes":pulse.missed,"reason":pulse.failure,
            "lastTimeout":pulse.timeout.map(|(kind,t)|json!({"kind":kind,"ageMs":age(t)})),
            "unknownWrites":writes.writes.len(),"moreUnknown":writes.overflow.is_some(),
            "diagnostics":self.diagnostics.0.lock().unwrap().view(now)})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_timeout_or_a_stale_probe_cannot_freeze_a_responsive_instance() {
        let mut pulse = Pulse::default();
        let now = Instant::now();
        pulse.timeout("response", now);
        assert_eq!(pulse.missed, 0);
        pulse.missed(0, now);
        pulse.responded(now);
        pulse.missed(0, now);
        assert!(pulse.probe_after.is_none());
        pulse.timeout("response", now);
        pulse.missed(1, now);
        pulse.missed(1, now);
        assert_eq!(pulse.missed, 2);
        assert_eq!(pulse.probe_after, Some(now + RETRY_PROBE));
        pulse.responded(now);
        assert_eq!(pulse.missed, 0);
    }
    #[test]
    fn stderr_is_bounded_redacted_and_short_lived() {
        let health = Monitor::new(&Activation::sample("test", "a"), Default::default());
        let input = "secret-ticket\nSyntaxError: request body\n".repeat(10000)
            + "&key=".repeat(100000).as_str();
        health.diagnostics.drain(input.as_bytes());
        let view = health.view("terminated", 0, 0);
        assert!(!view.to_string().contains("secret"));
        assert!(!view.to_string().contains("key="));
        assert!(!view.to_string().contains("request body"));
        assert_eq!(view["diagnostics"].as_array().unwrap().len(), 8);
        assert!(
            health
                .diagnostics
                .0
                .lock()
                .unwrap()
                .view(Instant::now() + DIAGNOSTIC_TTL)
                .is_empty()
        );
    }
    #[test]
    fn pending_evidence_survives_only_reconnects_to_the_same_provider() {
        let source = |stamp: &str, version: u64| {
            Provider::from_spec(
                Activation::sample("test", stamp),
                Path::new("package"),
                None,
                &json!({"provides":{"sample":version},"contract":{}}),
            )
            .unwrap()
        };
        let mut outcomes = Outcomes::default();
        let health = outcomes.connect(&source("a", 1));
        for n in 0..150 {
            health.uncertain(Some(n.to_string()));
        }
        health.uncertain(Some("149".into()));
        let next = outcomes.connect(&source("a", 1));
        assert_ne!(next.instance, health.instance);
        assert_ne!(next.activation, health.activation);
        assert_eq!(next.view("online", 0, 0)["unknownWrites"], 128);
        next.resolved("149");
        assert_eq!(next.view("online", 0, 0)["unknownWrites"], 127);
        assert_eq!(
            outcomes.connect(&source("b", 1)).view("online", 0, 0)["unknownWrites"],
            0
        );
        assert_eq!(
            outcomes.connect(&source("a", 2)).view("online", 0, 0)["unknownWrites"],
            0
        );
        drop((health, next));
        outcomes.prune(Instant::now());
        assert_eq!(outcomes.0.len(), 1);
        let dormant = outcomes.dormant(&source("a", 1), true);
        assert_eq!(dormant["phase"], "unconfirmed");
        assert_eq!(dormant["unknownWrites"], 127);
        assert!(dormant.get("instance").is_none());
        outcomes.prune(Instant::now() + OUTCOME_TTL);
        assert!(outcomes.0.is_empty());
    }
}
