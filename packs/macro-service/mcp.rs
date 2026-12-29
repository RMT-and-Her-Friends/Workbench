//! Match this plugin's tool set aliases to the macro engine.
pub use crate::native::mcp::{Monitor, Registry};
use crate::{domain::Entry, plugins};
use rmcp::model::ToolAnnotations;
use serde_json::Value;

#[path = "../../src/mcp/definition.rs"]
mod definition;
pub(crate) use definition::current_definition;

impl Registry {
    pub fn macro_entries(&self) -> Vec<Entry> {
        self.tools("macro")
    }
    pub fn recording_entries(&self) -> Vec<Entry> {
        self.tools("recording")
    }
    pub fn monitor_entries(&self, node: &Value, monitor: &mut Monitor) -> Vec<Entry> {
        self.monitored_tools("monitor", node, monitor)
    }
}
