//! Tool eligibility is a property of the trusted contract. Neither service
//! aliases nor plugin labels grant access. The host still checks the exact
//! grant, approval, definition, connection and policy revision on dispatch.
use crate::policy;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    Interactive,
    Automation,
    Recording,
    Monitor,
    View,
}

impl Audience {
    /// 工具清单与运行时共用的受众名。声明受众只限制可见范围，不授予调用权。
    pub const NAMES: [&'static str; 5] = [
        Self::Interactive.name(),
        Self::Automation.name(),
        Self::Recording.name(),
        Self::Monitor.name(),
        Self::View.name(),
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Automation => "automation",
            Self::Recording => "recording",
            Self::Monitor => "monitor",
            Self::View => "view",
        }
    }

    pub fn permitted(self, spec: &Value) -> bool {
        let id = self.name();
        spec.get("audiences").is_none_or(|list| {
            list.as_array()
                .is_some_and(|items| items.iter().any(|v| v == id))
        })
    }
    pub fn visible(self, spec: &Value) -> bool {
        let group = spec["group"].as_str().unwrap_or_default();
        self.permitted(spec)
            && match self {
                Self::Interactive => true,
                Self::View => group == "external",
                _ => !policy::interactive_only(group),
            }
    }
    pub fn pin_connection(self) -> bool {
        matches!(self, Self::Monitor | Self::Recording | Self::View)
    }

    // Monitor dependencies are audited bundled rules. A third-party tool
    // with a matching display name cannot opt into this selection.
    pub fn accepts(self, spec: &Value, node: Option<&Value>) -> bool {
        if !self.visible(spec) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn restrictions_never_override_platform_limits() {
        let restricted = json!({"group":"external","audiences":["automation","recording"]});
        for audience in [Audience::Interactive, Audience::View] {
            assert!(audience.accepts(&json!({"group":"external"}), None));
            assert!(!audience.accepts(&restricted, None));
        }
        for audience in [Audience::Automation, Audience::Recording] {
            assert!(audience.accepts(&restricted, None));
            assert!(!audience.accepts(
                &json!({"group":"conversation","audiences":["automation","recording"]}),
                None
            ));
        }
    }

    #[test]
    fn monitors_only_include_the_bound_tool_and_trusted_support_tools() {
        let node = json!({"plugin":"p","server":"s","rawName":"n"});
        let accepts = |spec: &Value| Audience::Monitor.accepts(spec, Some(&node));
        assert!(accepts(&node));
        assert!(!accepts(&json!({"plugin":"p","server":"s2","rawName":"n"})));
        assert!(!accepts(&json!({"group":"external","name":"list_windows"})));
        assert!(accepts(&json!({"group":"desktop","name":"list_windows"})));
        assert!(!Audience::Monitor.accepts(&node, None));
        assert!(!Audience::Automation.accepts(&node, Some(&node)));
    }

    #[test]
    fn external_names_cannot_inherit_a_compiled_confirmation_exception() {
        assert_eq!(
            policy::classify("conversation", "ask_user", false, false, false),
            ("conversation", "question")
        );
        assert_eq!(
            policy::classify("files", "read_file", false, true, true),
            ("files", "session")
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
