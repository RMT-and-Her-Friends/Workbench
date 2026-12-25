use super::*;

#[derive(Clone, Default)]
pub(super) struct Flow {
    pub window: Option<String>,
    pub chain: Vec<String>,
    pub generation: String,
}
impl Flow {
    pub fn window(win: &str) -> Self {
        Self {
            window: Some(win.into()),
            ..Default::default()
        }
    }
}
pub(super) struct Task {
    pub owner: String,
    pub window: Option<String>,
    pub shared: bool,
    caller: Value,
    generation: String,
    local: Option<String>,
    name: String,
    phase: &'static str,
    data: Value,
    flow: Option<String>,
}
impl Task {
    pub fn visible(&self, win: &str) -> bool {
        self.shared || self.window.as_deref() == Some(win)
    }
    pub fn summary(&self) -> Value {
        json!({"name":self.name,"caller":self.caller,"window":self.window,"shared":self.shared,
          "state":self.phase,"data":self.data,"cancellable":self.local.is_some()&&self.phase!="cancelling"})
    }
}
pub(super) struct Finished {
    handle: String,
    task: Task,
    at: Instant,
}
impl Hub {
    pub(super) fn trim_history(&self) {
        let mut past = self.history.borrow_mut();
        while past.len() > HISTORY_SIZE
            || past
                .front()
                .is_some_and(|t| t.at.elapsed().as_secs() >= HISTORY_SECONDS as u64)
        {
            past.pop_front();
        }
    }
    pub(super) fn query(&self, win: &str, key: &str) -> Result<Value> {
        self.trim_history();
        if let Some(t) = self.tasks.borrow().get(key).filter(|t| t.visible(win)) {
            return Ok(t.summary());
        }
        self.history
            .borrow()
            .iter()
            .find(|r| r.handle == key && r.task.visible(win))
            .map(|r| r.task.summary())
            .ok_or_else(|| "resultUnknown".into())
    }
    fn reserve(
        &self,
        target: &str,
        generation: &str,
        flow: &Flow,
        p: &mut Value,
    ) -> Result<String> {
        self.trim_history();
        let key = match p["operationId"].as_str() {
            Some(s) if !s.is_empty() && s.len() <= 128 => s.to_owned(),
            None => packages::token()?,
            _ => return Err("invalid".into()),
        };
        let mut active = self.tasks.borrow_mut();
        if active.contains_key(&key) || self.history.borrow().iter().any(|r| r.handle == key) {
            return Err("taskConflict".into());
        }
        if active.len() >= MAX_TASKS_LIMIT {
            return Err("taskLimit".into());
        }
        active.insert(
            key.clone(),
            Task {
                owner: target.into(),
                generation: generation.into(),
                window: flow.window.clone(),
                shared: false,
                caller: p["caller"].clone(),
                local: None,
                name: string(p, "command")?.to_owned(),
                phase: "accepted",
                data: Value::Null,
                flow: None,
            },
        );
        p["operationId"] = json!(key);
        Ok(key)
    }
    pub(super) fn end_task(&self, key: &str, phase: &'static str) {
        let Some(mut t) = self.tasks.borrow_mut().remove(key) else {
            return;
        };
        if let Some(token) = t.flow.take() {
            self.flows.borrow_mut().remove(&token);
        }
        t.phase = phase;
        if t.local.is_some() || phase == "unknown" {
            for (win, w) in self.windows.borrow().iter() {
                if !w.paused && t.visible(win) {
                    let _ = w.peer.notify(
                        if phase == "unknown" {
                            "task.unknown"
                        } else {
                            "task.finish"
                        },
                        json!({"handle":key,"id":t.owner,"state":phase,"data":t.data}),
                    );
                }
            }
        }
        self.history.borrow_mut().push_back(Finished {
            handle: key.into(),
            task: t,
            at: Instant::now(),
        });
        self.trim_history();
    }
    fn bind_task(&self, key: &str, local: &str, p: &Value) -> Result<()> {
        let mut tasks = self.tasks.borrow_mut();
        let Some(t) = tasks.get(key) else {
            return Err("cancelled".into());
        };
        if local.is_empty()
            || local.len() > 128
            || t.local.as_deref().is_some_and(|id| id != local)
            || tasks.iter().any(|(k, other)| {
                k != key && t.owner == other.owner && other.local.as_deref() == Some(local)
            })
        {
            return Err("taskConflict".into());
        }
        if t.local.is_some() {
            return Ok(());
        }
        let shared = p["background"] == true && self.registry.borrow()[&t.owner].allows("resident");
        if !shared
            && t.window
                .as_ref()
                .is_some_and(|w| !self.windows.borrow().contains_key(w))
        {
            return Err("cancelled".into());
        }
        let t = tasks.get_mut(key).unwrap();
        t.shared = shared;
        t.local = Some(local.into());
        t.phase = "running";
        if let Some(name) = p["name"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
        {
            t.name = name.into()
        }
        Ok(())
    }
    pub(super) fn task_event(
        self: &Rc<Self>,
        id: &str,
        generation: &str,
        method: &str,
        p: &Value,
    ) -> Result<Value> {
        let local = string(p, "taskId")?;
        let key = self
            .tasks
            .borrow()
            .iter()
            .find(|(k, t)| {
                t.owner == id
                    && t.generation == generation
                    && match p["operationId"].as_str() {
                        Some(s) => s == *k,
                        None => t.local.as_deref() == Some(local),
                    }
            })
            .map(|(k, _)| k.clone())
            .ok_or("cancelled")?;
        if serde_json::to_vec(&p["data"]).unwrap().len() > MESSAGE_LIMIT / MAX_TASKS_LIMIT {
            return Err("stateTooLarge".into());
        }
        self.bind_task(&key, local, p)?;
        if method != "task.accept" {
            self.tasks.borrow_mut().get_mut(&key).unwrap().data = p["data"].clone();
        }
        if method == "task.finish" {
            let phase = if p["failed"] == true {
                "failed"
            } else if p["cancelled"] == true {
                "cancelled"
            } else {
                "completed"
            };
            self.end_task(&key, phase)
        }
        if method == "task.progress" {
            self.report_progress(id)
        } else {
            self.report()
        }
        Ok(json!({"operationId":key}))
    }
    pub(super) async fn cancel(&self, handle: &str, win: Option<&str>) -> Result<Value> {
        let (owner, local, previous) = {
            let mut tasks = self.tasks.borrow_mut();
            let t = tasks.get_mut(handle).ok_or("cancelled")?;
            if win.is_some_and(|w| !t.visible(w)) {
                return Err("permissionDenied".into());
            }
            let local = t.local.clone().ok_or("stateBusy")?;
            if t.phase == "cancelling" {
                return Err("stateBusy".into());
            }
            (
                t.owner.clone(),
                local,
                std::mem::replace(&mut t.phase, "cancelling"),
            )
        };
        self.report();
        let worker = self.workers.borrow().get(&owner).cloned();
        let result = match worker {
            Some(w) => {
                w.request("task.cancel", json!({"taskId":local,"operationId":handle}))
                    .await
            }
            None => Err("disconnected".into()),
        };
        if result.as_ref().is_ok_and(|r| r["cancelled"] == true) {
            self.end_task(handle, "cancelled")
        } else if let Some(t) = self.tasks.borrow_mut().get_mut(handle) {
            t.phase = previous
        }
        self.report();
        result
    }
    pub(super) async fn orphan(self: Rc<Self>, key: String) {
        let _ = self.cancel(&key, None).await;
        // A refused cancellation remains tracked by the supervisor until finish/stop.
    }
    pub(super) async fn invoke(
        self: &Rc<Self>,
        target: &str,
        method: &str,
        mut p: Value,
        mut flow: Flow,
    ) -> Result<Value> {
        if flow.chain.iter().any(|id| id == target) || flow.chain.len() >= MAX_DEPTH_LIMIT {
            return Err("activationCycle".into());
        }
        let worker = self.worker(target, method).await?;
        if flow
            .window
            .as_ref()
            .is_some_and(|win| !self.windows.borrow().contains_key(win))
        {
            return Err("cancelled".into());
        }
        let token = packages::token()?;
        let command = method == "command.execute";
        let key = if command {
            Some(self.reserve(target, &worker.generation, &flow, &mut p)?)
        } else {
            None
        };
        flow.chain.push(target.into());
        flow.generation = worker.generation.clone();
        p["_context"] = json!(token);
        self.flows.borrow_mut().insert(token.clone(), flow);
        if let Some(key) = &key
            && let Some(t) = self.tasks.borrow_mut().get_mut(key)
        {
            t.flow = Some(token.clone());
        }
        let reply = worker.request(method, p).await;
        let Some(key) = key else {
            self.flows.borrow_mut().remove(&token);
            return reply;
        };
        let active = self.tasks.borrow().get(&key).map(|t| t.local.is_some());
        let result = match reply {
            Ok(v) => v,
            Err(e) => {
                if active == Some(false) {
                    self.end_task(
                        &key,
                        if matches!(e.code, "hostTimeout" | "resultUnknown" | "disconnected") {
                            "unknown"
                        } else {
                            "failed"
                        },
                    );
                    self.report_progress(target)
                } else if active.is_none() {
                    // No task was accepted and none is bound: the flow is over.
                    self.flows.borrow_mut().remove(&token);
                }
                return Err(Fault {
                    code: e.code,
                    detail: Some(key),
                });
            }
        };
        let keep_flow = active == Some(true) || result["taskId"].is_string();
        if !keep_flow {
            self.flows.borrow_mut().remove(&token);
        }
        let mut result = result;
        if let Some(local) = result["taskId"].as_str() {
            if active.is_some()
                && let Err(e) = self.bind_task(&key, local, &result)
            {
                self.end_task(&key, "unknown");
                self.report();
                return Err(e);
            }
            result["taskId"] = json!(key);
        } else if active == Some(false) {
            self.end_task(&key, "completed")
        }
        if active == Some(true) || result["taskId"].is_string() {
            self.report()
        }
        if result.is_object() {
            result["operationId"] = json!(key)
        }
        Ok(result)
    }
}
