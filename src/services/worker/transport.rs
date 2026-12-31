//! One supervisor owns the entire child tree, a single reader and a single
//! writer. Connection state, pending work and task commands belong to the
//! individual channels. A malformed outer frame closes the physical pipe.
use super::*;
use std::collections::BTreeMap;
use std::process::{ChildStdin, ChildStdout};

pub(super) struct Supervisor {
    process: Arc<Process>,
    runner: Option<thread::JoinHandle<()>>,
}

struct Process {
    keyboard: shortcuts::Shared,
    channels: BTreeMap<String, Arc<Connection>>,
    stopping: AtomicBool,
    writer: SyncSender<()>,
    wake: SyncSender<()>,
}

struct Queue {
    connection: Arc<Connection>,
    frames: Receiver<Value>,
    closed: bool,
}

impl Supervisor {
    pub(super) fn start(
        launch: Provider,
        endpoints: Vec<(Provider, Arc<health::Monitor>)>,
        context: &Hub,
        diagnostics: health::Diagnostics,
    ) -> Result<Vec<Worker>, String> {
        let (writer, ready) = mpsc::sync_channel(1);
        let (wake, signal) = mpsc::sync_channel(1);
        let mut channels = BTreeMap::new();
        let mut queues = Vec::new();
        for (provider, monitor) in endpoints {
            if provider.activation != launch.activation
                || provider.multiplexed != launch.multiplexed
                || channels.contains_key(&provider.id)
            {
                return Err("不能混用不同安装或重复的服务连接。".into());
            }
            let (frames, rx) = mpsc::sync_channel(256);
            let tx = control::Mailbox::new(frames, writer.clone());
            let connection = Arc::new(Connection {
                prepared: context.prepared_reviews.clone(),
                client: context
                    .directory
                    .snapshot()
                    .service_client(&provider)
                    .then(|| context.clients.port()),
                controls: Arc::new(control::Controls::for_provider(tx.clone(), &provider)),
                provider,
                monitor,
                tx,
                pending: Pending::default(),
                phase: Phase::default(),
                ping: AtomicBool::new(false),
                wake: wake.clone(),
                output: context.output.clone(),
                directory: context.directory.clone(),
                tools: context.tools.clone(),
                epoch: context.epoch.clone(),
            });
            channels.insert(connection.provider.id.clone(), connection.clone());
            queues.push(Queue {
                connection,
                frames: rx,
                closed: false,
            });
        }
        if !channels
            .get(&launch.id)
            .is_some_and(|c| c.provider.same_endpoint(&launch))
            || (!launch.multiplexed && channels.len() != 1)
        {
            return Err("没有与本次启动匹配的服务连接。".into());
        }
        let process = Arc::new(Process {
            keyboard: context.keyboard.clone(),
            channels,
            stopping: AtomicBool::new(false),
            writer,
            wake,
        });
        let root = context.root.clone();
        let run = process.clone();
        let runner = thread::Builder::new()
            .name(format!("service-{}", launch.activation.name))
            .spawn(move || {
                let result = run.supervise(&launch, &root, queues, ready, signal, diagnostics);
                run.stop();
                for c in run.channels.values() {
                    if result.is_err() {
                        c.monitor.failed("startupFailed");
                    }
                    c.disconnect(
                        result
                            .as_ref()
                            .err()
                            .map(String::as_str)
                            .unwrap_or("服务已断开"),
                    );
                }
                if let Err(error) = result {
                    let details = json!({
                        "plugin":launch.activation.name,
                        "services":run.channels.keys().collect::<Vec<_>>(),
                        "error":error
                    });
                    crate::journal::record("app", "error", "", "服务连接失败", details);
                }
            })
            .map_err(|_| "无法启动服务管理线程")?;
        let supervisor = Arc::new(Self {
            process: process.clone(),
            runner: Some(runner),
        });
        Ok(process
            .channels
            .values()
            .map(|connection| Worker {
                connection: connection.clone(),
                supervisor: supervisor.clone(),
                next: 1,
                health_probe: None,
            })
            .collect())
    }

    pub(super) fn finished(&self) -> bool {
        self.runner.as_ref().is_none_or(|t| t.is_finished())
    }
    pub(super) fn members(&self) -> impl Iterator<Item = &Connection> {
        self.process.channels.values().map(Arc::as_ref)
    }
    pub(super) fn stop(&self) {
        self.process.stop();
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
        if let Some(job) = self.runner.take() {
            let _ = job.join();
        }
    }
}

