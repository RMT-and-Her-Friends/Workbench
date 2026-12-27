//! One explicit, local preview. No model request, file, or persistent grant.
use crate::mcp::Registry;
use serde_json::Value;
use std::sync::{Arc, atomic::AtomicBool};

#[cfg(not(windows))]
pub(super) fn capture(_: &Arc<Registry>, _: &Value, _: &AtomicBool) -> Result<String, String> {
    Err("截取当前画面仅支持 Windows。".into())
}

#[cfg(windows)]
pub(super) fn capture(
    registry: &Arc<Registry>,
    params: &Value,
    stop: &AtomicBool,
) -> Result<String, String> {
    use native::*;
    check(stop)?;
    let tools = registry.macro_entries();
    let readable = |name: &str| tools.iter().find(|e| allowed(&e.spec, name));
    let capture = readable("capture_window").ok_or("请启用桌面插件并允许截取窗口。")?;
    let scope = params["scope"].as_str();
    if scope == Some("desktop") {
        let (w, h, rgba) = rmt_window::capture_desktop(None, stop, |_, _, w, h, p| (w, h, p))?;
        return preview(w as usize, h as usize, &rgba, false, stop);
    }
    let list = readable("list_windows").ok_or("请启用列出窗口工具。")?;
    let session = crate::mcp::window_session()?;
    let target = match scope {
        Some("foreground") => rmt_window::foreground_target(session)?.0,
        Some("window") => {
            let title = params["windowTitle"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("请先指定目标窗口标题。")?;
            // The service and recording_target must use the same host session.
            let windows = (list.invoke)(Default::default(), stop)?;
            let id = unique_id(&windows, title)?;
            rmt_window::recording_target(id, session, stop)?
        }
        _ => return Err("请选择要截取的画面范围。".into()),
    };
    check(stop)?;
    // Listing can wait for a service restart. A revoked or replaced tool
    // must not authorize the subsequent local capture.
    let current = registry.macro_entries();
    for original in [list, capture] {
        if !current
            .iter()
            .any(|e| e.spec["grantId"] == original.spec["grantId"])
        {
            return Err("截图所需的工具或权限已变化，请重新截图。".into());
        }
    }
    let _dpi = rmt_window::PixelContext::enter()?;
    rmt_window::capture(&target, stop, |w, h, bgra| {
        if scope == Some("foreground") && !target.recording_foreground() {
            return Err("前台窗口已切换，请重新截图。".into());
        }
        preview(w as usize, h as usize, bgra, true, stop)
    })
}

#[cfg(windows)]
mod native {
    use super::*;
    use base64::prelude::*;
    use std::sync::atomic::Ordering;

    const PREFIX: &str = "data:image/png;base64,";
    const LIMIT: usize = 3 * 1024 * 1024;
    const ENCODE_ERROR: &str = "无法生成截图预览。";

    pub(super) fn check(stop: &AtomicBool) -> Result<(), String> {
        if stop.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        Ok(())
    }

    pub(super) fn allowed(spec: &Value, name: &str) -> bool {
        spec["group"] == "desktop"
            && spec["rawName"] == name
            && spec["readOnly"] == true
            && spec["blocked"] != true
            && spec.get("flow").is_none()
            && (name == "list_windows"
                || (spec["plugin"] == "rmt-desktop" && spec["server"] == "desktop"))
    }

    pub(super) fn unique_id<'a>(list: &'a Value, title: &str) -> Result<&'a str, String> {
        if list["truncated"] == true {
            return Err("窗口列表不完整，无法确认标题唯一。".into());
        }
        let windows = list["windows"].as_array().ok_or("无法读取窗口列表。")?;
        let mut matches = windows.iter().filter(|w| w["title"] == title);
        let window = matches.next().ok_or("未找到标题完全匹配的窗口。")?;
        if matches.next().is_some() {
            return Err("存在多个同名窗口，请关闭多余窗口后重试。".into());
        }
        window["window_id"]
            .as_str()
            .ok_or_else(|| "窗口编号无效。".into())
    }

    pub(super) fn preview(
        width: usize,
        height: usize,
        bytes: &[u8],
        window: bool,
        stop: &AtomicBool,
    ) -> Result<String, String> {
        check(stop)?;
        // Both sources are bounded 32-bit surfaces from rmt_window. The
        // reserved fourth byte of a window bitmap must never reach the PNG.
        let pixels = bytes.as_chunks::<4>().0;
        if width == 0 || height == 0 || pixels.len() != width * height {
            return Err(ENCODE_ERROR.into());
        }
        if window && pixels.iter().all(|p| p[..3] == pixels[0][..3]) {
            return Err("此窗口无法提供有效画面。".into());
        }
        let longest = width.max(height);
        let mut side = longest.min(1920);
        loop {
            let w = (width * side / longest).max(1);
            let h = (height * side / longest).max(1);
            let mut rgb = Vec::with_capacity(w * h * 3);
            // Average each source box so thin glyphs survive downsampling.
            for y in 0..h {
                check(stop)?;
                let rows = y * height / h..(y + 1) * height / h;
                for x in 0..w {
                    let cols = x * width / w..(x + 1) * width / w;
                    let count = (cols.len() * rows.len()) as u32;
                    let mut sums = [0u32; 3];
                    for row in rows.clone() {
                        let start = row * width + cols.start;
                        for p in &pixels[start..start + cols.len()] {
                            sums[0] += u32::from(p[0]);
                            sums[1] += u32::from(p[1]);
                            sums[2] += u32::from(p[2]);
                        }
                    }
                    if window {
                        sums.swap(0, 2);
                    }
                    rgb.extend_from_slice(&sums.map(|sum| (sum / count) as u8));
                }
            }
            check(stop)?;
            let mut data = Vec::new();
            let mut encoder = png::Encoder::new(&mut data, w as u32, h as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header().map_err(|_| ENCODE_ERROR)?;
            writer.write_image_data(&rgb).map_err(|_| ENCODE_ERROR)?;
            writer.finish().map_err(|_| ENCODE_ERROR)?;
            check(stop)?;
            if PREFIX.len() + data.len().div_ceil(3) * 4 <= LIMIT {
                let mut url = PREFIX.to_owned();
                BASE64_STANDARD.encode_string(data, &mut url);
                check(stop)?;
                return Ok(url);
            }
            // Retry the same frame, never take a second screenshot.
            if side <= 800 {
                return Err("截图预览过大。".into());
            }
            side = (side * 3 / 4).max(800);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        #[test]
        fn only_enabled_read_only_builtins_and_unique_titles() {
            let mut spec = json!({"group":"desktop","rawName":"capture_window",
                "server":"desktop","plugin":"rmt-desktop","readOnly":true});
            assert!(allowed(&spec, "capture_window"));
            spec["blocked"] = json!(true);
            assert!(!allowed(&spec, "capture_window"));
            spec["blocked"] = json!(false);
            spec["group"] = json!("external");
            assert!(!allowed(&spec, "capture_window"));
            let item = json!({"title":"编辑器","window_id":"one"});
            let mut list = json!({"windows":[item]});
            assert_eq!(unique_id(&list, "编辑器").unwrap(), "one");
            assert!(unique_id(&list, "编辑").is_err());
            list["truncated"] = json!(true);
            assert!(unique_id(&list, "编辑器").is_err());
            assert!(unique_id(&json!({"windows":[item,item]}), "编辑器").is_err());
        }

        #[test]
        fn preview_preserves_rgb_and_respects_cancellation() {
            let stop = AtomicBool::new(false);
            let pixels = [1, 2, 3, 77, 4, 5, 6, 88];
            for window in [true, false] {
                let url = preview(2, 1, &pixels, window, &stop).unwrap();
                let data = BASE64_STANDARD
                    .decode(url.strip_prefix(PREFIX).unwrap())
                    .unwrap();
                let mut decoder = png::Decoder::new(std::io::Cursor::new(data))
                    .read_info()
                    .unwrap();
                let mut rgb = [0; 6];
                decoder.next_frame(&mut rgb).unwrap();
                assert_eq!(
                    rgb,
                    if window {
                        [3, 2, 1, 6, 5, 4]
                    } else {
                        [1, 2, 3, 4, 5, 6]
                    }
                );
            }
            assert!(preview(2, 1, &[0; 8], true, &stop).is_err());
            stop.store(true, Ordering::Release);
            assert_eq!(preview(2, 1, &pixels, false, &stop).unwrap_err(), "已取消");
        }

        #[test]
        fn noisy_preview_fits_including_base64_and_prefix() {
            let mut seed = 1u32;
            let mut pixels = vec![0; 1024 * 1024 * 4];
            for byte in &mut pixels {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                *byte = (seed >> 24) as u8;
            }
            let url = preview(1024, 1024, &pixels, false, &AtomicBool::new(false)).unwrap();
            assert!(url.starts_with(PREFIX) && url.len() <= LIMIT);
        }
    }
}
