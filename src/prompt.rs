//! Native prompts owned by the host, independent of any WebView.
use tao::window::Window;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Deny,
    Once,
    Remember,
}

/// Dropping a pending review calls this on the UI thread, including on timeout.
pub type Dismiss = Box<dyn FnOnce()>;

#[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
pub fn review(
    _: &Window,
    title: &'static str,
    message: String,
    rememberable: bool,
    reply: impl Fn(Choice) + Send + 'static,
) -> Option<Dismiss> {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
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
    let cancelled = Arc::new(AtomicBool::new(false));
    let closed = cancelled.clone();
    std::thread::Builder::new()
        .name("review".into())
        .spawn(move || {
            *active.lock().unwrap() = Some(unsafe { GetCurrentThreadId() });
            let choice = if closed.load(Ordering::Acquire) {
                Choice::Deny
            } else if rememberable {
                capability_dialog(title, &message, &closed)
            } else if unsafe {
                MessageBoxW(
                    None,
                    &HSTRING::from(message),
                    &HSTRING::from(title),
                    MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST,
                ) == IDOK
            } {
                Choice::Once
            } else {
                Choice::Deny
            };
            *active.lock().unwrap() = None;
            if !closed.load(Ordering::Acquire) {
                reply(choice);
            }
        })
        .ok()?;
    Some(Box::new(move || {
        cancelled.store(true, Ordering::Release);
        if let Some(id) = *thread.lock().unwrap() {
            let _ = unsafe { EnumThreadWindows(id, Some(dismiss), LPARAM(0)) };
        }
    }))
}

// Use explicit action labels rather than assigning an approval to a system
// "No" button. The multiline field scrolls even for long installation IDs.
#[cfg(all(windows, not(all(debug_assertions, feature = "architecture-e2e"))))]
fn capability_dialog(
    title: &str,
    message: &str,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Choice {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    };

    const ONCE: usize = 101;
    const REMEMBER: usize = 102;
    unsafe extern "system" fn handle(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
        let result = match msg {
            WM_INITDIALOG => {
                // The borrowed flag lives through the modal call. Dismissal
                // can race creation before the thread has a visible window.
                let cancelled = unsafe { &*(l.0 as *const AtomicBool) };
                if !cancelled.load(Ordering::Acquire) {
                    return 1; // focus the first control, 拒绝
                }
                0
            }
            WM_CLOSE => 0,
            WM_COMMAND if w.0 == IDCANCEL.0 as usize => 0,
            WM_COMMAND if matches!(w.0, ONCE | REMEMBER) => w.0 as isize,
            _ => return 0,
        };
        let _ = unsafe { EndDialog(hwnd, result) };
        1
    }

    if message.is_empty() || message.contains('\0') || message.starts_with('\u{ffff}') {
        return Choice::Deny;
    }
    // DLGTEMPLATE and DLGITEMTEMPLATE contain DWORD styles followed by
    // WORD fields and zero-terminated UTF-16 strings. No resource DLL is needed.
    let dword = |n: u32| [n as u16, (n >> 16) as u16];
    let style =
        (WS_POPUP | WS_SYSMENU | WS_CAPTION).0 | (DS_MODALFRAME | DS_CENTER | DS_SETFONT) as u32;
    let mut words = Vec::from(dword(style));
    words.extend(dword(WS_EX_TOPMOST.0));
    words.extend([4, 0, 0, 328, 205, 0, 0]); // 4 controls, no menu or custom class
    words.extend(title.encode_utf16());
    words.extend([0, 9]); // title terminator and font size
    words.extend("Microsoft YaHei UI\0".encode_utf16());
    let mut control = |class: u16, id: u16, rect: [u16; 4], style: u32, label: &str| {
        if !words.len().is_multiple_of(2) {
            words.push(0);
        }
        words.extend(dword((WS_VISIBLE | WS_CHILD | WS_TABSTOP).0 | style));
        words.extend([0, 0]); // no extended styles
        words.extend(rect);
        words.extend([id, 0xffff, class]);
        words.extend(label.encode_utf16());
        words.extend([0, 0]); // label terminator and no creation data
    };
    const BUTTON: u16 = 0x80;
    const EDIT: u16 = 0x81;
    control(
        BUTTON,
        IDCANCEL.0 as u16,
        [10, 175, 65, 20],
        BS_DEFPUSHBUTTON as u32,
        "拒绝",
    );
    control(BUTTON, ONCE as u16, [115, 175, 75, 20], 0, "仅允许本次");
    control(
        BUTTON,
        REMEMBER as u16,
        [198, 175, 120, 20],
        0,
        "允许并记住此精确范围",
    );
    control(
        EDIT,
        103,
        [10, 10, 308, 155],
        (WS_BORDER | WS_VSCROLL).0 | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
        &message.replace("\r\n", "\n").replace('\n', "\r\n"),
    );
    // DialogBoxIndirectParamW requires DWORD alignment, including the base.
    words.push(0);
    let template: Vec<u32> = words
        .as_chunks::<2>()
        .0
        .iter()
        .map(|w| u32::from(w[0]) | (u32::from(w[1]) << 16))
        .collect();
    let result = unsafe {
        DialogBoxIndirectParamW(
            None,
            template.as_ptr().cast(),
            None,
            Some(handle),
            LPARAM(std::ptr::from_ref(cancelled) as isize),
        )
    };
    match result as usize {
        ONCE => Choice::Once,
        REMEMBER => Choice::Remember,
        _ => Choice::Deny,
    }
}

