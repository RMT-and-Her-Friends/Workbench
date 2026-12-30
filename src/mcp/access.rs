//! A live decision binds the provider, definition and policy observed at
//! selection. Invocation and delivery both consult the same decision.
use super::*;
use std::sync::Weak;

pub(crate) struct ActionGrant {
    pub(super) registry: Arc<Registry>,
    pub(super) server: Weak<Server>,
    pub(super) source: Source,
    pub(super) binding: Value,
    pub(super) connection: Option<u64>,
    pub(super) revision: Arc<AtomicU64>,
    pub(super) upstream: Option<Delegator>,
}

impl ActionGrant {
    pub(super) fn check(&self, server: &Arc<Server>) -> Result<(Source, u64), CallError> {
        let active = self.registry.active.lock().unwrap();
        let current =
            active
                .rules
                .access(&self.source, &server.plugin, &server.stamp, &self.binding);
        if !active.chain_active(&self.source, self.upstream.as_ref())
            || !active.current(server, &self.binding, self.connection)
            || current.blocked
            || current.revision != self.revision.load(Ordering::Acquire)
        {
            return Err(CallError::Changed);
        }
        Ok((self.source.clone(), current.revision))
    }
    pub(crate) fn current(&self) -> bool {
        self.server
            .upgrade()
            .is_some_and(|server| self.check(&server).is_ok())
    }
}
