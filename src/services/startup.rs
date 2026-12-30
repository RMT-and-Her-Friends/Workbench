//! A consumer never suppresses background work. An explicit workspace gets a
//! bounded opportunity to initialize the matching revision; only a successful
//! operation acknowledges it. Do not replay startup on WebView reload or crash.
use super::*;
const GRACE: Duration = Duration::from_secs(12);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Initializer {
    name: String,
    stamp: String,
    operation: String,
}

impl Initializer {
    pub(super) fn for_provider(catalog: &Catalog, provider: &Provider) -> Option<Self> {
        let mut owners = catalog
            .plugins
            .iter()
            .filter(|p| p.enabled && p.bound_to(provider))
            .filter_map(|p| {
                let manifest = &p.frontend.as_ref()?["manifest"];
                Self::from_manifest(&p.name, &p.stamp, manifest, provider)
            });
        let owner = owners.next()?;
        owners.next().is_none().then_some(owner)
    }
    pub(crate) fn from_manifest(
        name: &str,
        stamp: &str,
        manifest: &Value,
        p: &Provider,
    ) -> Option<Self> {
        let service = &p.id;
        let access = Access::new(manifest, p, None);
        let operation = p.contract["initializer"].as_str()?;
        if !p.background
            || manifest["layout"] != true
            || manifest["requiresServices"][service] != p.version
            || manifest["initializesServices"][service] != operation
            || access.authorize(operation).is_err()
            || access.required().is_err()
        {
            return None;
        }
        Some(Self {
            name: name.into(),
            stamp: stamp.into(),
            operation: operation.into(),
        })
    }
    pub(super) fn matches(&self, name: &str, stamp: &str, op: &str) -> bool {
        self.name == name && self.stamp == stamp && self.operation == op
    }
}

// A completion belongs to one worker generation. Late receipts can only
// update their own Arc. Only the host can certify a pre-dispatch failure.
#[derive(Default)]
pub(super) struct Attempt {
    sent: AtomicBool,
    pub confirmed: AtomicBool,
    not_dispatched: AtomicBool,
    failed: AtomicBool,
}

impl Attempt {
    pub fn dispatched(&self) {
        self.sent.store(true, Ordering::Release);
    }