#[cfg(target_os = "linux")]
pub fn review(
    window: &Window,
    title: &'static str,
    message: String,
    rememberable: bool,
    reply: impl Fn(Choice) + 'static,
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
    if rememberable {
        dialog.add_button("拒绝", ResponseType::Cancel);
        dialog.add_button("仅允许本次", ResponseType::Accept);
        dialog.add_button("允许并记住此精确范围", ResponseType::Other(1));
    } else {
        dialog.add_button("取消", ResponseType::Cancel);
        dialog.add_button("确认授权", ResponseType::Accept);
    }
    dialog.set_default_response(ResponseType::Cancel);
    dialog.connect_response(move |_, response| {
        reply(match response {
            ResponseType::Accept => Choice::Once,
            ResponseType::Other(1) if rememberable => Choice::Remember,
            _ => Choice::Deny,
        })
    });
    dialog.show_all();
    Some(Box::new(move || dialog.close()))
}

#[cfg(target_os = "macos")]
pub fn review(
    window: &Window,
    title: &'static str,
    message: String,
    rememberable: bool,
    reply: impl Fn(Choice) + 'static,
) -> Option<Dismiss> {
    use block2::RcBlock;
    use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn, NSAlertThirdButtonReturn, NSWindow};
    use objc2_foundation::{MainThreadMarker, NSString};
    use tao::platform::macos::WindowExtMacOS;
    let alert = NSAlert::new(MainThreadMarker::new()?);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(&message));
    if rememberable {
        alert.addButtonWithTitle(&NSString::from_str("拒绝"));
        alert.addButtonWithTitle(&NSString::from_str("仅允许本次"));
        alert.addButtonWithTitle(&NSString::from_str("允许并记住此精确范围"));
    } else {
        alert.addButtonWithTitle(&NSString::from_str("取消"));
        alert.addButtonWithTitle(&NSString::from_str("确认授权"));
    }
    // Tao owns this NSWindow throughout the UI callback. AppKit copies the
    // block, and the pending review retains the alert until completion.
    let parent = unsafe { window.ns_window().cast::<NSWindow>().as_ref()? };
    let completion = RcBlock::new(move |result| {
        reply(if result == NSAlertSecondButtonReturn {
            Choice::Once
        } else if rememberable && result == NSAlertThirdButtonReturn {
            Choice::Remember
        } else {
            Choice::Deny
        })
    });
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
