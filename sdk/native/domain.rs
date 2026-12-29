//! Shared tool dispatch, identifiers and wire constraints.
use serde::Deserialize;
use serde_json::{Map, Value};
use std::sync::{Arc, atomic::AtomicBool};

pub const CANCELLED: &str = "已取消";
pub const STEP_INPUT_LIMIT: usize = 16 * 1024;

pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

pub const CHANGED: &str = "工具定义已变更，请刷新并重新确认。";
pub fn valid_tool_id(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub type Arguments = Map<String, Value>;
type Invoke = dyn Fn(Arguments, Dispatch<'_>) -> Result<Value, CallError> + Send + Sync;

// A native capability, never a field in a tool schema or persisted input.
pub type ClickCheck<'a> = dyn Fn(&AtomicBool) -> Result<String, CallError> + 'a;
pub struct Dispatch<'a> {
    pub cancelled: &'a AtomicBool,
    pub before_click: Option<&'a ClickCheck<'a>>,
    pub selector: Option<&'a Value>,
}

/// Only an affirmative no-effect result permits replay of a write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    #[default]
    None,
    Applied,
    Unknown,
}

/// The host alone can invalidate a grant. Never derive this decision from
/// plugin text, translated UI strings, or a plugin-supplied error code.
#[derive(Debug, PartialEq, serde::Serialize, Deserialize)]
pub enum CallError {
    // The host rejected this action before handing it to the MCP client.
    // A failed read-only verification may itself have a plugin error.
    NotSent(Box<CallError>),
    Execution(String),
    Timeout(String),
    Reported {
        message: String,
        hint: Option<String>,
        timeout: bool,
        effect: Option<Effect>,
    },
    Changed,
    Cancelled,
}

impl CallError {
    pub fn before_dispatch(self) -> Self {
        match self {
            Self::Changed | Self::NotSent(_) => self,
            error => Self::NotSent(Box::new(error)),
        }
    }

    pub fn effect(&self) -> Option<Effect> {
        match self {
            Self::NotSent(_) => Some(Effect::None),
            Self::Reported { effect, .. } => *effect,
            _ => None,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::NotSent(error) => error.code(),
            Self::Execution(_) | Self::Reported { timeout: false, .. } => "execution_error",
            Self::Timeout(_) | Self::Reported { timeout: true, .. } => "timeout",
            Self::Changed => "permission_error",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::NotSent(error) => error.message(),
            Self::Execution(m) | Self::Timeout(m) => m,
            Self::Reported { message, .. } => message,
            Self::Changed => CHANGED,
            Self::Cancelled => CANCELLED,
        }
    }
}
impl From<String> for CallError {
    fn from(value: String) -> Self {
        Self::Execution(value)
    }
}
impl From<&str> for CallError {
    fn from(value: &str) -> Self {
        Self::Execution(value.into())
    }
}
impl From<CallError> for String {
    fn from(value: CallError) -> Self {
        value.message().to_owned()
    }
}

#[derive(Clone)]
pub struct Entry {
    pub spec: Value,
    pub invoke: Arc<Invoke>,
    pub remember: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
}

impl Entry {
    pub fn call(&self, args: Arguments, cancelled: &AtomicBool) -> Result<Value, CallError> {
        (self.invoke)(
            args,
            Dispatch {
                cancelled,
                before_click: None,
                selector: None,
            },
        )
    }
}
