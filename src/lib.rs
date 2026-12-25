use serde::Serialize;
use std::io;

pub mod config {
    include!(concat!(env!("OUT_DIR"), "/config.rs"));
}
#[cfg(feature = "desktop")]
pub mod shell {
    include!(concat!(env!("OUT_DIR"), "/bundled.rs"));
}
mod capabilities;
pub mod client;
mod layout_record;
mod manifest;
pub mod packages;
pub mod platform;
pub mod runtime;
pub mod session;
pub mod storage;
mod upload;

/// Codes are stable i18n keys. Keep OS diagnostics separate from user-facing messages.
#[derive(Debug, Serialize, Clone)]
pub struct Fault {
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl From<&'static str> for Fault {
    fn from(code: &'static str) -> Self {
        Self { code, detail: None }
    }
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        let code = match error.kind() {
            io::ErrorKind::NotFound => "notFound",
            io::ErrorKind::PermissionDenied => "denied",
            io::ErrorKind::AlreadyExists => "exists",
            io::ErrorKind::CrossesDevices => "crossDevice",
            io::ErrorKind::InvalidInput => "invalidName",
            io::ErrorKind::StorageFull => "diskFull",
            _ => "ioError",
        };
        Self {
            code,
            detail: Some(error.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, Fault>;
