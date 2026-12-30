//! Capability handles live in the host. Processes only see indices scoped to
//! their connection. A click guard is re-entered at dispatch, never cached.
use super::*;
use crate::domain::{
    CallError, DISPATCH_EVIDENCE_VERSION, Dispatch, Effect, Entry, OperationAttempt,
};
use crate::tool_grants::{ToolGrant, ToolSet};
use std::sync::atomic::{AtomicBool, Ordering};
struct Flight {
    cancel: Arc<AtomicBool>,
    check: mpsc::Sender<Value>,
}
impl Drop for Flight {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}
pub(super) struct Broker<'a> {
    provider: &'a Provider,
    tool_sets: HashMap<String, ToolGrant>,
    input: Option<DesktopKeys>,
    batches: HashMap<u64, Arc<Vec<Entry>>>,
    monitors: HashMap<u64, crate::mcp::Monitor>,
    running: Arc<Mutex<HashMap<u64, Flight>>>,
}
impl Drop for Broker<'_> {
    fn drop(&mut self) {
        self.running.lock().unwrap().clear()
    }
}
#[derive(Default)]
struct DesktopKeys {
    listener: Option<shortcuts::Emergency>,
    ordinary: shortcuts::Hotkeys,
    registered: std::collections::HashSet<String>,
}
impl DesktopKeys {
    fn handle(&mut self, controls: &Arc<control::Controls>, v: &Value) -> Result<Value, String> {
        let key = v["key"].as_str().unwrap_or_default();
        match v["action"].as_str() {
            Some("arm") if self.listener.is_none() => {
                let controls = controls.clone();
                self.listener = Some(
                    shortcuts::Emergency::listen(move || controls.emergency())
                        .ok_or("急停快捷键不可用")?,
                );
            }
            Some("release") => self.listener = None,
            Some("register") if key != shortcuts::STOP => {
                self.ordinary.register(key)?;
                self.registered.insert(key.to_owned());
            }
            Some("unregister") => {
                self.ordinary.unregister(key);
                self.registered.remove(key);
            }
            Some("held") if self.registered.contains(key) => {
                return Ok(json!(shortcuts::Hotkeys::held(key)));
            }
            Some("drain") => {
                return Ok(Value::Array(
                    self.ordinary
                        .drain()
                        .into_iter()
                        .map(|e| {
                            let _ = e.at;
                            json!([e.key, e.tick])
                        })
                        .collect(),
                ));
            }
            _ => return Err("未授权的快捷键请求".into()),
        }
        Ok(Value::Null)
    }
}
impl<'a> Broker<'a> {
    pub fn new(provider: &'a Provider) -> Self {
        Self {
            provider,
            tool_sets: ToolGrant::parse(&provider.contract["toolSets"]).unwrap_or_default(),
            input: (provider.contract["shortcuts"] == true).then(DesktopKeys::default),
            batches: HashMap::new(),
            monitors: HashMap::new(),
            running: Default::default(),
        }
    }
    fn authorize(&self, op: &str) -> Result<(), String> {
        let permission = match op {
            "snapshot" | "skill" => "tools.catalog",
            "remember" => "tools.remember",
            "log" => "journal.write",
            // Entries and shortcuts are checked against the precise grant below.
            // An invocation can only reference a batch issued on this connection.
            _ => return Ok(()),
        };
        if !self.provider.permissions.contains(permission) {
            return Err(format!("未声明服务权限 {permission}"));
        }
        Ok(())
    }
    // A full reply queue means this connection can no longer make progress.
    // End it instead of blocking the protocol reader and losing cancellation.
    pub fn handle(
        &mut self,
        registry: &Arc<Registry>,
        out: &control::Mailbox,
        controls: &Arc<control::Controls>,
        mut v: Value,
    ) -> bool {
        let reply = v["rpc"].is_u64();
        let id = v["rpc"].as_u64().unwrap_or_default();
        let key = v["batch"].as_u64().unwrap_or_default();
        let op = v["op"].as_str().unwrap_or_default().to_owned();
        let result = (|| -> Result<Option<Value>, String> {
            self.authorize(&op)?;
            // The service can cache a batch long before the pause, so the
            // decision belongs here at each use. Previously admitted calls
            // keep their cancellation, verification and status channels.
            let work = match op.as_str() {
                "release" | "cancel" | "checked" | "toolStatus" | "log" => None,
                "shortcuts"
                    if matches!(
                        v["action"].as_str(),
                        Some("release" | "unregister" | "held" | "drain")
                    ) =>
                {
                    None
                }
                _ => {
                    self.provider.activation.admission()?;
                    Some(controls.tool_work()?)
                }
            };
            match op.as_str() {
                "shortcuts" => self
                    .input
                    .as_mut()
                    .ok_or("未授权系统输入")?
                    .handle(controls, &v)
                    .map(Some),
                "log" => {
                    let s = |k: &str| v[k].as_str().unwrap_or_default();
                    let _scope = crate::trace::enter_scope(s("scope"));
                    crate::journal::record(
                        crate::journal::service_source(&self.provider.id),
                        s("level"),
                        s("trace"),
                        s("message"),
                        v["detail"].clone(),
                    );
                    Ok(None)
                }
                "snapshot" => Ok(Some(registry.snapshot())),
                "skill" => {
                    let command = v["command"].as_str().ok_or("缺少技能指令")?;
                    Ok(Some(Value::String(registry.skill(command)?)))
                }
                "toolStatus" => {
                    let mode = v["mode"].as_str().ok_or("缺少工具集")?;
                    let grant = self.tool_sets.get(mode).ok_or("未知工具集")?;
                    let id = v["operationId"].as_str().ok_or("缺少工具操作编号")?;
                    Ok(Some(json!(registry.operation_status(
                        self.provider,
                        grant,
                        id
                    )?)))
                }
                "entries" => {
                    let mode = v["mode"].as_str().ok_or("缺少工具集")?;
                    if self.batches.len() >= 256 && !self.batches.contains_key(&key) {
                        return Err("未释放的工具集过多".into());
                    }
                    let grant = self.tool_sets.get(mode).ok_or("未知工具集")?;
                    let monitor = if grant.set == ToolSet::Monitor {
                        let id = v["monitor"][1].as_u64().ok_or("监控参数无效")?;
                        Some((&v["monitor"][0], self.monitors.entry(id).or_default()))
                    } else {
                        None
                    };
                    let entries = registry.service_entries(self.provider, grant, monitor)?;
                    let list = entries
                        .iter()
                        .map(|e| json!({"spec":e.spec,"remember":self.provider.permissions.contains("tools.remember") && e.remember.is_some()}))
                        .collect();
                    self.batches.insert(key, Arc::new(entries));
                    Ok(Some(Value::Array(list)))
                }
                "release" => {
                    self.batches.remove(&key);
                    self.monitors.remove(&key);
                    Ok(None)
                }
                "cancel" | "checked" => {
                    if let Some(job) = self.running.lock().unwrap().get(&id) {
                        if op == "cancel" {
                            job.cancel.store(true, Ordering::Release)
                        } else {
                            let _ = job.check.send(v["result"].take());
                        }
                    }
                    Ok(None)
                }
                "invoke" | "remember" => {
                    let index = v["index"].as_u64().ok_or("无效工具")? as usize;
                    let entries = self
                        .batches
                        .get(&key)
                        .filter(|a| index < a.len())
                        .ok_or("工具已过期")?
                        .clone();
                    let entry = &entries[index];
                    if op == "remember" {
                        entry.remember.as_ref().ok_or("不能保存")?()?;
                        return Ok(Some(Value::Null));
                    }
                    let args =
                        serde_json::from_value(v["args"].take()).map_err(|_| "工具参数无效")?;
                    let operation: Option<OperationAttempt> =
                        serde_json::from_value(v["operation"].take())
                            .map_err(|_| "工具操作编号无效")?;
                    if operation.as_ref().is_some_and(|attempt| !attempt.valid()) {
                        return Err("工具操作编号无效".into());
                    }
                    let running = self.running.clone();
                    let cancel = Arc::new(AtomicBool::new(false));
                    let (check, rx) = mpsc::channel();
                    {
                        let mut flights = running.lock().unwrap();
                        if flights.len() >= 256 || flights.contains_key(&id) {
                            return Err("工具请求重复或过多".into());
                        }
                        flights.insert(
                            id,
                            Flight {
                                check,
                                cancel: cancel.clone(),
                            },
                        );
                    }
                    let out = out.clone();
                    thread::spawn(move || {
                        let _work = work;
                        let guard = |cancel: &AtomicBool| -> Result<String, CallError> {
                            out.send(json!({"rpc":id,"check":true}))
                                .map_err(|_| CallError::Cancelled)?;
                            while !cancel.load(Ordering::Acquire) {
                                match rx.recv_timeout(Duration::from_millis(30)) {
                                    Ok(val) => {
                                        return serde_json::from_value(val)
                                            .unwrap_or(Err(CallError::Changed));
                                    }
                                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                    _ => break,
                                }
                            }
                            Err(CallError::Cancelled)
                        };
                        let _scope =
                            crate::trace::enter_scope(v["scope"].as_str().unwrap_or_default());
                        let mut result =
                            crate::trace::with(v["trace"].as_str().unwrap_or_default(), || {
                                (entries[index].invoke)(
                                    args,
                                    Dispatch {
                                        cancelled: &cancel,
                                        operation: operation.as_ref(),
                                        before_click: if v["check"] == true {
                                            Some(&guard)
                                        } else {
                                            None
                                        },
                                        selector: v.get("selector").filter(|s| !s.is_null()),
                                    },
                                )
                            });
                        // Older consumers treat a bare "none" as host proof.
                        // Preserve NotSent (including a check's own report),
                        // but never give a legacy writer that ambiguous label.
                        if v["evidenceVersion"] != DISPATCH_EVIDENCE_VERSION
                            && entries[index].spec["readOnly"] != true
                            && let Err(CallError::Reported { effect, .. }) = &mut result
                            && *effect == Some(Effect::None)
                        {
                            *effect = Some(Effect::Unknown);
                        }
                        running.lock().unwrap().remove(&id);
                        let _ = out.send(json!({"rpc":id,"result":result}));
                    });
                    Ok(None)
                }
                _ => Err("未知平台操作".into()),
            }
        })();
        let msg = match result {
            Ok(None) => return true,
            Ok(Some(value)) => json!({"rpc":id,"result":value}),
            Err(error) => json!({"rpc":id,"error":error}),
        };
        !reply || out.try_send(msg).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> Provider {
        Provider::from_spec(
            Activation::sample("sample", "stamp"),
            Path::new("package"),
            None,
            &json!({"provides":{"transfer":1},"contract":{
                "requires":["transfer.run"],
                "toolSets":{"selected":"automation"}
            }}),
        )
        .unwrap()
    }

    #[test]
    fn a_batch_obtained_before_a_drain_cannot_start_work_during_the_hold() {
        let root = std::env::temp_dir().join(rmt_workbench::storage::unique());
        let (directory, _) = Directory::open(&root);
        let (registry, _) = Registry::new(&root, directory.snapshot(), None);
        let (tx, rx) = mpsc::sync_channel(8);
        let tx = control::Mailbox::new(tx, mpsc::sync_channel(1).0);
        let controls = Arc::new(control::Controls::new(tx.clone()));
        let p = provider();
        let mut broker = Broker::new(&p);
        let ran = Arc::new(AtomicBool::new(false));
        let called = ran.clone();
        broker.batches.insert(
            1,
            Arc::new(vec![Entry {
                spec: json!({"readOnly":true}),
                invoke: Arc::new(move |_, _| {
                    called.store(true, Ordering::Release);
                    Ok(json!(42))
                }),
                remember: None,
            }]),
        );
        let invoke = |broker: &mut Broker| {
            let request = json!({"op":"invoke","rpc":2,"batch":1,"index":0,"args":{}});
            assert!(broker.handle(&registry, &tx, &controls, request));
            rx.recv_timeout(Duration::from_secs(3)).unwrap()
        };
        let hold = controls.begin_drain().unwrap();
        let reply = invoke(&mut broker);
        assert!(
            reply["error"].as_str().is_some_and(|s| s.contains("停用")),
            "{reply}"
        );
        assert!(!ran.load(Ordering::Acquire));
        drop(hold);
        assert_eq!(invoke(&mut broker)["result"]["Ok"], 42);
        assert!(ran.load(Ordering::Acquire));
    }

    #[test]
    fn only_evidence_aware_consumers_receive_a_raw_no_effect_report_for_a_write() {
        let root = std::env::temp_dir().join(rmt_workbench::storage::unique());
        let (directory, _) = Directory::open(&root);
        let (registry, _) = Registry::new(&root, directory.snapshot(), None);
        let (tx, rx) = mpsc::sync_channel(8);
        let tx = control::Mailbox::new(tx, mpsc::sync_channel(1).0);
        let controls = Arc::new(control::Controls::new(tx.clone()));
        let p = provider();
        let mut broker = Broker::new(&p);
        let entry = Entry {
            spec: json!({"readOnly":false}),
            invoke: Arc::new(|_, _| {
                Err(CallError::Reported {
                    message: "provider error".into(),
                    hint: None,
                    timeout: false,
                    effect: Some(Effect::None),
                })
            }),
            remember: None,
        };
        broker.batches.insert(1, Arc::new(vec![entry]));
        for (version, expected) in [(None, "unknown"), (Some(1), "none"), (Some(2), "unknown")] {
            let mut request = json!({"op":"invoke","rpc":1,"batch":1,"index":0,"args":{}});
            if let Some(version) = version {
                request["evidenceVersion"] = json!(version);
            }
            assert!(broker.handle(&registry, &tx, &controls, request));
            let reply = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(reply["result"]["Err"]["Reported"]["effect"], expected);
        }
    }

    #[test]
    fn broker_grants_are_scoped_to_the_current_provider() {
        let provider = provider();
        let limited = Broker::new(&provider);
        assert_eq!(limited.tool_sets["selected"].set, ToolSet::Automation);
        assert!(limited.input.is_none());
        for op in ["log", "snapshot", "skill", "remember"] {
            assert!(limited.authorize(op).is_err());
        }
        let mut provider = provider.clone();
        provider.permissions.insert("tools.catalog".into());
        provider.permissions.insert("journal.write".into());
        provider.contract["shortcuts"] = json!(true);
        let richer = Broker::new(&provider);
        assert!(richer.input.is_some());
        assert!(richer.authorize("log").is_ok());
        assert!(richer.authorize("snapshot").is_ok());
        assert!(richer.authorize("skill").is_ok());
        assert!(richer.authorize("remember").is_err());
        assert!(limited.authorize("snapshot").is_err());
    }
}
