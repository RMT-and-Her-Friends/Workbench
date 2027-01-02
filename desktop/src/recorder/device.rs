//! Process-local platform primitives for the trusted desktop recorder.
//! No global input stream is forwarded through the plugin protocol.
use windows::{
    Win32::{
        Foundation::HWND,
        UI::{
            Input::{
                KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY},
                *,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
pub fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0.into()) < 0 }
}
pub fn acquire() -> std::sync::MutexGuard<'static, ()> {
    static REGISTRATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
    REGISTRATION.lock().unwrap_or_else(|e| e.into_inner())
}
const MOUSE_ERROR: &str = "无法接收目标窗口的鼠标操作。";
const DEVICE_SIZE: u32 = size_of::<RAWINPUTDEVICE>() as u32;

// Raw Input permits one registration per device class per process. Borrow
// only the mouse registration while the target is active, then restore its previous owner.
pub struct MouseSink {
    pub hwnd: HWND,
    previous: RAWINPUTDEVICE,
}

fn registered_mouse() -> Result<Option<RAWINPUTDEVICE>, String> {
    let mut count = 0;
    unsafe {
        if GetRegisteredRawInputDevices(None, &mut count, DEVICE_SIZE) == u32::MAX {
            return Err(MOUSE_ERROR.into());
        }
        if count == 0 {
            return Ok(None);
        }
        let mut devices = vec![RAWINPUTDEVICE::default(); count as usize];
        let read =
            GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut count, DEVICE_SIZE);
        if read == u32::MAX {
            return Err(MOUSE_ERROR.into());
        }
        Ok(devices
            .into_iter()
            .take(read as usize)
            .find(|d| d.usUsagePage == 1 && d.usUsage == 2))
    }
}

impl MouseSink {
    pub fn open() -> Result<Self, String> {
        let remove = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        };
        let previous = registered_mouse()?.unwrap_or(remove);
        unsafe {
            let hwnd = CreateWindowExW(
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
            .map_err(|_| MOUSE_ERROR)?;
            let sink = Self { hwnd, previous };
            let mouse = RAWINPUTDEVICE {
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
                ..remove
            };
            RegisterRawInputDevices(&[mouse], DEVICE_SIZE).map_err(|_| MOUSE_ERROR)?;
            Ok(sink)
        }
    }
}

impl Drop for MouseSink {
    fn drop(&mut self) {
        unsafe {
            // Don't overwrite a newer registration if another component took over.
            if matches!(registered_mouse(), Ok(Some(d)) if d.hwndTarget == self.hwnd) {
                let _ = RegisterRawInputDevices(&[self.previous], DEVICE_SIZE);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

pub fn mouse_packet(msg: &MSG) -> Option<(u32, i32)> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    unsafe {
        let read = GetRawInputData(
            HRAWINPUT(msg.lParam.0 as _),
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if read != size_of::<RAWINPUT>() as u32 || raw.header.dwType != RIM_TYPEMOUSE.0 {
            return None;
        }
        let buttons = raw.data.mouse.Anonymous.Anonymous;
        Some((
            buttons.usButtonFlags.into(),
            buttons.usButtonData as i16 as i32,
        ))
    }
}
