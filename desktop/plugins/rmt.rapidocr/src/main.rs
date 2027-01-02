use serde_json::json;
use std::{
    ffi::{CStr, c_char, c_void},
    io::{self, Read},
    os::windows::ffi::OsStrExt,
    process::ExitCode,
    ptr,
};

type Handle = *mut c_void;
type Callback = unsafe extern "system" fn(Handle, *const c_char, *const c_void);

// Windows x64 ABI from RMT Plugins/RapidOcr/RapidOcr.ahk.
#[link(name = "RapidOcrOnnx", kind = "raw-dylib")]
unsafe extern "C" {
    fn OcrInit(
        det: *const u16,
        cls: *const u16,
        rec: *const u16,
        dict: *const u16,
        threads: i32,
    ) -> Handle;
    fn OcrGetLastError(handle: Handle) -> *const c_char;
    fn OcrDetectBinary(
        handle: Handle,
        data: *const u8,
        size: usize,
        options: *const c_void,
        callback: Callback,
        user: Handle,
    ) -> i32;
    fn OcrDestroy(handle: Handle);
}

struct Engine(Handle);
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { OcrDestroy(self.0) }
    }
}
impl Engine {
    fn check(&self) -> Result<(), String> {
        let message = unsafe { OcrGetLastError(self.0) };
        if !message.is_null() {
            let error = unsafe { CStr::from_ptr(message) };
            if !error.is_empty() {
                return Err(error.to_string_lossy().into_owned());
            }
        }
        Ok(())
    }
}

// Detection is synchronous. Copy the engine-owned text before the callback returns.
unsafe extern "system" fn receive(user: Handle, text: *const c_char, _: *const c_void) {
    let output = unsafe { &mut *user.cast::<Option<String>>() };
    *output = Some(if text.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .trim()
            .to_owned()
    });
}

fn recognize() -> Result<String, String> {
    if std::env::args().nth(1).as_deref() != Some("recognize") {
        return Err("未知指令".into());
    }
    let mut png = Vec::new();
    io::stdin()
        .lock()
        .take(70_000_001)
        .read_to_end(&mut png)
        .map_err(|e| e.to_string())?;
    if png.len() > 70_000_000 || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("需要不超过 70 MB 的 PNG 图片".into());
    }
    let models = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("models");
    let model = |file: &str| {
        models
            .join(file)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<u16>>()
    };
    let det = model("ch_PP-OCRv6_det.onnx");
    let rec = model("ch_PP-OCRv6_rec.onnx");
    let dict = model("ppocrv6_tiny_dict.txt");
    let handle = unsafe {
        OcrInit(
            det.as_ptr(),
            [0u16].as_ptr(),
            rec.as_ptr(),
            dict.as_ptr(),
            2,
        )
    };
    if handle.is_null() {
        return Err("模型初始化失败".into());
    }
    let engine = Engine(handle);
    engine.check()?;
    let mut result: Option<String> = None;
    let ok = unsafe {
        OcrDetectBinary(
            engine.0,
            png.as_ptr(),
            png.len(),
            ptr::null(),
            receive,
            ptr::from_mut(&mut result).cast(),
        )
    };
    if ok == 0 || result.is_none() {
        engine.check()?;
        return Err("RapidOCR 未返回识别结果".into());
    }
    Ok(result.unwrap())
}

fn main() -> ExitCode {
    match recognize() {
        Ok(text) => {
            println!("{}", json!({"value":text}));
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{}", json!({"error":error}));
            ExitCode::FAILURE
        }
    }
}