impl Process {
    fn stop(&self) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        for c in self.channels.values() {
            c.stop();
        }
        let _ = self.writer.try_send(());
        let _ = self.wake.try_send(());
    }

    fn live(&self) -> bool {
        !self.stopping.load(Ordering::Acquire)
    }

    fn write_frame(
        input: &mut ChildStdin,
        provider: &Provider,
        frame: &Value,
    ) -> std::io::Result<()> {
        if provider.multiplexed {
            // IDs have been restricted to ASCII service identifiers.
            writeln!(
                input,
                "{{\"channel\":\"{}\",\"frame\":{frame}}}",
                provider.id
            )?;
        } else {
            writeln!(input, "{frame}")?;
        }
        input.flush()
    }

    fn write(
        &self,
        input: &mut ChildStdin,
        mut queues: Vec<Queue>,
        ready: Receiver<()>,
    ) -> std::io::Result<()> {
        while self.live() {
            let mut progressed = false;
            // Drain priority mailboxes first. A queued call on an unregistered
            // channel consumes neither a permit nor a turn on the pipe.
            for q in &mut queues {
                let c = &q.connection;
                if !c.phase.live() && !q.closed && c.provider.multiplexed {
                    q.closed = true;
                    Self::write_frame(input, &c.provider, &json!({"shutdown":true}))?;
                }
                if !c.phase.online() {
                    continue;
                }
                if let Some(control) = c.controls.next() {
                    Self::write_frame(input, &c.provider, &control)?;
                    progressed = true;
                }
            }
            if progressed {
                continue;
            }
            for q in &queues {
                let c = &q.connection;
                if !c.phase.online() {
                    continue;
                }
                let Ok(mut frame) = q.frames.try_recv() else {
                    continue;
                };
                progressed = true;
                if frame.is_null() {
                    continue;
                }
                if frame["epoch"] == "runtime"
                    && let Some(id) = frame["id"].as_u64()
                    && !c.dispatchable(id, &mut frame)
                {
                    continue;
                }
                Self::write_frame(input, &c.provider, &frame)?;
            }
            if !progressed && ready.recv().is_err() {
                break;
            }
        }
        writeln!(input, "{{\"shutdown\":true}}")?;
        input.flush()
    }

    fn read(&self, output: ChildStdout, single: Option<&str>) -> &'static str {
        let mut reader = BufReader::new(output);
        let mut handlers: HashMap<_, _> = self
            .channels
            .iter()
            .map(|(name, c)| {
                let contract = &c.provider.contract;
                let broker = (!crate::plugins::service::delegation::enabled(contract))
                    .then(|| broker::Broker::new(&c.provider, &self.keyboard));
                let review = contract["operations"]
                    .as_object()
                    .is_some_and(|ops| ops.values().any(|rule| rule["approval"].is_object()));
                (name.as_str(), (c, broker, review))
            })
            .collect();
        while self.live() {
            let mut buf = Vec::new();
            if reader
                .by_ref()
                .take(96 * 1024 * 1024)
                .read_until(b'\n', &mut buf)
                .is_err()
                || buf.last() != Some(&b'\n')
            {
                return "transportClosed";
            }
            let Ok(mut message) = serde_json::from_slice::<Value>(&buf) else {
                return "invalidFrame";
            };
            let (id, frame) = match single {
                Some(id) => (id, message),
                None => {
                    let Some(obj) = message.as_object_mut().filter(|obj| obj.len() == 2) else {
                        return "invalidFrame";
                    };
                    let Some(frame) = obj.remove("frame").filter(Value::is_object) else {
                        return "invalidFrame";
                    };
                    let Some(id) = obj.get("channel").and_then(Value::as_str) else {
                        return "invalidFrame";
                    };
                    (id, frame)
                }
            };
            let Some((c, broker, review)) = handlers.get_mut(id) else {
                return "invalidFrame";
            };
            if !c.phase.live() {
                continue;
            }
            if !c.receive(frame, broker, *review, buf.len()) {
                if c.provider.multiplexed && c.monitor.rejection().is_some() {
                    c.reject();
                    continue;
                }
                return "transportClosed";
            }
        }
        "transportClosed"
    }

    fn hello(
        &self,
        launch: &Provider,
        storage: Option<&crate::plugins::service_storage::Storage>,
    ) -> Result<Value, String> {
        if !launch.multiplexed {
            return launch.hello(storage);
        }
        let channels = self
            .channels
            .iter()
            .map(|(id, c)| Ok((id.clone(), c.provider.hello(None)?)))
            .collect::<Result<serde_json::Map<_, _>, String>>()?;
        Ok(json!({"api":rmt_workbench::platform::RUNTIME_API,"channels":channels}))
    }

    fn supervise(
        self: &Arc<Self>,
        launch: &Provider,
        root: &Path,
        queues: Vec<Queue>,
        ready: Receiver<()>,
        signal: Receiver<()>,
        diagnostics: health::Diagnostics,
    ) -> Result<(), String> {
        let validate = || {
            crate::plugins::validate_runtime_entry(
                &launch.path,
                &launch.activation.name,
                &launch.activation.stamp,
                root,
            )
        };
        let grant = validate()?;
        if grant
            .channels
            .as_ref()
            .map(|g| g.matches(self.channels.keys()))
            != launch.multiplexed.then_some(true)
        {
            return Err("已批准的服务能力发生变化，请重新发现。".into());
        }
        let active = || {
            self.live()
                && self
                    .channels
                    .values()
                    .all(|c| c.directory.snapshot().runtime_enabled(&c.provider))
        };
        if !active() {
            return Err("服务已停用或提供方冲突".into());
        }
        let storage = grant
            .storage
            .as_ref()
            .map(|store| store.open())
            .transpose()?;
        // Copying a large profile may take longer than a refresh. Check the
        // installed bytes, approval and owner again before delivering a path.
        if storage.is_some() && validate()?.storage != grant.storage {
            return Err("准备服务资料期间安装来源发生变化，请重新发现。".into());
        }
        let hello = self.hello(launch, storage.as_ref())?;
        if !active() {
            return Err("准备服务资料期间授权发生变化，请重新发现。".into());
        }
        let mut tree = tree::Tree::spawn(
            launch
                .command()?
                .current_dir(&launch.path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .map_err(|e| format!("无法启动服务 {}，{e}", launch.activation.name))?;
        let stderr = tree.child.stderr.take().unwrap();
        let errors = thread::spawn(move || diagnostics.drain(stderr));
        let mut input = tree.child.stdin.take().unwrap();
        let output = tree.child.stdout.take().unwrap();
        let single = (!launch.multiplexed).then(|| launch.id.clone());
        let deadline = Instant::now() + Duration::from_secs(5);
        let pipe = self.clone();
        let io = thread::spawn(move || {
            // Keep even the first blocking write off the supervisor.
            if writeln!(input, "{hello}")
                .and_then(|_| input.flush())
                .is_err()
            {
                for c in pipe.channels.values() {
                    c.monitor.failed("handshakeClosed");
                }
                pipe.stop();
                return Err("服务启动失败".to_owned());
            }
            let peer = pipe.clone();
            let reader = thread::spawn(move || {
                let reason = peer.read(output, single.as_deref());
                if peer.live() {
                    for c in peer.channels.values().filter(|c| c.phase.live()) {
                        c.monitor
                            .failed(if c.phase.online() || reason == "invalidFrame" {
                                reason
                            } else {
                                "handshakeClosed"
                            });
                    }
                }
                peer.stop();
            });
            let _ = pipe.write(&mut input, queues, ready);
            pipe.stop();
            drop(input);
            reader.join().map_err(|_| "服务读取线程中断".to_owned())
        });
        let mut result = Ok(());
        let mut connected = false;
        while self.live() {
            let now = Instant::now();
            let mut delay = Duration::from_secs(30);
            let mut active = false;
            for c in self.channels.values().filter(|c| c.phase.live()) {
                delay = delay.min(c.expire(now));
                if c.phase.online() {
                    connected = true;
                } else if now >= deadline {
                    let error = format!("{} 的 {} 握手超时", launch.activation.name, c.provider.id);
                    if launch.multiplexed {
                        // Only the first completion can decide registration.
                        if c.monitor.registration.set(Err(error)).is_ok() {
                            c.monitor.failed("handshakeTimeout");
                            c.reject();
                            continue;
                        }
                    } else {
                        c.monitor.failed("handshakeTimeout");
                        result = Err(error);
                        self.stop();
                        break;
                    }
                } else {
                    delay = delay.min(deadline - now);
                }
                active = true;
            }
            if !active {
                break;
            }
            let _ = signal.recv_timeout(delay);
        }
        self.stop();
        if connected {
            let limit = Instant::now() + Duration::from_millis(600);
            while Instant::now() < limit {
                if matches!(tree.child.try_wait(), Ok(Some(_))) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        if !tree.reap() {
            for c in self.channels.values() {
                c.monitor.unconfirmed.store(true, Ordering::Release);
            }
        }
        let transport = io
            .join()
            .unwrap_or_else(|_| Err("服务写入线程中断".to_owned()));
        let _ = errors.join();
        result.and(transport)
    }
}
