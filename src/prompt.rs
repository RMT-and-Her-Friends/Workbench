//! Native last resort when the WebView cannot display its own exit confirmation.
use tao::window::Window;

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
