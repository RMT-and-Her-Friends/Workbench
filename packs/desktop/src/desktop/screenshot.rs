//! Local export keeps pixels out of the MCP result, including desktop captures.
use super::{BAD_ARGS, check, clipboard};
use rmt_local_path::{BAD_PATH, MAX_PATH, open_path, validate_mutation};
use rmt_vision_source::{Frame, Region, load, region_schema};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    sync::atomic::AtomicBool,
};
use windows::Win32::{
    Foundation::{GENERIC_WRITE, HANDLE},
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FileDispositionInfo,
        SetFileInformationByHandle,
    },
};

const CREATE: &str = "无法新建截图，请检查目录权限并使用尚未存在的 PNG 文件名。";
const SAVE: &str = "无法保存 PNG 截图。";

pub(super) fn spec() -> Value {
    let mut region = region_schema();
    region["title"] = json!("截图区域");
    region["description"] = json!("相对窗口客户区或虚拟桌面左上角的像素范围，省略时截取整个目标。");
    json!({
        "name":"export_screenshot","risk":"localWrite","title":"导出截图","group":"desktop",
        "approval":true,"confirm":"once",
        "description":"截取指定窗口客户区，或明确指定 desktop=true 截取所有显示器的可见画面。可限定区域。file 新建本机 PNG，clipboard 用图片替换剪贴板全部内容。只返回位置和尺寸，不发送图像。",
        "parameters":{"type":"object","additionalProperties":false,"required":["destination"],"properties":{
            "window_id":{"type":"string","minLength":1,"description":"最近一次列出窗口返回的编号。与整个桌面互斥。"},
            "desktop":{"type":"boolean","enum":[false,true],"default":false,"description":"显式选择整个桌面，可能包含其他窗口的隐私信息。"},
            "region":region,
            "destination":{"type":"string","title":"导出到","enum":["file","clipboard"],"default":"file","description":"file 新建文件，clipboard 替换剪贴板。"},
            "output_path":{"type":"string","title":"新 PNG 文件路径","minLength":1,"maxLength":MAX_PATH,"description":"仅 file 必填。本机已有目录下的新 PNG 文件绝对路径。"}
        }},
        "outputSchema":{"type":"object","additionalProperties":false,"required":["destination","width","height","x","y"],"properties":{
            "destination":{"type":"string","enum":["file","clipboard"]},"path":{"type":"string","title":"文件路径"},
            "x":{"type":"integer"},"y":{"type":"integer"},"width":{"type":"integer"},"height":{"type":"integer"}
        }}
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Destination {
    File,
    Clipboard,
}

// An explicit null region must not silently broaden a capture to the entire desktop.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default, deserialize_with = "present")]
    window_id: Option<String>,
    #[serde(default)]
    desktop: bool,
    #[serde(default, deserialize_with = "present")]
    region: Option<Region>,
    destination: Destination,
    #[serde(default, deserialize_with = "present")]
    output_path: Option<String>,
}

fn parse(raw: &str) -> Result<Args, String> {
    let args: Args = serde_json::from_str(raw).map_err(|_| BAD_ARGS)?;
    if args.desktop == args.window_id.is_some()
        || args
            .window_id
            .as_ref()
            .is_some_and(|id| id.trim().is_empty())
    {
        return Err("请选择一个窗口，或明确选择整个桌面。".into());
    }
    if args.region.is_some_and(|r| r.width == 0 || r.height == 0) {
        return Err("截图区域不能为空。".into());
    }
    match (&args.destination, &args.output_path) {
        (Destination::Clipboard, None) => (),
        (Destination::File, Some(path)) => {
            validate_mutation(path)?;
            if !path.to_ascii_lowercase().ends_with(".png") {
                return Err("仅可新建 PNG 截图文件。".into());
            }
        }
        _ => return Err("导出文件时请填写新 PNG 文件路径，写入剪贴板时请留空。".into()),
    }
    Ok(args)
}

pub(super) fn execute(raw: &str, stop: &AtomicBool) -> Result<Value, String> {
    let args = parse(raw)?;
    // Pin all ancestors until after writing, and reject existing names before capture.
    let path = args.output_path.as_deref().map(Path::new);
    let _parents = if let Some(path) = path {
        let handles = open_path(path.parent().ok_or(BAD_PATH)?, true, stop)?;
        if !matches!(path.symlink_metadata(),Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Err(CREATE.into());
        }
        handles
    } else {
        Vec::new()
    };
    let frame = load(
        args.window_id.as_deref(),
        None,
        args.desktop,
        args.region,
        stop,
    )?;
    check(stop)?;
    let mut result = json!({"x":frame.x,"y":frame.y,"width":frame.width,"height":frame.height});
    if let Some(path) = path {
        save_new(path, &frame, stop)?;
        result["destination"] = json!("file");
        result["path"] = json!(path);
    } else {
        clipboard::write_dib(&dib(&frame, stop)?, stop)?;
        result["destination"] = json!("clipboard");
    }
    Ok(result)
}

// Mark only this exclusive handle for deletion on failure. Never unlink by path
// after closing the file, when the name could refer to something else.
fn pending_delete(file: &File, pending: bool) -> Result<(), String> {
    let info = FILE_DISPOSITION_INFO {
        DeleteFile: pending,
    };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )
    }
    .map_err(|_| SAVE.into())
}

