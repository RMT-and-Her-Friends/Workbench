//! Output-only Interception adapter. No receive loop or device filters.
use super::*;
use std::{collections::BTreeMap, ffi::c_void, os::windows::fs::MetadataExt};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE, POINT},
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        UI::WindowsAndMessaging::{
            GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    },
    core::{HSTRING, s},
};

const DLL: &str = "请在键鼠包的 drivers/ahi 目录安装匹配系统架构的 interception.dll。";
const DRIVER: &str = "无法连接 Interception，请检查驱动及设备状态。";
const KEY: &str = "AHI 不支持该键或文本，请检查输入方式。";
const POINTER: &str = "AHI 无法确认指针到达目标位置，已停止输入。";

// C ABI from https://github.com/oblitum/Interception/blob/master/library/interception.h
type Context = *mut c_void;
type Create = unsafe extern "C" fn() -> Context;
type Destroy = unsafe extern "C" fn(Context);
type HardwareId = unsafe extern "C" fn(Context, i32, *mut c_void, u32) -> u32;
type SendStroke = unsafe extern "C" fn(Context, i32, *const Stroke, u32) -> i32;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyStroke {
    code: u16,
    state: u16,
    information: u32,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct MouseStroke {
    state: u16,
    flags: u16,
    rolling: i16,
    padding: u16,
    x: i32,
    y: i32,
    information: u32,
}
#[repr(C)]
union Stroke {
    key: KeyStroke,
    mouse: MouseStroke,
}

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this guard owns one reference returned by LoadLibraryExW.
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

impl Library {
    fn open() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|_| DLL)?;
        let mut path = exe
            .parent()
            .filter(|p| p.is_absolute())
            .ok_or(DLL)?
            .to_owned();
        const REPARSE_POINT: u32 = 0x400;
        for component in ["drivers", "ahi", "interception.dll"] {
            path.push(component);
            let meta = path.symlink_metadata().map_err(|_| DLL)?;
            if meta.file_attributes() & REPARSE_POINT != 0 {
                return Err(DLL.into());
            }
        }
        let path = HSTRING::from(path.as_os_str());
        // SAFETY: the trusted package supplies the absolute DLL path. Restrict
        // dependency lookup to System32, excluding PATH and the working directory.
        unsafe { LoadLibraryExW(&path, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map(Self)
            .map_err(|_| DLL.into())
    }
}

fn key_stroke(scan: u32) -> Result<KeyStroke, String> {
    if scan & 0xff == 0 {
        return Err(KEY.into());
    }
    let state = match scan >> 8 {
        0 => 0,
        0xe0 => 2, // INTERCEPTION_KEY_E0
        _ => return Err(KEY.into()),
    };
    Ok(KeyStroke {
        code: (scan & 0xff) as u16,
        state,
        information: 0,
    })
}

fn mouse_stroke(flags: MOUSE_EVENT_FLAGS, delta: i32) -> Result<MouseStroke, String> {
    let state = match flags {
        MOUSEEVENTF_LEFTDOWN => 0x01,
        MOUSEEVENTF_LEFTUP => 0x02,
        MOUSEEVENTF_RIGHTDOWN => 0x04,
        MOUSEEVENTF_RIGHTUP => 0x08,
        MOUSEEVENTF_MIDDLEDOWN => 0x10,
        MOUSEEVENTF_MIDDLEUP => 0x20,
        MOUSEEVENTF_WHEEL => 0x400,
        MOUSEEVENTF_HWHEEL => 0x800,
        _ => return Err(BAD.into()),
    };
    let rolling = i16::try_from(delta).map_err(|_| BAD)?;
    Ok(MouseStroke {
        state,
        rolling,
        ..Default::default()
    })
}

// Quantize the center of the pixel, including monitors with negative origins.
fn axis(pixel: i32, origin: i32, extent: i32) -> Result<i32, String> {
    let offset = i64::from(pixel) - i64::from(origin);
    if !(1..=65536).contains(&extent) || !(0..i64::from(extent)).contains(&offset) {
        return Err(POINTER.into());
    }
    // x = floor(normalized * extent / 65536). Pick the midpoint of all
    // representable values that map to the desired pixel, including edges.
    let extent = i64::from(extent);
    let first = |n| (n * 65536 + extent - 1) / extent;
    Ok(((first(offset) + first(offset + 1)) / 2) as i32)
}

#[derive(Default)]
struct Plan {
    keyboard: Option<i32>,
    mouse: Option<i32>,
    scans: BTreeMap<u16, KeyStroke>,
}
impl Plan {
    fn new(steps: &[Step], keyboard: Option<i32>, mouse: Option<i32>) -> Result<Self, String> {
        let mut plan = Self::default();
        for step in steps {
            match step {
                Step::PressKey { key, .. } | Step::KeyChord { key, .. } => {
                    let id = keyboard
                        .filter(|n| (1..=10).contains(n))
                        .ok_or("请为 AHI 选择键盘设备编号 1–10。")?;
                    plan.keyboard = Some(id);
                    plan.add(virtual_key(key)?)?;
                    if let Step::KeyChord { modifiers, .. } = step {
                        for m in modifiers {
                            plan.add(match m {
                                Modifier::Ctrl => VK_CONTROL,
                                Modifier::Shift => VK_SHIFT,
                                Modifier::Alt => VK_MENU,
                            })?;
                        }
                    }
                }
                Step::TypeText { .. } => return Err(KEY.into()),
                Step::Wait { .. } => {}
                Step::ClickWindow { .. }
                | Step::MoveMouse { .. }
                | Step::DragMouse { .. }
                | Step::ScrollMouse { .. } => {
                    let id = mouse
                        .filter(|n| (11..=20).contains(n))
                        .ok_or("请为 AHI 选择鼠标设备编号 11–20。")?;
                    plan.mouse = Some(id);
                }
            }
        }
        Ok(plan)
    }

    // Resolve once so a keyboard layout change cannot alter the release.
    fn add(&mut self, key: VIRTUAL_KEY) -> Result<(), String> {
        let scan = unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_VSC_EX) };
        self.scans.insert(key.0, key_stroke(scan)?);
        Ok(())
    }
}

