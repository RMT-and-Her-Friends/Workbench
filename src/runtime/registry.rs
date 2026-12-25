use super::*;

// Keys affected by a changed declaration include both ends of the contract.
#[derive(Default)]
pub(super) struct Catalog {
    points: BTreeMap<(String, String), Value>,
    providers: BTreeMap<(String, String), String>,
}
impl Catalog {
    pub fn new(reg: &Registry) -> Self {
        let mut catalog = Self::default();
        catalog.update(&Registry::default(), reg);
        catalog
    }
    pub fn update(&mut self, old: &Registry, new: &Registry) {
        let mut changed = BTreeSet::new();
        for (id, p) in old.iter().chain(new) {
            if matches!((old.get(id),new.get(id)),(Some(a),Some(b)) if a.live()==b.live() && a.revision==b.revision)
            {
                continue;
            }
            for kind in ["extensionPoints", "contributes", "uses", "provides"] {
                for d in items(p.m(), kind) {
                    if let Some(key) =
                        d[if kind == "contributes" { "point" } else { "id" }].as_str()
                    {
                        changed.insert(key.to_owned());
                    }
                }
            }
        }
        self.points.retain(|(_, k), _| !changed.contains(k));
        self.providers.retain(|(_, k), _| !changed.contains(k));
        for (id, p) in new.iter().filter(|(_, p)| p.live()) {
            for d in items(p.m(), "extensionPoints") {
                if let Some(k) = d["id"].as_str()
                    && changed.contains(k)
                    && let Ok(list) = routes::points(new, id, k)
                {
                    self.points.insert((id.clone(), k.to_owned()), list);
                }
            }
            for d in items(p.m(), "uses") {
                if let Some(k) = d["id"].as_str()
                    && changed.contains(k)
                    && let Ok(owner) = routes::provider(new, id, k)
                {
                    self.providers.insert((id.clone(), k.to_owned()), owner);
                }
            }
        }
    }
    pub fn list(&self, id: &str, key: &str) -> Result<&Value> {
        self.points
            .get(&(id.to_owned(), key.to_owned()))
            .ok_or_else(|| "permissionDenied".into())
    }
    pub fn provider(&self, id: &str, key: &str) -> Result<&String> {
        self.providers
            .get(&(id.to_owned(), key.to_owned()))
            .ok_or_else(|| "extensionMissing".into())
    }
    pub fn invalidate(&self, hub: &Hub, id: &str, generation: &str) {
        for (consumer, w) in hub.workers.borrow().iter() {
            w.subscriptions.borrow_mut().retain(|key| {
                if self
                    .provider(consumer, key)
                    .is_ok_and(|provider| provider == id)
                {
                    let _ = w.peer.notify(
                        "service.invalidated",
                        json!({"service":key,"generation":generation}),
                    );
                    false
                } else {
                    true
                }
            })
        }
    }
}

fn effective(def: &Value, prefs: &Value) -> Value {
    let value = &prefs["settings"][def["id"].as_str().unwrap_or("")];
    let valid = match def["kind"].as_str() {
        Some("integer") => value.as_i64().is_some_and(|n| {
            def["min"].as_i64().is_some_and(|v| n >= v)
                && def["max"].as_i64().is_some_and(|v| n <= v)
        }),
        Some("boolean") => value.is_boolean(),
        Some("enum") => items(def, "values").contains(value),
        _ => false,
    };
    if valid {
        value.clone()
    } else {
        def["default"].clone()
    }
}
impl Hub {
    pub(super) fn storage_gate(&self, id: &str) -> Rc<tokio::sync::Mutex<()>> {
        self.storage_gates
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .clone()
    }
    pub(super) async fn capability(
        &self,
        id: &str,
        generation: &str,
        method: &str,
        mut p: Value,
    ) -> Result<Value> {
        if p.is_null() {
            p = json!({})
        }
        if !p.is_object() {
            return Err("invalid".into());
        }
        let gate = self.storage_gate(id);
        let guard = gate.lock().await;
        if self
            .workers
            .borrow()
            .get(id)
            .is_none_or(|w| w.generation != generation)
        {
            return Err("cancelled".into());
        }
        let grants = self
            .registry
            .borrow()
            .get(id)
            .ok_or("packageDisabled")?
            .grants
            .clone();
        let root = self.root.clone();
        let id = id.to_owned();
        p["op"] = json!(method);
        let result =
            tokio::task::spawn_blocking(move || capabilities::invoke(&root, &id, &grants, p))
                .await
                .map_err(|_| "ioError")?;
        drop(guard);
        result
    }
    async fn preferences(&self) -> Result<Value> {
        let path = self.root.join("preferences.json");
        tokio::task::spawn_blocking(move || {
            if !path.try_exists()? {
                return Ok(Value::Null);
            }
            serde_json::from_slice(&storage::read(&path, STATE_LIMIT)?)
                .map_err(|_| "invalidState".into())
        })
        .await
        .map_err(|_| "ioError")?
    }
    pub(super) async fn setting(&self, id: &str, key: &str) -> Result<Value> {
        let def = {
            let reg = self.registry.borrow();
            let pkg = reg.get(id).ok_or("packageDisabled")?;
            items(pkg.m(), "settings")
                .iter()
                .find(|d| d["id"] == key)
                .ok_or("permissionDenied")?
                .clone()
        };
        Ok(effective(&def, &self.preferences().await?))
    }
    pub(super) async fn committed(&self, win: &str) -> Result<Value> {
        let _guard = self.settings_gate.lock().await;
        let settings = self.preferences().await?;
        let revision = self.settings_revision.get() + 1;
        self.settings_revision.set(revision);
        for (id, w) in self.workers.borrow().iter() {
            if let Some(pkg) = self.registry.borrow().get(id) {
                for def in items(pkg.m(), "settings") {
                    let _=w.peer.notify("settings.changed",json!({"revision":revision,"key":def["id"],"value":effective(def,&settings)}));
                }
            }
        }
        for (id, w) in self.windows.borrow().iter().filter(|(_, w)| !w.paused) {
            if id != win {
                let _ = w
                    .peer
                    .notify("settings.committed", json!({"revision":revision}));
            }
        }
        Ok(Value::Null)
    }
    pub(super) async fn preflight(&self, id: &str, p: &Value) -> Result<()> {
        let old = self.registry.borrow().get(id).cloned();
        let release = match string(p, "action")? {
            "permissions" | "enable" => {
                let old = old.ok_or("extensionMissing")?;
                if p["action"] == "permissions" && !old.enabled {
                    return Err("packageDisabled".into());
                }
                if let Some(e) = old.blocked {
                    return Err(e);
                }
                let grants: Vec<String> =
                    serde_json::from_value(p["grants"].clone()).map_err(|_| "permissionInvalid")?;
                capabilities::validate(old.m(), &grants)?;
                old.current
            }
            "rollback" => old.and_then(|v| v.previous).ok_or("packageInvalid")?,
            "disable" | "remove" | "install" => return Ok(()),
            _ => return Err("invalid".into()),
        };
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || release.verify(&root))
            .await
            .map_err(|_| "ioError")?
    }
}