fn save_new(path: &Path, frame: &Frame, stop: &AtomicBool) -> Result<(), String> {
    check(stop)?;
    let file = File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .access_mode(GENERIC_WRITE.0 | DELETE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(|_| CREATE)?;
    pending_delete(&file, true)?;
    let mut encoder = png::Encoder::new(&file, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| SAVE)?;
    writer.write_image_data(&frame.rgba).map_err(|_| SAVE)?;
    writer.finish().map_err(|_| SAVE)?;
    file.sync_all().map_err(|_| SAVE)?;
    check(stop)?;
    pending_delete(&file, false)
}

// CF_DIB uses BITMAPINFOHEADER followed by bottom-up, DWORD-aligned BGRX rows.
fn dib(frame: &Frame, stop: &AtomicBool) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(40 + frame.rgba.len());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&frame.width.to_le_bytes());
    bytes.extend_from_slice(&frame.height.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.resize(40, 0); // BI_RGB without a palette or masks.
    for row in frame.rgba.chunks_exact(frame.width as usize * 4).rev() {
        check(stop)?;
        for &[r, g, b, _] in row.as_chunks::<4>().0 {
            bytes.extend_from_slice(&[b, g, r, 0]);
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Frame {
        Frame {
            x: -10,
            y: 0,
            width: 1,
            height: 2,
            rgba: vec![1, 2, 3, 255, 4, 5, 6, 255],
        }
    }

    #[test]
    fn explicit_source_and_exclusive_destination_before_capture() {
        for raw in [
            r#"{"destination":"clipboard"}"#,
            r#"{"window_id":"x","desktop":true,"destination":"clipboard"}"#,
            r#"{"desktop":true,"destination":"clipboard","region":null}"#,
            r#"{"desktop":true,"destination":"clipboard","region":{"x":0,"y":0,"width":0,"height":2}}"#,
            r#"{"desktop":true,"destination":"clipboard","output_path":"C:/pics/a.png"}"#,
            r#"{"desktop":true,"destination":"file"}"#,
            r#"{"desktop":true,"destination":"file","output_path":"pic.png"}"#,
            r#"{"desktop":true,"destination":"file","output_path":"C:/pics/a.txt"}"#,
            r#"{"desktop":true,"destination":"file","output_path":"C:/pics/../a.png"}"#,
            r#"{"desktop":true,"destination":"file","output_path":"//server/share/a.png"}"#,
            r#"{"desktop":true,"destination":"file","output_path":"C:/pics/nul.png"}"#,
            r#"{"desktop":true,"destination":"file","output_path":"C:/Windows/test.png"}"#,
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
        assert!(parse(r#"{"desktop":true,"destination":"clipboard","region":{"x":0,"y":1,"width":2,"height":3}}"#).is_ok());
        assert!(
            parse(r#"{"window_id":"x","destination":"file","output_path":"C:/pics/a.PNG"}"#)
                .is_ok()
        );
    }

    #[test]
    fn clipboard_pixels_are_bottom_up_without_touching_clipboard() {
        let bytes = dib(&sample(), &AtomicBool::new(false)).unwrap();
        assert_eq!(bytes.len(), 48);
        assert_eq!(
            &bytes[..16],
            &[40, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 1, 0, 32, 0]
        );
        assert_eq!(&bytes[40..], &[6, 5, 4, 0, 3, 2, 1, 0]);
        assert!(dib(&sample(), &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn local_png_rejects_conflicts_and_discards_failed_writes() {
        let root =
            std::env::temp_dir().join(format!("rmt-shot-{}", rmt_mcp_server::token().unwrap()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("a.png");
        let stop = AtomicBool::new(false);
        let mut broken = sample();
        broken.rgba.clear();
        assert!(save_new(&path, &broken, &stop).is_err());
        assert!(!path.exists());
        save_new(&path, &sample(), &stop).unwrap();
        let link = root.join("link.png");
        std::fs::hard_link(&path, &link).unwrap();
        for occupied in [&path, &link] {
            assert_eq!(save_new(occupied, &broken, &stop).unwrap_err(), CREATE);
        }
        let bytes = std::fs::read(&path).unwrap();
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = [0; 8];
        decoder.next_frame(&mut pixels).unwrap();
        assert_eq!(pixels.as_slice(), sample().rgba);
        std::fs::remove_file(link).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