pub(super) struct Ahi {
    _library: Library,
    ctx: Context,
    destroy: Destroy,
    output: SendStroke,
    plan: Plan,
}
impl Drop for Ahi {
    fn drop(&mut self) {
        // SAFETY: the context is owned by this instance. The DLL is unloaded
        // after this destructor, including on an unsuccessful device check.
        unsafe { (self.destroy)(self.ctx) }
    }
}

impl Ahi {
    pub(super) fn device(&self, keyboard: bool) -> Option<i32> {
        if keyboard {
            self.plan.keyboard
        } else {
            self.plan.mouse
        }
    }

    pub(super) fn open(
        steps: &[Step],
        keyboard: Option<i32>,
        mouse: Option<i32>,
    ) -> Result<Self, String> {
        let plan = Plan::new(steps, keyboard, mouse)?;
        let library = Library::open()?;
        macro_rules! export {
            ($name:literal, $ty:ty) => {{
                // SAFETY: these four exports have the C signatures above.
                // Keep the module loaded for the entire context lifetime.
                unsafe {
                    let ptr = GetProcAddress(library.0, s!($name)).ok_or(DLL)?;
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(ptr)
                }
            }};
        }
        let create = export!("interception_create_context", Create);
        let destroy = export!("interception_destroy_context", Destroy);
        let hardware_id = export!("interception_get_hardware_id", HardwareId);
        let output = export!("interception_send", SendStroke);
        let ctx = unsafe { create() };
        if ctx.is_null() {
            return Err(DRIVER.into());
        }
        let session = Self {
            _library: library,
            ctx,
            destroy,
            output,
            plan,
        };
        for id in [session.plan.keyboard, session.plan.mouse]
            .into_iter()
            .flatten()
        {
            let mut buffer = [0u16; 1024];
            let capacity = size_of_val(&buffer) as u32;
            // SAFETY: a live context, a validated slot and a writable buffer
            // whose capacity the driver accepts in bytes.
            let bytes = unsafe { hardware_id(ctx, id, buffer.as_mut_ptr().cast(), capacity) };
            if !(2..=capacity).contains(&bytes) || buffer[0] == 0 {
                return Err(format!("AHI 设备 {id} 不可用，未发送输入。"));
            }
        }
        Ok(session)
    }

    fn emit(&self, device: Option<i32>, stroke: Stroke) -> Result<(), String> {
        let id = device.ok_or(DRIVER)?;
        // SAFETY: one aligned record matching the selected device class.
        if unsafe { (self.output)(self.ctx, id, &stroke, 1) } == 1 {
            Ok(())
        } else {
            Err(DRIVER.into())
        }
    }

