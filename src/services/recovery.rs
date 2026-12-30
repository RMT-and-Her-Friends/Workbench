//! A cancellable reservation on all connections sharing an exact process.
//! Losing the page drops its reservation. Once confirmed, the supervisor
//! owns shutdown and the next connection cannot inherit in-flight calls.
use super::*;
use worker::{IdleProbe, Impact};

const STALE: &str = "服务连接或恢复请求已变化，请刷新服务状态。";
const BUSY: &str = "服务仍在处理任务，请先正常结束相关操作。";
const EXPIRED: &str = "恢复确认已过期，请重新检查服务。";

// The replaceable page only carries a ticket. A weak reference lets the
// native prompt read the host's exact review without prolonging a reservation.
#[derive(Clone, Default)]
pub(crate) struct Reviews(Arc<Mutex<HashMap<String, std::sync::Weak<Reviewed>>>>);

struct Reviewed {
    epoch: String,
    service: String,
    activation: Activation,
    instance: String,
    until: Instant,
    impact: Impact,
    wait: Option<String>,
}

impl Reviewed {
    fn bound(&self, req: &Request) -> bool {
        let p = &req.params;
        let purpose = match self.wait.as_deref() {
            None => req.method == "services.recover" && p.get("waitId").is_none(),
            Some(id) => {
                req.method == "services.drain"
                    && p["waitId"] == id
                    && p["name"] == self.activation.name
                    && p["activationId"] == self.activation.id()
            }
        };
        purpose
            && p.get("caller").is_none()
            && self.epoch == req.epoch
            && p["service"] == self.service
            && p["stamp"] == self.activation.stamp
            && p["instance"] == self.instance
            && Instant::now() < self.until
    }
}

pub(super) struct Termination {
    ticket: String,
    review: Arc<Reviewed>,
}
impl Termination {
    pub(super) fn bound(&self, req: &Request) -> bool {
        req.params["ticket"] == self.ticket && self.review.bound(req)
    }
    pub(super) fn describe(&self) -> Value {
        json!({"ticket":self.ticket,"affected":self.review.impact.describe()})
    }
    pub(super) fn stop(&self, worker: &Worker) -> bool {
        worker.instance() == self.review.instance
            && worker.provider().activation == self.review.activation
            && worker.stop_reviewed(&self.review.impact)
    }
}

impl Reviews {
    pub(super) fn termination(
        &self,
        request: &Request,
        worker: &Worker,
        wait: &str,
    ) -> Result<Termination, String> {
        let ticket = rmt_workbench::token().map_err(|_| STALE)?;
        let review = Arc::new(Reviewed {
            epoch: request.epoch.clone(),
            service: worker.provider().id.clone(),
            activation: worker.provider().activation.clone(),
            instance: worker.instance().into(),
            until: Instant::now() + Duration::from_secs(90),
            impact: worker.impact().ok_or(STALE)?,
            wait: Some(wait.to_owned()),
        });
        self.publish(&ticket, &review);
        Ok(Termination { ticket, review })
    }
    fn publish(&self, ticket: &str, review: &Arc<Reviewed>) {
        let mut current = self.0.lock().unwrap();
        current.retain(|_, entry| entry.strong_count() != 0);
        current.insert(ticket.into(), Arc::downgrade(review));
    }

    pub(crate) fn lookup(&self, req: &Request) -> Option<Value> {
        let p = &req.params;
        let r = self
            .0
            .lock()
            .unwrap()
            .get(p["ticket"].as_str()?)?
            .upgrade()?;
        if p["action"] != "confirm" || !r.bound(req) {
            return None;
        }
        Some(
            json!({"plugin":r.activation.name,"stamp":r.activation.stamp,"instance":r.instance,
            "service":r.service,"terminate":r.wait.is_some(),"force":r.impact.forced(),"affected":r.impact.describe()}),
        )
    }
}

enum Step {
    Checking {
        request: Request,
        probes: Vec<IdleProbe>,
        until: Instant,
    },
    Ready {
        _reservations: Vec<IdleProbe>,
        review: Arc<Reviewed>,
    },
    Draining,
    Connecting {
        until: Instant,
    },
    Manual,
}
pub(super) struct Case {
    pub activation: Activation,
    instance: String,
    members: Vec<Slot>,
    epoch: String,
    ticket: String,
    step: Step,
}
impl Case {
    pub fn status(&self) -> &'static str {
        match self.step {
            Step::Checking { .. } => "checking",
            Step::Ready { .. } => "awaitingConfirmation",
            Step::Draining => "draining",
            Step::Connecting { .. } => "recovering",
            Step::Manual => "manual",
        }
    }
    pub fn blocks_change(&self, name: Option<&str>) -> bool {
        !matches!(self.step, Step::Manual) && name.is_none_or(|n| n == self.activation.name)
    }
    // Keep checking a stalled connection during review. If it revives, the
    // previous request to force a stop is invalid, even with a valid ticket.
    pub fn needs_heartbeat(&self) -> bool {
        match &self.step {
            Step::Ready { review, .. } => review.impact.forced(),
            Step::Manual => true,
            _ => false,
        }
    }
    pub fn covers(&self, slot: &Slot) -> bool {
        self.members.contains(slot)
    }
    pub fn probing(&self) -> bool {
        matches!(self.step, Step::Checking { .. })
    }
    fn bound(&self, req: &Request) -> bool {
        self.epoch == req.epoch
            && req.params["instance"] == self.instance
            && req.params["stamp"] == self.activation.stamp
            && req.params["ticket"] == self.ticket
    }
}

