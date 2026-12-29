//! Tool set selection belongs to the individual AI operation.
use crate::domain::Entry;
use crate::native::mcp::Registry as Host;
use serde_json::Value;

pub struct Registry;
impl Registry {
    pub fn snapshot(&self) -> Value {
        let mut snapshot = Host.snapshot();
        let source = snapshot["policyDomains"]
            .as_array()
            .and_then(|domains| {
                domains
                    .iter()
                    .find(|d| d["service"] == "ai" && d["set"] == "interactive")?["id"]
                    .as_str()
            })
            .map(str::to_owned);
        if let Some(tools) = snapshot.get_mut("tools").and_then(Value::as_array_mut) {
            tools.retain_mut(|tool| {
                if tool["group"] == "skill" {
                    return true;
                }
                let Some(policy) = source
                    .as_ref()
                    .and_then(|id| tool["policies"].get(id))
                    .and_then(Value::as_object)
                    .cloned()
                else {
                    return false;
                };
                tool.as_object_mut().unwrap().extend(policy);
                true
            });
        }
        snapshot
    }
    pub fn skill(&self, command: &str) -> Result<String, String> {
        Host.skill(command)
    }
    pub fn entries(&self) -> Vec<Entry> {
        Host.tools("chat")
    }
}
