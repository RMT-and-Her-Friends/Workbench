//! Native prompts owned by the host, independent of any WebView.
use tao::window::Window;

/// Dropping a pending review calls this on the UI thread, including on timeout.
pub type Dismiss = Box<dyn FnOnce()>;

#[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
pub fn review(
    _: &Window,
    title: &'static str,
    message: String,
    reply: impl Fn(bool) + Send + 'static,
) -> Option<Dismiss> {
    use std::sync::{Arc, Mutex};
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, WPARAM},
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{
                EnumThreadWindows, GetDlgItem, IDCANCEL, IDOK, MB_DEFBUTTON2, MB_ICONWARNING,
                MB_OKCANCEL, MB_TOPMOST, MessageBoxW, PostMessageW, WM_CLOSE,
            },
        },
        core::{BOOL, HSTRING},
    };

    unsafe extern "system" fn dismiss(hwnd: HWND, _: LPARAM) -> BOOL {
        // Only the isolated dialog thread is enumerated, never another app.
        unsafe {
            if GetDlgItem(Some(hwnd), IDCANCEL.0).is_ok() {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        BOOL(1)
    }

    // A modal call on the WebView thread would stop task updates and the
    // deadline. Keep the thread id valid until dismissal has been posted.
    let thread = Arc::new(Mutex::new(None));
    let active = thread.clone();
    std::thread::Builder::new()
        .name("review".into())
        .spawn(move || {
            *active.lock().unwrap() = Some(unsafe { GetCurrentThreadId() });
            let approved = unsafe {
                MessageBoxW(
                    None,
                    &HSTRING::from(message),
                    &HSTRING::from(title),
                    MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST,
                ) == IDOK
            };
            *active.lock().unwrap() = None;
            reply(approved);
        })
        .ok()?;
    Some(Box::new(move || {
        if let Some(id) = *thread.lock().unwrap() {
            let _ = unsafe { EnumThreadWindows(id, Some(dismiss), LPARAM(0)) };
        }
    }))
}

#[cfg(target_os = "linux")]
pub fn review(
    window: &Window,
    title: &'static str,
    message: String,
    reply: impl Fn(bool) + 'static,
) -> Option<Dismiss> {
    use gtk::{ButtonsType, DialogFlags, MessageDialog, MessageType, ResponseType, prelude::*};
    use tao::platform::unix::WindowExtUnix;
    let dialog = MessageDialog::new(
        Some(window.gtk_window()),
        DialogFlags::MODAL,
        MessageType::Warning,
        ButtonsType::None,
        &message,
    );
    dialog.set_title(title);
    dialog.add_button("取消", ResponseType::Cancel);
    dialog.add_button("确认授权", ResponseType::Accept);
    dialog.set_default_response(ResponseType::Cancel);
    dialog.connect_response(move |_, response| reply(response == ResponseType::Accept));
    dialog.show_all();
    Some(Box::new(move || dialog.close()))
}

#[cfg(target_os = "macos")]
pub fn review(
    window: &Window,
    title: &'static str,
    message: String,
    reply: impl Fn(bool) + 'static,
) -> Option<Dismiss> {
    use block2::RcBlock;
    use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn, NSWindow};
    use objc2_foundation::{MainThreadMarker, NSString};
    use tao::platform::macos::WindowExtMacOS;
    let alert = NSAlert::new(MainThreadMarker::new()?);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(&message));
    alert.addButtonWithTitle(&NSString::from_str("取消"));
    alert.addButtonWithTitle(&NSString::from_str("确认授权"));
    // Tao owns this NSWindow throughout the UI callback. AppKit copies the
    // block, and the pending review retains the alert until completion.
    let parent = unsafe { window.ns_window().cast::<NSWindow>().as_ref()? };
    let completion = RcBlock::new(move |result| reply(result == NSAlertSecondButtonReturn));
    alert.beginSheetModalForWindow_completionHandler(parent, Some(&completion));
    Some(Box::new(move || {
        let sheet = alert.window();
        if let Some(parent) = sheet.sheetParent() {
            parent.endSheet(&sheet);
        }
    }))
}

