//! A wait belongs to an activation and its original process. A client can
//! reconnect to a wait, but cannot move it to a new installation or renew a
//! stale request. The actor never waits on the pipe or a client.
use super::*;
use worker::IdleProbe;

const STALE: &str = "停用等待、插件或连接已发生变化，请重新检查。";
const BUSY: &str = "插件已有变更，或尚有工作需要收尾。";
const REFUSED: &str = "服务未确认暂停新工作，已撤销本次等待。";
const UNSUPPORTED: &str = "请先结束任务再停用。当前插件的部分入口无法协商停用等待。";
const WINDOW: Duration = Duration::from_secs(30);
const INTERVAL: Duration = Duration::from_millis(500);

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Command {
    name: String,
    stamp: String,
    activation_id: String,
    action: String,
    wait_id: Option<String>,
    service: String,
    instance: String,
    ticket: Option<String>,
}

struct Member {
    slot: Slot,
    hold: IdleProbe,
}

pub(super) struct Wait {
    activation: Activation,
    id: String,
    anchor: Slot,
    instance: String,
    members: Vec<Member>,
    _pause: crate::plugins::Pause,
    phase: Phase,
    deadline: Instant,
    next_probe: Instant,
    checks: Vec<IdleProbe>,
    commit: Option<Request>,
    review: Option<recovery::Termination>,
}

enum Phase {
    Preparing(Request),
    Waiting,
    Ready,
    Closing,
    Unconfirmed,
    Closed,
}

impl Wait {
    pub(super) fn allows_continuation(&self) -> bool {
        self.commit.is_none() && matches!(self.phase, Phase::Preparing(_) | Phase::Waiting)
    }
    fn timed_out(&self) -> bool {
        matches!(self.phase, Phase::Waiting) && Instant::now() >= self.deadline
    }

    pub(super) fn describe(&self) -> Value {
        let phase = match self.phase {
            Phase::Preparing(_) => "preparing",
            Phase::Waiting => "waiting",
            Phase::Ready => "ready",
            Phase::Closing => "closing",
            Phase::Closed => "closed",
            Phase::Unconfirmed => "unconfirmed",
        };
        json!({"phase":phase,"waitId":self.id,"service":self.anchor.service,
            "instance":self.instance,"timedOut":self.timed_out()})
    }

    pub(super) fn polling(&self) -> bool {
        matches!(self.phase, Phase::Preparing(_)) || !self.checks.is_empty()
    }

