use serde::Serialize;
use std::io;

pub mod distribution;
pub mod platform;
pub mod session;
pub mod storage;

pub mod config {
    pub const NAME: &str = "RMT";
    pub const WIDTH: f64 = 1240.0;
    pub const HEIGHT: f64 = 800.0;
    pub const MIN_WIDTH: f64 = 760.0;
    pub const MIN_HEIGHT: f64 = 500.0;
    pub const BACKGROUND: [u8; 4] = [32, 33, 35, 255];
    pub const STATE_LIMIT: usize = 64 * 1024;
    pub const HOST_QUEUE: usize = 32;
    pub const WAKE_POLL_MS: u32 = 50;
    pub const WAKE_TIMEOUT_MS: u32 = 3000;
    pub const CLOSE_TIMEOUT_MS: u32 = 14000;

    pub fn close_labels(_: &str) -> [&'static str; 3] {
        [
            "工作台暂时没有响应。强制退出可能丢失未保存的消息，仍要退出吗？",
            "继续等待",
            "退出",
        ]
    }
}

pub mod shell {
    pub fn asset(path: &str) -> Option<&'static [u8]> {
        if let Some(file) = path.strip_prefix("/sdk/platform/")
            && (file.ends_with(".js") || file.ends_with(".css"))
        {
            return asset(&format!("/ui/{file}"));
        }
        match path {
            "/sdk/shell.js" => Some(include_bytes!("../sdk/shell.js")),
            "/sdk/core.js" => Some(include_bytes!("../sdk/core.js")),
            "/sdk/workspace.js" => Some(include_bytes!("../sdk/workspace.js")),
            "/ui/commands.js" => Some(include_bytes!("../ui/commands.js")),
            "/ui/contributions.js" => Some(include_bytes!("../ui/contributions.js")),
            "/ui/controls.js" => Some(include_bytes!("../ui/controls.js")),
            "/ui/dom.js" => Some(include_bytes!("../ui/dom.js")),
            "/ui/index.html" => Some(include_bytes!("recovery/index.html")),
            "/ui/journal.js" => Some(include_bytes!("../ui/journal.js")),
            "/ui/isolated.js" => Some(include_bytes!("../ui/isolated.js")),
            "/ui/plugin-runtime.js" => Some(include_bytes!("../ui/plugin-runtime.js")),
            "/ui/protocol.js" => Some(include_bytes!("../ui/protocol.js")),
            "/ui/service-contracts.js" => Some(include_bytes!("../ui/service-contracts.js")),
            "/ui/security.js" => Some(include_bytes!("../ui/security.js")),
            "/ui/session-view.js" => Some(include_bytes!("../ui/session-view.js")),
            "/ui/recovery.js" => Some(include_bytes!("recovery/recovery.js")),
            "/ui/source-policy.js" => Some(include_bytes!("../ui/source-policy.js")),
            "/ui/styles/extensions.css" => Some(include_bytes!("../ui/styles/extensions.css")),
            "/ui/styles/journal.css" => Some(include_bytes!("../ui/styles/journal.css")),
            "/ui/styles/shell.css" => Some(include_bytes!("../ui/styles/shell.css")),
            "/ui/styles/sidebars.css" => Some(include_bytes!("../ui/styles/sidebars.css")),
            "/ui/styles/source-policy.css" => {
                Some(include_bytes!("../ui/styles/source-policy.css"))
            }
            "/ui/styles/updates.css" => Some(include_bytes!("../ui/styles/updates.css")),
            "/ui/styles/widgets.css" => Some(include_bytes!("../ui/styles/widgets.css")),
            "/ui/styles/window.css" => Some(include_bytes!("../ui/styles/window.css")),
            "/ui/task-runtime.js" => Some(include_bytes!("../ui/task-runtime.js")),
            "/ui/task-service.js" => Some(include_bytes!("../ui/task-service.js")),
            "/ui/tool-definition.js" => Some(include_bytes!("../ui/tool-definition.js")),
            "/ui/tool-dependencies.js" => Some(include_bytes!("../ui/tool-dependencies.js")),
            "/ui/tools.js" => Some(include_bytes!("../ui/tools.js")),
            "/ui/updates.js" => Some(include_bytes!("../ui/updates.js")),
            "/ui/views/extensions.js" => Some(include_bytes!("../ui/views/extensions.js")),
            "/ui/views/sidebars.js" => Some(include_bytes!("../ui/views/sidebars.js")),
            "/ui/views/view-actions.js" => Some(include_bytes!("../ui/views/view-actions.js")),
            "/ui/views/widgets.js" => Some(include_bytes!("../ui/views/widgets.js")),
            "/ui/views/window.js" => Some(include_bytes!("../ui/views/window.js")),
            "/ui/workbench-sdk.js" => Some(include_bytes!("../ui/workbench-sdk.js")),
            "/ui/workbench-state.js" => Some(include_bytes!("../ui/workbench-state.js")),
            _ => None,
        }
    }
}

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
