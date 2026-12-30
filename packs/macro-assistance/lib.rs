//! Data-only macro assistance contract shared by the macro domain's
//! consumer and optional adapters. No service, editor, transport, credentials,
//! tool access, task or file authority is part of the protocol.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

mod destination;
mod input;
mod proposal;
pub use destination::{Destination, Offer};

pub const INVALID: &str = "辅助请求与已选内容不一致，请重新核对。";
pub const REJECTED: &str = "辅助建议超出本次允许的范围，未应用任何更改。";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Purpose {
    Edit,
    Organize,
    Repair,
}

pub struct Review {
    purpose: Purpose,
    // Only these three fields may be disclosed to the selected provider.
    context: Value,
    images: Vec<Value>,
    // Identifiers and bounds remain local and are checked again at adoption.
    ranges: BTreeMap<String, (u64, u64)>,
    events: Vec<u64>,
}

pub fn require(test: bool, reason: &str) -> Result<(), String> {
    test.then_some(()).ok_or_else(|| reason.into())
}

pub fn nonempty(v: &Value, limit: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= limit)
}

pub fn fields(value: &Value, permitted: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|v| v.keys().all(|k| permitted.contains(&k.as_str())))
}

impl Review {
    pub fn purpose(&self) -> Purpose {
        self.purpose
    }
    pub fn context(&self) -> &Value {
        &self.context
    }
    pub fn images(&self) -> &[Value] {
        &self.images
    }
    pub fn ranges(&self) -> &BTreeMap<String, (u64, u64)> {
        &self.ranges
    }

    /// A consumer can retain just what is needed for later selection.
    pub fn discard_disclosed(&mut self) {
        self.images.clear();
        if self.purpose != Purpose::Edit {
            self.context = Value::Null
        }
    }
}
