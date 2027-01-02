//! Windows client coordinates and identity checks shared by local MCP services.
use super::{display_title, test_fields, validate};
use base64::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    mem::size_of,
    sync::{
        Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
                CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors,
                GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, HMONITOR, ReleaseDC, SRCCOPY, SelectObject,
            },
        },
        Storage::Xps::{PW_CLIENTONLY, PrintWindow},
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PWSTR},
};

const BAD_ARGS: &str = "工具参数格式不正确。";
const MAX_WINDOWS: usize = 64;
const STALE: &str = "窗口已变化或编号无效，请重新列出窗口。";
const NO_FOCUS: &str = "无法确认目标窗口仍在前台，未发送输入。";
const NO_CAPTURE: &str = "此窗口不允许截图或无法提供客户区画面。";
const LARGE: &str = "窗口截图过大，请缩小窗口后重试。";
const BUSY: &str = "另一项桌面操作尚未完成。";
// Only the launching host can grant foreground activation. A standard
// client without this hint can still operate an already focused target.
static HOST_PID: LazyLock<Option<u32>> = LazyLock::new(|| {
    std::env::var("RMT_HOST_PID")
        .ok()?
        .parse::<u32>()
        .ok()
        .filter(|pid| *pid > 4 && *pid != std::process::id())
});

fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("已取消".into())
    } else {
        Ok(())
    }
}