impl Hub {
    pub fn recovery(&mut self, request: Request) {
        let reply = |result: Result<Option<Value>, String>, output: &Output| match result {
            Ok(None) => (),
            Ok(Some(value)) => {
                output.packet(json!({"epoch":request.epoch,"id":request.id,"value":value}))
            }
            Err(detail) => output.reject(&request, detail),
        };
        reply(self.recovery_action(&request), &self.output);
    }
    fn recovery_action(&mut self, request: &Request) -> Result<Option<Value>, String> {
        if request.params.get("caller").is_some() || *self.epoch.lock().unwrap() != request.epoch {
            return Err(STALE.into());
        }
        let p = &request.params;
        let id = p["service"].as_str().ok_or(STALE)?;
        let provider = self
            .directory
            .snapshot()
            .installed_service(id, p["stamp"].as_str().ok_or(STALE)?)
            .ok_or(STALE)?;
        let id = &provider.slot();
        let action = p["action"].as_str().ok_or(STALE)?;
        match action {
            "prepare" => {
                let worker = self
                    .workers
                    .get(id)
                    .filter(|w| {
                        w.online()
                            && p["instance"] == w.instance()
                            && w.provider().same_endpoint(&provider)
                    })
                    .ok_or(STALE)?;
                if self.retiring.contains_key(&provider.activation.name)
                    || self.drains.contains_key(&provider.activation.name)
                    || self
                        .check
                        .as_ref()
                        .is_some_and(|check| check.blocks(&provider.activation.name))
                    || self
                        .recoveries
                        .values()
                        .any(|case| case.covers(id) && !matches!(case.step, Step::Manual))
                {
                    return Err("服务已有变更或恢复请求。".into());
                }
                let instance = worker.instance().to_owned();
                let members = worker.members();
                let mut probes = vec![];
                for key in &members {
                    let member = self.workers.get_mut(key).ok_or(STALE)?;
                    if member.rejected() {
                        continue;
                    }
                    if !member.online() {
                        return Err(STALE.into());
                    }
                    match member.prepare() {
                        Ok(probe) => probes.push(probe),
                        Err(_) if member.frozen() => (),
                        Err(detail) => return Err(detail),
                    }
                }
                self.recoveries.retain(|_, case| !case.covers(id));
                self.recoveries.insert(
                    id.clone(),
                    Case {
                        activation: provider.activation,
                        instance,
                        members,
                        epoch: request.epoch.clone(),
                        ticket: rmt_workbench::token().map_err(|_| STALE)?,
                        step: Step::Checking {
                            request: request.clone(),
                            probes,
                            until: Instant::now() + Duration::from_millis(1300),
                        },
                    },
                );
                return Ok(None);
            }
            "cancel" | "confirm" => {
                let case = self
                    .recoveries
                    .get_mut(id)
                    .filter(|case| case.activation == provider.activation && case.bound(request))
                    .ok_or(STALE)?;
                let Step::Ready { review, .. } = &case.step else {
                    return Err(STALE.into());
                };
                if action == "cancel" {
                    self.recoveries.remove(id);
                    return Ok(Some(json!({"state":"cancelled"})));
                }
                // Keep all reservations until dispatch has been fenced.
                let stopped = Instant::now() < review.until
                    && self.workers.get(id).is_some_and(|w| {
                        w.online()
                            && w.instance() == case.instance
                            && w.provider().activation == case.activation
                            && w.stop_reviewed(&review.impact)
                    });
                if !stopped {
                    self.recoveries.remove(id);
                    return Err(EXPIRED.into());
                }
                case.step = Step::Draining;
            }
            "retry" => {
                let case = self
                    .recoveries
                    .values_mut()
                    .find(|case| {
                        case.covers(id)
                            && matches!(case.step, Step::Manual)
                            && case.activation == provider.activation
                    })
                    .ok_or(STALE)?;
                if case
                    .members
                    .iter()
                    .any(|key| self.workers.contains_key(key))
                    || !self
                        .monitors
                        .get(id)
                        .is_some_and(|m| p["instance"] == m.instance)
                {
                    return Err(STALE.into());
                }
                case.step = Step::Draining;
            }
            _ => return Err("未知服务恢复操作。".into()),
        }
        Ok(Some(json!({"state":"recovering"})))
    }

