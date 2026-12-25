use std::{io, path::Path};

pub fn background(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    command.creation_flags(CREATE_NO_WINDOW);
}
pub use background as extension_child;
use windows::{
    Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW},
    core::HSTRING,
};

fn win_error(error: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(error.code().0 & 0xffff)
}

pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    // No REPLACE_EXISTING and no cross-volume copy/delete fallback.
    unsafe {
        MoveFileExW(
            &HSTRING::from(from.as_os_str()),
            &HSTRING::from(to.as_os_str()),
            MOVE_FILE_FLAGS::default(),
        )
    }
    .map_err(win_error)
}
