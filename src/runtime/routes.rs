use super::*;

pub(super) fn points(reg: &Registry, owner: &str, key: &str) -> Result<Value> {
    let p = reg.get(owner).ok_or("extensionMissing")?;
    let def = items(p.m(), "extensionPoints")
        .iter()
        .find(|d| d["id"] == key)
        .ok_or("permissionDenied")?;
    let mut list = vec![];
    let mut invalid = vec![];
    for (id, p) in reg.iter().filter(|(_, p)| p.live()) {
        for batch in items(p.m(), "contributes")
            .iter()
            .filter(|b| b["point"] == key && compatible(&def["version"], &b["range"]))
        {
            for item in items(batch, "items") {
                if conforms(item, &def["contract"]) {
                    list.push(json!({"owner":id,"item":item,"title":p.m()["texts"].get(item["titleKey"].as_str().unwrap_or(""))}));
                } else {
                    invalid.push(item["id"].clone())
                }
            }
        }
    }
    list.sort_by_key(|v| {
        (
            v["item"]["order"].as_i64().unwrap_or(0),
            v["item"]["id"].as_str().unwrap_or("").to_owned(),
        )
    });
    let revision = storage::revision(&serde_json::to_vec(&list).unwrap());
    Ok(json!({"items":list,"invalid":invalid,"revision":revision}))
}
pub(super) fn provider(reg: &Registry, caller: &str, key: &str) -> Result<String> {
    let req = items(reg[caller].m(), "uses")
        .iter()
        .find(|d| d["id"] == key)
        .ok_or("permissionDenied")?;
    reg.iter()
        .find(|(_, p)| {
            p.live()
                && items(p.m(), "provides")
                    .iter()
                    .any(|d| d["id"] == key && compatible(&d["version"], &req["range"]))
        })
        .map(|(id, _)| id.clone())
        .ok_or_else(|| "extensionMissing".into())
}
impl Hub {
    pub(super) fn unmount(&self, win: &str, s: &str) {
        let mut surfaces = self.surfaces.borrow_mut();
        if let Some((owner, window, _, _)) = surfaces.get(s)
            && window == win
        {
            if let Some(w) = self.workers.borrow().get(owner) {
                let _ = w.peer.notify("surface.close", json!({"surface":s}));
            }
            surfaces.remove(s);
        }
    }
    async fn route(
        self: &Rc<Self>,
        owner: &str,
        target: String,
        method: &str,
        p: Value,
        flow: Flow,
    ) -> Result<Value> {
        if flow.chain.contains(&target) || flow.chain.len() >= MAX_DEPTH_LIMIT {
            return Err("activationCycle".into());
        }
        let activating = self
            .workers
            .borrow()
            .get(owner)
            .is_some_and(|w| !w.ready.get())
            && self
                .workers
                .borrow()
                .get(&target)
                .is_none_or(|w| !w.ready.get());
        let edge = (owner.to_owned(), target.clone());
        if activating {
            let mut edges = self.edges.borrow_mut();
            let mut queue = vec![target.clone()];
            let mut visited = BTreeSet::new();
            while let Some(k) = queue.pop() {
                if k == owner {
                    return Err("activationCycle".into());
                }
                if visited.insert(k.clone()) {
                    for (a, b) in edges.keys() {
                        if a == &k {
                            queue.push(b.clone())
                        }
                    }
                }
            }
            *edges.entry(edge.clone()).or_default() += 1;
        }
        let response = if method == "service.subscribe" {
            self.worker(&target, method).await.and_then(|worker| {
                let subscriber = self
                    .workers
                    .borrow()
                    .get(owner)
                    .filter(|w| w.generation == flow.generation && !w.stopping.get())
                    .cloned()
                    .ok_or("cancelled")?;
                let key = p["service"].as_str().unwrap_or("");
                if self.catalog.borrow().provider(owner, key)? != &target {
                    return Err("packageChanged".into());
                }
                subscriber.subscriptions.borrow_mut().insert(key.to_owned());
                let revision = self
                    .service_sequences
                    .borrow()
                    .get(&(target.clone(), key.to_owned()))
                    .copied()
                    .unwrap_or_default();
                Ok(json!({"generation":worker.generation,"revision":revision}))
            })
        } else {
            self.invoke(&target, method, p, flow).await
        };
        let mut edges = self.edges.borrow_mut();
        if activating && let Some(n) = edges.get_mut(&edge) {
            *n -= 1;
            if *n == 0 {
                edges.remove(&edge);
            }
        }
        response
    }
    async fn window(self: &Rc<Self>, win: &str, method: &str, mut p: Value) -> Result<Value> {
        let paused = self.windows.borrow().get(win).ok_or("cancelled")?.paused;
        if method == "packages" {
            return self.snapshot(win);
        }
        if method == "changePackage" {
            if paused
                && !matches!(
                    p["action"].as_str(),
                    Some("remove" | "disable" | "install" | "rollback")
                )
            {
                return Err("packagePaused".into());
            }
            return self.update(&p).await;
        }
        if paused {
            return Err("packagePaused".into());
        }
        if method == "runtime.status" {
            return Ok(self.status(win));
        }
        if method == "settings.committed" {
            return self.committed(win).await;
        }
        if method == "task.query" {
            return self.query(win, string(&p, "operationId")?);
        }
        if method == "task.cancel" {
            return self.cancel(string(&p, "handle")?, Some(win)).await;
        }
        if method == "surface.close" {
            self.unmount(win, string(&p, "surface")?);
            return Ok(Value::Null);
        }
        let id = string(&p, "id")?.to_owned();
        if self.frozen.borrow().contains(&id) {
            return Err("stateBusy".into());
        }
        {
            let reg = self.registry.borrow();
            let pkg = reg.get(&id).filter(|p| p.live()).ok_or("packageDisabled")?;
            if pkg.revision != p["revision"] {
                return Err("packageChanged".into());
            }
            let m = pkg.m();
            match method {
                "command.execute"
                    if items(m, "commands").iter().any(|d| d["id"] == p["command"]) => {}
                "surface.open"
                    if items(m, "pages")
                        .iter()
                        .chain(items(m, "views"))
                        .any(|d| d["id"] == p["view"] && d["backend"] == true) => {}
                "surface.event" | "surface.save"
                    if self
                        .surfaces
                        .borrow()
                        .get(string(&p, "surface")?)
                        .is_some_and(|(owner, window, view, _)| {
                            owner == &id && window == win && view == &p["view"]
                        }) => {}
                "runtime.stop" | "runtime.retry" => {}

                _ => return Err("permissionDenied".into()),
            }
        }
        match method {
            "runtime.stop" => {
                if self.updating.replace(true) {
                    return Err("stateBusy".into());
                }
                let tx = storage::unique();
                self.frozen.borrow_mut().insert(id.clone());
                let result = async {
                    self.prepare(&BTreeSet::from([id.clone()]), &tx).await?;
                    let current = self
                        .registry
                        .borrow()
                        .get(&id)
                        .is_some_and(|pkg| pkg.live() && pkg.revision == p["revision"]);
                    if !current {
                        return Err("packageChanged".into());
                    }
                    self.manual.borrow_mut().insert(id.clone());
                    self.stop(&id, "user").await
                }
                .await;
                self.frozen.borrow_mut().clear();
                self.updating.set(false);
                self.broadcast("window.resume", json!({"transaction":tx,"stopped":[]}));
                result?;
                self.broadcast("runtime.stopped", json!({"id":id}));
                Ok(Value::Null)
            }
            "runtime.retry" => {
                self.manual.borrow_mut().remove(&id);
                self.failures.borrow_mut().remove(&id);
                self.worker(&id, "retry").await?;
                self.broadcast("runtime.retry", json!({"id":id}));
                Ok(Value::Null)
            }
            "surface.open" => {
                self.worker(&id, method).await?;
                let token = packages::token()?;
                p["surface"] = json!(token);
                self.surfaces.borrow_mut().insert(
                    token.clone(),
                    (
                        id.clone(),
                        win.into(),
                        string(&p, "view")?.into(),
                        p["mount"].as_str().unwrap_or("").to_owned(),
                    ),
                );
                match self.invoke(&id, method, p, Flow::window(win)).await {
                    Ok(data) => Ok(json!({"surface":token,"data":data})),
                    Err(e) => {
                        self.unmount(win, &token);
                        Err(e)
                    }
                }
            }
            _ => self.invoke(&id, method, p, Flow::window(win)).await,
        }
    }
    pub(super) async fn dispatch(
        self: &Rc<Self>,
        owner: &Owner,
        method: &str,
        mut p: Value,
    ) -> Result<Value> {
        if self.shutting.get() && !matches!(method, "task.finish" | "storage.set") {
            return Err("cancelled".into());
        }
        let Owner::Native(id, generation) = owner else {
            let Owner::Window(win) = owner else {
                unreachable!()
            };
            return self.window(win, method, p).await;
        };
        let w = self
            .workers
            .borrow()
            .get(id)
            .filter(|w| &w.generation == generation && !w.peer.closed.get())
            .cloned()
            .ok_or("cancelled")?;
        if w.stopping.get() && !matches!(method, "storage.set" | "task.finish") {
            return Err("cancelled".into());
        }
        match method {
            "storage.get" | "storage.set" | "storage.remove" | "platform.info" => {
                return self.capability(id, generation, method, p).await;
            }
            "settings.get" => return self.setting(id, string(&p, "id")?).await,
            _ => {}
        }
        let mut dest = None;
        {
            let reg = self.registry.borrow();
            let pkg = reg.get(id).filter(|p| p.live()).ok_or("packageDisabled")?;
            let catalog = self.catalog.borrow();
            match method {
                "points.list" => return catalog.list(id, string(&p, "point")?).cloned(),
                "command.execute" => {
                    let cmd = string(&p, "command")?;
                    for point in items(pkg.m(), "extensionPoints") {
                        let list = catalog.list(id, string(point, "id")?)?;
                        if let Some(item) = items(list, "items")
                            .iter()
                            .find(|v| v["item"]["command"] == cmd)
                        {
                            dest = Some(string(item, "owner")?.to_owned());
                            break;
                        }
                    }
                }
                "service.call" | "service.subscribe" | "service.unsubscribe" => {
                    let service = string(&p, "service")?;
                    dest = Some(catalog.provider(id, service)?.clone());
                    if method == "service.unsubscribe" {
                        w.subscriptions.borrow_mut().remove(service);
                        return Ok(Value::Null);
                    }
                }
                "service.publish" => {
                    let key = string(&p, "service")?;
                    if !items(pkg.m(), "provides").iter().any(|d| d["id"] == key) {
                        return Err("permissionDenied".into());
                    }
                    let revision = {
                        let mut sequences = self.service_sequences.borrow_mut();
                        let revision = sequences.entry((id.clone(), key.to_owned())).or_default();
                        *revision += 1;
                        *revision
                    };
                    let event = json!({"service":key,"data":p["data"],"revision":revision,"generation":generation});
                    for (other, worker) in self.workers.borrow().iter() {
                        if worker.subscriptions.borrow().contains(key)
                            && catalog.provider(other, key).ok() == Some(id)
                        {
                            let _ = worker.peer.notify("service.event", event.clone());
                        }
                    }
                    return Ok(Value::Null);
                }
                "surface.update" => {
                    let surfaces = self.surfaces.borrow();
                    let (_, window, _, mount) = surfaces
                        .get(string(&p, "surface")?)
                        .filter(|(owner, _, _, _)| owner == id)
                        .ok_or("cancelled")?;
                    p["mount"] = json!(mount);
                    self.windows
                        .borrow()
                        .get(window)
                        .ok_or("cancelled")?
                        .peer
                        .notify(method, p)?;
                    return Ok(Value::Null);
                }
                "surface.broadcast" => {
                    let wanted = match p.get("view") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(view)) if !view.is_empty() => Some(view.as_str()),
                        _ => return Err("invalid".into()),
                    };
                    let data = p.get("data").cloned().unwrap_or(Value::Null);
                    let surfaces = self.surfaces.borrow();
                    let windows = self.windows.borrow();
                    for (token, (owner, window, view, mount)) in surfaces.iter() {
                        if owner != id || wanted.is_some_and(|wanted| wanted != view) {
                            continue;
                        }
                        if let Some(peer) = windows.get(window) {
                            let _ = peer.peer.notify(
                                "surface.update",
                                json!({"surface":token,"view":view,"mount":mount,"data":data}),
                            );
                        }
                    }
                    return Ok(Value::Null);
                }
                "task.accept" | "task.progress" | "task.finish" => {
                    return self.task_event(id, generation, method, &p);
                }
                _ => return Err("permissionDenied".into()),
            }
        }
        let target = dest.ok_or("permissionDenied")?;
        let data = if method == "command.execute" {
            json!({"command":p["command"],"args":p["args"],"caller":id})
        } else {
            json!({"service":p["service"],"data":p["data"],"caller":id})
        };
        let flow = if let Some(key) = p["_context"].as_str() {
            self.flows
                .borrow()
                .get(key)
                .filter(|f| f.generation == *generation && f.chain.last() == Some(id))
                .cloned()
                .ok_or("cancelled")?
        } else {
            Flow {
                window: None,
                chain: vec![id.clone()],
                generation: generation.clone(),
            }
        };
        self.route(id, target, method, data, flow).await
    }
}
