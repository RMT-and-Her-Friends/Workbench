//! The consumer can explain and compare recipients without access to the
//! model protocol, a credential or an invocation handle.
use super::*;
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Destination {
    pub provider: String,
    pub connection: String,
    pub recipient: String,
    pub revision: String,
    pub base: String,
    pub model: String,
    pub images: bool,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub id: String,
    pub title: String,
    pub destination: Destination,
    pub primary: bool,
}
fn visible(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
impl Offer {
    pub fn valid(&self) -> bool {
        let d = &self.destination;
        visible(&self.id, 256)
            && visible(&self.title, 128)
            && visible(&d.provider, 128)
            && visible(&d.connection, 128)
            && visible(&d.recipient, 128)
            && visible(&d.revision, 128)
            && visible(&d.base, 2048)
            && visible(&d.model, 256)
    }
}
