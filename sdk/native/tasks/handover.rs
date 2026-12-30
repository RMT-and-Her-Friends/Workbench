//! The credential and any pending business decision belong to the service.
//! An offer is provisional. It becomes usable only if a later request from
//! the host carries the matching interaction on the same task.
use super::*;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub name: String,
    pub stamp: String,
    pub activation_id: String,
}

impl Workspace {
    fn valid(&self) -> bool {
        [&self.name, &self.stamp, &self.activation_id]
            .into_iter()
            .all(|s| (1..=256).contains(&s.len()))
    }
}

pub struct Handover<'a> {
    request: u64,
    id: &'a str,
    task: &'a Task,
    pub from: Workspace,
    pub to: Workspace,
}

impl Handover<'_> {
    pub fn id(&self) -> &str {
        self.id
    }

    /// Return this envelope on the original service connection. The
    /// caller supplies its own new credential, never the previous holder's.
    pub fn accept(self, credential: Value) -> Result<Value, String> {
        if self.task.stop_requested() || credential.is_null() {
            return Err("任务已停止或没有提供业务凭据。".into());
        }
        Ok(json!({"id":self.request,"value":credential,"acceptedHandover":self.id}))
    }
}

impl Task {
    /// A live interaction is scoped to this registration. A local run ID,
    /// an offer or a page-supplied parameter cannot substitute for it.
    pub fn interaction<'a>(&self, frame: &'a Value) -> Option<&'a str> {
        if !self.can_handover || !self.matches_continuation(frame) {
            return None;
        }
        frame["continuation"]["interaction"]
            .as_str()
            .filter(|s| (1..=256).contains(&s.len()))
    }

    pub fn handover<'a>(&'a self, frame: &'a Value) -> Option<Handover<'a>> {
        let current = self.interaction(frame)?;
        let proposed = frame.get("handover")?;
        let id = proposed["id"].as_str()?;
        if id == current
            || !(1..=256).contains(&id.len())
            || self.stop_requested()
            || frame.get("taskOrigin").is_some()
            || frame.get("delegation").is_some()
        {
            return None;
        }
        let from: Workspace = serde_json::from_value(proposed["from"].clone()).ok()?;
        let to: Workspace = serde_json::from_value(proposed["to"].clone()).ok()?;
        if !from.valid() || !to.valid() || from.activation_id == to.activation_id {
            return None;
        }
        Some(Handover {
            request: frame["id"].as_u64().filter(|n| *n > 0)?,
            id,
            task: self,
            from,
            to,
        })
    }
}