    pub(super) fn send(&self, event: &INPUT) -> Result<(), String> {
        match event.r#type {
            INPUT_KEYBOARD => {
                // SAFETY: native::keyboard initialized the keyboard union member.
                let k = unsafe { event.Anonymous.ki };
                if k.dwFlags.contains(KEYEVENTF_UNICODE) {
                    return Err(KEY.into());
                }
                let mut key = *self.plan.scans.get(&k.wVk.0).ok_or(KEY)?;
                if k.dwFlags.contains(KEYEVENTF_KEYUP) {
                    key.state |= 1;
                }
                if k.dwFlags.contains(KEYEVENTF_EXTENDEDKEY) {
                    key.state |= 2;
                }
                self.emit(self.plan.keyboard, Stroke { key })
            }
            INPUT_MOUSE => {
                // SAFETY: native::mouse initialized the mouse union member.
                let m = unsafe { event.Anonymous.mi };
                let mouse = mouse_stroke(m.dwFlags, m.mouseData as i32)?;
                self.emit(self.plan.mouse, Stroke { mouse })
            }
            _ => Err(BAD.into()),
        }
    }

    pub(super) fn position(&self, screen: POINT) -> Result<(), String> {
        let metrics = |index| unsafe { GetSystemMetrics(index) };
        let mouse = MouseStroke {
            flags: 0x001 | 0x002, // absolute + virtual desktop
            x: axis(
                screen.x,
                metrics(SM_XVIRTUALSCREEN),
                metrics(SM_CXVIRTUALSCREEN),
            )?,
            y: axis(
                screen.y,
                metrics(SM_YVIRTUALSCREEN),
                metrics(SM_CYVIRTUALSCREEN),
            )?,
            ..Default::default()
        };
        self.emit(self.plan.mouse, Stroke { mouse })?;
        // Driver completion and desktop cursor state can lag each other.
        // Re-read for a bounded interval without ever resending the motion.
        let stop = std::time::Instant::now() + std::time::Duration::from_millis(25);
        loop {
            let mut actual = POINT::default();
            unsafe { GetCursorPos(&mut actual) }.map_err(|_| POINTER)?;
            if actual == screen {
                return Ok(());
            }
            if std::time::Instant::now() >= stop {
                return Err(POINTER.into());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stroke_abi_and_mapping() {
        assert_eq!(size_of::<KeyStroke>(), 8);
        assert_eq!(size_of::<Stroke>(), 20);
        assert_eq!(std::mem::offset_of!(MouseStroke, x), 8);
        assert_eq!(key_stroke(0x1e).unwrap().state, 0);
        let arrow = key_stroke(0xe04b).unwrap();
        assert_eq!((arrow.code, arrow.state), (0x4b, 2));
        assert!(key_stroke(0).is_err());
        assert!(key_stroke(0xe11d).is_err());
        assert_eq!(mouse_stroke(MOUSEEVENTF_LEFTUP, 0).unwrap().state, 2);
        let wheel = mouse_stroke(MOUSEEVENTF_HWHEEL, -120).unwrap();
        assert_eq!((wheel.state, wheel.rolling), (0x800, -120));
        assert!(mouse_stroke(MOUSEEVENTF_WHEEL, i32::MAX).is_err());
    }

    #[test]
    fn exact_pixel_center_on_negative_origin_screen() {
        for x in [-1920, -15, 0, 1, 1919] {
            let value = axis(x, -1920, 3840).unwrap();
            assert_eq!(value * 3840 / 65536 - 1920, x);
        }
        for x in [0, 1, 59998, 59999] {
            let value = axis(x, 0, 60000).unwrap();
            assert_eq!(i64::from(value) * 60000 / 65536, i64::from(x));
        }
        assert!(axis(-1921, -1920, 3840).is_err());
        assert!(axis(1920, -1920, 3840).is_err());
        assert!(axis(i32::MAX, i32::MIN, 0).is_err());
    }

    #[test]
    fn devices_required_before_opening_the_library() {
        let steps = [Step::MoveMouse {
            x: 1,
            y: 2,
            relative: false,
            duration_ms: 0,
        }];
        for id in [None, Some(10), Some(21)] {
            assert!(Plan::new(&steps, None, id).is_err());
        }
        assert_eq!(Plan::new(&steps, None, Some(11)).unwrap().mouse, Some(11));
        let keys = [Step::PressKey {
            key: "A".into(),
            count: 1,
            hold_ms: 0,
            interval_ms: 0,
        }];
        for id in [None, Some(0), Some(11)] {
            assert!(Plan::new(&keys, id, None).is_err());
        }
        let [key] = keys;
        let [movement] = steps;
        let both = [key, movement];
        assert!(Plan::new(&both, Some(1), None).is_err());
        let plan = Plan::new(&both, Some(1), Some(20)).unwrap();
        assert_eq!((plan.keyboard, plan.mouse), (Some(1), Some(20)));
        assert!(plan.scans.contains_key(&VK_A.0));
    }
}
