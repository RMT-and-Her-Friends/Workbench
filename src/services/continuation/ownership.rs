//! A task's actor is a live activation and a fresh interaction. Even when
//! the same actor returns, requests from the previous tenure stay invalid.
//! Credentials belong to the producer. None enter this state or the ledger.
use super::*;

#[derive(Debug)]
pub(super) struct Holder {
    pub caller: Activation,
    pub interaction: Option<String>,
}

impl Holder {
    pub fn original(caller: &Activation, enabled: bool) -> Option<Arc<Self>> {
        let interaction = if enabled {
            Some(rmt_workbench::token().ok()?)
        } else {
            None
        };
        Some(Arc::new(Self {
            caller: caller.clone(),
            interaction,
        }))
    }

    fn identity(&self) -> Value {
        json!({"name":self.caller.name,"stamp":self.caller.stamp,"activationId":self.caller.id()})
    }
}

#[derive(Debug)]
pub(super) struct State {
    pub holder: Arc<Holder>,
    pub live: bool,
    pub calls: usize,
    pub transferring: bool,
}

impl State {
    pub fn new(caller: &Activation, enabled: bool) -> Option<Self> {
        Some(Self {
            holder: Holder::original(caller, enabled)?,
            live: true,
            calls: 0,
            transferring: false,
        })
    }

    pub fn available(&self, takeover: bool) -> bool {
        self.live && !self.transferring && (!takeover || self.calls == 0)
    }
}

#[derive(Debug)]
pub(super) struct Offer {
    pub target: Arc<Holder>,
    pub approved: bool,
    pub text: String,
    request: String,
    prior_active: bool,
}

fn fingerprint(req: &Request) -> String {
    crate::plugins::digest(&serde_json::to_vec(req).expect("JSON request"))
}

impl Offer {
    pub fn prepare(
        scope: &Continuation,
        caller: &Activation,
        provider: &Provider,
        req: &Request,
        catalog: &Publication,
        access: &Access<'_>,
    ) -> Result<Self, String> {
        let prior = &scope.holder;
        let prior_active = catalog.active(&prior.caller);
        let status = if prior_active {
            ""
        } else {
            "原工作区已断开。新启用的同名工作区不继承原资格。\n"
        };
        let origin = &scope.origin.0;
        if prior.interaction.is_none()
            || caller == &prior.caller
            || req.method != "services.call"
            || req.epoch.is_empty()
        {
            return Err(INVALID.into());
        }
        let contract = &provider.contract;
        let applies = |name: &&str| {
            matches!(
                task_role(&contract["operations"][*name]),
                Some(TaskRole::Continues{group,..}) if group==origin.group
            )
        };
        let operations = access
            .operations()
            .into_iter()
            .filter(applies)
            .collect::<Vec<_>>();
        if operations.is_empty() {
            return Err("当前工作区没有可接管的已授权方法。".into());
        }
        let method = req.params["operation"].as_str().ok_or(INVALID)?;
        let contract_id = contract["contractId"].as_str().ok_or(INVALID)?;
        let reference = match contract["publisher"].as_str() {
            Some(publisher) => format!("{publisher} / {contract_id}"),
            None => contract_id.to_owned(),
        };
        let text = format!(
            "允许接管这项任务的后续交互？\n任务名称　{:?}\n任务标识　{}\n原工作区　{}　{}\n{status}接管工作区　{}　{}\n服务插件　{}　{}\n服务　{} v{}\n契约　{}\n任务组　{}\n接管方法　{}\n可跟进的方法　{}\n服务确认后，原工作区将失去这项任务的交互资格。业务决定仍需单独处理，不转交其他任务、控制权限或工具授权。",
            origin.title,
            scope.task_id,
            prior.caller.name,
            prior.caller.stamp,
            caller.name,
            caller.stamp,
            provider.activation.name,
            provider.activation.stamp,
            provider.id,
            provider.version,
            reference,
            origin.group,
            method,
            operations.join("、")
        );
        if text.len() > 4096 {
            return Err("接管范围过大，无法完整确认。".into());
        }
        Ok(Self {
            target: Holder::original(caller, true).ok_or(INVALID)?,
            approved: false,
            text,
            request: fingerprint(req),
            prior_active,
        })
    }

    pub fn matches(&self, req: &Request) -> bool {
        self.approved && self.request == fingerprint(req)
    }

    pub fn frame(&self, prior: &Holder) -> Value {
        json!({"id":self.target.interaction,"from":prior.identity(),"to":self.target.identity()})
    }
}

impl Continuation {
    pub(in crate::services) fn same_participants(&self, catalog: &Publication) -> bool {
        self.offer
            .as_ref()
            .is_none_or(|offer| catalog.active(&self.holder.caller) == offer.prior_active)
    }
    pub(in crate::services) fn is_handover(&self) -> bool {
        self.offer.is_some()
    }
    pub(in crate::services) fn handover_text(&self) -> Option<&str> {
        self.offer.as_ref().map(|o| o.text.as_str())
    }
    pub(in crate::services) fn approve_handover(&mut self) {
        if let Some(offer) = &mut self.offer {
            offer.approved = true;
        }
    }
    pub(in crate::services) fn handover_frame(&self) -> Option<Value> {
        self.offer.as_ref().map(|o| o.frame(&self.holder))
    }

    // Hold the same right used by the writer until the flight is resolved,
    // cancelled, lost or timed out. Never call the provider under this lock.
    pub(in crate::services) fn dispatch(&self, commit: impl FnOnce() -> bool) -> bool {
        let mut state = self.origin.0.state.lock().unwrap();
        if !state.available(self.offer.is_some())
            || !Arc::ptr_eq(&self.holder, &state.holder)
            || self.dispatched.load(Ordering::Relaxed)
            || !commit()
        {
            return false;
        }
        state.calls += 1;
        state.transferring = self.offer.is_some();
        self.dispatched.store(true, Ordering::Relaxed);
        true
    }

    // An offer is side-effect free until this comparison succeeds. A failed
    // result, a lost request or another publication cannot install a holder.
    pub(in crate::services) fn accept(
        &self,
        catalog: &Publication,
        page: &worker::Page,
        until: Instant,
        accepted: Option<&str>,
    ) -> bool {
        let Some(offer) = &self.offer else {
            return false;
        };
        if !self.same_participants(catalog)
            || !offer.approved
            || !self.dispatched.load(Ordering::Relaxed)
            || accepted != offer.target.interaction.as_deref()
            || page.caller != offer.target.caller
        {
            return false;
        }
        let mut done = false;
        catalog.if_current(|| {
            let mut state = self.origin.0.state.lock().unwrap();
            if !state.live || !state.transferring || !Arc::ptr_eq(&state.holder, &self.holder) {
                return;
            }
            self.origin.0.provider.accept(&page.generation, || {
                if !page.cancel.cancelled() && Instant::now() < until {
                    state.holder = offer.target.clone();
                    done = true;
                }
            });
        });
        done
    }
}

impl Drop for Continuation {
    fn drop(&mut self) {
        if *self.dispatched.get_mut() {
            let mut state = self.origin.0.state.lock().unwrap();
            state.calls -= 1;
            if self.offer.is_some() {
                state.transferring = false;
            }
        }
    }
}
