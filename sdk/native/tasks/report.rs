//! The service describes its work. Identity, routing, registration and
//! terminal state are reserved to the connection and execution handle.
use super::{Outcome, Task};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Stop,
    Pause,
    Resume,
}

#[derive(Clone, Copy, Debug)]
pub struct Description<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub owner: Option<&'a str>,
    pub trace_id: Option<&'a str>,
    pub parent_id: Option<&'a str>,
    pub parent_name: Option<&'a str>,
    pub detached: bool,
    pub save_as: Option<&'a str>,
}

impl<'a> Description<'a> {
    pub fn new(name: &'a str, kind: &'a str) -> Self {
        Self {
            name,
            kind,
            owner: None,
            trace_id: None,
            parent_id: None,
            parent_name: None,
            detached: false,
            save_as: None,
        }
    }

    pub(super) fn queued(&self) -> Value {
        json!({"start":true, "state":"queued", "canStop":true,
            "name":self.name.chars().take(512).collect::<String>(),
            "kind":self.kind.chars().take(128).collect::<String>(),
            "owner":self.owner, "traceId":self.trace_id, "parentId":self.parent_id,
            "parentName":self.parent_name, "detached":self.detached, "saveAs":self.save_as})
    }
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    #[default]
    Running,
    Checking,
    Approval,
    Pausing,
    Paused,
}

/// Omitted fields retain their last value. Sequence numbers order control
/// acknowledgements from workers that reach a pause point concurrently.
#[derive(Clone, Copy, Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress<'a> {
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_pause: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_resume: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
}

impl Task {
    pub fn update(&self, progress: Progress<'_>) -> bool {
        !self.stop_requested() && self.send(json!(progress))
    }

    pub fn progress(&self, stage: &str, step: u64) -> bool {
        self.update(Progress {
            stage: Some(stage),
            step: Some(step),
            ..Default::default()
        })
    }

    /// Consume the execution handle. A stop request alone is not a result.
    pub fn finish(self, outcome: Outcome, result: &str) -> bool {
        self.finish_with_timing(outcome, result, None, false)
    }

    pub fn finish_with_timing(
        mut self,
        outcome: Outcome,
        result: &str,
        ms: Option<u64>,
        timed_out: bool,
    ) -> bool {
        let state = match outcome {
            Outcome::Success => "success",
            Outcome::Stopped => "stopped",
            Outcome::Error => "error",
        };
        self.finished = true;
        self.send(json!({"state":state,"result":result,"ms":ms,"timedOut":timed_out}))
    }
}
