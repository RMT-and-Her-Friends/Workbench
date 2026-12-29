#[path = "../sdk/native/domain.rs"]
mod wire;
pub(crate) use wire::*;

pub(crate) static SESSION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
pub(crate) fn window_session() -> Result<&'static str, String> {
    SESSION
        .get_or_init(|| rmt_workbench::token().ok())
        .as_deref()
        .ok_or_else(|| "无法初始化窗口会话。".into())
}
