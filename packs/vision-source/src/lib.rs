//! Normalize both image sources to the same coordinates, without sending
//! captured pixels through MCP. Offsets always refer to the original client.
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

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub x: u32,
    pub y: u32,
    pub rgba: Vec<u8>,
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
        x: r.x,
        y: r.y,
        rgba,
    })
}

pub fn load(
    window_id: Option<&str>,
    path: Option<&str>,
    region: Option<Region>,
    cancelled: &AtomicBool,
) -> Result<Frame, String> {
    check(cancelled)?;
    match (window_id, path) {
        (Some(id), None) => rmt_window::with_target(id, cancelled, |target| {
            rmt_window::capture(target, cancelled, |w, h, pixels| {
                crop(w as u32, h as u32, pixels, true, region, cancelled)
            })
        }),
        (None, Some(path)) => {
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
        _ => Err("请提供 window_id 或 path，两者只能选择一个。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(load(Some("abc"), Some("x"), None, &c).is_err());
    }
}
