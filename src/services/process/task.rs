//! A project pipeline owns one connection and one execution. Registration
//! goes to the same session ledger as stdio producers, before creating the
//! output directory or spawning a worker. Nothing waits on a window.
use super::{Output, Report, Sender, Value, json, mpsc};
use rmt_protocol::tasks::{AdmissionReceipt, AdmissionState};

pub(super) struct Run {
    pub id: String,
    pub task_id: String,
    pub control: Sender,
    commands: mpsc::Receiver<Value>,
    source: String,
    initiator: String,
    output: Output,
}

impl Run {
    pub fn admit(
        output: &Output,
        caller: &crate::plugins::Activation,
        name: &str,
    ) -> Result<Self, String> {
        let plugin = &caller.name;
        let (control, commands) = mpsc::sync_channel(4);
        let mut run = Self {
            id: rmt_workbench::storage::unique(),
            task_id: String::new(),
            source: format!("process:{plugin}"),
            initiator: caller.id().into(),
            output: output.clone(),
            control,
            commands,
        };
        run.report(
            json!({"start":true,"name":name,"owner":plugin,"kind":"构建与测试",
            "state":"queued","canStop":true,"stage":"准备","traceId":run.id}),
        );
        // Local delivery is synchronous. If a receipt was lost, only
        // query the original registration. Never publish a second start.
        let reply = run.commands.try_recv().or_else(|_| {
            run.report(json!({"query":true}));
            run.commands.try_recv()
        });
        if let Ok(frame) = reply
            && let Ok(AdmissionReceipt {
                request: 1,
                status: AdmissionState::Active { task_id },
            }) = serde_json::from_value(frame["taskAdmission"].clone())
            && !task_id.is_empty()
        {
            run.task_id = task_id;
            return Ok(run);
        }
        run.report(json!({"state":"stopped","result":"任务未开始"}));
        Err("未确认任务登记，项目未启动。".into())
    }

    pub fn report(&self, mut data: Value) {
        data["id"] = json!(1);
        data["source"] = json!(self.source);
        data["runId"] = json!(self.id);
        self.deliver(Some(data));
    }

    pub fn stopped(&self, wait: std::time::Duration) -> bool {
        !matches!(
            self.commands.recv_timeout(wait),
            Err(mpsc::RecvTimeoutError::Timeout)
        )
    }

    fn deliver(&self, data: Option<Value>) {
        self.output.task(Report {
            instance: self.id.clone(),
            channel: crate::services::TaskChannel::Process(
                self.control.clone(),
                Some(self.initiator.clone()),
            ),
            data,
        });
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // Also covers a failed setup or an executor exiting without a result.
        self.deliver(None);
    }
}
