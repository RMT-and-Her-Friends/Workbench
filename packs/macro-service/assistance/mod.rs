//! The macro domain owns the data boundary for every kind of advisor.
//! An advisor receives an explicit projection; it never receives the
//! working document, an execution handle or the requested application.
use rmt_macro_assistance::{INVALID, Purpose, REJECTED, Review, fields, nonempty, require};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod catalog;
mod editor;
mod external;
mod local;
mod locator;
#[cfg(windows)]
mod scene;
mod session;
pub(crate) use session::Advisors;
crate::native::service_methods! {
    pub(crate) enum Operation("macro"){
        Options=>"advisors",
        Suggest=>"suggest",
        External=>"externalAdvisors",
        Prepare=>"prepareSuggestion",
        Send=>"sendSuggestion",
        Adopt=>"adoptSuggestion",
        Cancel=>"cancelSuggestion",
        #[cfg(windows)] Capture=>"captureSuggestion",
    }
}
#[cfg(test)]
mod tests;
