pub use rmt_runtime::{Fault, Result, storage, token};

pub mod data_home;
pub mod deployment;
pub mod distribution;
pub mod platform;
pub mod session;

pub mod config {
    pub const NAME: &str = "RMT";
    pub const WIDTH: f64 = 1240.0;
    pub const HEIGHT: f64 = 800.0;
    pub const MIN_WIDTH: f64 = 760.0;
    pub const MIN_HEIGHT: f64 = 500.0;
    pub const BACKGROUND: [u8; 4] = [32, 33, 35, 255];
    pub const STATE_LIMIT: usize = 64 * 1024;
    pub use rmt_protocol::HOST_QUEUE;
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
    // Use one canonical module URL. Older workbenches may still import
    // ./protocol.js, but their calls must share the SDK's single IPC client.
    pub fn asset(path: &str) -> Option<&'static [u8]> {
        macro_rules! platform {
            ($($file:literal),+ $(,)?) => {
                match path {
                    $(
                        concat!("/sdk/platform/", $file) => Some(include_bytes!(concat!("../sdk/platform/", $file))),
                        concat!("/ui/", $file) => Some(concat!("export * from '/sdk/platform/", $file, "'").as_bytes()),
                    )+
                    _ => None,
                }
            };
        }
        match path {
            "/sdk/shell.js" => Some(include_bytes!("../sdk/shell.js")),
            "/sdk/core.js" => Some(include_bytes!("../sdk/core.js")),
            "/sdk/workspace.js" => Some(include_bytes!("../sdk/workspace.js")),
            "/ui/index.html" => Some(include_bytes!("recovery/index.html")),
            "/ui/recovery.js" => Some(include_bytes!("recovery/recovery.js")),
            _ => platform!(
                "commands.js",
                "contributions.js",
                "dom.js",
                "isolated.js",
                "lifecycle.js",
                "plugin-runtime.js",
                "protocol.js",
                "service-contracts.js",
                "service-recovery.js",
                "task-feed.js",
                "task-runtime.js",
                "task-service.js",
                "workbench-sdk.js",
                "workbench-state.js",
            ),
        }
    }
}
