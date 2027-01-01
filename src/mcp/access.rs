//! A live decision binds the provider, definition and policy observed at
//! selection. Invocation and delivery both consult the same decision.
use super::*;
use std::sync::Weak;

/// A durable rule names an installation. An invocation, pending prompt or
/// session preview additionally belongs to one uninterrupted activation.
/// Keep this identity out of policy serialization and receipt ownership.
#[derive(Clone)]
pub(super) struct LiveSource {
    pub(super) policy: Source,
    activation: Option<Activation>,
}

impl LiveSource {
    pub(super) fn service(current: &ServiceProvider, domain: Domain) -> Self {
        Self {
            policy: current.tool_source(domain),
            activation: Some(current.activation.clone()),
        }
    }

    pub(super) fn view() -> Self {
        Self {
            policy: Source::view(),
            activation: None,
        }
    }

    pub(super) fn live_id(&self) -> String {
        let id = self.policy.id();
        match &self.activation {
            Some(active) => format!("{id}:{}", active.id()),
            None => id,
        }
    }

    pub(super) fn active(&self, catalog: &Publication, upstream: Option<&Delegator>) -> bool {
        let Some(provider) = &self.activation else {
            return self.policy.domain == Domain::View && upstream.is_none();
        };
        catalog.active(provider)
            && catalog.plugins.iter().any(|p| {
                self.policy.matches(&p.name, &p.stamp)
                    && p.services_ready()
                    && p.runtime
                        .as_ref()
                        .and_then(|runtime| {
                            plugins::service::Declaration::for_source(runtime, &self.policy)
                        })
                        .is_some_and(|entry| {
                            plugins::service::delegation::enabled(entry.contract())
                                == upstream.is_some()
                        })
                    && upstream.is_none_or(|origin| {
                        provider.id() == origin.service_activation
                            && catalog
                                .activation(&origin.caller, &origin.stamp)
                                .is_some_and(|client| client.id() == origin.caller_activation)
                    })
            })
    }
}

pub(crate) struct ActionGrant {
    pub(super) registry: Arc<Registry>,
    pub(super) server: Weak<Server>,
    pub(super) source: LiveSource,
    pub(super) binding: Value,
    pub(super) connection: Option<u64>,
    pub(super) revision: Arc<AtomicU64>,
    pub(super) upstream: Option<Delegator>,
    pub(super) consent: std::sync::OnceLock<String>,
}

impl ActionGrant {
    pub(super) fn check(&self, server: &Arc<Server>) -> Result<(LiveSource, u64), CallError> {
        self.check_locked(&self.registry.active.lock().unwrap(), server)
    }

    pub(super) fn check_locked(
        &self,
        active: &Inventory,
        server: &Arc<Server>,
    ) -> Result<(LiveSource, u64), CallError> {
        let current = active.rules.access(
            &self.source.policy,
            &server.plugin,
            &server.stamp,
            &self.binding,
        );
        if !self.source.active(&active.catalog, self.upstream.as_ref())
            || !active.current(server, &self.binding, self.connection)
            || self
                .consent
                .get()
                .is_some_and(|id| !active.consents.contains(id))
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
