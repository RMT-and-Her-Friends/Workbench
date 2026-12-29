use rmt_workbench::{config::*, storage};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tao::{
    dpi::{LogicalSize, PhysicalPosition},
    monitor::MonitorHandle,
    window::{Window, WindowBuilder},
};

#[derive(Serialize, Deserialize)]
pub struct Geometry {
    width: f64,
    height: f64,
    position: Option<(i32, i32)>,
    maximized: bool,
}
impl Geometry {
    pub fn load(slot: &Path) -> Self {
        storage::read(&slot.join("window.json"), STATE_LIMIT)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or(Self {
                width: WIDTH,
                height: HEIGHT,
                position: None,
                maximized: false,
            })
    }
    pub fn builder(
        &self,
        monitors: impl Iterator<Item = MonitorHandle>,
        title: &str,
    ) -> WindowBuilder {
        let mut builder = WindowBuilder::new()
            .with_title(title)
            .with_maximized(self.maximized);
        let mut width = self.width.max(MIN_WIDTH);
        let mut height = self.height.max(MIN_HEIGHT);
        let mut min_size = LogicalSize::new(MIN_WIDTH, MIN_HEIGHT);
        let mut best = None;
        let mut coverage = -1.0;
        for monitor in monitors {
            let (left, top, right, bottom) = work_area(&monitor);
            let scale = monitor.scale_factor();
            let area = self.position.map_or(0.0, |(x, y)| {
                let x = x as f64;
                let y = y as f64;
                ((x + width * scale).min(right) - x.max(left)).max(0.0)
                    * ((y + height * scale).min(bottom) - y.max(top)).max(0.0)
            });
            if area > coverage {
                coverage = area;
                best = Some((left, top, right, bottom, scale));
            }
        }
        if let Some((left, top, right, bottom, scale)) = best {
            width = width.min((right - left) / scale);
            height = height.min((bottom - top) / scale);
            min_size = LogicalSize::new(MIN_WIDTH.min(width), MIN_HEIGHT.min(height));
            if let Some((x, y)) = self.position {
                let x = (x as f64).clamp(left, (right - width * scale).max(left));
                let y = (y as f64).clamp(top, (bottom - height * scale).max(top));
                builder = builder
                    .with_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
            }
        }
        builder
            .with_min_inner_size(min_size)
            .with_inner_size(LogicalSize::new(width, height))
    }
    pub fn update(&mut self, window: &Window) {
        if window.is_minimized() {
            return;
        }
        self.maximized = window.is_maximized();
        if self.maximized {
            return;
        }
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        self.width = size.width;
        self.height = size.height;
        self.position = window.outer_position().ok().map(|pos| (pos.x, pos.y));
    }
    pub fn save(&self, slot: &Path) {
        if let Ok(data) = serde_json::to_vec(self)
            && let Err(e) = storage::write(&slot.join("window.json"), &data)
        {
            eprintln!("{e:?}")
        }
    }
}

pub(crate) fn work_area(monitor: &MonitorHandle) -> (f64, f64, f64, f64) {
    #[cfg(windows)]
    {
        use tao::platform::windows::MonitorHandleExtWindows;
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // Tao owns the monitor handle. The OS fills this stack record synchronously.
        if unsafe { GetMonitorInfoW(HMONITOR(monitor.hmonitor() as *mut _), &mut info).as_bool() } {
            let r = info.rcWork;
            return (r.left as f64, r.top as f64, r.right as f64, r.bottom as f64);
        }
    }
    let p = monitor.position();
    let size = monitor.size();
    (
        p.x as f64,
        p.y as f64,
        p.x as f64 + size.width as f64,
        p.y as f64 + size.height as f64,
    )
}
