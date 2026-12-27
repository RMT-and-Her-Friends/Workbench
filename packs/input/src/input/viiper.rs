//! One local VIIPER bus per call. Only the service creates virtual devices.
//! Wire format: https://github.com/Alia5/VIIPER/blob/v0.9.0/docs/api/overview.md
use super::*;
use std::{
    cell::Cell,
    collections::BTreeMap,
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::UI::Input::{
    GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME,
    RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};

const OFFLINE: &str = "无法连接本机 VIIPER 服务（127.0.0.1:3242）。";
const INVALID: &str = "VIIPER 服务拒绝请求或应答无效，请检查本机服务和 USBIP 挂载。";
const LOST: &str = "VIIPER 设备连接已断开或发送失败。";
const TIMEOUT: &str = "等待 VIIPER 设备就绪超时，请检查 USBIP 驱动。";
const POLL: Duration = Duration::from_millis(50);

fn connect(command: &str) -> Result<TcpStream, String> {
    let address = SocketAddr::from(([127, 0, 0, 1], 3242));
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_millis(500)).map_err(|_| OFFLINE)?;
    stream.set_nodelay(true).map_err(|_| OFFLINE)?;
    stream
        .set_write_timeout(Some(Duration::from_millis(500)))
        .map_err(|_| OFFLINE)?;
    stream
        .write_all(format!("{command}\0").as_bytes())
        .map_err(|_| LOST)?;
    Ok(stream)
}

fn check(cancelled: Option<&AtomicBool>, deadline: Instant) -> Result<(), String> {
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err("已取消".into());
    }
    if Instant::now() >= deadline {
        return Err(TIMEOUT.into());
    }
    Ok(())
}

fn request(
    command: &str,
    cancelled: Option<&AtomicBool>,
    deadline: Instant,
) -> Result<Value, String> {
    check(cancelled, deadline)?;
    let mut stream = connect(command)?;
    stream.set_read_timeout(Some(POLL)).map_err(|_| LOST)?;
    let mut data = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        check(cancelled, deadline)?;
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(_) => return Err(LOST.into()),
        };
        let len = chunk[..n]
            .iter()
            .position(|b| matches!(b, 0 | b'\n'))
            .unwrap_or(n);
        data.extend_from_slice(&chunk[..len]);
        if data.len() > 65536 {
            return Err(INVALID.into());
        }
        if n == 0 || len < n {
            let reply: Value = serde_json::from_slice(&data).map_err(|_| INVALID)?;
            if !reply.is_object() || reply.get("status").is_some() {
                return Err(INVALID.into());
            }
            return Ok(reply);
        }
    }
}

fn id(value: &Value) -> Result<u32, String> {
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|v| *v != 0)
        .ok_or_else(|| INVALID.into())
}

// Compare Raw Input handles, since an existing VIIPER device of the same
// model is not evidence that the new USBIP device attached.
fn devices() -> Result<Vec<RAWINPUTDEVICELIST>, String> {
    let size = size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut count = 0;
    if unsafe { GetRawInputDeviceList(None, &mut count, size) } == u32::MAX {
        return Err("无法读取 Windows 输入设备列表。".into());
    }
    count += 8;
    let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
    let n = unsafe { GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, size) };
    if n == u32::MAX {
        return Err("无法读取 Windows 输入设备列表。".into());
    }
    list.truncate(n as usize);
    Ok(list)
}

fn matches_device(device: &RAWINPUTDEVICELIST, keyboard: bool) -> bool {
    let (kind, marker) = if keyboard {
        (RIM_TYPEKEYBOARD, "VID_2E8A&PID_0010")
    } else {
        (RIM_TYPEMOUSE, "VID_2E8A&PID_0011")
    };
    if device.dwType != kind {
        return false;
    }
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let n = unsafe {
        GetRawInputDeviceInfoW(
            Some(device.hDevice),
            RIDI_DEVICENAME,
            Some(path.as_mut_ptr().cast()),
            &mut len,
        )
    } as usize;
    n <= path.len()
        && String::from_utf16_lossy(&path[..n])
            .to_ascii_uppercase()
            .contains(marker)
}

