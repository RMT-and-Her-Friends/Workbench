//! The two different tickets cannot be substituted for one another.
//! A disclosure is removed before the first outgoing call. A later adoption
//! uses a fresh ticket and has no ability to send data to the advisor.
use super::*;

const DISCLOSURE: Duration = Duration::from_secs(180);
struct Pending {
    draft: Draft,
    cancelled: Arc<AtomicBool>,
    ticket: String,
    at: Instant,
}
#[derive(Default)]
pub(super) struct Desk {
    waiting: BTreeMap<Key, Pending>,
    ready: BTreeMap<Key, Proposal>,
    expiring: bool,
}
impl Desk {
    pub(super) fn occupied(&self, key: &Key) -> bool {
        self.waiting.contains_key(key) || self.ready.contains_key(key)
    }

    pub(super) fn cancel(&mut self, key: &Key) {
        self.ready.remove(key);
        self.waiting.remove(key);
    }

    pub(super) fn sweep(&mut self) {
        self.waiting
            .retain(|_, p| p.at.elapsed() < DISCLOSURE && !p.cancelled.load(Ordering::Acquire));
        self.ready
            .retain(|_, p| p.at.elapsed() < LIFE && !p.cancelled.load(Ordering::Acquire));
    }
    pub(super) fn stage(
        shared: &Arc<Mutex<Self>>,
        key: Key,
        draft: Draft,
        cancelled: Arc<AtomicBool>,
    ) -> Result<String, String> {
        let mut desk = shared.lock().map_err(|_| STALE)?;
        desk.sweep();
        require(!cancelled.load(Ordering::Acquire), CANCELLED)?;
        require(!desk.occupied(&key), STALE)?;
        require(desk.waiting.len() < LIMIT, BUSY)?;
        let ticket = rmt_runtime::token().map_err(|_| BUSY)?;
        // Nothing may hold the user's screenshots indefinitely while the
        // service sleeps waiting for another command. One timer for all pages.
        if !desk.expiring {
            let weak = Arc::downgrade(shared);
            thread::Builder::new()
                .name("expire-disclosure".into())
                .spawn(move || {
                    while let Some(next) = Self::until_expiry(&weak) {
                        thread::sleep(next)
                    }
                })
                .map_err(|_| BUSY)?;
            desk.expiring = true;
        }
        desk.waiting.insert(
            key,
            Pending {
                draft,
                cancelled,
                ticket: ticket.clone(),
                at: Instant::now(),
            },
        );
        Ok(ticket)
    }
    fn until_expiry(weak: &Weak<Mutex<Self>>) -> Option<Duration> {
        let shared = weak.upgrade()?;
        let mut desk = shared.lock().ok()?;
        desk.sweep();
        let next = desk
            .waiting
            .values()
            .map(|p| DISCLOSURE.saturating_sub(p.at.elapsed()))
            .min();
        desk.expiring = next.is_some();
        next
    }
    pub(super) fn begin(&mut self, scope: &str, ticket: &str) -> Result<(Key, Draft), String> {
        self.sweep();
        let key = self
            .waiting
            .iter()
            .find(|((page, _), p)| page == scope && p.ticket == ticket)
            .map(|(k, _)| k.clone())
            .ok_or(STALE)?;
        let pending = self.waiting.remove(&key).ok_or(STALE)?;
        require(!pending.cancelled.load(Ordering::Acquire), CANCELLED)?;
        Ok((key, pending.draft))
    }
    pub(super) fn publish(&mut self, key: Key, proposal: Proposal) -> Result<(), String> {
        require(!proposal.cancelled.load(Ordering::Acquire), CANCELLED)?;
        self.sweep();
        require(!self.occupied(&key), STALE)?;
        if self.ready.len() >= LIMIT {
            let oldest = self
                .ready
                .iter()
                .min_by_key(|(_, p)| p.at)
                .map(|(k, _)| k.clone())
                .ok_or(BUSY)?;
            self.ready.remove(&oldest);
        }
        self.ready.insert(key, proposal);
        Ok(())
    }
    pub(super) fn take(&mut self, key: &Key, ticket: &str) -> Result<Proposal, String> {
        self.sweep();
        require(
            self.ready.get(key).is_some_and(|p| p.ticket == ticket),
            STALE,
        )?;
        self.ready.remove(key).ok_or_else(|| STALE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draft() -> Draft {
        Draft{advisor:Source::External("offer".into()),binding:Binding::None,
            review:Review::new(Purpose::Repair,json!({"scope":"window","error":"missing","methods":[{"type":"text"}],"candidates":[]}),vec![]).unwrap()}
    }
    #[test]
    fn pending_disclosure_is_single_use_page_scoped_and_separate_from_adoption() {
        let desk = Arc::new(Mutex::new(Desk::default()));
        let key = ("page".to_string(), "sample".to_string());
        let token = Desk::stage(&desk, key.clone(), draft(), Default::default()).unwrap();
        assert!(Desk::stage(&desk, key.clone(), draft(), Default::default()).is_err());
        {
            let mut state = desk.lock().unwrap();
            assert!(state.take(&key, &token).is_err());
            assert!(state.begin("other", &token).is_err());
            assert_eq!(state.begin("page", &token).unwrap().0, key);
            assert!(state.begin("page", &token).is_err());
        }
        let flag = Arc::new(AtomicBool::new(false));
        let token = Desk::stage(&desk, key.clone(), draft(), flag.clone()).unwrap();
        flag.store(true, Ordering::Release);
        assert!(desk.lock().unwrap().begin("page", &token).is_err());
        let token = Desk::stage(&desk, key.clone(), draft(), Default::default()).unwrap();
        desk.lock().unwrap().waiting.get_mut(&key).unwrap().at -= DISCLOSURE;
        assert!(desk.lock().unwrap().begin("page", &token).is_err());
        assert!(desk.lock().unwrap().waiting.is_empty());
    }
}
