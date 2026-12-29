//! Native window and browser defaults shared by the main window, trial and overlays.
use tao::window::{ResizeDirection, Window, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

// WebView2 requires matching browser arguments for windows sharing a profile.
pub(crate) fn webview(context: &mut WebContext) -> WebViewBuilder<'_> {
    let builder = WebViewBuilder::new_with_web_context(context);
    #[cfg(all(windows, feature = "sandbox-e2e"))]
    use wry::WebViewBuilderExtWindows;
    // The fixed WebView2 runtime in Windows Sandbox ignores the usual
    // environment override. Only the sandbox test build accepts a port.
    #[cfg(all(windows, feature = "sandbox-e2e"))]
    let builder = if std::env::var("USERNAME").as_deref() == Ok("WDAGUtilityAccount")
        && let Ok(args) = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        && let Some(port) = args
            .strip_prefix("--remote-debugging-port=")
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|p| *p > 0)
    {
        builder.with_additional_browser_args(&format!("--remote-debugging-port={port}"))
    } else {
        builder
    };
    builder.with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
}

pub(crate) fn show(window: &Window) {
    window.set_visible(true);
    if window.is_minimized() {
        window.set_minimized(false);
    }
    window.set_focus();
}

#[derive(Debug)]
pub enum Action {
    Minimize,
    ToggleMaximize,
    Drag,
    Resize(ResizeDirection),
    Query,
}

pub fn frame(builder: WindowBuilder) -> WindowBuilder {
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::WindowBuilderExtMacOS;
        // Keep the native resize border on macOS, where drag_resize_window is unsupported.
        builder
            .with_titlebar_transparent(true)
            .with_title_hidden(true)
            .with_titlebar_buttons_hidden(true)
            .with_fullsize_content_view(true)
    }
    #[cfg(not(target_os = "macos"))]
    builder.with_decorations(false)
}

impl Action {
    pub fn parse(message: &str) -> Option<Self> {
        use ResizeDirection::*;
        Some(match message.strip_prefix("window:")? {
            "minimize" => Self::Minimize,
            "maximize" => Self::ToggleMaximize,
            "drag" => Self::Drag,
            "query" => Self::Query,
            "n" => Self::Resize(North),
            "s" => Self::Resize(South),
            "e" => Self::Resize(East),
            "w" => Self::Resize(West),
            "ne" => Self::Resize(NorthEast),
            "nw" => Self::Resize(NorthWest),
            "se" => Self::Resize(SouthEast),
            "sw" => Self::Resize(SouthWest),
            _ => return None,
        })
    }

    pub fn apply(self, window: &Window) -> bool {
        match self {
            Self::Minimize => window.set_minimized(true),
            Self::ToggleMaximize => window.set_maximized(!window.is_maximized()),
            Self::Drag => {
                return window.drag_window().is_ok();
            }
            Self::Resize(edge) if !window.is_maximized() => {
                return window.drag_resize_window(edge).is_ok();
            }
            _ => {}
        }
        true
    }
}