struct Device {
    id: u32,
    stream: TcpStream,
    keyboard: bool,
    handle: usize,
}

impl Device {
    fn verify(&self) -> Result<(), String> {
        let mut feedback = [0; 256];
        // Only keyboard LED feedback is valid after the stream handshake.
        match (&self.stream).read(&mut feedback) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Ok(n) if n > 0 && self.keyboard && feedback[..n].iter().all(|&v| v < 32) => Ok(()),
            _ => Err(LOST.into()),
        }
    }

    fn report(&self, bytes: &[u8]) -> Result<(), String> {
        self.verify()?;
        (&self.stream).write_all(bytes).map_err(|_| {
            // A partial packet cannot be followed by another HID report.
            let _ = self.stream.shutdown(Shutdown::Both);
            LOST.to_owned()
        })
    }
}

#[derive(Default)]
pub(super) struct Viiper {
    bus: Option<u32>,
    keyboard: Option<Device>,
    mouse: Option<Device>,
    usages: BTreeMap<u16, u8>,
    // Each native stroke is one main key plus zero or more modifiers.
    keys: Cell<[u8; 3]>,
    buttons: Cell<u8>,
}

impl Viiper {
    pub(super) fn open(steps: &[Step], cancelled: &AtomicBool) -> Result<Self, String> {
        let mut session = Self::default();
        let mut mouse = false;
        for step in steps {
            match step {
                Step::PressKey { key, .. } | Step::KeyChord { key, .. } => {
                    let vk = virtual_key(key)?;
                    session.usages.insert(vk.0, usage(vk)?);
                    if matches!(step, Step::KeyChord { .. }) {
                        for vk in [VK_CONTROL, VK_SHIFT, VK_MENU] {
                            session.usages.insert(vk.0, usage(vk)?);
                        }
                    }
                }
                Step::ClickWindow { .. } | Step::DragMouse { .. } | Step::ScrollMouse { .. } => {
                    mouse = true
                }
                Step::TypeText { .. } => return Err("VIIPER 不支持 Unicode 文本输入。".into()),
                Step::MoveMouse { .. } | Step::Wait { .. } => {}
            }
        }
        let keyboard = !session.usages.is_empty();
        let deadline = Instant::now() + Duration::from_secs(19);
        check(Some(cancelled), deadline)?;
        if !keyboard && !mouse {
            return Ok(session);
        }
        // Finish reading the assigned bus ID even if cancellation arrives
        // during create. From here on Drop handles every partial mount.
        let reply = request(
            "bus/create",
            None,
            Instant::now() + Duration::from_millis(1500),
        )?;
        let bus = id(&reply["busId"])?;
        session.bus = Some(bus);
        for (kind, needed, slot) in [
            ("keyboard", keyboard, &mut session.keyboard),
            ("mouse", mouse, &mut session.mouse),
        ] {
            if !needed {
                continue;
            }
            check(Some(cancelled), deadline)?;
            let before = devices()?;
            let command = format!(r#"bus/{bus}/add {{"type":"{kind}"}}"#);
            let reply = request(&command, Some(cancelled), deadline)?;
            if id(&reply["busId"])? != bus || reply["type"] != kind {
                return Err(INVALID.into());
            }
            let dev = id(&reply["devId"])?;
            let stream = connect(&format!("bus/{bus}/{dev}"))?;
            stream.set_nonblocking(true).map_err(|_| LOST)?;
            let device = slot.insert(Device {
                id: dev,
                stream,
                keyboard: kind == "keyboard",
                handle: 0,
            });
            let ready_by = deadline.min(Instant::now() + Duration::from_secs(3));
            loop {
                check(Some(cancelled), ready_by)?;
                device.verify()?;
                if let Some(d) = devices()?.iter().find(|d| {
                    !before.iter().any(|old| old.hDevice == d.hDevice)
                        && matches_device(d, device.keyboard)
                }) {
                    device.handle = d.hDevice.0 as usize;
                    break;
                }
                thread::sleep(POLL);
            }
        }
        check(Some(cancelled), deadline)?;
        let attached = devices()?;
        for device in session.keyboard.iter().chain(&session.mouse) {
            if !attached
                .iter()
                .any(|d| d.hDevice.0 as usize == device.handle)
            {
                return Err(LOST.into());
            }
            device.verify()?;
        }
        Ok(session)
    }

    pub(super) fn send(&self, event: &INPUT) -> Result<(), String> {
        match event.r#type {
            INPUT_KEYBOARD => {
                let key = unsafe { event.Anonymous.ki };
                if key.dwFlags.contains(KEYEVENTF_UNICODE) {
                    return Err(BAD.into());
                }
                let code = *self.usages.get(&key.wVk.0).ok_or(BAD)?;
                let report =
                    keyboard_report(self.keys.get(), code, key.dwFlags.contains(KEYEVENTF_KEYUP));
                self.keyboard
                    .as_ref()
                    .ok_or(LOST)?
                    .report(&report[..2 + report[1] as usize])?;
                self.keys.set(report);
            }
            INPUT_MOUSE => {
                let report = mouse_report(self.buttons.get(), unsafe { event.Anonymous.mi })?;
                self.mouse.as_ref().ok_or(LOST)?.report(&report)?;
                self.buttons.set(report[0]);
            }
            _ => return Err(BAD.into()),
        }
        Ok(())
    }
}

