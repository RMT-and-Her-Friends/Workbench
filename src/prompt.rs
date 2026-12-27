//! Native last resort when the WebView cannot display its own exit confirmation.
use tao::window::Window;

#[cfg(windows)]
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

#[cfg(windows)]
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
