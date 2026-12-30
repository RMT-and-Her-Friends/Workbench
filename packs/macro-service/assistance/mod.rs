//! The macro domain owns the data boundary for every kind of advisor.
//! An advisor receives an explicit projection; it never receives the
//! working document, an execution handle or the requested application.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

mod catalog;
mod editor;
mod input;
mod local;
mod locator;
mod proposal;
#[cfg(windows)]
mod scene;
mod session;
pub(crate) use session::Advisors;
crate::native::service_methods! {
    pub(crate) enum Operation("macro"){
        Options=>"advisors",
        Suggest=>"suggest",
        Adopt=>"adoptSuggestion",
        Cancel=>"cancelSuggestion",
        #[cfg(windows)] Capture=>"captureSuggestion",
    }
}
#[cfg(test)]
mod tests;

const INVALID: &str = "辅助请求与已选内容不一致，请重新核对。";
const REJECTED: &str = "辅助建议超出本次允许的范围，未应用任何更改。";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Purpose {
    Edit,
    Organize,
    Repair,
}

struct Review {
    purpose: Purpose,
    // Only these three fields may be disclosed to the selected provider.
    context: Value,
    images: Vec<Value>,
    // Identifiers and bounds remain local and are checked again at adoption.
    ranges: BTreeMap<String, (u64, u64)>,
    events: Vec<u64>,
}

fn require(test: bool, reason: &str) -> Result<(), String> {
    test.then_some(()).ok_or_else(|| reason.into())
}

fn nonempty(v: &Value, limit: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= limit)
}

fn fields(value: &Value, permitted: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|v| v.keys().all(|k| permitted.contains(&k.as_str())))
}
