//! Window management, capture and clipboard. Input is served by rmt-input.
mod clipboard;
mod management;
mod screenshot;

use base64::prelude::*;
use rmt_window::{UNPAINTED_BGRA, capture, list_spec, list_windows, with_target};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

const BAD_ARGS: &str = "工具参数格式不正确。";
const MAX_PNG: usize = 3 * 1024 * 1024;
const BAD_PIXEL: &str = "取色位置超出窗口客户区。";
const NO_CAPTURE: &str = "此窗口不允许截图或无法提供客户区画面。";
const LARGE: &str = "窗口截图过大，请缩小窗口后重试。";
fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("已取消".into())
    } else {
        Ok(())
    }
}

fn tool(
    name: &str,
    risk: &str,
    title: &str,
    description: &str,
    inputs: Value,
    outputs: Value,
) -> Value {
    let schema = |fields: Value| {
        let keys: Vec<_> = fields.as_object().unwrap().keys().collect();
        json!({"type":"object","properties":fields,"required":keys,"additionalProperties":false})
    };
    json!({"name":name,"risk":risk,"title":title,"description":description,"group":"desktop",
        "approval":true,"confirm":"once","parameters":schema(inputs),"outputSchema":schema(outputs)})
}

pub(super) fn catalog() -> Vec<Value> {
    let mut specs = vec![list_spec()];
    specs.extend([
        (
            "focus_window",
            "localWrite",
            "激活窗口",
            "将指定应用窗口恢复并切换到前台。",
        ),
        (
            "capture_window",
            "localRead",
            "截取窗口",
            "截取指定窗口的客户区并把 PNG 图像发送给模型。最小化时需先激活。",
        ),
        (
            "get_pixel_color",
            "localRead",
            "窗口取色",
            "在本机读取指定窗口客户区像素的颜色。左上角为 (0,0)，仅返回坐标和 #RRGGBB 颜色。",
        ),
        (
            "find_color",
            "localRead",
            "窗口找色",
            "在本机从上到下逐行从左到右查找颜色。容差为每个 RGB 分量允许的最大差值。只返回首个匹配位置及实际颜色或未找到。",
        ),
    ]
    .into_iter()
    .map(|(name, risk, title, description)| {
        let mut fields = json!({"window_id":{"type":"string","description":"最近一次 list_windows 返回的窗口编号"}});
        if name=="get_pixel_color" {
            for field in ["x", "y"] {
                fields[field] = json!({"type":"integer","minimum":0});
            }
        }
        if name == "find_color" {
            fields["color"] = json!({"type":"string","pattern":"^#[0-9A-Fa-f]{6}$"});
            fields["tolerance"] = json!({"type":"integer","minimum":0,"maximum":255});
        }
        let required: Vec<_> = fields.as_object().unwrap().keys().collect();
        json!({"name":name,"risk":risk,"title":title,"description":description,"group":"desktop",
            "approval":true,"confirm":"once","parameters":{"type":"object","properties":fields,
            "required":required,"additionalProperties":false}})
    })
    );
    specs.extend(management::catalog());
    specs.extend(clipboard::catalog());
    specs.push(screenshot::spec());
    specs
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowArgs {
    window_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PointArgs {
    window_id: String,
    x: i32,
    y: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FindArgs {
    window_id: String,
    color: String,
    tolerance: u8,
}

pub(super) fn execute(
    name: &str,
    arguments: &str,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    check(cancelled)?;
    // Allow the complete JSON envelope even for 4096 escaped control characters.
    let limit = if name == "write_clipboard" {
        32 * 1024
    } else {
        16 * 1024
    };
    if arguments.len() > limit || !arguments.trim_start().starts_with('{') {
        return Err(BAD_ARGS.into());
    }
    match name {
        "list_windows" => list_windows(arguments, cancelled),
        "export_screenshot" => screenshot::execute(arguments, cancelled),
        "focus_window" | "capture_window" => {
            let WindowArgs { window_id } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            with_target(&window_id, cancelled, |t| {
                if name == "focus_window" {
                    t.focus_window(cancelled)?;
                    return Ok(json!({"window_id":window_id,"focused":true}));
                }
                capture(t, cancelled, |width, height, pixels| {
                    let data = encode_png(width, height, pixels)?;
                    check(cancelled)?;
                    let image = format!("data:image/png;base64,{}", BASE64_STANDARD.encode(data));
                    Ok(json!({"window_id":window_id,"width":width,"height":height,"image":image}))
                })
            })
        }
        "get_pixel_color" => {
            let PointArgs { window_id, x, y } =
                serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            with_target(&window_id, cancelled, |t| {
                if !t.contains(x, y) {
                    return Err(BAD_PIXEL.into());
                }
                capture(t, cancelled, |width, _, pixels| {
                    let pixel = pixels.as_chunks::<4>().0[(y * width + x) as usize];
                    if pixel == UNPAINTED_BGRA {
                        return Err(NO_CAPTURE.into());
                    }
                    let [b, g, r, _] = pixel;
                    Ok(json!({"x":x,"y":y,"color":hex_color([r,g,b])}))
                })
            })
        }
        "find_color" => {
            let FindArgs {
                window_id,
                color,
                tolerance,
            } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
            let hex = color.strip_prefix('#').ok_or(BAD_ARGS)?;
            if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("颜色应为 #RRGGBB 格式。".into());
            }
            let [_, red, green, blue] = u32::from_str_radix(hex, 16)
                .map_err(|_| BAD_ARGS)?
                .to_be_bytes();
            with_target(&window_id, cancelled, |t| {
                capture(t, cancelled, |width, _, pixels| {
                    let samples = pixels.as_chunks::<4>().0;
                    let mut painted = false;
                    for (y, row) in samples.chunks_exact(width as usize).enumerate() {
                        check(cancelled)?;
                        for (x, &pixel) in row.iter().enumerate() {
                            if pixel == UNPAINTED_BGRA {
                                continue;
                            }
                            painted = true;
                            let [b, g, r, _] = pixel;
                            if r.abs_diff(red) <= tolerance
                                && g.abs_diff(green) <= tolerance
                                && b.abs_diff(blue) <= tolerance
                            {
                                return Ok(
                                    json!({"found":true,"x":x,"y":y,"color":hex_color([r,g,b])}),
                                );
                            }
                        }
                    }
                    if !painted {
                        return Err(NO_CAPTURE.into());
                    }

                    Ok(json!({"found":false}))
                })
            })
        }
        "clipboard_has_text" | "read_clipboard" | "write_clipboard" | "clear_clipboard" => {
            clipboard::execute(name, arguments, cancelled)
        }
        _ => management::execute(name, arguments, cancelled),
    }
}

fn hex_color([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}
fn encode_png(width: i32, height: i32, pixels: &[u8]) -> Result<Vec<u8>, String> {
    let count = (width * height) as usize;
    if pixels.len() != count * 4
        || pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3] == pixels[..3])
    {
        return Err(NO_CAPTURE.into());
    }
    // GDI's fourth byte is reserved. Encode only RGB, never that byte.
    let mut rgb = Vec::with_capacity(count * 3);
    for p in pixels.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| NO_CAPTURE)?;
    writer.write_image_data(&rgb).map_err(|_| NO_CAPTURE)?;
    writer.finish().map_err(|_| NO_CAPTURE)?;
    if data.len() > MAX_PNG {
        return Err(LARGE.into());
    }
    Ok(data)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_needs_individual_confirmation() {
        let entries = catalog();
        let metadata: Value = serde_json::from_str(include_str!("../workbench.json")).unwrap();
        let actions = metadata["toolMetadata"]["local.rmt.actions.v1"]
            .as_object()
            .unwrap();
        assert_eq!(entries.len(), actions.len() + 1);
        for spec in entries {
            let name = spec["name"].as_str().unwrap();
            if name != "list_windows" {
                let action = &actions[&format!("desktop/{name}")];
                assert_eq!(action["macro"], true);
                if let Some(field) = action["condition"]["field"].as_str()
                    && name != "find_color"
                {
                    assert_eq!(spec["outputSchema"]["properties"][field]["type"], "boolean");
                    assert_eq!(action["trigger"]["mode"], "poll");
                }
            }
            assert_eq!(
                execute(name, "{}", &AtomicBool::new(true)).unwrap_err(),
                "已取消"
            );
            assert_eq!(spec["group"], "desktop");
            assert_eq!(spec["approval"], true);
            assert_eq!(spec["confirm"], "once");
            assert_eq!(spec["parameters"]["additionalProperties"], false);
        }
    }

    #[test]
    fn execution_never_accepts_handles_unknown_ids_or_extra_parameters() {
        for (name, args) in [
            ("list_windows", r#"{"include_hidden":true}"#),
            ("list_windows", "[]"),
            ("focus_window", r#"{"window_id":"0x123456"}"#),
            ("focus_window", r#"{"window_id":100}"#),
            ("capture_window", r#"{"window_id":"unlisted"}"#),
        ] {
            assert!(execute(name, args, &AtomicBool::new(false)).is_err());
        }
    }
    #[test]
    fn blank_pixels_and_color_conversion() {
        assert!(encode_png(2, 1, &[0, 0, 0, 0, 0, 0, 0, 255]).is_err());
        assert!(encode_png(2, 1, &[0; 7]).is_err());
        let data = encode_png(2, 1, &[3, 2, 1, 0, 6, 5, 4, 255]).unwrap();
        let mut decoder = png::Decoder::new(std::io::Cursor::new(data))
            .read_info()
            .unwrap();
        let mut rgb = [0; 6];
        decoder.next_frame(&mut rgb).unwrap();
        assert_eq!(rgb, [1, 2, 3, 4, 5, 6]);
    }
}