impl Drop for Viiper {
    fn drop(&mut self) {
        let Some(bus) = self.bus.take() else {
            return;
        };
        if self.keys.get() != [0; 3]
            && let Some(device) = &self.keyboard
        {
            let _ = device.report(&[0; 2]);
        }
        if self.buttons.get() != 0
            && let Some(device) = &self.mouse
        {
            let _ = device.report(&[0; 9]);
        }
        // A restarted server can reuse an ID. Never remove a bus containing
        // unrelated devices. Closing our streams also enables server cleanup.
        let deadline = Instant::now() + Duration::from_millis(1500);
        let Ok(reply) = request(&format!("bus/{bus}/list"), None, deadline) else {
            return;
        };
        let Some(devices) = reply["devices"].as_array() else {
            return;
        };
        if devices.iter().all(|item| {
            self.keyboard.iter().chain(&self.mouse).any(|device| {
                id(&item["devId"]) == Ok(device.id)
                    && item["type"] == if device.keyboard { "keyboard" } else { "mouse" }
                    && device.verify().is_ok()
            })
        }) {
            let _ = request(&format!("bus/remove {bus}"), None, deadline);
        }
    }
}

fn usage(vk: VIRTUAL_KEY) -> Result<u8, String> {
    Ok(match vk {
        VK_CONTROL => 0xe0,
        VK_SHIFT => 0xe1,
        VK_MENU => 0xe2,
        VK_RETURN => 40,
        VK_ESCAPE => 41,
        VK_BACK => 42,
        VK_TAB => 43,
        VK_SPACE => 44,
        VK_INSERT => 73,
        VK_HOME => 74,
        VK_PRIOR => 75,
        VK_DELETE => 76,
        VK_END => 77,
        VK_NEXT => 78,
        VK_RIGHT => 79,
        VK_LEFT => 80,
        VK_DOWN => 81,
        VK_UP => 82,
        VIRTUAL_KEY(0x70..=0x7b) => (vk.0 - VK_F1.0 + 58) as u8,
        VIRTUAL_KEY(0x7c..=0x87) => (vk.0 - VK_F13.0 + 104) as u8,
        // Resolve printable keys through the active keyboard layout. Cache
        // this usage for the entire call, including any emergency release.
        _ => match unsafe { MapVirtualKeyW(vk.0.into(), MAPVK_VK_TO_VSC_EX) } {
            sc @ 0x02..=0x0b => 30 + (sc - 2) as u8,
            0x0c => 45,
            0x0d => 46,
            sc @ 0x10..=0x19 => b"QWERTYUIOP"[(sc - 0x10) as usize] - b'A' + 4,
            sc @ 0x1e..=0x26 => b"ASDFGHJKL"[(sc - 0x1e) as usize] - b'A' + 4,
            sc @ 0x2c..=0x32 => b"ZXCVBNM"[(sc - 0x2c) as usize] - b'A' + 4,
            0x1a => 47,
            0x1b => 48,
            0x2b => 49,
            0x27 => 51,
            0x28 => 52,
            0x29 => 53,
            0x33 => 54,
            0x34 => 55,
            0x35 => 56,
            0x56 => 100,
            _ => return Err("VIIPER 不支持此按键。".into()),
        },
    })
}

