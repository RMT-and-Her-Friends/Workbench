//! An explicit, cancellable reservation on one exact service connection.
//! Losing the page drops its reservation. Once confirmed, the supervisor
//! owns shutdown and the next connection cannot inherit in-flight calls.
use super::*;
use worker::IdleProbe;

const STALE: &str = "服务连接或恢复请求已变化，请刷新服务状态。";
const BUSY: &str = "服务仍在处理任务，请先正常结束相关操作。";
const EXPIRED: &str = "恢复确认已过期，请重新检查服务。";

enum Step {
    Checking {
        request: Request,
        probe: IdleProbe,
        until: Instant,
    },
    Ready {
        reservation: Option<IdleProbe>,
        until: Instant,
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
        matches!(
            self.step,
            Step::Ready {
                reservation: None,
                ..
            } | Step::Manual
        )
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
                    .get_mut(id)
                    .filter(|w| {
                        w.online()
                            && p["instance"] == w.instance()
                            && w.provider().same_endpoint(&provider)
                    })
                    .ok_or(STALE)?;
                if self.retiring.contains_key(&provider.activation.name)
                    || self
                        .check
                        .as_ref()
                        .is_some_and(|check| check.blocks(&provider.activation.name))
                    || self
                        .recoveries
                        .get(id)
                        .is_some_and(|case| !matches!(case.step, Step::Manual))
                {
                    return Err("服务已有变更或恢复请求。".into());
                }
                let probe = worker.prepare()?;
                self.recoveries.insert(
                    id.clone(),
                    Case {
                        activation: provider.activation,
                        instance: worker.instance().into(),
                        epoch: request.epoch.clone(),
                        ticket: rmt_workbench::token().map_err(|_| STALE)?,
                        step: Step::Checking {
                            request: request.clone(),
                            probe,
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
                let Step::Ready { reservation, until } = &case.step else {
                    return Err(STALE.into());
                };
                if action == "cancel" {
                    self.recoveries.remove(id);
                    return Ok(Some(json!({"state":"cancelled"})));
                }
                let force = reservation.is_none();
                let worker = self
                    .workers
                    .get(id)
                    .filter(|w| {
                        w.online()
                            && w.instance() == case.instance
                            && w.provider().activation == case.activation
                    })
                    .ok_or(STALE)?;
                if Instant::now() >= *until || force && !worker.frozen() || !force && !worker.idle()
                {
                    self.recoveries.remove(id);
                    return Err(EXPIRED.into());
                }
                // Drop the reservation *after* closing dispatch, so no trigger
                // can run between the user's decision and process teardown.
                worker.stop();
                case.step = Step::Draining;
            }
            "retry" => {
                let case = self
                    .recoveries
                    .get_mut(id)
                    .filter(|case| {
                        matches!(case.step, Step::Manual) && case.activation == provider.activation
                    })
                    .ok_or(STALE)?;
                if self.workers.contains_key(id)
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
                Destination::Background(attempt),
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
                    probe,
                    until,
                } => {
                    let Some(worker) = worker.filter(|w| {
                        w.online() && w.instance() == case.instance && case.epoch == epoch
                    }) else {
                        self.output.reject(request, STALE.into());
                        continue;
                    };
                    let idle = probe.poll().or_else(|| (now >= *until).then_some(false));
                    if let Some(idle) = idle {
                        if !(if idle { worker.idle() } else { worker.frozen() }) {
                            self.output.reject(request, BUSY.into());
                            continue;
                        }
                        self.output.packet(json!({"epoch":request.epoch,"id":request.id,
                            "value":{"ticket":case.ticket,"force":!idle,"health":worker.diagnostics()}}));
                        let Step::Checking { probe, .. } = case.step else {
                            unreachable!()
                        };
                        case.step = Step::Ready {
                            reservation: idle.then_some(probe),
                            until: now + Duration::from_secs(90),
                        };
                    }
                }
                Step::Ready { until, .. } => {
                    if now >= *until
                        || case.epoch != epoch
                        || !worker.is_some_and(|w| w.online() && w.instance() == case.instance)
                    {
                        continue;
                    }
                }
                Step::Draining => {
                    if worker.is_none() {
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
                    if worker.is_some_and(Worker::online)
                        && background.is_none_or(Background::accepts_calls)
                    {
                        self.output.packet(json!({"epoch":epoch,"event":"services.recovered","data":{"service":id.service,"stamp":case.activation.stamp}}));
                        continue;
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
