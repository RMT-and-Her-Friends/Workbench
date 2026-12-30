//! A private request/reply pipe for a single macro. No workspace, plugin
//! executable or model credentials are needed by the interpreter.
use super::calls::{Children, stack_value, visit};
use super::debug::{Clock, Debugger, Snapshot};
use super::{Action, Control, Engine, Fault, Grants, HashMap, Node, StepData, initial_scope, walk};
use crate::macros::{RunControl, tasks::Context};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    cell::Cell,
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
    let (nodes, children, parameters, debugging): (Vec<Node>, Children, Option<Value>, bool) =
        receive(&mut input)?;
    let mut scope = initial_scope(parameters);
    let host_paused = Cell::default();
    let mut clock = Clock::new(debugging, &host_paused);
    let result = walk(
        &nodes,
        &children,
        &mut scope,
        Some(&mut clock),
        &mut |node, data| {
            send(&mut out, &Some((&node.id, data))).map_err(Fault::fatal)?;
            let (paused, result) = receive(&mut input).map_err(Fault::fatal)?;
            host_paused.set(paused);
            result
        },
    )
    .map_err(|error| error.message);
    send(&mut out, &Value::Null)?;
    send(&mut out, &result)?;
    if debugging && result.is_ok() {
        send(&mut out, &Snapshot::new(&scope))?;
    }
    Ok(())
}

fn index(nodes: &[Node]) -> HashMap<&str, (&Node, bool)> {
    let mut by_id = HashMap::new();
    visit(nodes, 1, false, &mut |node, _, repeated| {
        by_id.insert(node.id.as_str(), (node, repeated));
    });
    by_id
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
    fn watch(
        mut self,
        cancelled: &AtomicBool,
        control: &RunControl,
        tasks: Option<&Context>,
        done: mpsc::Receiver<()>,
    ) -> Result<(), String> {
        loop {
            if control.expire()
                && let Some(tasks) = tasks
            {
                tasks.stop_descendants();
            }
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
    pub(crate) fn run_in_worker(
        self,
        debug: Option<&Debugger>,
        control: &RunControl,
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
            // env_clear drops the service PATH. On clean Windows installations
            // the VC runtime lives beside the host, not beside this worker.
            if let Some(dir) = std::env::var_os("RMT_RUNTIME_DIR")
                && std::path::Path::new(&dir).is_absolute()
                && let Ok(path) = std::env::join_paths([dir])
            {
                cmd.env("PATH", path);
            }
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
        let checkpoint = || control.checkpoint();
        let mut run = self.session(&report, &grants, &self.cancelled);
        run.tools.set_checkpoint(&checkpoint);
        run.debugging = debug.is_some();
        let root = index(&self.nodes);
        let children: HashMap<_, _> = self
            .children
            .iter()
            .map(|(id, child)| (id.as_str(), index(&child.nodes)))
            .collect();
        if let Some(debug) = debug
            && !root
                .values()
                .chain(children.values().flat_map(|map| map.values()))
                .any(|(node, _)| node.breakpoint)
        {
            debug.enter()?;
        }
        thread::scope(|scope| {
            let (finish, done) = mpsc::channel();
            let cancelled = &self.cancelled;
            let tasks = self.tasks.as_ref();
            let watcher = thread::Builder::new()
                .spawn_scoped(scope, move || worker.watch(cancelled, control, tasks, done))
                .map_err(|e| format!("无法监控宏执行进程。{e}"))?;
            let result = (|| {
                send(
                    &mut out,
                    &(
                        &self.nodes,
                        &self.children,
                        &self.parameters,
                        debug.is_some(),
                    ),
                )?;
                // Node IDs are unique only within one macro. The host selects
                // the target from its own checked call node, never from the pipe.
                let mut scopes = vec![root];
                while let Some((id, data)) = receive::<Option<(String, StepData)>>(&mut input)? {
                    if cancelled.load(Ordering::Acquire) {
                        return Err("已取消".into());
                    }
                    if matches!(data, StepData::Leave(_)) {
                        scopes.pop().ok_or(FAILED)?;
                    }
                    let by_id = scopes.last_mut().ok_or(FAILED)?;
                    let &(node, repeated) = by_id.get(id.as_str()).ok_or(FAILED)?;
                    if let StepData::Inspect(snapshot, internal) = data {
                        let edits = debug.ok_or(FAILED)?.inspect(
                            node,
                            snapshot,
                            internal,
                            run.stack.len(),
                            cancelled,
                            &|mut event| {
                                if let Some(stack) = stack_value(&run.stack) {
                                    event["stack"] = stack;
                                }
                                notify(event)
                            },
                        )?;
                        send(&mut out, &(run.tools.paused(), Ok::<_, Fault>(edits)))?;
                        continue;
                    }
                    let enter = matches!(data, StepData::Enter(_));
                    if !repeated && !enter && !matches!(data, StepData::Load | StepData::Handler(_))
                    {
                        by_id.remove(id.as_str());
                    }
                    let reply = run.dispatch(node, data);
                    if let Err(error) = &reply
                        && error.is_fatal()
                    {
                        return Err(error.message.clone());
                    }
                    if enter
                        && reply.is_ok()
                        && let Action::Call(call) = &node.action
                    {
                        scopes.push(children.get(call.macro_id.as_str()).ok_or(FAILED)?.clone());
                    }
                    send(&mut out, &(run.tools.paused(), &reply))?;
                }
                if !run.stack.is_empty() {
                    return Err(FAILED.into());
                }
                let outcome: Result<Control, String> = receive(&mut input)?;
                if debug.is_some() && outcome.is_ok() {
                    let snapshot: Snapshot = receive(&mut input)?;
                    notify(snapshot.event("", "finished", 0, ""));
                }
                let _ = finish.send(());
                outcome.map(Control::returned)
            })();
            drop(finish);
            watcher.join().map_err(|_| FAILED)??;
            result.map_err(|error| run.child_error(error))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{DispatchEvidence, Effect};
    use crate::tool_executor::ToolFailure;
    use serde_json::json;

    #[test]
    fn worker_replies_keep_recoverable_error_metadata_even_for_cancellation_text() {
        let reply = |code| ToolFailure {
            code,
            message: "已取消".into(),
            evidence: DispatchEvidence::Responded {
                reported: Some(Effect::Applied),
            },
            read_only: false,
        };
        for code in ["execution_error", "timeout"] {
            let fault = Fault::tool(reply(code));
            assert!(!fault.is_fatal());
            let mut pipe = Vec::new();
            send(&mut pipe, &(Duration::ZERO, Err::<Value, _>(&fault))).unwrap();
            let (_, result): (Duration, Result<Value, Fault>) =
                receive(&mut pipe.as_slice()).unwrap();
            let decoded = result.unwrap_err();
            assert!(!decoded.is_fatal());
            assert_eq!(decoded.effect(), Effect::Applied);
            assert_eq!(json!(decoded), json!(fault));
        }
        for code in ["denied", "permission_error", "cancelled"] {
            assert!(Fault::tool(reply(code)).is_fatal());
        }
    }
}
