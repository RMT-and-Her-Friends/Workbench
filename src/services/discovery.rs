//! Catalog reads never eagerly start optional providers. An explicit
//! inspection joins one specific worker handshake on the existing hub loop.
use super::*;

pub(super) struct Inspection {
    request: Request,
    provider: Provider,
    caller: Activation,
    monitor: Option<Arc<health::Monitor>>,
    until: Instant,
}

impl Hub {
    pub fn inspect(&mut self, request: Request) {
        let verify = &request.params["verify"];
        let catalog = self.directory.snapshot();
        let Some(provider) = verify["service"]
            .as_str()
            .and_then(|id| catalog.service_for(&request.params, id))
            .filter(|p| {
                verify["stamp"] == p.activation.stamp
                    && p.activation.matches_hint(verify.get("activationId"))
                    && p.contract["contractId"].is_string()
            })
        else {
            return self
                .output
                .reject(&request, "服务已变化，请重新发现。".into());
        };
        let Some(caller) = catalog.caller(&request.params).cloned() else {
            return self
                .output
                .reject(&request, "调用方已停用或发生变化。".into());
        };
        if self.inspections.len() >= 128 {
            return self
                .output
                .reject(&request, "正在核对的服务过多，请稍后重试。".into());
        }
        self.inspections.push(Inspection {
            request,
            provider,
            caller,
            monitor: None,
            until: Instant::now() + Duration::from_secs(6),
        });
    }

    fn inspect_step(&mut self, inspection: &mut Inspection) -> Result<Option<Value>, String> {
        let Inspection {
            request,
            provider: p,
            caller,
            monitor,
            until,
        } = inspection;
        let catalog = self.directory.snapshot();
        let slot = p.slot();
        if !catalog.bound(caller, p) || !catalog.runtime_enabled(p) || self.busy(&p.activation.name)
        {
            return Err("服务已变化或正在停用，请重新发现。".into());
        }
        if *until <= Instant::now() {
            return Err(format!("核对 {} 的运行时注册超时。", p.id));
        }
        catalog
            .with_frontend(&caller.name, &caller.stamp, |m| {
                let access = Access::new(m, p, None);
                if !access.listed() || access.operations().is_empty() {
                    return Err("未声明或未授权访问该服务。".into());
                }
                access.required()
            })
            .ok_or("调用方插件已停用或变化")??;
        if monitor.is_none() {
            if !self.workers.contains_key(&slot) {
                if p.startup.after_discovery && !catalog.tools_ready() {
                    return Ok(None);
                }
                if let Some(reason) = p.startup_issue(&catalog, &self.tools) {
                    return Err(reason);
                }
            }
            self.worker(p.clone())?;
            *monitor = self.monitors.get(&slot).cloned();
        }
        let evidence = monitor.as_ref().ok_or("服务未连接")?;
        if let Some(reason) = evidence.rejection() {
            return Err(reason.into());
        }
        let worker = self
            .workers
            .get(&slot)
            .filter(|w| w.live() && w.instance() == evidence.instance)
            .ok_or("服务连接中断或实例已变化。")?;
        if !worker.online() {
            return Ok(None);
        }
        self.describe(request).map(Some)
    }
    pub(super) fn poll_inspections(&mut self) {
        for mut pending in std::mem::take(&mut self.inspections) {
            if pending.request.epoch != *self.epoch.lock().unwrap() {
                continue;
            }
            match self.inspect_step(&mut pending) {
                Ok(None) => self.inspections.push(pending),
                Ok(Some(value)) => self.output.packet(
                    json!({"epoch":pending.request.epoch,"id":pending.request.id,"value":value}),
                ),
                Err(detail) => self.output.reject(&pending.request, detail),
            }
        }
    }
    pub fn catalog(&mut self, request: &Request) -> Result<Value, String> {
        self.maintain();
        self.describe(request)
    }

