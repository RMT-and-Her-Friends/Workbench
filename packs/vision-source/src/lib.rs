//! Keep pixels local. Frame origins use client, file or physical screen coordinates.
#![cfg(windows)]
use rmt_local_path::check;
pub use rmt_window::{list_spec, list_windows};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::AtomicBool};

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
pub fn region_schema() -> Value {
    json!({"type":"object","description":"原始像素坐标中的识别范围，默认整幅图。左上角为 (0,0)。",
        "properties":{"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},
            "width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}},
        "required":["x","y","width","height"],"additionalProperties":false})
}

pub fn desktop_schema() -> Value {
    json!({"type":"boolean","description":"设为 true 时识别整个桌面（所有显示器的可见画面），无需窗口。desktop=true、window_id、path 三选一。region 从虚拟桌面左上角计算非负偏移，返回实际屏幕坐标，可为负数。"})
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn tile(&self, region: Region, cancelled: &AtomicBool) -> Result<Self, String> {
        let mut tile = crop(
            self.width,
            self.height,
            &self.rgba,
            false,
            Some(region),
            cancelled,
        )?;
        tile.x += self.x;
        tile.y += self.y;
        Ok(tile)
    }
}

fn crop(
    width: u32,
    height: u32,
    bytes: &[u8],
    window: bool,
    region: Option<Region>,
    cancelled: &AtomicBool,
) -> Result<Frame, String> {
    let r = region.unwrap_or(Region {
        x: 0,
        y: 0,
        width,
        height,
    });
    if r.width == 0
        || r.height == 0
        || r.x >= width
        || r.y >= height
        || r.width > width - r.x
        || r.height > height - r.y
    {
        return Err("识别区域为空或超出了目标范围。".into());
    }
    let mut rgba = Vec::with_capacity((r.width * r.height * 4) as usize);
    let mut painted = false;
    for y in r.y..r.y + r.height {
        check(cancelled)?;
        let begin = ((y * width + r.x) * 4) as usize;
        let row = &bytes[begin..begin + (r.width * 4) as usize];
        if !window {
            rgba.extend_from_slice(row);
            continue;
        }
        for &[b, g, red, x] in row.as_chunks::<4>().0 {
            if [b, g, red, x] == rmt_window::UNPAINTED_BGRA {
                rgba.extend_from_slice(&[0; 4]);
            } else {
                rgba.extend_from_slice(&[red, g, b, 255]);
                painted = true;
            }
        }
    }
    if window && !painted {
        return Err("目标窗口没有绘制所选区域。".into());
    }
    Ok(Frame {
        width: r.width,
        height: r.height,
        x: r.x as i32,
        y: r.y as i32,
        rgba,
    })
}

pub fn load(
    window_id: Option<&str>,
    path: Option<&str>,
    desktop: bool,
    region: Option<Region>,
    cancelled: &AtomicBool,
) -> Result<Frame, String> {
    check(cancelled)?;
    match (window_id, path, desktop) {
        (None, None, true) => rmt_window::capture_desktop(
            region.map(|r| (r.x, r.y, r.width, r.height)),
            cancelled,
            |x, y, width, height, rgba| Frame {
                x,
                y,
                width,
                height,
                rgba,
            },
        ),
        (Some(id), None, false) => rmt_window::with_target(id, cancelled, |target| {
            rmt_window::capture(target, cancelled, |w, h, pixels| {
                crop(w as u32, h as u32, pixels, true, region, cancelled)
            })
        }),
        (None, Some(path), false) => {
            let pixels = rmt_image::load(Path::new(path), cancelled)?;
            let (width, height) = (pixels.width, pixels.height);
            let rgba = pixels.into_rgba();
            check(cancelled)?;
            if region.is_none() {
                return Ok(Frame {
                    width,
                    height,
                    x: 0,
                    y: 0,
                    rgba,
                });
            }
            crop(width, height, &rgba, false, region, cancelled)
        }
        _ => Err("请在 window_id、path 和 desktop=true 中选择一项。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ocr_tile_keeps_screen_origin_and_pixels() {
        let frame = Frame {
            x: -20,
            y: -30,
            width: 2,
            height: 2,
            rgba: (0..16).collect(),
        };
        let region = Region {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        let tile = frame.tile(region, &AtomicBool::new(false)).unwrap();
        assert_eq!((tile.x, tile.y), (-19, -29));
        assert_eq!(tile.rgba, vec![12, 13, 14, 15]);
        assert!(frame.tile(region, &AtomicBool::new(true)).is_err());
    }
    #[test]
    fn checked_pixels_preserve_origin() {
        let c = AtomicBool::new(false);
        let r = Region {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        let p = crop(2, 2, &[1, 2, 3, 0].repeat(4), true, Some(r), &c).unwrap();
        assert_eq!((p.x, p.y, p.rgba), (1, 1, vec![3, 2, 1, 255]));
        assert!(crop(2, 2, &[], false, Some(Region { x: u32::MAX, ..r }), &c).is_err());
        assert!(load(Some("abc"), Some("x"), false, None, &c).is_err());
        assert!(load(None, None, false, None, &c).is_err());
        assert!(load(None, Some("x"), true, None, &c).is_err());
        assert!(load(Some("abc"), None, true, None, &c).is_err());
    }
}
