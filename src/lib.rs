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
        match path {
            "/ui/index.html" => Some(include_bytes!("../ui/index.html")),
            "/ui/workbench-state.js" => Some(include_bytes!("../ui/workbench-state.js")),
            "/ui/commands.js" => Some(include_bytes!("../ui/commands.js")),
            "/ui/macro/editor-state.js" => Some(include_bytes!("../ui/macro/editor-state.js")),
            "/ui/dom.js" => Some(include_bytes!("../ui/dom.js")),
            "/ui/protocol.js" => Some(include_bytes!("../ui/protocol.js")),
            "/ui/updates.js" => Some(include_bytes!("../ui/updates.js")),
            "/ui/styles/updates.css" => Some(include_bytes!("../ui/styles/updates.css")),
            "/ui/contributions.js" => Some(include_bytes!("../ui/contributions.js")),
            "/ui/session-view.js" => Some(include_bytes!("../ui/session-view.js")),
            "/ui/journal.js" => Some(include_bytes!("../ui/journal.js")),
            "/ui/styles/journal.css" => Some(include_bytes!("../ui/styles/journal.css")),
            "/ui/views/window.js" => Some(include_bytes!("../ui/views/window.js")),
            "/ui/views/sidebars.js" => Some(include_bytes!("../ui/views/sidebars.js")),
            "/ui/views/extensions.js" => Some(include_bytes!("../ui/views/extensions.js")),
            "/ui/views/widgets.js" => Some(include_bytes!("../ui/views/widgets.js")),
            "/ui/views/view-actions.js" => Some(include_bytes!("../ui/views/view-actions.js")),
            "/ui/styles/extensions.css" => Some(include_bytes!("../ui/styles/extensions.css")),
            "/ui/styles/widgets.css" => Some(include_bytes!("../ui/styles/widgets.css")),
            "/ui/styles/window.css" => Some(include_bytes!("../ui/styles/window.css")),
            "/ui/styles/sidebars.css" => Some(include_bytes!("../ui/styles/sidebars.css")),
            "/ui/ai/app.js" => Some(include_bytes!("../ui/ai/app.js")),
            "/ui/ai/drafts.js" => Some(include_bytes!("../ui/ai/drafts.js")),
            "/ui/ai/controls.js" => Some(include_bytes!("../ui/ai/controls.js")),
            "/ui/ai/tools.js" => Some(include_bytes!("../ui/ai/tools.js")),
            "/ui/ai/source-policy.js" => Some(include_bytes!("../ui/ai/source-policy.js")),
            "/ui/ai/source-policy.css" => Some(include_bytes!("../ui/ai/source-policy.css")),
            "/ui/ai/tool-selection.js" => Some(include_bytes!("../ui/ai/tool-selection.js")),
            "/ui/ai/markdown.js" => Some(include_bytes!("../ui/ai/markdown.js")),
            "/ui/ai/style.css" => Some(include_bytes!("../ui/ai/style.css")),
            "/ui/security.js" => Some(include_bytes!("../ui/security.js")),
            "/ui/macro/app.js" => Some(include_bytes!("../ui/macro/app.js")),
            "/ui/macro/tool-definition.js" => {
                Some(include_bytes!("../ui/macro/tool-definition.js"))
            }
            "/ui/macro/definition-migration.js" => {
                Some(include_bytes!("../ui/macro/definition-migration.js"))
            }
            "/ui/macro/launcher.js" => Some(include_bytes!("../ui/macro/launcher.js")),
            "/ui/macro/plugin-impact.js" => Some(include_bytes!("../ui/macro/plugin-impact.js")),
            "/ui/macro/launcher-model.js" => Some(include_bytes!("../ui/macro/launcher-model.js")),
            "/ui/macro/launcher.css" => Some(include_bytes!("../ui/macro/launcher.css")),
            "/ui/macro/assist-plan.js" => Some(include_bytes!("../ui/macro/assist-plan.js")),
            "/ui/macro/assist.js" => Some(include_bytes!("../ui/macro/assist.js")),
            "/ui/macro/assist.css" => Some(include_bytes!("../ui/macro/assist.css")),
            "/ui/macro/record.js" => Some(include_bytes!("../ui/macro/record.js")),
            "/ui/macro/playback.js" => Some(include_bytes!("../ui/macro/playback.js")),
            "/ui/macro/timeline.js" => Some(include_bytes!("../ui/macro/timeline.js")),
            "/ui/macro/timeline.css" => Some(include_bytes!("../ui/macro/timeline.css")),
            "/ui/macro/organize.js" => Some(include_bytes!("../ui/macro/organize.js")),
            "/ui/macro/organize-rules.js" => Some(include_bytes!("../ui/macro/organize-rules.js")),
            "/ui/macro/record.css" => Some(include_bytes!("../ui/macro/record.css")),
            "/ui/macro/target.js" => Some(include_bytes!("../ui/macro/target.js")),
            "/ui/macro/target.css" => Some(include_bytes!("../ui/macro/target.css")),
            "/ui/macro/repair.js" => Some(include_bytes!("../ui/macro/repair.js")),
            "/ui/macro/action.js" => Some(include_bytes!("../ui/macro/action.js")),
            "/ui/macro/expand.js" => Some(include_bytes!("../ui/macro/expand.js")),
            "/ui/macro/versions.js" => Some(include_bytes!("../ui/macro/versions.js")),
            "/ui/macro/version-diff.js" => Some(include_bytes!("../ui/macro/version-diff.js")),
            "/ui/macro/history.js" => Some(include_bytes!("../ui/macro/history.js")),
            "/ui/macro/batch.js" => Some(include_bytes!("../ui/macro/batch.js")),
            "/ui/macro/groups.js" => Some(include_bytes!("../ui/macro/groups.js")),
            "/ui/macro/selection.js" => Some(include_bytes!("../ui/macro/selection.js")),
            "/ui/macro/paste-check.js" => Some(include_bytes!("../ui/macro/paste-check.js")),
            "/ui/macro/clipboard-links.js" => {
                Some(include_bytes!("../ui/macro/clipboard-links.js"))
            }
            "/ui/macro/action-compose.js" => Some(include_bytes!("../ui/macro/action-compose.js")),
            "/ui/macro/action-library.js" => Some(include_bytes!("../ui/macro/action-library.js")),
            "/ui/macro/action-links.js" => Some(include_bytes!("../ui/macro/action-links.js")),
            "/ui/macro/step-links.js" => Some(include_bytes!("../ui/macro/step-links.js")),
            "/ui/macro/action.css" => Some(include_bytes!("../ui/macro/action.css")),
            "/ui/macro/repair.css" => Some(include_bytes!("../ui/macro/repair.css")),
            "/ui/macro/tasks.js" => Some(include_bytes!("../ui/macro/tasks.js")),
            "/ui/macro/tasks.css" => Some(include_bytes!("../ui/macro/tasks.css")),
            "/ui/macro/triggers.js" => Some(include_bytes!("../ui/macro/triggers.js")),
            "/ui/macro/calendar.js" => Some(include_bytes!("../ui/macro/calendar.js")),
            "/ui/macro/window.js" => Some(include_bytes!("../ui/macro/window.js")),
            "/ui/macro/hotkeys.js" => Some(include_bytes!("../ui/macro/hotkeys.js")),
            "/ui/macro/package-graph.js" => Some(include_bytes!("../ui/macro/package-graph.js")),
            "/ui/macro/package-resources.js" => {
                Some(include_bytes!("../ui/macro/package-resources.js"))
            }
            "/ui/macro/package-ui.js" => Some(include_bytes!("../ui/macro/package-ui.js")),
            "/ui/macro/legacy-trigger.js" => Some(include_bytes!("../ui/macro/legacy-trigger.js")),
            "/ui/macro/legacy-import.js" => Some(include_bytes!("../ui/macro/legacy-import.js")),
            "/ui/macro/legacy-steps.js" => Some(include_bytes!("../ui/macro/legacy-steps.js")),
            "/ui/macro/triggers.css" => Some(include_bytes!("../ui/macro/triggers.css")),
            "/ui/macro/step-find.js" => Some(include_bytes!("../ui/macro/step-find.js")),
            "/ui/macro/replace.js" => Some(include_bytes!("../ui/macro/replace.js")),
            "/ui/macro/replace-change.js" => Some(include_bytes!("../ui/macro/replace-change.js")),
            "/ui/macro/replace-fields.js" => Some(include_bytes!("../ui/macro/replace-fields.js")),
            "/ui/macro/library-find.js" => Some(include_bytes!("../ui/macro/library-find.js")),
            "/ui/macro/steps.js" => Some(include_bytes!("../ui/macro/steps.js")),
            "/ui/macro/predicate.js" => Some(include_bytes!("../ui/macro/predicate.js")),
            "/ui/macro/palette.js" => Some(include_bytes!("../ui/macro/palette.js")),
            "/ui/macro/failure.js" => Some(include_bytes!("../ui/macro/failure.js")),
            "/ui/macro/variables.js" => Some(include_bytes!("../ui/macro/variables.js")),
            "/ui/macro/variable-links.js" => Some(include_bytes!("../ui/macro/variable-links.js")),
            "/ui/macro/variable-rename.js" => {
                Some(include_bytes!("../ui/macro/variable-rename.js"))
            }
            "/ui/macro/variable-tools.js" => Some(include_bytes!("../ui/macro/variable-tools.js")),
            "/ui/macro/sidebar.js" => Some(include_bytes!("../ui/macro/sidebar.js")),
            "/ui/macro/fields.js" => Some(include_bytes!("../ui/macro/fields.js")),
            "/ui/macro/array-rows.js" => Some(include_bytes!("../ui/macro/array-rows.js")),
            "/ui/macro/fields.css" => Some(include_bytes!("../ui/macro/fields.css")),
            "/ui/macro/style.css" => Some(include_bytes!("../ui/macro/style.css")),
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
