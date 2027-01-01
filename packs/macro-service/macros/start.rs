//! Manual requests and native triggers use the same validation, approval,
//! execution and logging path. A pending start is also cancellable while
//! preparing its library and tool catalogue.
use super::*;

pub(super) struct Launch<'a> {
    pub root: &'a Path,
    pub method: &'a str,
    pub params: &'a Value,
    pub emit: tasks::Emit,
    pub pending: PendingStart,
    pub started: Option<Value>,
}

impl Manager {
    pub(super) fn start(
        &mut self,
        registry: &Arc<Registry>,
        launch: Launch<'_>,
    ) -> Result<Value, String> {
        let Launch {
            root,
            method,
            params,
            emit,
            pending,
            started,
        } = launch;
        let id = key(&params["id"])?.to_string();
        pending.check()?;
        let picker = method != "macro.run";
        let owner = if picker {
            None
        } else {
            Some(key(&params["macroId"])?)
        };
        self.runs.check_start(&id, owner)?;
        if !picker {
            operation_history::check_new(root, &id, self.access.history_identity())?;
        }
        let slot = owner
            .map(|id| self.runs.tasks.instances.acquire(id))
            .transpose()?;
        let armed = !picker && self.triggers.arm(true);
        let stop_keys = self.triggers.status()["stopKeys"].clone();
        let mut entries = registry.macro_entries();
        let mut permit = access::Permit::default();
        if picker {
            for e in &mut entries {
                if e.spec["strict"] != true
                    && e.spec["readOnly"] == true
                    && e.spec["group"] != "external"
                {
                    e.spec["approval"] = json!(false);
                }
            }
        }
        let pool = self.runs.tasks.clone();
        let mut seconds = 0;
        let mut engine = if method == "macro.locate" {
            Engine::preview_target(&params["target"], entries)?
        } else if picker {
            let (name, group, args) = if method == "macro.controls" {
                let title = &params["title"];
                window::validate(title)?;
                (
                    "list_controls",
                    "uia",
                    json!({"window_id":{"$window":title}}),
                )
            } else {
                ("list_windows", "desktop", json!({}))
            };
            let spec = &entries
                .iter()
                .find(|e| {
                    e.spec["name"] == name && e.spec["group"] == group && e.spec["readOnly"] == true
                })
                .ok_or("请检查窗口和控件树插件是否已启用并允许使用。")?
                .spec;
            let steps = json!([{"kind":"tool","id":name,"plugin":spec["plugin"],"server":spec["server"],"rawName":name,"definition":spec["definition"],"args":args}]);
            Engine::new(&steps, entries)?
        } else {
            if params["revision"] != self.book.revision() {
                return Err(CONFLICT.into());
            }
            let library = self
                .book
                .program(root, params["revision"].as_str().ok_or(CONFLICT)?)?;
            let macro_id = key(&params["macroId"])?;
            if let Err(error) = self.check_run(root, macro_id, params, &mut entries, &mut permit) {
                // Without an editor there is no catalog listener to refresh
                // the timer when its tool or permission becomes unavailable.
                if params.get("trigger").is_some()
                    && self.triggers.automations.contains_key(macro_id)
                {
                    self.refresh_schedule(&entries)?;
                    emit("macro.triggers", self.triggers.status());
                }
                return Err(error);
            }
            permit.check_stop_key(armed)?;
            let mut engine = self
                .triggers
                .prepare(params, macro_id, &library, |args, limit| {
                    seconds = control::limit(&library, macro_id, limit);
                    Engine::from_target(&library, macro_id, entries, args)
                })?;
            engine.shared = self.shared.clone();
            engine.tasks = Some(tasks::Context::root(
                pool.clone(),
                library,
                (registry.clone(), permit.clone()),
                &engine,
                emit.clone(),
                &id,
                macro_id,
            )?);
            engine
        };
        let manual = !picker && params.get("trigger").is_none();
        let debug = (manual && params["debug"] == true).then(Arc::<Debugger>::default);
        let repair = (manual && params["repair"] == true).then(|| engine.enable_repair());
        let controller = debug.clone();
        let approval = engine.approval.clone();
        let control = RunControl::new(&id, &engine.cancelled, seconds, &emit);
        let worker_control = control.clone();
        let job = id.clone();
        let mode = if picker {
            "preview"
        } else if !manual {
            "trigger"
        } else if debug.is_some() {
            "debug"
        } else {
            "manual"
        };
        let name = engine
            .tasks
            .as_ref()
            .map(|ctx| ctx.name.as_str())
            .unwrap_or("");
        let registration = (!picker).then(|| json!({"id":id,"name":name,"macroId":owner,"mode":mode,"revision":params["revision"]}));
        let related = params["runId"]
            .as_str()
            .filter(|_| picker)
            .and_then(|id| self.repair_owner(id).map(|owner| (id, owner)));
        let mut log = log::RunLog::new(
            &id,
            owner.or(related.map(|v| v.1)).unwrap_or_default(),
            name,
            mode,
            None,
        );
        if let Some((trace, _)) = related {
            log.trace = trace.to_owned();
        }
        self.triggers
            .stops
            .activate(pending, &id, &control, !picker && !manual)?;
        // The host must own the run and its control before a worker can
        // publish events or call a tool. In particular the UI needs the
        // automatic job before the first step asks for approval.
        let (release, wait) = std::sync::mpsc::channel();
        let thread = thread::Builder::new()
            .name("macro".into())
            .spawn(move || {
                if wait.recv().is_err() {
                    return;
                }
                if let Some(event) = started
                    && !emit("macro.started", event)
                {
                    worker_control.stop();
                    crate::tasks::unstarted(&job);
                    return;
                }
                let start = std::time::Instant::now();
                if !picker && cfg!(windows) {
                    emit(
                        "macro.hotkey",
                        json!({"id":job,"enabled":armed,"stopKeys":stop_keys}),
                    );
                }
                let (mut result, review) = execute(
                    engine,
                    &log,
                    picker,
                    controller.as_deref(),
                    &worker_control,
                    &emit,
                );
                let end = worker_control.finish(&mut result);
                if end != End::Exited || result.is_err() {
                    pool.stop_descendants(&job);
                }
                done(&emit, &log, &result, review, end, start);
            })
            .map_err(|_| {
                self.triggers.arm(self.runs.running());
                "无法启动宏。"
            })?;
        // The worker is parked. Failure drops the release sender, so it
        // cannot emit a start, run a step, or ask for tool approval.
        if let Some(summary) = registration
            && let Err(error) = self.runs.tasks.admit(&summary, &control)
        {
            control.stop();
            self.triggers.arm(self.runs.running());
            return Err(error);
        }
        if let Some(owner) = owner {
            self.triggers.started_job(
                owner,
                &id,
                params.get("trigger").is_some(),
                self.runs.tasks.instances.available(owner),
            );
        }
        self.runs.by_id.insert(
            id,
            Run {
                _slot: slot,
                permit,
                owner: owner.map(str::to_owned),
                control,
                approval,
                debug,
                repair,
                thread,
            },
        );
        let _ = release.send(());
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract_tests::{event, validate};
    use std::{fs, sync::mpsc};

    #[test]
    fn startup_runs_natively_once_and_registers_the_stop_before_its_first_event() {
        let dir = std::env::temp_dir().join(rmt_runtime::storage::unique());
        fs::create_dir(&dir).unwrap();
        let root = dunce::canonicalize(&dir).unwrap();
        let registry = Arc::new(Registry::open(&root));
        let lib = json!({"version":1,"items":[{"kind":"macro","id":"m","name":"startup",
            "steps":[{"id":"r","kind":"return","value":42}],
            "triggers":[{"id":"t","kind":"startup","enabled":true}]}]});
        let mut book = library::Book::default();
        let (saved, _) = book
            .save(
                &mut Default::default(),
                &root,
                &json!({"revision":"","library":lib}),
            )
            .unwrap();
        let revision = &saved["revision"];
        for mode in ["blocked", "legacy", "native"] {
            let stops = Stops::default();
            let mut manager = Manager::new(
                stops.clone(),
                "a".repeat(64),
                "b".repeat(64),
                Default::default(),
            );
            manager.reload("ui");
            manager
                .handle(
                    &root,
                    &registry,
                    ("macro.open", &Value::Null, None),
                    None,
                    |_, _| true,
                )
                .unwrap();
            // A pre-ledger library is inert until its owner reviews startup.
            if mode == "blocked" {
                assert!(manager.triggers.status()["errors"]["t"].is_string());
                let mut grant = json!({"macroId":"m","revision":revision,"op":"trust"});
                validate("permission", "params", &grant);
                let preview = manager
                    .permission_request(&root, &registry, "macro.permission", &grant)
                    .unwrap();
                validate("permission", "result", &preview);
                grant["ticket"] = preview["ticket"].clone();
                validate("permission", "params", &grant);
                let granted = manager
                    .permission_request(&root, &registry, "macro.permission", &grant)
                    .unwrap();
                validate("permission", "result", &granted);
                assert!(
                    manager
                        .permission_request(&root, &registry, "macro.permission", &grant)
                        .is_err()
                );
            }
            let (tx, rx) = mpsc::channel();
            let cancel = stops.clone();
            let mut request = json!({"revision":revision});
            if mode != "legacy" {
                request["blocked"] = json!(mode == "blocked");
                request["gateVersion"] =
                    json!(stops.gate("ui", revision.as_str(), mode == "blocked", None));
            }
            validate("ready", "params", &request);
            let result = manager
                .handle(
                    &root,
                    &registry,
                    ("macro.ready", &request, None),
                    None,
                    move |name, data| {
                        event(name, &data);
                        // Stop inside the first notification. The actual worker
                        // process must never be started by this unit test.
                        if name == "macro.started" {
                            validate("stop", "params", &json!({"id":data["id"]}));
                            let stopped = cancel.stop("ui", data["id"].as_str().unwrap()).unwrap();
                            validate("stop", "result", &stopped);
                        }
                        tx.send((name.to_owned(), data)).is_ok()
                    },
                )
                .unwrap();
            validate("ready", "result", &result);
            if mode == "legacy" {
                assert!(result.is_null());
                assert_eq!(rx.try_recv().unwrap().0, "macro.trigger");
                assert!(rx.try_recv().is_err());
                assert!(manager.runs.by_id.is_empty());
                continue;
            }
            assert_eq!(result["hostTriggers"], true);
            if mode == "blocked" {
                let gate = json!({"revision":revision,"blocked":false,"gateVersion":stops.gate("ui", revision.as_str(), false, None)});
                validate("triggerGate", "params", &gate);
                let unblocked = manager
                    .handle(
                        &root,
                        &registry,
                        ("macro.triggerGate", &gate, None),
                        None,
                        |_, _| true,
                    )
                    .unwrap();
                validate("triggerGate", "result", &unblocked);
                assert!(rx.try_recv().is_err());
                assert!(manager.runs.by_id.is_empty());
            } else {
                let (first, event) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
                assert_eq!(first, "macro.started");
                assert_eq!(event["macroId"], "m");
                assert_eq!(event["triggerId"], "t");
                assert_eq!(&event["revision"], revision);
                loop {
                    let (name, data) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
                    assert_eq!(data["id"], event["id"]);
                    if name == "macro.done" {
                        assert_eq!(data["cancelled"], true);
                        break;
                    }
                    assert_eq!(name, "macro.hotkey");
                }
            }
            manager
                .handle(
                    &root,
                    &registry,
                    ("macro.ready", &json!({"revision":revision}), None),
                    None,
                    |_, _| panic!("startup replayed"),
                )
                .unwrap();
            assert!(rx.try_recv().is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
