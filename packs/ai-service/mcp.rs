//! Tool set selection belongs to the individual AI operation.
use crate::domain::Entry;
pub use crate::native::mcp::Registry;
impl Registry {
    pub fn entries(&self) -> Vec<Entry> {
        self.tools("chat")
    }
    pub fn macro_entries(&self) -> Vec<Entry> {
        self.tools("macro")
    }
    pub fn recording_entries(&self) -> Vec<Entry> {
        self.tools("recording")
    }
}
