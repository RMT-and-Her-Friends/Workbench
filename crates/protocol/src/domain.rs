//! Shared tool dispatch, identifiers and wire constraints.
use serde::Deserialize;
use serde_json::{Map, Value};
use std::sync::{Arc, atomic::AtomicBool};

pub const CANCELLED: &str = "已取消";
pub const STEP_INPUT_LIMIT: usize = 16 * 1024;
/// The caller distinguishes host pre-dispatch failures from provider claims.
pub const DISPATCH_EVIDENCE_VERSION: u64 = 1;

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

/// Correlation only. Possession of an operation ID never grants access to
/// another caller's receipt or permission to dispatch a new attempt.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationAttempt {
    pub id: String,
    pub number: u32,
}

impl OperationAttempt {
    pub fn valid_id(id: &str) -> bool {
        id.len() == 32 && valid_tool_id(id)
    }
    pub fn valid(&self) -> bool {
        Self::valid_id(&self.id) && self.number != 0
    }
}

// A native capability, never a field in a tool schema or persisted input.
pub type ClickCheck<'a> = dyn Fn(&AtomicBool) -> Result<String, CallError> + 'a;
pub struct Dispatch<'a> {
    pub cancelled: &'a AtomicBool,
    pub operation: Option<&'a OperationAttempt>,
    pub before_click: Option<&'a ClickCheck<'a>>,
    pub selector: Option<&'a Value>,
}

/// An effect label alone carries no authority to repeat an operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    None,
    Applied,
    #[default]
    Unknown,
}

/// Evidence about the action itself. In particular a precondition may have
/// contacted another provider without dispatching the requested action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(tag = "delivery", rename_all = "camelCase")]
pub enum DispatchEvidence {
    NotSent,
    #[default]
    Unconfirmed,
    Responded {
        #[serde(skip_serializing_if = "Option::is_none")]
        reported: Option<Effect>,
    },
}

impl DispatchEvidence {
    /// Conservative projection for existing effect displays. The original
    /// provider report remains distinct from a host observation of delivery.
    pub fn effect(self, read_only: bool) -> Effect {
        match self {
            Self::NotSent => Effect::None,
            Self::Responded {
                reported: Some(Effect::Applied),
            } => Effect::Applied,
            Self::Responded {
                reported: Some(Effect::Unknown),
            } => Effect::Unknown,
            _ if read_only => Effect::None,
            _ => Effect::Unknown,
        }
    }
}

/// These are observations of transport, not proof of a business commit.
/// Unresolved includes an interrupted host and a pending response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttemptState {
    Unresolved,
    Returned,
    Failed,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttemptReceipt {
    pub number: u32,
    pub started_at: u64,
    pub state: AttemptState,
    pub evidence: DispatchEvidence,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationReceipt {
    pub id: String,
    pub attempts: Vec<AttemptReceipt>,
}

impl AttemptReceipt {
    /// A necessary transport condition only. Authorization, budgets and the
    /// caller's policy must still be checked before another dispatch.
    pub fn permits_successor(&self) -> bool {
        self.state == AttemptState::Failed && self.evidence == DispatchEvidence::NotSent
    }
}

impl OperationReceipt {
    pub fn well_formed(&self) -> bool {
        OperationAttempt::valid_id(&self.id)
            && !self.attempts.is_empty()
            && self.attempts.iter().enumerate().all(|(i, a)| {
                if a.number as usize != i + 1 {
                    return false;
                }
                if i + 1 < self.attempts.len() {
                    return a.permits_successor();
                }
                match a.state {
                    AttemptState::Unresolved => a.evidence == DispatchEvidence::Unconfirmed,
                    AttemptState::Returned => {
                        matches!(a.evidence, DispatchEvidence::Responded { reported: None })
                    }
                    AttemptState::Failed | AttemptState::Blocked => true,
                }
            })
    }
}

/// The host alone can invalidate a grant. Never derive this decision from
/// plugin text, translated UI strings, or a plugin-supplied error code.
#[derive(Debug, PartialEq, serde::Serialize, Deserialize)]
pub enum CallError {
    // The host rejected this action before handing it to the MCP client.
    // A failed read-only verification may itself have a plugin error.
    NotSent(Box<CallError>),
    /// A platform constraint that a consumer must not catch or ignore.
    Refused(String),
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

    pub fn evidence(&self) -> DispatchEvidence {
        match self {
            Self::NotSent(_) => DispatchEvidence::NotSent,
            Self::Reported { effect, .. } => DispatchEvidence::Responded { reported: *effect },
            _ => DispatchEvidence::Unconfirmed,
        }
    }

    pub fn cause(&self) -> &Self {
        match self {
            Self::NotSent(reason) => reason.cause(),
            error => error,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::NotSent(error) => error.code(),
            Self::Execution(_) | Self::Reported { timeout: false, .. } => "execution_error",
            Self::Timeout(_) | Self::Reported { timeout: true, .. } => "timeout",
            Self::Changed => "permission_error",
            Self::Refused(_) => "platform_error",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::NotSent(error) => error.message(),
            Self::Execution(m) | Self::Timeout(m) | Self::Refused(m) => m,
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
                operation: None,
                before_click: None,
                selector: None,
            },
        )
    }
}
