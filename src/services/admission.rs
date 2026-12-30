//! Only the host can capture a service call. The inbox, native prompt,
//! owner probe and pipe writer must all preserve that same decision.
use super::*;
use std::sync::Weak;

/// The UI thread can inspect one publication and submit work, never
/// publish a directory or create grants on behalf of a plugin.
pub(crate) struct Gateway {
    directory: Weak<Directory>,
    tools: Weak<Registry>,
}

const CHANGED: &str = "服务或调用方已发生变化，请重新发现。";

impl Gateway {
    pub(crate) fn new(directory: &Arc<Directory>, tools: &Arc<Registry>) -> Self {
        Self {
            directory: Arc::downgrade(directory),
            tools: Arc::downgrade(tools),
        }
    }

    pub(crate) fn snapshot(&self) -> Option<Arc<Publication>> {
        Some(self.directory.upgrade()?.snapshot())
    }

    pub(crate) fn admit(&self, req: &mut Request) -> Result<(Admission, Value), String> {
        let admitted = tick();
        let catalog = self.snapshot().ok_or(CHANGED)?;
        let caller = catalog
            .caller(&req.params)
            .ok_or("调用方已停用或发生变化。")?;
        let provider = catalog
            .serving(caller, req.params["service"].as_str().ok_or("缺少服务名")?)
            .ok_or("找不到可用服务，请重新发现。")?;
        req.params["providerStamp"] = json!(provider.activation.stamp);
        req.params["providerActivation"] = json!(provider.activation.id());
        req.params["providerName"] = json!(provider.activation.name);
        req.params["admittedAt"] = json!(admitted);
        let mut admission = Admission::capture(&catalog, &provider, req)?;
        if crate::plugins::service::delegation::enabled(&provider.contract) {
            admission.reviewed = Some(delegation::Offer::prepare(
                &catalog,
                &self.tools.upgrade().ok_or(CHANGED)?,
                &provider,
                req,
            )?);
        }
        Ok((admission, provider.contract))
    }

    // Snapshot requests do not issue a service RPC but may inspect a real
    // process or start a build. Pin them before placing them on the queue.
    pub(crate) fn pin(&self, req: &mut Request) -> Result<(), String> {
        let catalog = self.snapshot().ok_or(CHANGED)?;
        let params = &mut req.params;
        let caller = catalog.caller(params).ok_or(CHANGED)?;
        params["callerActivation"] = json!(caller.id());
        if req.method == "services.list"
            && let Some(verify) = params.get_mut("verify")
        {
            let provider = catalog
                .serving(caller, verify["service"].as_str().ok_or(CHANGED)?)
                .filter(|p| {
                    verify["stamp"] == p.activation.stamp
                        && p.activation.matches_hint(verify.get("activationId"))
                })
                .ok_or(CHANGED)?;
            verify["activationId"] = json!(provider.activation.id());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct Admission {
    pub cancel: Arc<Cancellation>,
    pub reviewed: Option<Box<delegation::Offer>>,
    pub(super) binding: Binding,
}

/// Distinct from a durable provider choice. Even re-enabling exactly the
/// same two packages requires a new call and, when applicable, a new review.
#[derive(Debug)]
pub(super) struct Binding {
    pub caller: Activation,
    provider: Activation,
    generation: crate::plugins::AdmissionWindow,
    service: String,
    version: u64,
}

impl Binding {
    pub fn current(&self, catalog: &Publication, provider: &Provider, req: &Request) -> bool {
        provider.activation == self.provider
            && self.provider.accept(&self.generation, || {})
            && provider.id == self.service
            && provider.version == self.version
            && req.params["caller"] == self.caller.name
            && req.params["stamp"] == self.caller.stamp
            && catalog.bound(&self.caller, provider)
            && catalog.runtime_enabled(provider)
    }
}

impl Admission {
    fn capture(catalog: &Publication, provider: &Provider, req: &Request) -> Result<Self, String> {
        let p = &req.params;
        if p.get("expectedProvider")
            .is_some_and(|s| s != &provider.activation.stamp)
        {
            return Err("服务已更换，请重新发现。".into());
        }
        if !provider
            .activation
            .matches_hint(p.get("expectedActivation"))
        {
            return Err("服务启用标识已失效，请重新发现。".into());
        }
        if p["service"] != provider.id
            || p["version"] != provider.version
            || p["providerStamp"] != provider.activation.stamp
            || !catalog.runtime_enabled(provider)
        {
            return Err("服务已变化，请重新发现。".into());
        }
        let caller = catalog.caller(p).ok_or("调用方已停用或发生变化。")?.clone();
        Ok(Self {
            cancel: Default::default(),
            reviewed: None,
            binding: Binding {
                caller,
                provider: provider.activation.clone(),
                generation: provider.activation.admission()?,
                service: provider.id.clone(),
                version: provider.version,
            },
        })
    }

    #[cfg(test)]
    pub(crate) fn sample() -> Self {
        let provider = Activation::sample("provider", "source");
        Self {
            cancel: Default::default(),
            reviewed: None,
            binding: Binding {
                caller: Activation::sample("client", "caller"),
                generation: provider.admission().unwrap(),
                provider,
                service: "test".into(),
                version: 1,
            },
        }
    }
}

#[cfg(test)]
impl Hub {
    pub(crate) fn capture(&self, req: &Request) -> Admission {
        let catalog = self.directory.snapshot();
        let provider = catalog
            .service_for(&req.params, req.params["service"].as_str().unwrap())
            .unwrap();
        Admission::capture(&catalog, &provider, req).unwrap()
    }
    pub(crate) fn call(&mut self, req: &Request) {
        self.route(req, self.capture(req));
    }
}
