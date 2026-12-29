//! Tool set selection belongs to the individual AI operation.
use crate::domain::Entry;
use crate::native::mcp::Registry as Host;
use serde_json::Value;

pub struct Registry;
impl Registry {
    pub fn snapshot(&self) -> Value {
        Host.snapshot()
    }
    pub fn skill(&self, command: &str) -> Result<String, String> {
        Host.skill(command)
    }
    pub fn entries(&self) -> Vec<Entry> {
        Host.tools("chat")
    }
    pub fn macro_entries(&self) -> Vec<Entry> {
        Host.tools("macro")
    }
    pub fn recording_entries(&self) -> Vec<Entry> {
        Host.tools("recording")
    }
}
