use tao::window::{ResizeDirection, Window, WindowBuilder};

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
