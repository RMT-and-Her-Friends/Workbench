//! A private request/reply pipe for a single macro. No workspace, plugin
//! executable or model credentials are needed by the interpreter.
use super::debug::{Clock, Debugger, Snapshot};
use super::{Action, Engine, Grants, HashMap, Node, StepData, Variables, walk};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const FAILED: &str = "宏执行进程异常退出或通信中断。";

fn send(out: &mut impl Write, value: &impl Serialize) -> Result<(), String> {
    let mut line = serde_json::to_vec(value).map_err(|_| FAILED)?;
    line.push(b'\n');
    out.write_all(&line)
        .and_then(|()| out.flush())
        .map_err(|_| FAILED.into())
}

fn receive<T: DeserializeOwned>(input: &mut impl BufRead) -> Result<T, String> {
    let mut line = String::new();
    input.read_line(&mut line).map_err(|_| FAILED)?;
    serde_json::from_str(&line).map_err(|_| FAILED.into())
}

pub fn serve() -> Result<(), String> {
    let (mut input, mut out) = (io::stdin().lock(), io::stdout().lock());
    let (nodes, debugging): (Vec<Node>, bool) = receive(&mut input)?;
    let mut scope = Variables::new();
    let mut clock = debugging.then(Clock::default);
    walk(&nodes, &mut scope, clock.as_mut(), &mut |node, data| {
        send(&mut out, &Some((&node.id, data)))?;
        receive(&mut input)
    })?;
    send(&mut out, &Value::Null)?;
    if debugging {
        send(&mut out, &Snapshot::new(&scope))?;
    }
    Ok(())
}

fn index<'a>(nodes: &'a [Node], repeated: bool, by_id: &mut HashMap<&'a str, (&'a Node, bool)>) {
    for node in nodes.iter().filter(|n| !n.disabled) {
        by_id.insert(
            &node.id,
            (node, repeated || matches!(node.action, Action::Flow(_))),
        );
        match &node.action {
            Action::If {
                then, otherwise, ..
            } => {
                index(then, repeated, by_id);
                index(otherwise, repeated, by_id);
            }
            Action::Flow(flow) => {
                for branch in flow.branches.values() {
                    index(branch, true, by_id);
                }
            }
            Action::Tool(_)
            | Action::Variable(_)
            | Action::Break
            | Action::Continue
            | Action::Return { .. } => {}
        }
    }
}

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Worker {
    // Watch even during a blocking approval or MCP call. A crash aborts that
    // call, but must not be reported as a user-initiated cancellation.
    fn watch(mut self, cancelled: &AtomicBool, done: mpsc::Receiver<()>) -> Result<(), String> {
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            match self.0.try_wait() {
                Ok(None) => {}
                exit => {
                    // Even a zero exit code is premature without the final
                    // frame. Unblock any outstanding approval before joining.
                    cancelled.store(true, Ordering::Release);
                    if matches!(exit, Ok(Some(status)) if status.success()) && done.recv().is_ok() {
                        return Ok(());
                    }
                    return Err(FAILED.into());
                }
            }
            match done.recv_timeout(Duration::from_millis(15)) {
                Ok(()) => {
                    return if self.0.wait().is_ok_and(|s| s.success()) {
                        Ok(())
                    } else {
                        Err(FAILED.into())
                    };
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Engine {
    pub fn run_in_worker(
        self,
        debug: Option<&Debugger>,
        report: impl Fn(Value) -> bool,
        notify: impl Fn(Value) -> bool,
    ) -> Result<Option<Value>, String> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        cmd.arg("--macro-worker")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
            if let Some(root) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", root);
            }
        }
        let mut worker = Worker(
            cmd.spawn()
                .map_err(|e| format!("无法启动宏执行进程。{e}"))?,
        );
        let mut out = worker.0.stdin.take().ok_or(FAILED)?;
        let mut input = BufReader::new(worker.0.stdout.take().ok_or(FAILED)?);
        let grants = Grants::default();
        let mut run = self.session(&report, &grants, &self.cancelled);
        run.debugging = debug.is_some();
        let mut by_id = HashMap::new();
        index(&self.nodes, false, &mut by_id);
        if let Some(debug) = debug
            && !by_id.values().any(|(node, _)| node.breakpoint)
        {
            debug.enter()?;
        }
        thread::scope(|scope| {
            let (finish, done) = mpsc::channel();
            let cancelled = &self.cancelled;
            let watcher = thread::Builder::new()
                .spawn_scoped(scope, move || worker.watch(cancelled, done))
                .map_err(|e| format!("无法监控宏执行进程。{e}"))?;
            let result = (|| {
                send(&mut out, &(&self.nodes, debug.is_some()))?;
                while let Some((id, data)) = receive::<Option<(String, StepData)>>(&mut input)? {
                    if run.returned.is_some() {
                        return Err(FAILED.into());
                    }
                    if cancelled.load(Ordering::Acquire) {
                        return Err("已取消".into());
                    }
                    let &(node, repeated) = by_id.get(id.as_str()).ok_or(FAILED)?;
                    if let StepData::Inspect(snapshot, internal) = data {
                        let edits = debug
                            .ok_or(FAILED)?
                            .inspect(node, snapshot, internal, cancelled, &notify)?;
                        send(&mut out, &edits)?;
                        continue;
                    }
                    if !repeated && !matches!(data, StepData::Load) {
                        by_id.remove(id.as_str());
                    }
                    let reply = run.dispatch(node, data)?;
                    send(&mut out, &reply)?;
                }
                if debug.is_some() {
                    let snapshot: Snapshot = receive(&mut input)?;
                    notify(snapshot.event("", "finished", 0, ""));
                }
                let _ = finish.send(());
                Ok(run.returned.take())
            })();
            drop(finish);
            watcher.join().map_err(|_| FAILED)??;
            result
        })
    }
}