    fn same_process<'a>(&self, workers: &'a HashMap<Slot, Worker>) -> Option<&'a Worker> {
        workers.get(&self.anchor).filter(|w| {
            w.online()
                && w.instance() == self.instance
                && w.provider().activation == self.activation
        })
    }

    fn poll_all<'a>(probes: impl Iterator<Item = &'a mut IdleProbe>) -> Option<bool> {
        let mut complete = true;
        for probe in probes {
            match probe.poll() {
                Some(true) => (),
                Some(false) => return Some(false),
                None => complete = false,
            }
        }
        complete.then_some(true)
    }

    fn request_check(&mut self, workers: &mut HashMap<Slot, Worker>) -> Result<(), String> {
        self.checks = self
            .members
            .iter()
            .map(|member| {
                workers
                    .get_mut(&member.slot)
                    .ok_or(STALE)?
                    .check_drained(&member.hold)
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    fn reject_pending(&mut self, output: &Output, reason: &str) {
        if let Phase::Preparing(request) = &self.phase {
            output.reject(request, reason.into());
        }
        if let Some(request) = self.commit.take() {
            output.reject(&request, reason.into());
        }
    }

    // A true pause reply still says nothing about active work. Confirm the
    // producer's readiness and the host's ledger again on the final commit.
    fn advance(
        &mut self,
        workers: &mut HashMap<Slot, Worker>,
        output: &Output,
    ) -> Result<(), String> {
        if matches!(self.phase, Phase::Preparing(_)) {
            match Self::poll_all(self.members.iter_mut().map(|m| &mut m.hold)) {
                None => return Ok(()),
                Some(false) => return Err(REFUSED.into()),
                Some(true) => {}
            }
            if self.same_process(workers).is_none() {
                return Err(REFUSED.into());
            }
            self.deadline = Instant::now() + WINDOW;
            let Phase::Preparing(request) = std::mem::replace(&mut self.phase, Phase::Waiting)
            else {
                unreachable!()
            };
            output.packet(json!({"id":request.id,"epoch":request.epoch,"value":self.describe()}));
        }
        if self.same_process(workers).is_none()
            && !matches!(
                self.phase,
                Phase::Closed | Phase::Closing | Phase::Unconfirmed
            )
        {
            self.reject_pending(output, STALE);
            self.closing();
        }
        if matches!(self.phase, Phase::Closing) {
            if self.members.iter().all(|m| m.hold.settled())
                && !workers
                    .values()
                    .any(|w| w.provider().activation == self.activation)
            {
                self.phase = if self.members.iter().any(|m| m.hold.unconfirmed()) {
                    Phase::Unconfirmed
                } else {
                    Phase::Closed
                };
                self.members.clear();
            }
            return Ok(());
        }
        if !matches!(self.phase, Phase::Waiting) {
            return Ok(());
        }
        let now = Instant::now();
        if self.checks.is_empty() {
            if now < self.next_probe {
                return Ok(());
            }
            self.next_probe = now + INTERVAL;
            if self.request_check(workers).is_err() {
                return Ok(());
            }
        }
        if let Some(ok) = Self::poll_all(self.checks.iter_mut()) {
            self.checks.clear();
            if ok
                && self
                    .same_process(workers)
                    .and_then(Worker::impact)
                    .is_some_and(|i| i.idle())
            {
                self.phase = Phase::Ready;
                self.review = None;
            } else if let Some(request) = self.commit.take() {
                output.reject(&request, BUSY.into());
            }
        }
        Ok(())
    }

    fn closing(&mut self) {
        self.review = None;
        self.phase = Phase::Closing;
        self.checks.clear();
        // The ledger may still be processing disconnects after process exit.
        // Keep the original handles until all terminal reports are applied.
    }

    fn confirm(
        &mut self,
        request: Request,
        workers: &mut HashMap<Slot, Worker>,
    ) -> Result<(), String> {
        if self.commit.is_some()
            || request.params["waitId"] != self.id
            || request.params["stamp"] != self.activation.stamp
        {
            return Err(STALE.into());
        }
        match self.phase {
            Phase::Ready => {
                self.request_check(workers)?;
                self.phase = Phase::Waiting;
            }
            Phase::Closed => (),
            _ => return Err(BUSY.into()),
        }
        self.commit = Some(request);
        Ok(())
    }
}

impl Hub {
    pub(super) fn can_drain(&self, catalog: &Publication, provider: &Provider) -> bool {
        let activation = &provider.activation;
        if self.busy(&activation.name)
            || !self.processes.idle(Some(&activation.name))
            || !catalog.plugins.iter().any(|p| {
                p.name == activation.name
                    && p.stamp == activation.stamp
                    && p.enabled
                    && p.frontend.is_none()
                    && p.launches.is_empty()
                    && p.skills.is_empty()
            })
        {
            return false;
        }
        self.workers.get(&provider.slot()).is_some_and(|w| {
            w.online()
                && w.provider().same_endpoint(provider)
                && w.members().iter().all(|slot| {
                    self.workers.get(slot).is_some_and(|member| {
                        member.rejected()
                            || (member.online() && member.provider().contract["drain"] == true)
                    })
                })
        })
    }

    fn begin_wait(
        &mut self,
        cmd: Command,
        request: Request,
        catalog: &Publication,
        provider: Provider,
    ) -> Result<(), String> {
        if cmd.wait_id.is_some() || cmd.ticket.is_some() || !self.can_drain(catalog, &provider) {
            return Err(UNSUPPORTED.into());
        }
        let anchor = provider.slot();
        let worker = self
            .workers
            .get(&anchor)
            .filter(|w| w.instance() == cmd.instance)
            .ok_or(STALE)?;
        let pause = provider.activation.pause_admission().ok_or(BUSY)?;
        let mut members = vec![];
        for slot in worker.members() {
            let member = self.workers.get_mut(&slot).ok_or(STALE)?;
            if !member.rejected() {
                members.push(Member {
                    slot,
                    hold: member.begin_drain()?,
                });
            }
        }
        let now = Instant::now();
        self.drains.insert(
            cmd.name,
            Wait {
                activation: provider.activation,
                id: rmt_workbench::token().map_err(|_| STALE)?,
                anchor,
                instance: cmd.instance,
                members,
                _pause: pause,
                phase: Phase::Preparing(request),
                deadline: now + WINDOW,
                next_probe: now,
                checks: vec![],
                commit: None,
                review: None,
            },
        );
        Ok(())
    }

    pub(crate) fn drain(&mut self, request: &Request) -> Result<Option<Value>, String> {
        if request.epoch != *self.epoch.lock().unwrap() || request.method != "services.drain" {
            return Err(STALE.into());
        }
        let cmd: Command = serde_json::from_value(request.params.clone()).map_err(|_| STALE)?;
        let catalog = self.directory.snapshot();
        let provider = catalog
            .installed_service(&cmd.service, &cmd.stamp)
            .filter(|p| p.activation.name == cmd.name && p.activation.id() == cmd.activation_id)
            .ok_or(STALE)?;
        self.collect_retirements();
        if cmd.action == "begin" {
            self.begin_wait(cmd, request.clone(), &catalog, provider)?;
            return Ok(None);
        }
        let wait = self
            .drains
            .get_mut(&cmd.name)
            .filter(|w| {
                w.activation == provider.activation
                    && w.anchor == provider.slot()
                    && w.instance == cmd.instance
                    && cmd.wait_id.as_ref() == Some(&w.id)
                    && w.commit.is_none()
                    && !self.retiring.contains_key(&cmd.name)
            })
            .ok_or(STALE)?;
        match cmd.action.as_str() {
            "cancel" if cmd.ticket.is_none() && !matches!(wait.phase, Phase::Closing) => {
                wait.reject_pending(&self.output, "已取消停用等待。");
                self.drains.remove(&cmd.name);
                return Ok(Some(json!({"phase":"cancelled"})));
            }
            "extend" if wait.timed_out() && cmd.ticket.is_none() => {
                wait.review = None;
                wait.deadline = Instant::now() + WINDOW;
            }
            "prepareForce" if wait.timed_out() && cmd.ticket.is_none() => {
                let worker = wait.same_process(&self.workers).ok_or(STALE)?;
                let review = self
                    .recovery_reviews
                    .termination(request, worker, &wait.id)?;
                let value = review.describe();
                wait.review = Some(review);
                return Ok(Some(value));
            }
            "confirm" | "cancelForce" if wait.timed_out() => {
                let review = wait
                    .review
                    .as_ref()
                    .filter(|r| r.bound(request))
                    .ok_or(STALE)?;
                if cmd.action == "confirm" {
                    let worker = wait.same_process(&self.workers).ok_or(STALE)?;
                    if !review.stop(worker) {
                        wait.review = None;
                        return Err(STALE.into());
                    }
                    wait.closing();
                } else {
                    wait.review = None;
                }
            }
            _ => return Err(STALE.into()),
        }
        Ok(Some(wait.describe()))
    }

    pub(super) fn confirm_drain(&mut self, name: &str, request: &Request) -> Result<(), String> {
        let catalog = self.directory.snapshot();
        let wait = self
            .drains
            .get_mut(name)
            .filter(|w| catalog.active(&w.activation))
            .ok_or(STALE)?;
        if self.retiring.contains_key(name)
            || !self.processes.idle(Some(name))
            || self.check.is_some()
            || self
                .monitors
                .values()
                .any(|m| m.activation == wait.activation && m.unconfirmed.load(Ordering::Acquire))
        {
            return Err(BUSY.into());
        }
        wait.confirm(request.clone(), &mut self.workers)
    }

    pub(super) fn poll_drains(&mut self) -> Option<Request> {
        if self.drains.is_empty() {
            return None;
        }
        let catalog = self.directory.snapshot();
        let mut ready = None;
        self.drains.retain(|name, wait| {
            if !catalog.active(&wait.activation) {
                wait.reject_pending(&self.output, STALE);
                return false;
            }
            if let Err(reason) = wait.advance(&mut self.workers, &self.output) {
                wait.reject_pending(&self.output, &reason);
                return false;
            }
            if ready.is_none()
                && matches!(wait.phase, Phase::Ready | Phase::Closed)
                && let Some(req) = wait.commit.take()
            {
                if self.processes.idle(Some(name)) && req.epoch == *self.epoch.lock().unwrap() {
                    ready = Some(req);
                } else {
                    self.output.reject(&req, STALE.into());
                }
            }
            true
        });
        ready
    }
}

#[cfg(test)]
impl Hub {
    pub(crate) fn simulate_unconfirmed_exit(&self, site: &Value) {
        let provider = self
            .directory
            .snapshot()
            .installed_service(
                site["name"].as_str().unwrap(),
                site["stamp"].as_str().unwrap(),
            )
            .unwrap();
        self.monitors[&provider.slot()]
            .unconfirmed
            .store(true, Ordering::Release);
    }

    pub(crate) fn elapse_drain(&mut self, name: &str) {
        self.drains.get_mut(name).expect("waiting").deadline = Instant::now();
    }

    pub(crate) fn test_page(&mut self, epoch: &str) {
        *self.epoch.lock().unwrap() = epoch.into();
    }
}
