//! Match this plugin's tool set aliases to the macro engine.
pub use crate::native::mcp::Monitor;
use crate::{domain::Entry, native::mcp::Registry as Host};
pub(crate) use rmt_tool_contract::definition::current_definition;
use serde_json::Value;

pub struct Registry;
impl Registry {
    pub fn macro_entries(&self) -> Vec<Entry> {
        Host.tools("macro")
    }
    pub fn recording_entries(&self) -> Vec<Entry> {
        Host.tools("recording")
    }
    pub fn monitor_entries(&self, node: &Value, monitor: &mut Monitor) -> Vec<Entry> {
        Host.monitored_tools("monitor", node, monitor)
    }
}