    fn reconnect(&mut self, provider: Provider) -> Result<(), String> {
        if let Some(reason) = provider.startup_issue(&self.directory.snapshot(), &self.tools) {
            return Err(reason);
        }
        let attempt = self
            .background
            .get_mut(&provider.slot())
            .filter(|b| b.activation == provider.activation)
            .and_then(|b| b.reconnect(provider.contract["resume"] == true));
        let worker = self.worker(provider)?;
        if let Some(attempt) = attempt {
            worker.issue(
                "runtime.resume",
                Value::Null,
                None,
                Destination::Background(attempt, worker.provider().activation.admission()?),
                Instant::now() + Duration::from_secs(30),
            )?;
        }
        Ok(())
    }

    pub(super) fn poll_recovery(&mut self) {
        if self.recoveries.is_empty() {
            return;
        }
        let now = Instant::now();
        let epoch = self.epoch.lock().unwrap().clone();
        for (id, mut case) in std::mem::take(&mut self.recoveries) {
            let Some(provider) = self
                .directory
                .snapshot()
                .installed_service(&id.service, &case.activation.stamp)
                .filter(|p| p.activation == case.activation)
            else {
                if let Step::Checking { request, .. } = &case.step {
                    self.output.reject(request, STALE.into());
                }
                continue;
            };
            let worker = self.workers.get(&id);
            match &mut case.step {
                Step::Checking {
                    request,
                    probes,
                    until,
                } => {
                    let Some(worker) = worker.filter(|w| {
                        w.online() && w.instance() == case.instance && case.epoch == epoch
                    }) else {
                        self.output.reject(request, STALE.into());
                        continue;
                    };
                    let mut idle = true;
                    let mut waiting = false;
                    for probe in probes.iter_mut() {
                        match probe.poll() {
                            Some(true) => (),
                            Some(false) => idle = false,
                            None => {
                                waiting = true;
                                idle = false;
                            }
                        }
                    }
                    if !waiting || now >= *until {
                        let Some(impact) = worker.impact() else {
                            self.output.reject(request, STALE.into());
                            continue;
                        };
                        if !impact.forced() && (!idle || !impact.idle()) {
                            self.output.reject(request, BUSY.into());
                            continue;
                        }
                        let review = Arc::new(Reviewed {
                            wait: None,
                            epoch: case.epoch.clone(),
                            service: id.service.clone(),
                            activation: case.activation.clone(),
                            instance: case.instance.clone(),
                            until: now + Duration::from_secs(90),
                            impact,
                        });
                        self.recovery_reviews.publish(&case.ticket, &review);
                        self.output
                            .packet(json!({"epoch":request.epoch,"id":request.id,
                            "value":{"ticket":case.ticket,"force":review.impact.forced(),
                            "health":worker.diagnostics(false),"affected":review.impact.describe()}}));
                        case.step = Step::Ready {
                            _reservations: std::mem::take(probes),
                            review,
                        };
                    }
                }
                Step::Ready { review, .. } => {
                    if now >= review.until
                        || case.epoch != epoch
                        || !worker.is_some_and(|w| w.online() && w.instance() == case.instance)
                    {
                        continue;
                    }
                }
                Step::Draining => {
                    if case
                        .members
                        .iter()
                        .all(|key| !self.workers.contains_key(key))
                    {
                        case.step = if self.reconnect(provider).is_ok() {
                            Step::Connecting {
                                until: now + Duration::from_secs(36),
                            }
                        } else {
                            Step::Manual
                        };
                    }
                }
                Step::Connecting { until } => {
                    let background = self.background.get(&id);
                    let settled = case.members.iter().all(|key| {
                        self.workers
                            .get(key)
                            .is_some_and(|w| w.online() || w.rejected())
                    });
                    if settled && background.is_none_or(Background::accepts_calls) {
                        let available: Vec<_> = case
                            .members
                            .iter()
                            .filter(|key| self.workers.get(*key).is_some_and(Worker::online))
                            .map(|key| key.service.as_str())
                            .collect();
                        if let Some(first) = available.first() {
                            // A rejected member did not recover, even when it was
                            // the original point of entry for this request.
                            let service = if available.contains(&id.service.as_str()) {
                                id.service.as_str()
                            } else {
                                first
                            };
                            self.output.packet(json!({"epoch":epoch,"event":"services.recovered",
                                "data":{"service":service,"stamp":case.activation.stamp,"available":available}}));
                            continue;
                        }
                    }
                    if worker.is_none()
                        || now >= *until
                        || background.is_some_and(|b| b.status() == "failed")
                    {
                        case.step = Step::Manual;
                    }
                }
                Step::Manual => (),
            }
            self.recoveries.insert(id, case);
        }
    }
}
