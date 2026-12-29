//! Bounded persistence, migration backups and per-process IDs shared by native components.
use serde::Serialize;
use std::io;
pub mod storage;
pub mod upgrade;

pub fn token() -> Result<String> {
    use base64::prelude::*;
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(|_| "ioError")?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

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
