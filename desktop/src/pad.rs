//! A virtual controller belongs to one independent run. Never feed its buttons back to triggers.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use vigem_client::{Client, TargetId, XGamepad, Xbox360Wired};
use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};

static OWNED: AtomicU32 = AtomicU32::new(0);
const BUTTONS: [(&str, u16); 14] = [
    ("Up", 1),
    ("Down", 2),
    ("Left", 4),
    ("Right", 8),
    ("Start", 16),
    ("Back", 32),
    ("LS", 64),
    ("RS", 128),
    ("LB", 256),
    ("RB", 512),
    ("A", 4096),
    ("B", 8192),
    ("X", 16384),
    ("Y", 32768),
];
pub fn mask(name: &str) -> Option<u16> {
    BUTTONS
        .iter()
        .find(|(label, _)| *label == name)
        .map(|p| p.1)
}
fn state(index: u32) -> Option<u16> {
    let mut value = XINPUT_STATE::default();
    (unsafe { XInputGetState(index, &mut value) } == 0).then_some(value.Gamepad.wButtons.0)
}
pub fn physical() -> Option<u16> {
    let excluded = OWNED.load(Ordering::Acquire);
    (0..4).filter(|&i| excluded & (1 << i) == 0).find_map(state)
}
#[tauri::command]
pub fn pad_buttons() -> Option<Vec<String>> {
    let flags = physical()?;
    Some(
        BUTTONS
            .iter()
            .filter(|(_, mask)| flags & mask != 0)
            .map(|(name, _)| format!("Pad.{name}"))
            .collect(),
    )
}

pub struct Output {
    device: Xbox360Wired<Client>,
    index: u32,
}
impl Output {
    pub fn connect() -> Result<Self, String> {
        let client = Client::connect().map_err(|e| format!("ViGEmBus 不可用 · {e}"))?;
        let mut device = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
        device
            .plugin()
            .map_err(|e| format!("无法连接虚拟手柄 · {e}"))?;
        device
            .wait_ready()
            .map_err(|e| format!("虚拟手柄未就绪 · {e}"))?;
        let index = device
            .get_user_index()
            .map_err(|e| format!("无法取得虚拟手柄槽位 · {e}"))?;
        if index >= 4 {
            return Err("没有可用的 XInput 槽位".into());
        }
        OWNED.fetch_or(1 << index, Ordering::AcqRel);
        Ok(Self { device, index })
    }
    fn update(&mut self, bits: u16) -> Result<(), String> {
        self.device
            .update(&XGamepad {
                buttons: bits.into(),
                ..Default::default()
            })
            .map_err(|e| format!("手柄输出未确认 · {e}"))
    }
    pub fn press(
        &mut self,
        token: &str,
        mask: u16,
        duration: u64,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        rmt_window::with_target(token, stop, |window| {
            let check = || {
                if stop.load(Ordering::Acquire) {
                    return Err("已停止".to_owned());
                }
                window.verify()?;
                if unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                    != window.hwnd()
                {
                    return Err("模拟手柄仅在绑定窗口位于前台时可用".into());
                }
                Ok(())
            };
            check()?;
            self.update(mask)?;
            let start = std::time::Instant::now();
            let outcome = loop {
                if let Err(e) = check() {
                    break Err(e);
                }
                if start.elapsed().as_millis() >= duration as u128 {
                    break Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            self.update(0)?;
            outcome
        })
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.update(0);
        let _ = self.device.unplug();
        OWNED.fetch_and(!(1 << self.index), Ordering::AcqRel);
    }
}
#[test]
#[ignore = "requires ViGEmBus, connects a temporary neutral controller"]
fn virtual_neutral() {
    let mut output = Output::connect().unwrap();
    output.update(0).unwrap();
    let index = output.index;
    for _ in 0..80 {
        if state(index) == Some(0) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(state(index), Some(0));
    assert_ne!(OWNED.load(Ordering::Acquire) & (1 << index), 0);
    drop(output);
    for _ in 0..80 {
        if state(index).is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(state(index), None);
}
