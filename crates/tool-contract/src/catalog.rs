//! Tool eligibility is a property of the trusted contract. Neither service
//! aliases nor plugin labels grant access. The host still checks the exact
//! grant, approval, definition, connection and policy revision on dispatch.
use crate::{definition::valid_flow, history::History, policy};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    Interactive,
    Automation,
    Recording,
    Monitor,
    View,
}

pub fn manual_action(flow: bool, hint: Option<&Value>) -> bool {
    !flow && !hint.is_some_and(|h| h["macroOnly"] == true || h["trigger"]["mode"] == "event")
}

impl Audience {
    pub fn visible(self, spec: &Value, hint: Option<&Value>) -> bool {
        let flow = spec.get("flow").is_some();
        let group = spec["group"].as_str().unwrap_or_default();
        match self {
            Self::Interactive => !flow && !hint.is_some_and(|h| h["macroOnly"] == true),
            Self::View => group == "external" && manual_action(flow, hint),
            Self::Monitor => !flow && !policy::interactive_only(group),
            Self::Automation | Self::Recording => !policy::interactive_only(group),
        }
    }

    pub fn pin_connection(self) -> bool {
        matches!(self, Self::Monitor | Self::Recording | Self::View)
    }

    // Monitor dependencies are audited bundled rules. A third-party tool
    // with a matching display name cannot opt into this selection.
    pub fn accepts(self, spec: &Value, hint: Option<&Value>, node: Option<&Value>) -> bool {
        if !self.visible(spec, hint) || (spec.get("flow").is_some() && !valid_flow(spec)) {
            return false;
        }
        match (self, node) {
            (Self::Monitor, Some(node)) => {
                let group = spec["group"].as_str().unwrap_or_default();
                let name = spec["name"].as_str().unwrap_or_default();
                policy::bundled_tool(group, name).is_some_and(|rule| rule.monitor_dependency)
                    || ["plugin", "server", "rawName"]
                        .iter()
                        .all(|key| spec[*key].is_string() && spec[*key] == node[*key])
            }
            (Self::Monitor, None) | (_, Some(_)) => false,
            (_, None) => true,
        }
    }

    pub fn decorate(self, spec: &mut Value, hint: Option<&Value>, history: &History) {
        if matches!(self, Self::Automation | Self::Recording | Self::Monitor)
            && let Some(hint) = hint
        {
            spec["macro"] = hint.clone();
        }
        if matches!(self, Self::Automation | Self::Monitor) {
            history.decorate(spec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn manual_and_interactive_sources_respect_action_constraints() {
        let external = json!({"group":"external"});
        let action = json!({"macroOnly":true});
        for audience in [Audience::Interactive, Audience::View] {
            assert!(audience.accepts(&external, None, None));
            assert!(!audience.accepts(&external, Some(&action), None));
            assert!(!audience.accepts(&json!({"flow":{}, "group":"external"}), None, None));
        }
        let event = json!({"trigger":{"mode":"event"}});
        assert!(!Audience::View.accepts(&external, Some(&event), None));
        assert!(Audience::Interactive.accepts(&json!({"group":"conversation"}), None, None));
        for audience in [Audience::Automation, Audience::Recording] {
            assert!(audience.accepts(&external, Some(&action), None));
            assert!(!audience.accepts(&json!({"group":"conversation"}), None, None));
        }
    }

    #[test]
    fn monitors_only_include_the_bound_tool_and_trusted_support_tools() {
        let node = json!({"plugin":"p","server":"s","rawName":"n"});
        let accepts = |spec: &Value| Audience::Monitor.accepts(spec, None, Some(&node));
        assert!(accepts(&node));
        assert!(!accepts(&json!({"plugin":"p","server":"s2","rawName":"n"})));
        assert!(!accepts(&json!({"group":"external","name":"list_windows"})));
        assert!(accepts(&json!({"group":"desktop","name":"list_windows"})));
        assert!(!Audience::Monitor.accepts(&node, None, None));
        assert!(!Audience::Automation.accepts(&node, None, Some(&node)));
    }

    #[test]
    fn external_names_cannot_inherit_a_compiled_confirmation_exception() {
        assert_eq!(
            policy::classify("conversation", "ask_user", false, false, false),
            ("conversation", "question")
        );
        assert_eq!(
            policy::classify("files", "read_file", false, true, true),
            ("files", "chat")
        );
        assert_eq!(
            policy::classify("files", "read_file", false, true, false),
            ("files", "once")
        );
        assert_eq!(
            policy::classify("files", "read_file", true, true, true),
            ("external", "once")
        );
        assert_eq!(
            policy::classify("input", "list_windows", false, true, true).0,
            "desktop"
        );
        assert_eq!(
            policy::classify("input", "list_windows", true, true, true).0,
            "external"
        );
    }
}