    pub fn complete(&self, message: &Value) {
        if let Some(error) = message.get("error") {
            if error["code"] == "notDispatched" {
                self.not_dispatched.store(true, Ordering::Release);
            } else {
                self.failed.store(true, Ordering::Release);
            }
        } else if message.get("value").is_some() {
            self.confirmed.store(true, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Start,
    Resume,
    Manual,
}

pub(super) struct Background {
    pub activation: Activation,
    deadline: Instant,
    initiated: bool,
    retry_after: Instant,
    failures: u32,
    mode: Mode,
    pub attempt: Arc<Attempt>,
}

impl Background {
    pub fn new(activation: &Activation, now: Instant) -> Self {
        Self {
            activation: activation.clone(),
            deadline: now + GRACE,
            initiated: false,
            retry_after: now,
            failures: 0,
            mode: Mode::Start,
            attempt: Arc::default(),
        }
    }

    pub fn status(&self) -> &'static str {
        if self.mode == Mode::Manual {
            "manual"
        } else if self.attempt.confirmed.load(Ordering::Acquire) {
            "ready"
        } else if self.attempt.failed.load(Ordering::Acquire) {
            "failed"
        } else if !self.initiated && self.failures != 0 {
            "retry"
        } else if self.mode == Mode::Resume {
            "resuming"
        } else if self.initiated {
            "starting"
        } else {
            "waiting"
        }
    }

    pub fn method(&self) -> &'static str {
        if self.mode == Mode::Resume {
            "runtime.resume"
        } else {
            "runtime.background"
        }
    }

    // An explicit restart may reconnect an existing runtime, never invoke
    // the first-start hook or reuse an earlier attempt's completion flag.
    pub fn reconnect(&mut self, resumable: bool) -> Option<Arc<Attempt>> {
        self.mode = if resumable {
            Mode::Resume
        } else {
            Mode::Manual
        };
        self.initiated = true;
        self.attempt = Arc::default();
        resumable.then(|| self.attempt.clone())
    }
    pub fn accepts_calls(&self) -> bool {
        // A replacement must process its recovery hook before normal calls.
        self.mode != Mode::Resume || self.attempt.confirmed.load(Ordering::Acquire)
    }

    pub fn launch(&mut self, waiting_for_workspace: bool, now: Instant) -> bool {
        if self.attempt.not_dispatched.swap(false, Ordering::AcqRel) {
            self.rejected(now);
        }
        if self.mode == Mode::Manual
            || self.initiated
            || now < self.retry_after
            || self.attempt.confirmed.load(Ordering::Acquire)
            || (self.mode == Mode::Start && waiting_for_workspace && now < self.deadline)
        {
            return false;
        }
        self.initiated = true;
        true
    }

    pub fn rejected(&mut self, now: Instant) {
        self.initiated = false;
        self.failures = (self.failures + 1).min(6);
        self.retry_after = now + Duration::from_secs((1 << self.failures).min(60));
    }

    // Never send runtime.background to a replacement after a possible
    // dispatch, including a workspace initializer with a lost receipt.
    pub fn disconnected(&mut self, resumable: bool, now: Instant) {
        if self.attempt.sent.load(Ordering::Acquire) || self.mode != Mode::Start {
            self.mode = if resumable {
                Mode::Resume
            } else {
                Mode::Manual
            };
        }
        self.attempt = Arc::default();
        self.rejected(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consumers_and_wrong_versions_do_not_claim_startup() {
        let p = Provider::from_spec(
            Activation::sample("calculator", "s"),
            Path::new("service"),
            None,
            &json!({"provides":{"calc":1},"background":true,"contract":{"initializer":"ready",
                    "requires":["calc.read"],"operations":{"ready":{"requires":["calc.start"]}}}}),
        )
        .unwrap();
        let manifest = json!({"requiresServices":{"calc":1},"layout":true});
        assert!(Initializer::from_manifest("widget", "v", &manifest, &p).is_none());
        let mut editor = json!({"requiresServices":{"calc":2},"layout":true,"initializesServices":{"calc":"ready"},
            "servicePermissions":{"calc":["calc.start"]}});
        assert!(Initializer::from_manifest("editor", "v", &editor, &p).is_none());
        editor["requiresServices"]["calc"] = json!(1);
        editor["servicePermissions"]["calc"] = json!(["calc.read"]);
        assert!(Initializer::from_manifest("editor", "v", &editor, &p).is_none());
        editor["servicePermissions"]["calc"] = json!(["calc.start"]);
        editor["initializesServices"]["calc"] = json!("open");
        assert!(Initializer::from_manifest("editor", "v", &editor, &p).is_none());
        editor["initializesServices"]["calc"] = json!("ready");
        editor["requiredOperations"] = json!({"calc":["ready", "missing"]});
        assert!(Initializer::from_manifest("editor", "v", &editor, &p).is_none());
        editor["requiredOperations"] = json!({"calc":["ready"]});
        let candidate = Initializer::from_manifest("editor", "v", &editor, &p).unwrap();
        assert!(!candidate.matches("editor", "old", "ready"));
        assert!(!candidate.matches("editor", "v", "open"));
        assert!(candidate.matches("editor", "v", "ready"));
    }
    #[test]
    fn a_full_queue_can_retry_after_backoff_but_a_late_ack_wins() {
        let now = Instant::now();
        let mut state = Background::new(&Activation::sample("test", "a"), now);
        assert!(state.launch(false, now));
        state.rejected(now);
        assert!(!state.launch(false, now));
        assert!(state.launch(false, now + Duration::from_secs(2)));
        state.rejected(now + Duration::from_secs(2));
        state.attempt.confirmed.store(true, Ordering::Release);
        assert!(!state.launch(false, now + GRACE));
    }
    #[test]
    fn only_acknowledged_startup_suppresses_fallback_and_no_case_replays() {
        let now = Instant::now();
        let mut state = Background::new(&Activation::sample("test", "a"), now);
        assert!(!state.launch(true, now));
        assert!(state.launch(true, now + GRACE));
        assert!(!state.launch(false, now + GRACE));
        let mut state = Background::new(&Activation::sample("test", "b"), now);
        assert!(state.launch(false, now));
        assert!(!state.launch(false, now));
        let mut state = Background::new(&Activation::sample("test", "c"), now);
        state.attempt.confirmed.store(true, Ordering::Release);
        assert!(!state.launch(true, now + GRACE));
        assert!(!state.launch(false, now + GRACE));
    }

    #[test]
    fn recovery_is_separate_from_startup_and_old_receipts_have_no_authority() {
        let now = Instant::now();
        let mut state = Background::new(&Activation::sample("test", "a"), now);
        assert!(state.launch(false, now));
        state
            .attempt
            .complete(&json!({"error":{"code":"notDispatched"}}));
        assert!(!state.launch(false, now));
        assert_eq!(state.status(), "retry");
        assert!(state.launch(false, now + Duration::from_secs(2)));
        assert_eq!(state.method(), "runtime.background");
        state.attempt.dispatched();
        let old = state.attempt.clone();
        old.complete(&json!({"error":{"code":"hostTimeout"}}));
        assert!(!state.launch(false, now + GRACE));
        assert_eq!(state.status(), "failed");
        state.disconnected(true, now + GRACE);
        old.complete(&json!({"value":true}));
        assert!(!state.accepts_calls());
        assert!(state.launch(true, now + GRACE + GRACE));
        assert_eq!(state.method(), "runtime.resume");
        state.attempt.dispatched();
        state.attempt.complete(&json!({"value":null}));
        assert!(state.accepts_calls());
        assert_eq!(state.status(), "ready");
        state.disconnected(false, now + GRACE + GRACE);
        assert_eq!(state.status(), "manual");
        assert!(!state.launch(false, now + Duration::from_secs(300)));
    }

    #[test]
    fn failed_handshake_is_retryable_but_a_dispatched_editor_initializer_is_not() {
        let now = Instant::now();
        let mut state = Background::new(&Activation::sample("test", "b"), now);
        assert!(state.launch(false, now));
        state.disconnected(false, now);
        assert!(!state.launch(false, now));
        assert!(state.launch(false, now + GRACE));
        assert_eq!(state.method(), "runtime.background");
        let mut state = Background::new(&Activation::sample("test", "c"), now);
        state.attempt.dispatched();
        state.disconnected(true, now);
        assert!(state.launch(true, now + Duration::from_secs(2)));
        assert_eq!(state.method(), "runtime.resume");
    }
}