    fn describe(&self, request: &Request) -> Result<Value, String> {
        let catalog = self.directory.snapshot();
        if request.params.get("skillsFor").is_some() {
            return skills::list(&catalog, &self.tools, &request.params);
        }
        let providers = catalog.runtimes();
        let describe = |consumer: Option<(&Activation, &Value)>| {
            let sources = consumer
                .filter(|(_, m)| {
                    m["permissions"]
                        .as_array()
                        .is_some_and(|perms| perms.iter().any(|v| v == "tools.catalog"))
                })
                .map(|_| crate::mcp::policy_sources(&catalog));
            Value::Array(
                providers
                    .iter()
                    .filter(|p| !self.retiring.contains_key(&p.activation.name))
                    .filter(|p| consumer.is_none_or(|(caller, _)| catalog.bound(caller, p)))
                    .filter_map(|p| {
                        self.describe_provider(
                            &catalog,
                            p,
                            consumer.map(|(_, m)| m),
                            sources.as_ref(),
                            consumer.is_none()
                                && request.params["reviewPlugin"] == p.activation.name,
                        )
                    })
                    .collect(),
            )
        };
        if request.params.get("caller").is_none() {
            return Ok(describe(None));
        }
        let caller = catalog
            .caller(&request.params)
            .ok_or("调用方已停用或发生变化。")?;
        catalog
            .with_frontend(&caller.name, &caller.stamp, |m| describe(Some((caller, m))))
            .ok_or_else(|| "调用方插件已停用或内容发生变化".into())
    }

    fn describe_provider(
        &self,
        catalog: &crate::plugins::Publication,
        p: &Provider,
        consumer: Option<&Value>,
        sources: Option<&crate::tool_grants::Sources>,
        with_tasks: bool,
    ) -> Option<Value> {
        let slot = p.slot();
        let worker = self
            .workers
            .get(&slot)
            .filter(|w| w.provider().same_endpoint(p));
        let online = worker.is_some_and(Worker::online);
        let evidence = self
            .monitors
            .get(&slot)
            .filter(|h| h.activation == p.activation);
        let registration = evidence.filter(|_| online).and_then(|h| h.registered());
        let rejected = evidence.and_then(|h| h.rejection());
        let status = if registration.is_some_and(|r| r.verified()) {
            "verified"
        } else if rejected.is_some() {
            "rejected"
        } else if p.contract["contractId"].is_string() {
            "declared"
        } else {
            "legacy"
        };
        let mut info = json!({"name":p.id,"plugin":p.activation.name,"version":p.version,"stamp":p.activation.stamp, "activationId":p.activation.id(),
            "online":online,"registration":status,"contractId":p.contract["contractId"],"publisher":p.contract["publisher"]});
        if let Some(state) = self
            .background
            .get(&slot)
            .filter(|b| b.activation == p.activation)
        {
            info["background"] = json!(state.status());
        }
        if let Some(manifest) = consumer {
            let access = Access::new(manifest, p, registration);
            if !access.listed() {
                return None;
            }
            let operations = access.operations();
            if manifest["permissions"]
                .as_array()
                .is_some_and(|p| p.iter().any(|v| v == "skills.catalog"))
            {
                info["skillOperations"] = json!(
                    operations
                        .iter()
                        .copied()
                        .filter(|op| p.contract["operations"][*op].get("skills").is_some())
                        .collect::<Vec<_>>()
                );
            }
            info["operations"] = json!(operations);
            if let Some(sources) = sources {
                info["toolSources"] =
                    sources.for_service(&p.activation.name, &p.activation.stamp, &p.id, p.version);
            }
            return Some(info);
        }
        // Health, diagnostics and native recovery belong to the shell only.
        if let Some(wait) = self.drains.get(&p.activation.name) {
            info["drain"] = wait.describe();
        } else if self.can_drain(catalog, p) {
            info["canDrain"] = json!(true);
        }
        if let Some(reason) = rejected {
            info["startupIssue"] = json!(reason);
        } else if worker.is_none()
            && let Some(reason) = p.startup_issue(catalog, &self.tools)
        {
            info["startupIssue"] = json!(reason);
        }
        info["health"] = worker
            .map(|w| w.diagnostics(with_tasks))
            .or_else(|| evidence.map(|h| h.view("terminated", 0, 0)))
            .unwrap_or_else(|| {
                let blocked = self.unconfirmed(&slot);
                self.outcomes.dormant(p, blocked)
            });
        if let Some(case) = self
            .recoveries
            .values()
            .find(|case| case.covers(&slot))
            .filter(|r| r.activation == p.activation)
        {
            info["health"]["recovery"] = json!(case.status());
        }
        Some(info)
    }
}
