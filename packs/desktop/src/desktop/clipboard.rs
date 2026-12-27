use super::{BAD_ARGS, check, tool};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::atomic::AtomicBool, thread, time::Duration};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const FORMAT: u32 = CF_UNICODETEXT.0 as u32;
const MAX_CHARS: usize = 4096;
const LONG: &str = "剪贴板文本超过 4096 个字符。";
const INVALID: &str = "剪贴板文本格式无效。";
const MEMORY: &str = "无法访问剪贴板缓冲区。";

pub(super) fn catalog() -> Vec<Value> {
    vec![
        tool(
            "clipboard_has_text",
            "localRead",
            "剪贴板是否有文本",
            "仅判断系统剪贴板是否提供文本格式，不读取正文。",
            json!({}),
            json!({"has_text":{"type":"boolean","title":"有文本格式"}}),
        ),
        tool(
            "read_clipboard",
            "localRead",
            "读取剪贴板文本",
            "读取系统剪贴板中的文本，最多 4096 个字符，可能包含密码等隐私信息。对话中授权发送后模型将收到正文。",
            json!({}),
            json!({"text":{"type":"string","title":"剪贴板文本","maxLength":MAX_CHARS}}),
        ),
        tool(
            "write_clipboard",
            "localWrite",
            "写入剪贴板文本",
            "用纯文本替换系统剪贴板的全部当前内容，最多 4096 个字符。不会自动粘贴。",
            json!({"text":{"type":"string","title":"要写入的文本","maxLength":MAX_CHARS}}),
            json!({"written":{"type":"boolean","title":"已写入"}}),
        ),
        tool(
            "clear_clipboard",
            "localWrite",
            "清空剪贴板",
            "清空系统剪贴板当前的所有格式，包括图片。不会删除剪贴板历史记录。",
            json!({}),
            json!({"cleared":{"type":"boolean","title":"已清空"}}),
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    text: String,
}

// EmptyClipboard needs a real owner for SetClipboardData. A message-only
// window lives on the worker thread until after the clipboard is closed.
struct Owner(HWND);
impl Owner {
    fn new() -> Result<Self, String> {
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .map(Self)
            .map_err(|_| "无法创建剪贴板所有者。".into())
        }
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Clipboard;
impl Clipboard {
    fn open(owner: Option<&Owner>, stop: &AtomicBool) -> Result<Self, String> {
        for _ in 0..10 {
            check(stop)?;
            if unsafe { OpenClipboard(owner.map(|w| w.0)) }.is_ok() {
                return Ok(Self);
            }
            thread::sleep(Duration::from_millis(15));
        }
        Err("剪贴板正被占用，请稍后重试。".into())
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct Buffer(HGLOBAL);
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}

fn check_length(text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_CHARS {
        return Err(LONG.into());
    }
    Ok(())
}

fn prepare(text: &str) -> Result<Buffer, String> {
    check_length(text)?;
    if text.contains('\0') {
        return Err("剪贴板文本不能包含空字符。".into());
    }
    let bytes: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    buffer(&bytes)
}

fn buffer(bytes: &[u8]) -> Result<Buffer, String> {
    unsafe {
        let buffer =
            Buffer(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).map_err(|_| MEMORY)?);
        let ptr = GlobalLock(buffer.0).cast::<u8>();
        if ptr.is_null() {
            return Err(MEMORY.into());
        }
        ptr.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        let _ = GlobalUnlock(buffer.0);
        Ok(buffer)
    }
}

fn decode(units: &[u16]) -> Result<String, String> {
    let end = units
        .iter()
        .position(|&v| v == 0)
        .ok_or(if units.len() > MAX_CHARS * 2 {
            LONG
        } else {
            INVALID
        })?;
    let text = String::from_utf16(&units[..end]).map_err(|_| INVALID)?;
    check_length(&text)?;
    Ok(text)
}

// The caller keeps the clipboard open (or owns this allocation) throughout.
// Bound access even for a maliciously large or unterminated CF_UNICODETEXT.
fn read_buffer(handle: HGLOBAL) -> Result<String, String> {
    unsafe {
        let count = (GlobalSize(handle) / size_of::<u16>()).min(MAX_CHARS * 2 + 1);
        let ptr = GlobalLock(handle).cast::<u16>();
        if ptr.is_null() {
            return Err(MEMORY.into());
        }
        let result = decode(std::slice::from_raw_parts(ptr, count));
        let _ = GlobalUnlock(handle);
        result
    }
}

pub(super) fn execute(name: &str, arguments: &str, stop: &AtomicBool) -> Result<Value, String> {
    let prepared = if name == "write_clipboard" {
        let Write { text } = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
        Some(prepare(&text)?)
    } else {
        let Empty {} = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
        None
    };
    if matches!(name, "clipboard_has_text" | "read_clipboard") {
        let _clipboard = Clipboard::open(None, stop)?;
        let available = unsafe { IsClipboardFormatAvailable(FORMAT) }.is_ok();
        if name == "clipboard_has_text" {
            return Ok(json!({"has_text":available}));
        }
        if !available {
            return Err("剪贴板中没有文本格式。".into());
        }
        check(stop)?;
        let data = unsafe { GetClipboardData(FORMAT) }.map_err(|_| "无法读取剪贴板文本。")?;
        let text = read_buffer(HGLOBAL(data.0))?;
        check(stop)?;
        return Ok(json!({"text":text}));
    }
    if !matches!(name, "write_clipboard" | "clear_clipboard") {
        return Err(BAD_ARGS.into());
    }
    replace(FORMAT, prepared, stop)?;
    Ok(if name == "write_clipboard" {
        json!({"written":true})
    } else {
        json!({"cleared":true})
    })
}

pub(super) fn write_dib(bytes: &[u8], stop: &AtomicBool) -> Result<(), String> {
    use windows::Win32::System::Ole::CF_DIB;
    check(stop)?;
    replace(CF_DIB.0.into(), Some(buffer(bytes)?), stop)
}

fn replace(format: u32, prepared: Option<Buffer>, stop: &AtomicBool) -> Result<(), String> {
    let owner = Owner::new()?;
    let _clipboard = Clipboard::open(Some(&owner), stop)?;
    check(stop)?;
    // Validate and allocate before discarding any data. Once emptied,
    // finish transferring ownership even if cancellation races the write.
    unsafe { EmptyClipboard() }.map_err(|_| "无法清空剪贴板。")?;
    if let Some(data) = prepared {
        unsafe { SetClipboardData(format, Some(HANDLE(data.0.0))) }
            .map_err(|_| "剪贴板已清空，但写入失败。")?;
        std::mem::forget(data);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_round_trip_uses_private_memory_only() {
        for text in ["", "多行\r\n文本\t🙂", &"🙂".repeat(MAX_CHARS)] {
            let buffer = prepare(text).unwrap();
            assert_eq!(read_buffer(buffer.0).unwrap(), text);
        }
        assert_eq!(decode(&[65, 0, 66, 0]).unwrap(), "A");
        assert!(decode(&[65]).is_err());
        assert!(decode(&[0xd800, 0]).is_err());
        assert!(decode(&vec![65; MAX_CHARS * 2 + 1]).is_err());
        assert!(
            decode(
                &vec![65; MAX_CHARS + 1]
                    .into_iter()
                    .chain([0])
                    .collect::<Vec<_>>()
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_invalid_input_before_opening_the_clipboard() {
        for text in ["a\0b", &"字".repeat(MAX_CHARS + 1)] {
            assert!(prepare(text).is_err());
        }
        let stop = AtomicBool::new(false);
        for name in [
            "clipboard_has_text",
            "read_clipboard",
            "write_clipboard",
            "clear_clipboard",
        ] {
            assert_eq!(
                execute(name, r#"{"extra":true}"#, &stop).unwrap_err(),
                BAD_ARGS
            );
        }
    }
}
