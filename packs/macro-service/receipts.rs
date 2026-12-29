//! The macro service owns the only writable library and its revision format.
use crate::{
    macros,
    native::receipts::{self, Documents, Write},
    plugins::digest,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) fn service_error_code(detail: &str) -> &'static str {
    match detail {
        macros::CONFLICT => "macroConflict",
        receipts::USED => "operationUsed",
        receipts::RECHECK => "writeUnknown",
        receipts::MISMATCH => "operationMismatch",
        _ => "requestFailed",
    }
}
pub(crate) struct Library<'a>(pub &'a Path);
impl Documents for Library<'_> {
    fn area(&self) -> Result<PathBuf, String> {
        Ok(self.0.to_owned())
    }
    fn document(&self, object: &str) -> Result<PathBuf, String> {
        if object != "library" {
            return Err(macros::CONFLICT.into());
        }
        Ok(self.0.join("library.json"))
    }
    fn revision(&self, bytes: &[u8]) -> String {
        digest(bytes)
    }
    fn limit(&self) -> usize {
        usize::MAX
    }
}

pub(crate) fn apply(
    root: &Path,
    method: &str,
    params: &Value,
    commit: impl FnOnce(&mut Write) -> Result<Value, String>,
) -> Result<Value, String> {
    if !matches!(
        method,
        "macro.put" | "macro.importPackage" | "macro.restore"
    ) {
        return commit(&mut Write::default());
    }
    let dir = macros::library::directory(root.join("macros"))?;
    let store = Library(&dir);
    Write::begin(&store, method, "library", params)?.run(&store, service_error_code, commit)
}
