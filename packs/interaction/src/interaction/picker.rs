//! A shell dialog runs its own modal loop. On timeout or cancellation
//! signal only dialogs on this invocation's native thread.
use super::*;
use std::{sync::mpsc, thread};
use windows::{
    Win32::{
        Foundation::{E_ABORT, ERROR_CANCELLED, HWND, LPARAM, WPARAM},
        System::{Com::*, Threading::GetCurrentThreadId},
        UI::{
            Shell::*,
            WindowsAndMessaging::{EnumThreadWindows, GetClassNameW, PostMessageW, WM_CLOSE},
        },
    },
    core::{BOOL, HRESULT, HSTRING},
};

unsafe extern "system" fn close_picker(hwnd: HWND, _: LPARAM) -> BOOL {
    let mut name = [0u16; 16];
    unsafe {
        let n = GetClassNameW(hwnd, &mut name);
        if name[..n as usize]
            .iter()
            .copied()
            .eq("#32770".encode_utf16())
        {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    true.into()
}

pub(super) fn pick(q: &Question, limit: Limit) -> Result<Value, String> {
    // All COM interfaces are released before uninitializing this worker.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| FAILED)?;
        let answer = (|| -> windows::core::Result<Value> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetTitle(&HSTRING::from(format!("若梦兔 · 宏输入　{}", q.prompt)))?;
            let mut options = dialog.GetOptions()?
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_NOCHANGEDIR
                | FOS_DONTADDTORECENT;
            options |= if q.mode() == "选择目录" {
                FOS_PICKFOLDERS
            } else {
                FOS_FILEMUSTEXIST
            };
            dialog.SetOptions(options)?;
            let tid = GetCurrentThreadId();
            let result = thread::scope(|scope| {
                let (done, wait) = mpsc::channel::<()>();
                let timer = &limit;
                thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        while let Err(mpsc::RecvTimeoutError::Timeout) =
                            wait.recv_timeout(Duration::from_millis(100))
                        {
                            if timer.expired() {
                                let _ = EnumThreadWindows(tid, Some(close_picker), LPARAM(0));
                            }
                        }
                    })
                    .map_err(|_| E_ABORT)?;
                let result = dialog.Show(None);
                drop(done);
                result
            });
            if limit.expired() {
                return Ok(dismissed(true));
            }
            if let Err(err) = result {
                if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                    return Ok(dismissed(false));
                }
                return Err(err);
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = path.to_string();
            CoTaskMemFree(Some(path.0.cast()));
            Ok(accepted(json!(text.map_err(|_| E_ABORT)?)))
        })();
        CoUninitialize();
        answer.map_err(|_| "无法打开文件或目录选择器。".into())
    }
}