fn keyboard_report(mut keys: [u8; 3], code: u8, up: bool) -> [u8; 3] {
    if code >= 0xe0 {
        let bit = 1 << (code - 0xe0);
        if up {
            keys[0] &= !bit;
        } else {
            keys[0] |= bit;
        }
    } else {
        keys[1] = u8::from(!up);
        keys[2] = if up { 0 } else { code };
    }
    keys
}

fn mouse_report(mut buttons: u8, event: MOUSEINPUT) -> Result<[u8; 9], String> {
    let mut packet = [0; 9];
    match event.dwFlags {
        MOUSEEVENTF_LEFTDOWN => buttons |= 1,
        MOUSEEVENTF_LEFTUP => buttons &= !1,
        MOUSEEVENTF_RIGHTDOWN => buttons |= 2,
        MOUSEEVENTF_RIGHTUP => buttons &= !2,
        MOUSEEVENTF_MIDDLEDOWN => buttons |= 4,
        MOUSEEVENTF_MIDDLEUP => buttons &= !4,
        MOUSEEVENTF_WHEEL | MOUSEEVENTF_HWHEEL => {
            let offset = if event.dwFlags == MOUSEEVENTF_WHEEL {
                5
            } else {
                7
            };
            let delta = event.mouseData as i32;
            if delta % 120 != 0 || !(1..=100).contains(&(delta / 120).abs()) {
                return Err(BAD.into());
            }
            packet[offset..offset + 2].copy_from_slice(&((delta / 120) as i16).to_le_bytes());
        }
        _ => return Err(BAD.into()),
    }
    packet[0] = buttons;
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_supported_keys_have_hid_usages() {
        for (_, vk) in KEY_NAMES {
            usage(*vk).unwrap();
        }
        for ch in ('A'..='Z').chain('0'..='9') {
            usage(virtual_key(&ch.to_string()).unwrap()).unwrap();
        }
        for n in 1..=24 {
            usage(virtual_key(&format!("F{n}")).unwrap()).unwrap();
        }
        assert!(usage(VK_PACKET).is_err());
        assert!(id(&json!("1/2")).is_err());
        assert_eq!(id(&json!("1")), Ok(1));
    }

    #[test]
    fn held_modifiers_persist_across_main_key_release() {
        let mut keys = [0; 3];
        for (code, up, expected) in [
            (0xe0, false, [1, 0, 0]),
            (0xe2, false, [5, 0, 0]),
            (4, false, [5, 1, 4]),
            (4, true, [5, 0, 0]),
            (0xe2, true, [1, 0, 0]),
            (0xe0, true, [0, 0, 0]),
        ] {
            keys = keyboard_report(keys, code, up);
            assert_eq!(keys, expected);
        }
    }

    #[test]
    fn mouse_buttons_and_signed_wheel_axes() {
        let mouse = |buttons, flags, delta: i32| {
            mouse_report(
                buttons,
                MOUSEINPUT {
                    dwFlags: flags,
                    mouseData: delta as u32,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        assert_eq!(mouse(0, MOUSEEVENTF_RIGHTDOWN, 0)[0], 2);
        assert_eq!(
            mouse(2, MOUSEEVENTF_WHEEL, -12000),
            [2, 0, 0, 0, 0, 156, 255, 0, 0]
        );
        assert_eq!(
            mouse(2, MOUSEEVENTF_HWHEEL, 12000),
            [2, 0, 0, 0, 0, 0, 0, 100, 0]
        );
        assert_eq!(mouse(2, MOUSEEVENTF_RIGHTUP, 0)[0], 0);
    }
}