pub fn list_spec() -> Value {
    json!({"name":"list_windows","risk":"localRead", "title":"列出窗口", "description":"列出可操作的可见窗口和客户区像素尺寸。后续工具使用本次返回的 window_id，窗口改变时请重新列出。","group":"desktop","approval":true,"confirm":"once",
        "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}})
}
#[derive(Clone)]
pub struct Target {
    id: String,
    // Store no Send/Sync raw HWND. Revalidate this handle before each use.
    handle: usize,
    identity: Identity,
    width: i32,
    height: i32,
    minimized: bool,
}

#[derive(Clone, PartialEq)]
struct Identity {
    pid: u32,
    thread: u32,
    started: u64,
    process: String,
    class: String,
    title: String,
}

// Tokens change on every enumeration. Coordinate by the actual HWND within
// this service, so independent background windows can make progress together.
static ACTIVE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static AVAILABLE: Condvar = Condvar::new();

struct WindowGuard(usize);

impl WindowGuard {
    fn acquire(handle: usize, cancelled: &AtomicBool) -> Result<Self, String> {
        let mut active = ACTIVE.lock().map_err(|_| BUSY)?;
        while active.contains(&handle) {
            check(cancelled)?;
            active = AVAILABLE
                .wait_timeout(active, Duration::from_millis(20))
                .map_err(|_| BUSY)?
                .0;
        }
        check(cancelled)?;
        active.push(handle);
        Ok(Self(handle))
    }
}

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            active.retain(|&handle| handle != self.0);
            AVAILABLE.notify_all();
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

// The host gives its own services one random session identifier. A standalone
// service gets a private one. A separate nonce per approved enumeration keeps
// IDs opaque and unique across listings, even for the same unchanged window.
// The host scopes the allowed IDs to one conversation or macro run.
static SESSION: LazyLock<Result<String, String>> =
    LazyLock::new(|| match std::env::var("RMT_WINDOW_SESSION") {
        Ok(value) if !value.is_empty() => Ok(value),
        _ => rmt_mcp_server::token(),
    });
fn window_id(target: &Target, nonce: &[u8], session: &str) -> String {
    let i = &target.identity;
    let mut hash = Sha256::new();
    hash.update(session.as_bytes());
    hash.update(nonce);
    hash.update((target.handle as u64).to_le_bytes());
    hash.update(i.pid.to_le_bytes());
    hash.update(i.thread.to_le_bytes());
    hash.update(i.started.to_le_bytes());
    hash.update(i.class.as_bytes());
    hash.update([0]);
    hash.update(i.title.as_bytes());
    hash.update(target.width.to_le_bytes());
    hash.update(target.height.to_le_bytes());
    hash.update([target.minimized as u8]);
    let mut bytes = [0u8; 24];
    bytes[..8].copy_from_slice(nonce);
    bytes[8..].copy_from_slice(&hash.finalize()[..16]);
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}
// Keep capture pixels, window coordinates and pointer hit-testing in one space.
pub struct PixelContext(DPI_AWARENESS_CONTEXT);
impl PixelContext {
    pub fn enter() -> Result<Self, String> {
        Self::set(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
    }
    fn set(context: DPI_AWARENESS_CONTEXT) -> Result<Self, String> {
        let old = unsafe { SetThreadDpiAwarenessContext(context) };
        if old.0.is_null() {
            return Err("无法确认窗口像素坐标。".into());
        }
        Ok(Self(old))
    }
}
impl Drop for PixelContext {
    fn drop(&mut self) {
        unsafe {
            let _ = SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn process_info(pid: u32) -> Option<(u64, String)> {
    let (mut created, mut ended, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = GetProcessTimes(process, &mut created, &mut ended, &mut kernel, &mut user);
        // A separately launched MCP client may have no host PID. In that
        // case still exclude a running Workbench identified by its image.
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let image = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result.ok()?;
        let name = if image.is_ok() {
            let path = String::from_utf16(&path[..len as usize]).ok()?;
            let name = path.rsplit('\\').next()?;
            if HOST_PID.is_none() && name.eq_ignore_ascii_case("rmt-workbench.exe") {
                return None;
            }
            name.to_owned()
        } else if HOST_PID.is_some() {
            // A missing image name must never satisfy a process criterion.
            String::new()
        } else {
            return None;
        };
        Some((
            ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64,
            name,
        ))
    }
}

fn owner(hwnd: HWND) -> (u32, u32) {
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid, tid)
}

/// A desktop click can target a different window from the foreground one,
/// including the shell or a popup. Bind both without granting window access
/// or exposing native handles. The host and physical input process compare
/// this same transient value in physical pixels.
pub fn desktop_click_target(x: i32, y: i32) -> Result<String, String> {
    let _dpi = PixelContext::enter()?;
    let invalid = "无法确认桌面点击目标，未点击。";
    let point = POINT { x, y };
    let mut hash = Sha256::new();
    unsafe {
        let foreground = GetForegroundWindow();
        let hit = WindowFromPoint(point);
        for window in [foreground, hit, GetAncestor(hit, GA_ROOT)] {
            let (pid, tid) = owner(window);
            if pid == 0 || tid == 0 {
                return Err(invalid.into());
            }
            let mut rect = RECT::default();
            GetWindowRect(window, &mut rect).map_err(|_| invalid)?;
            hash.update((window.0 as u64).to_le_bytes());
            hash.update(pid.to_le_bytes());
            hash.update(tid.to_le_bytes());
            for value in [rect.left, rect.top, rect.right, rect.bottom] {
                hash.update(value.to_le_bytes());
            }
        }
        for metric in [
            SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
            SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN,
        ] {
            hash.update(GetSystemMetrics(metric).to_le_bytes());
        }
        if foreground != GetForegroundWindow() || hit != WindowFromPoint(point) {
            return Err(invalid.into());
        }
    }
    hash.update(x.to_le_bytes());
    hash.update(y.to_le_bytes());
    Ok(BASE64_URL_SAFE_NO_PAD.encode(hash.finalize()))
}

fn identity(hwnd: HWND) -> Option<Identity> {
    let (pid, thread) = owner(hwnd);
    if pid <= 4 || pid == std::process::id() || Some(pid) == *HOST_PID || thread == 0 {
        return None;
    }
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || !IsWindowEnabled(hwnd).as_bool()
            || GetAncestor(hwnd, GA_ROOTOWNER) != hwnd
            || hwnd == GetDesktopWindow()
            || hwnd == GetShellWindow()
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)
                != 0
        {
            return None;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .ok()?;
        if cloaked != 0 {
            return None;
        }
        let mut class = [0u16; 256];
        let length = GetClassNameW(hwnd, &mut class);
        if length <= 0 {
            return None;
        }
        let class = String::from_utf16_lossy(&class[..length as usize]);
        if matches!(
            class.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Shell_NotifyIconOverflowWindow"
                | "DV2ControlHost"
                | "TaskSwitcherWnd"
                | "MultitaskingViewFrame"
                | "#32768"
                | "#32769"
                | "#32770"
        ) {
            return None;
        }
        let mut buffer = [0u16; 514];
        let n = GetWindowTextW(hwnd, &mut buffer);
        if !(1..=512).contains(&n) {
            return None;
        }
        let title = String::from_utf16(&buffer[..n as usize]).ok()?;
        if display_title(&title).is_empty() {
            return None;
        }
        let (started, process) = process_info(pid)?;
        if owner(hwnd) != (pid, thread) {
            return None;
        }
        Some(Identity {
            pid,
            thread,
            started,
            process,
            class,
            title,
        })
    }
}

impl Identity {
    fn fields(&self) -> Value {
        json!({"title":display_title(&self.title),"process":self.process,"class":self.class})
    }
}

/// Return the portable selector under a physical screen point after the picker closes.
pub fn selector_at(x: i32, y: i32) -> Option<Value> {
    let _dpi = PixelContext::enter().ok()?;
    let hwnd = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
    let target = identity(hwnd)?;
    Some(
        json!({"title":display_title(&target.title),"class":target.class,"process":target.process}),
    )
}

/// One local sample for all hotkey rules. This id is only for tracking
/// focus changes and must never be exposed as a tool's opaque window_id.
pub fn foreground() -> Option<Value> {
    let hwnd = unsafe { GetForegroundWindow() };
    let identity = identity(hwnd)?;
    let mut row = identity.fields();
    row["id"] = json!(format!(
        "{}:{}:{}",
        identity.pid, identity.started, hwnd.0 as usize
    ));
    (unsafe { GetForegroundWindow() } == hwnd).then_some(row)
}

fn dimensions(hwnd: HWND) -> Result<(i32, i32), String> {
    let mut bounds = RECT::default();
    unsafe { GetClientRect(hwnd, &mut bounds) }.map_err(|_| STALE)?;
    Ok((bounds.right, bounds.bottom))
}

unsafe extern "system" fn collect_window(hwnd: HWND, param: LPARAM) -> BOOL {
    // EnumWindows invokes us synchronously, on the thread borrowing this Vec.
    let list = unsafe { &mut *(param.0 as *mut Vec<HWND>) };
    list.push(hwnd);
    BOOL(1)
}

fn inspect(hwnd: HWND) -> Option<Target> {
    let identity = identity(hwnd)?;
    let (width, height) = dimensions(hwnd).ok()?;
    let minimized = unsafe { IsIconic(hwnd) }.as_bool();
    if !minimized && (width <= 0 || height <= 0) {
        return None;
    }
    Some(Target {
        id: String::new(),
        handle: hwnd.0 as usize,
        identity,
        width,
        height,
        minimized,
    })
}

// Bind just the active window before an approval prompt can take focus.
// The input service verifies the same identity again when executing the step.
pub fn foreground_window(session: &str) -> Result<(String, String), String> {
    let (target, id) = foreground_target(session)?;
    Ok((id, target.recording_title()))
}

/// Bind just the current foreground client, using the same identity and DPI
/// checks as a single action. The handle stays inside the workbench.
pub fn foreground_target(session: &str) -> Result<(Target, String), String> {
    let _dpi = PixelContext::enter()?;
    let hwnd = unsafe { GetForegroundWindow() };
    let target = inspect(hwnd).ok_or("请先切换到要操作的窗口，或在动作中指定目标窗口。")?;
    target.verify()?;
    target.check_size()?;
    if unsafe { GetForegroundWindow() } != hwnd {
        return Err(NO_FOCUS.into());
    }
    let random = rmt_mcp_server::token()?;
    let id = window_id(&target, &random.as_bytes()[..8], session);
    Ok((target, id))
}

fn window_handles() -> Result<Vec<HWND>, String> {
    let mut handles = Vec::<HWND>::new();
    unsafe { EnumWindows(Some(collect_window), LPARAM((&raw mut handles) as isize)) }
        .map_err(|_| "无法列出窗口。")?;
    Ok(handles)
}

/// Match the same visible title as list_windows, including minimized targets.
/// Do not issue IDs or mistake a truncated list for a negative match.
pub fn window_exists(selector: &Value, cancelled: &AtomicBool) -> Result<bool, String> {
    check(cancelled)?;
    validate(selector)?;
    let _dpi = PixelContext::enter()?;
    for hwnd in window_handles()? {
        check(cancelled)?;
        if inspect(hwnd).is_some_and(|target| test_fields(selector, &target.identity.fields())) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn enumerate(
    nonce: &[u8],
    session: &str,
    cancelled: &AtomicBool,
) -> Result<(Vec<Target>, bool), String> {
    let mut targets = Vec::new();
    let mut truncated = false;
    for hwnd in window_handles()? {
        check(cancelled)?;
        let Some(mut target) = inspect(hwnd) else {
            continue;
        };
        if targets.len() == MAX_WINDOWS {
            truncated = true;
            break;
        }
        target.id = window_id(&target, nonce, session);
        targets.push(target);
    }
    check(cancelled)?;
    Ok((targets, truncated))
}

pub fn list_windows(arguments: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    check(cancelled)?;
    if !arguments.trim_start().starts_with('{') {
        return Err(BAD_ARGS.into());
    }
    let Empty {} = serde_json::from_str(arguments).map_err(|_| BAD_ARGS)?;
    let _dpi = PixelContext::enter()?;
    let random = rmt_mcp_server::token()?;
    let session = SESSION.as_ref().map_err(Clone::clone)?;
    let (items, truncated) = enumerate(&random.as_bytes()[..8], session, cancelled)?;
    let windows: Vec<_> = items
        .iter()
        .map(|t| {
            json!({
                "window_id":t.id,"title":display_title(&t.identity.title),
                "class":t.identity.class,"process":t.identity.process,
                "width":t.width,"height":t.height,"minimized":t.minimized
            })
        })
        .collect();
    Ok(json!({"windows":windows,"truncated":truncated}))
}

pub fn with_target<R>(
    id: &str,
    cancelled: &AtomicBool,
    f: impl FnOnce(&Target) -> Result<R, String>,
) -> Result<R, String> {
    with_session_target(
        id,
        SESSION.as_ref().map_err(Clone::clone)?,
        cancelled,
        None,
        f,
    )
}

/// Authenticate the selected window against the host session. The recording
/// thread only observes it, so release the action lock after binding.
pub fn recording_target(
    id: &str,
    session: &str,
    stop: &AtomicBool,
    selector: &Value,
) -> Result<Target, String> {
    validate(selector)?;
    with_session_target(id, session, stop, Some(selector), |target| {
        target.check_size()?;
        Ok(target.clone())
    })
}

/// The macro host already resolved a title or selected a particular foreground
/// window. Keep the same authenticated client throughout one lookup and click.
pub fn locate_target(id: &str, session: &str, stop: &AtomicBool) -> Result<Target, String> {
    with_session_target(id, session, stop, None, |target| {
        target.check_size()?;
        Ok(target.clone())
    })
}

/// Reuse the original listing nonce. Re-listing with a new nonce would
/// change every ID and could silently retarget an already approved action.
pub fn verify_selection(
    id: &str,
    session: &str,
    stop: &AtomicBool,
    selector: &Value,
) -> Result<(), String> {
    validate(selector)?;
    with_session_target(id, session, stop, Some(selector), |_| Ok(()))
}

fn with_session_target<R>(
    id: &str,
    session: &str,
    cancelled: &AtomicBool,
    selector: Option<&Value>,
    f: impl FnOnce(&Target) -> Result<R, String>,
) -> Result<R, String> {
    check(cancelled)?;
    if id.len() != 32 {
        return Err(STALE.into());
    }
    let token = BASE64_URL_SAFE_NO_PAD.decode(id).map_err(|_| STALE)?;
    if token.len() != 24 {
        return Err(STALE.into());
    }
    let _dpi = PixelContext::enter()?;
    let (targets, truncated) = enumerate(&token[..8], session, cancelled)?;
    let target = targets.iter().find(|t| t.id == id).ok_or(STALE)?;
    if let Some(selector) = selector
        && (truncated
            || !test_fields(selector, &target.identity.fields())
            || targets
                .iter()
                .any(|t| t.handle != target.handle && test_fields(selector, &t.identity.fields())))
    {
        return Err("窗口列表不完整或条件未唯一匹配所选窗口，请重新选择。".into());
    }
    let _guard = WindowGuard::acquire(target.handle, cancelled)?;
    target.verify()?;
    check(cancelled)?;
    f(target)
}
impl Target {
    pub fn recording_selector(&self) -> Value {
        let mut fields = self.identity.fields();
        if fields["process"] == "" {
            fields.as_object_mut().unwrap().remove("process");
        }
        fields
    }

    pub fn recording_title(&self) -> String {
        display_title(&self.identity.title)
    }

    pub fn recording_foreground(&self) -> bool {
        let Ok(_dpi) = PixelContext::enter() else {
            return false;
        };
        (unsafe { GetForegroundWindow() == self.hwnd() })
            && self.verify().is_ok()
            && self.check_size().is_ok()
            && unsafe { GetForegroundWindow() == self.hwnd() }
    }

    pub fn hwnd(&self) -> HWND {
        HWND(self.handle as *mut _)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        (0..self.width).contains(&x) && (0..self.height).contains(&y)
    }

    pub fn verify(&self) -> Result<(), String> {
        if identity(self.hwnd()).as_ref() != Some(&self.identity) {
            return Err(STALE.into());
        }
        if unsafe { IsHungAppWindow(self.hwnd()) }.as_bool() {
            return Err("目标窗口未响应。".into());
        }
        Ok(())
    }

    pub fn check_size(&self) -> Result<(), String> {
        if self.minimized
            || unsafe { IsIconic(self.hwnd()) }.as_bool()
            || dimensions(self.hwnd())? != (self.width, self.height)
        {
            return Err("窗口已最小化或尺寸已改变，请激活后重新列出窗口。".into());
        }
        Ok(())
    }

    pub fn activate(&self, cancelled: &AtomicBool) -> Result<(), String> {
        self.activate_inner(cancelled, false)
    }

    /// A separately authorized focus action can switch from another app.
    /// Ordinary input must still stop if the user has switched away.
    pub fn focus_window(&self, cancelled: &AtomicBool) -> Result<(), String> {
        self.activate_inner(cancelled, true)
    }

    fn activate_inner(&self, cancelled: &AtomicBool, explicit: bool) -> Result<(), String> {
        let hwnd = self.hwnd();
        check(cancelled)?;
        unsafe {
            let foreground = GetForegroundWindow();
            if !explicit && foreground != hwnd && Some(owner(foreground).0) != *HOST_PID {
                return Err("前台已切换到其他应用，请手动激活目标窗口后重试。".into());
            }
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            if foreground != hwnd && !SetForegroundWindow(hwnd).as_bool() {
                return Err("Windows 未允许切换到此窗口，请手动激活后重试。".into());
            }
        }
        let deadline = Instant::now() + Duration::from_millis(750);
        while Instant::now() < deadline {
            check(cancelled)?;
            if unsafe { GetForegroundWindow() == hwnd && !IsIconic(hwnd).as_bool() } {
                self.verify()?;
                return Ok(());
            }
            thread::sleep(Duration::from_millis(15));
        }
        Err(NO_FOCUS.into())
    }

    pub fn owns_child(&self, child: HWND) -> bool {
        !child.is_invalid()
            && owner(child).0 == self.identity.pid
            && unsafe {
                GetAncestor(child, GA_ROOT) == self.hwnd() && IsWindowEnabled(child).as_bool()
            }
    }

    pub fn input_ready(&self, key: Option<VIRTUAL_KEY>) -> Result<(), String> {
        self.input_ready_with(key, |_| false)
    }

    /// Only the requested key can already be held by this input provider.
    /// Keep capture, focus, modifier and other interference checks intact.
    pub fn input_ready_with(
        &self,
        key: Option<VIRTUAL_KEY>,
        owned: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> Result<(), String> {
        self.verify()?;
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            // Mouse-up can still be in the target's queue after SendInput
            // returns. Wait only for that same foreground window to release
            // capture, never for a different window to return focus.
            let deadline = Instant::now() + Duration::from_millis(50);
            loop {
                GetGUIThreadInfo(0, &mut gui).map_err(|_| NO_FOCUS)?;
                if gui.hwndCapture.is_invalid() {
                    break;
                }
                if gui.hwndActive != self.hwnd()
                    || !self.owns_child(gui.hwndCapture)
                    || Instant::now() >= deadline
                {
                    return Err(NO_FOCUS.into());
                }
                thread::sleep(Duration::from_millis(2));
                self.verify()?;
            }
            if gui.hwndActive != self.hwnd()
                || !gui.hwndMenuOwner.is_invalid()
                || !gui.hwndMoveSize.is_invalid()
                || (key.is_some() && !self.owns_child(gui.hwndFocus))
            {
                return Err(NO_FOCUS.into());
            }
            let held = [
                VK_SHIFT,
                VK_CONTROL,
                VK_MENU,
                VK_LWIN,
                VK_RWIN,
                VK_LBUTTON,
                VK_RBUTTON,
                VK_MBUTTON,
                VK_XBUTTON1,
                VK_XBUTTON2,
            ];
            if held
                .into_iter()
                .chain(key.filter(|vk| !owned(*vk)))
                .any(|vk| GetAsyncKeyState(vk.0 as i32) < 0)
            {
                return Err("有按键或鼠标键正在按下，未发送输入。".into());
            }
            if GetForegroundWindow() != self.hwnd() || IsIconic(self.hwnd()).as_bool() {
                return Err(NO_FOCUS.into());
            }
        }
        Ok(())
    }
}
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                let _ = SelectObject(self.dc, self.previous);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

fn pixel_count(width: i32, height: i32) -> Result<usize, String> {
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || width * height > 9_000_000 {
        return Err(LARGE.into());
    }
    Ok((width * height) as usize)
}

// Some older applications paint WM_PRINTCLIENT in logical units, leaving
// untouched rows and columns in the physical bitmap. Use the target's own
// coordinate system to identify that rectangle. Never crop actual black pixels.
const UNPAINTED: u8 = 0xad;
fn normalize_client(
    pixels: &mut [u8],
    (w, h): (usize, usize),
    logical: (i32, i32),
) -> Result<(), String> {
    let (lw, lh) = (logical.0 as usize, logical.1 as usize);
    if lw == 0 || lh == 0 || pixels.len() != w * h * 4 {
        return Err(NO_CAPTURE.into());
    }
    if (lw, lh) == (w, h) || lw > w || lh > h {
        return Ok(());
    }
    let untouched = pixels.chunks_exact(w * 4).enumerate().all(|(y, row)| {
        let start = if y < lh { lw * 4 } else { 0 };
        row[start..].iter().all(|v| *v == UNPAINTED)
    });
    if untouched {
        // The source rectangle starts at (0,0). Expanding back to front
        // leaves source pixels intact and avoids a second full-size bitmap.
        let samples = pixels.as_chunks_mut::<4>().0;
        for y in (0..h).rev() {
            let source_row = y * lh / h * w;
            for x in (0..w).rev() {
                samples[y * w + x] = samples[source_row + x * lw / w];
            }
        }
    }
    Ok(())
}

pub const UNPAINTED_BGRA: [u8; 4] = [UNPAINTED; 4];

fn canvas(width: i32, height: i32, error: &str) -> Result<(Canvas, *mut u8), String> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let canvas = unsafe {
        let mut canvas = Canvas {
            dc: CreateCompatibleDC(None),
            bitmap: HBITMAP::default(),
            previous: HGDIOBJ::default(),
        };
        if canvas.dc.is_invalid() {
            return Err(error.into());
        }
        canvas.bitmap =
            CreateDIBSection(Some(canvas.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|_| error)?;
        if bits.is_null() {
            return Err(error.into());
        }
        canvas.previous = SelectObject(canvas.dc, canvas.bitmap.into());
        if canvas.previous.is_invalid() {
            return Err(error.into());
        }
        canvas
    };
    Ok((canvas, bits.cast()))
}

/// Borrow the flushed, top-down 32 bit GDI surface while its resources live.
pub fn capture<R>(
    t: &Target,
    cancelled: &AtomicBool,
    f: impl FnOnce(i32, i32, &[u8]) -> Result<R, String>,
) -> Result<R, String> {
    t.check_size()?;
    let logical = {
        let _context = PixelContext::set(unsafe { GetWindowDpiAwarenessContext(t.hwnd()) })?;
        dimensions(t.hwnd())?
    };
    let (width, height) = (t.width, t.height);
    let count = pixel_count(width, height)?;
    let (canvas, bits) = canvas(width, height, NO_CAPTURE)?;
    // A 32-bit top-down DIB has exactly width * 4 bytes per scanline.
    unsafe { std::ptr::write_bytes(bits, UNPAINTED, count * 4) };
    t.verify()?;
    t.check_size()?;
    check(cancelled)?;
    unsafe {
        let mut affinity = 0;
        GetWindowDisplayAffinity(t.hwnd(), &mut affinity).map_err(|_| NO_CAPTURE)?;
        // Ask the target itself to paint its client area. Never substitute
        // a screen rectangle, which could contain other applications.
        if affinity != 0
            || !PrintWindow(t.hwnd(), canvas.dc, PW_CLIENTONLY).as_bool()
            || !GdiFlush().as_bool()
        {
            return Err(NO_CAPTURE.into());
        }
    }
    check(cancelled)?;
    t.verify()?;
    t.check_size()?;
    // Drawing is flushed and the bitmap remains alive until encoding is done.
    let pixels = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), count * 4) };
    normalize_client(pixels, (width as usize, height as usize), logical)?;
    check(cancelled)?;
    f(width, height, pixels)
}

const DESKTOP_FAILED: &str = "无法获取当前桌面画面。";

fn desktop_area(
    (left, top, width, height): (i32, i32, i32, i32),
    region: Option<(u32, u32, u32, u32)>,
) -> Result<(i32, i32, i32, i32), String> {
    if width <= 0 || height <= 0 {
        return Err(DESKTOP_FAILED.into());
    }
    let (x, y, w, h) = region.unwrap_or((0, 0, width as u32, height as u32));
    if w == 0
        || h == 0
        || w > (width as u32).saturating_sub(x)
        || h > (height as u32).saturating_sub(y)
    {
        return Err("识别区域为空或超出了目标范围。".into());
    }
    // Allow a pair of 4K displays and an 8K desktop. Bound DIB and search allocations.
    if w.max(h) > 32_767 || u64::from(w) * u64::from(h) > 33_554_432 {
        return Err("桌面截图过大，请缩小识别区域。".into());
    }
    Ok((left + x as i32, top + y as i32, w as i32, h as i32))
}

unsafe extern "system" fn monitor_rect(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
    // EnumDisplayMonitors calls back synchronously with this thread's vector.
    unsafe { (*(data.0 as *mut Vec<RECT>)).push(*rect) };
    BOOL(1)
}

/// Only called for an explicit desktop source. Leave gaps between monitors
/// transparent so a search for black cannot match invisible desktop space.
pub fn capture_desktop<R>(
    region: Option<(u32, u32, u32, u32)>,
    cancelled: &AtomicBool,
    f: impl FnOnce(i32, i32, u32, u32, Vec<u8>) -> R,
) -> Result<R, String> {
    check(cancelled)?;
    let _context = PixelContext::enter()?;
    let bounds = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let (x, y, w, h) = desktop_area(bounds, region)?;
    let mut monitors = Vec::<RECT>::new();
    let (surface, bits) = canvas(w, h, DESKTOP_FAILED)?;
    let bytes = (w * h * 4) as usize;
    unsafe {
        if !EnumDisplayMonitors(
            None,
            None,
            Some(monitor_rect),
            LPARAM(std::ptr::from_mut(&mut monitors) as isize),
        )
        .as_bool()
            || monitors.is_empty()
        {
            return Err(DESKTOP_FAILED.into());
        }
        check(cancelled)?;
        // Areas outside any monitor might not be written by the display driver.
        std::ptr::write_bytes(bits, 0, bytes);
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(DESKTOP_FAILED.into());
        }
        let copied = BitBlt(
            surface.dc,
            0,
            0,
            w,
            h,
            Some(screen),
            x,
            y,
            SRCCOPY | CAPTUREBLT,
        );
        let flushed = GdiFlush().as_bool();
        ReleaseDC(None, screen);
        if copied.is_err() || !flushed {
            return Err(DESKTOP_FAILED.into());
        }
    }
    check(cancelled)?;
    let pixels = unsafe { std::slice::from_raw_parts(bits, bytes) };
    let mut rgba = vec![0; bytes];
    for rect in monitors {
        let left = rect.left.max(x);
        let right = rect.right.min(x + w);
        if left >= right {
            continue;
        }
        for row in rect.top.max(y)..rect.bottom.min(y + h) {
            check(cancelled)?;
            let begin = (((row - y) * w + left - x) * 4) as usize;
            let end = begin + ((right - left) * 4) as usize;
            for (dst, &[b, g, r, _]) in rgba[begin..end]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(pixels[begin..end].as_chunks::<4>().0)
            {
                *dst = [r, g, b, 255];
            }
        }
    }
    Ok(f(x, y, w as u32, h as u32, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_region_uses_virtual_origin_and_rejects_overflow() {
        let screens = (-3840, -120, 7680, 2280);
        assert_eq!(desktop_area(screens, None).unwrap(), screens);
        assert_eq!(
            desktop_area(screens, Some((20, 10, 100, 80))).unwrap(),
            (-3820, -110, 100, 80)
        );
        assert!(desktop_area(screens, Some((u32::MAX, 0, 1, 1))).is_err());
        assert!(desktop_area(screens, Some((7680, 0, 1, 1))).is_err());
        assert!(desktop_area(screens, Some((0, 0, 1, 0))).is_err());
        assert!(desktop_area((0, 0, 8192, 8192), None).is_err());
        assert!(capture_desktop(None, &AtomicBool::new(true), |_, _, _, _, _| ()).is_err());
    }
    #[test]
    fn title_check_rejects_invisible_and_truncated_titles_before_enumeration() {
        for title in ["", " ", "Title\n", "x\u{202e}y", &"🙂".repeat(257)] {
            assert!(window_exists(&json!(title), &AtomicBool::new(false)).is_err());
        }
        assert_eq!(
            window_exists(&json!("示例"), &AtomicBool::new(true)).unwrap_err(),
            "已取消"
        );
    }
    #[test]
    fn invalid_handles_and_identifiers_are_rejected() {
        let cancel = AtomicBool::new(false);
        for id in ["0x123456", "unlisted", "100"] {
            assert!(with_target(id, &cancel, |_| Ok(())).is_err());
            assert!(recording_target(id, "session", &cancel, &json!("示例")).is_err());
        }
        assert_eq!(display_title("  标题\n\u{202e}测试  "), "标题测试");
    }
    #[test]
    fn expands_only_untouched_margins_to_physical_click_coordinates() {
        let mut buffer = [UNPAINTED; 4 * 2 * 4];
        buffer[..8].copy_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        normalize_client(&mut buffer, (4, 2), (2, 1)).unwrap();
        assert_eq!(
            buffer[..16],
            [1, 2, 3, 0, 1, 2, 3, 0, 4, 5, 6, 0, 4, 5, 6, 0]
        );
        assert_eq!(buffer[..16], buffer[16..]);
        let original = buffer;
        normalize_client(&mut buffer, (4, 2), (2, 1)).unwrap();
        assert_eq!(buffer, original);
    }

    #[test]
    fn window_guards_allow_distinct_targets_and_cancel_waiters() {
        let cancelled = AtomicBool::new(false);
        let first = WindowGuard::acquire(1, &cancelled).unwrap();
        let _second = WindowGuard::acquire(2, &cancelled).unwrap();
        thread::scope(|scope| {
            let waiter = scope.spawn(|| WindowGuard::acquire(1, &cancelled));
            cancelled.store(true, Ordering::Release);
            assert!(waiter.join().unwrap().is_err());
        });
        drop(first);
        assert!(WindowGuard::acquire(1, &AtomicBool::new(false)).is_ok());
    }

    #[test]
    fn pixel_limits() {
        assert_eq!(pixel_count(3840, 2160).unwrap(), 8_294_400);
        assert!(pixel_count(i32::MAX, i32::MAX).is_err());
        assert!(pixel_count(4096, 4096).is_err());
        assert!(pixel_count(0, 1).is_err());
    }
}