#[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
pub fn startup_error(detail: &str) {
    use windows::{
        Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        core::{HSTRING, w},
    };
    let hint = if detail.contains("os error 5") || detail.contains("denied") {
        "Windows 拒绝了文件访问。请将工作台完整解压到用户可写的目录后重试。请保留原有数据和锁文件。"
    } else if detail.contains("alreadyRunning") || detail.contains("already running") {
        "已有工作台实例正在使用数据目录。请先检查任务栏和系统托盘。"
    } else {
        "请保留下面的错误信息，以便排查。"
    };
    let message = HSTRING::from(format!("{hint}\n\n{detail}"));
    unsafe {
        MessageBoxW(
            None,
            &message,
            w!("若梦兔工作台启动失败"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(all(windows, debug_assertions, feature = "architecture-e2e"))]
pub fn pick_file(_: &Window, _: bool) -> Option<String> {
    eprintln!("Unexpected file picker in isolated test");
    None
}

#[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
pub fn pick_file(window: &Window, image_only: bool) -> Option<String> {
    use tao::platform::windows::WindowExtWindows;
    use windows::{
        Win32::{Foundation::HWND, UI::Controls::Dialogs::*},
        core::{PCWSTR, PWSTR},
    };
    let mut path = vec![0u16; 32768];
    let filter: Vec<u16> = if image_only {
        "图片 (*.png, *.jpg, *.jpeg)\0*.png;*.jpg;*.jpeg\0\0"
    } else {
        "所有文件 (*.*)\0*.*\0\0"
    }
    .encode_utf16()
    .collect();
    let mut info = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(window.hwnd() as _),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(path.as_mut_ptr()),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    // Both buffers and the parent window live through the modal call.
    if !unsafe { GetOpenFileNameW(&mut info) }.as_bool() {
        return None;
    }
    String::from_utf16(&path[..path.iter().position(|&c| c == 0)?]).ok()
}

#[cfg(all(windows, debug_assertions, feature = "architecture-e2e"))]
pub fn confirm(_: &Window, _: &str, _: [&str; 3]) -> bool {
    eprintln!("Unexpected exit confirmation in isolated test");
    false
}

#[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
pub fn confirm(window: &Window, title: &str, [message, ..]: [&str; 3]) -> bool {
    use tao::platform::windows::WindowExtWindows;
    use windows::{
        Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{
                IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
            },
        },
        core::HSTRING,
    };
    let parent = HWND(window.hwnd() as _);
    // The window is owned by the current UI thread and outlives this modal call.
    unsafe {
        MessageBoxW(
            Some(parent),
            &HSTRING::from(message),
            &HSTRING::from(title),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

#[cfg(target_os = "linux")]
pub fn confirm(window: &Window, title: &str, [message, wait, quit]: [&str; 3]) -> bool {
    use gtk::{ButtonsType, DialogFlags, MessageDialog, MessageType, ResponseType, prelude::*};
    use tao::platform::unix::WindowExtUnix;
    let dialog = MessageDialog::new(
        Some(window.gtk_window()),
        DialogFlags::MODAL,
        MessageType::Warning,
        ButtonsType::None,
        message,
    );
    dialog.set_title(title);
    dialog.add_button(wait, ResponseType::Cancel);
    dialog.add_button(quit, ResponseType::Accept);
    dialog.set_default_response(ResponseType::Cancel);
    let confirmed = dialog.run() == ResponseType::Accept;
    dialog.close();
    confirmed
}

#[cfg(target_os = "macos")]
pub fn confirm(_: &Window, title: &str, [message, wait, quit]: [&str; 3]) -> bool {
    use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn};
    use objc2_foundation::{MainThreadMarker, NSString};
    let Some(main) = MainThreadMarker::new() else {
        return false;
    };
    let alert = NSAlert::new(main);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(message));
    alert.addButtonWithTitle(&NSString::from_str(wait));
    alert.addButtonWithTitle(&NSString::from_str(quit));
    alert.runModal() == NSAlertSecondButtonReturn
}
