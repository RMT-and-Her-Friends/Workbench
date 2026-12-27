//! Windows process queries and a cooperative close request. The plugin never
//! requests PROCESS_TERMINATE on a listed process.
use rmt_local_path::check;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::atomic::AtomicBool,
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_NO_MORE_FILES, FILETIME, HANDLE, HWND, LPARAM, LUID, WAIT_TIMEOUT, WPARAM,
        },
        Globalization::{CSTR_EQUAL, CompareStringOrdinal},
        Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                GetCurrentProcess, GetProcessTimes, IsProcessCritical, OpenProcess,
                OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
        UI::Input::KeyboardAndMouse::IsWindowEnabled,
        UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GetShellWindow, GetWindow, GetWindowThreadProcessId,
            IsWindowVisible, PostMessageW, WM_CLOSE,
        },
    },
    core::{BOOL, PWSTR},
};

#[cfg(test)]
mod tests;

const LIMIT: usize = 256;
const BAD_ARGS: &str = "请检查进程名称、PID 或进程标识。";
const SNAPSHOT: &str = "无法读取进程列表。";
const STALE: &str = "进程已变化或无法核验，请重新查询进程。";
const PROTECTED: &str = "无法向受保护或其他登录会话的进程请求关闭。";

pub(super) fn catalog() -> Vec<Value> {
    let query = json!({"type":"object","additionalProperties":false,"properties":{
        "name":{"type":"string","title":"进程名称","description":"完整文件名（如 notepad.exe），不区分大小写。","minLength":1,"maxLength":259},
        "pid":{"type":"integer","title":"进程 PID","minimum":1,"maximum":u32::MAX}
    }});
    vec![
        json!({
            "name":"process_exists","risk":"localRead","title":"检测进程","description":"按进程名称或 PID 检测程序是否运行。至少填写一项，两项均填时需同时匹配。",
            "parameters":query,
            "outputSchema":{"type":"object","additionalProperties":false,"required":["exists"],
                "properties":{"exists":{"type":"boolean","title":"进程存在"}}}
        }),
        json!({
            "name":"list_processes","risk":"localRead","title":"查询进程","description":"列出匹配的进程，名称与 PID 留空时查询全部。最多返回 256 项和总匹配数。可核验的进程带有 process_id，供请求关闭时使用。",
            "parameters":query,
            "outputSchema":{"type":"object","additionalProperties":false,"required":["processes","count","truncated"],
                "properties":{
                    "count":{"type":"integer","title":"匹配数"},"truncated":{"type":"boolean","title":"列表已截断"},
                    "processes":{"type":"array","title":"进程列表","items":{"type":"object","required":["pid","name"],
                        "properties":{"pid":{"type":"integer"},"name":{"type":"string"},"process_id":{"type":"string"}}}}
                }}
        }),
        json!({
            "name":"close_process","risk":"localWrite","title":"请求关闭程序","description":"向同一登录会话中指定程序的唯一可见主窗口发送正常关闭请求。可能弹出保存提示或继续运行，不强制结束。多窗口程序请用关闭窗口。",
            "parameters":{"type":"object","additionalProperties":false,"required":["process_id"],
                "properties":{"process_id":{"type":"string","title":"进程标识","description":"使用查询进程返回的 process_id，包含 PID、创建时间和进程名。","minLength":1,"maxLength":300}}},
            "outputSchema":{"type":"object","additionalProperties":false,"required":["pid","requested"],
                "properties":{"pid":{"type":"integer","title":"进程 PID"},"requested":{"type":"boolean","title":"已发送关闭请求"}}}
        }),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    name: Option<String>,
    pid: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    process_id: String,
}

pub(super) fn execute(name: &str, raw: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    check(cancelled)?;
    match name {
        "process_exists" | "list_processes" => {
            let query: Query = serde_json::from_str(raw).map_err(|_| BAD_ARGS)?;
            query.run(name == "process_exists", cancelled)
        }
        "close_process" => {
            let args: Close = serde_json::from_str(raw).map_err(|_| BAD_ARGS)?;
            close(&args.process_id, cancelled)
        }
        _ => Err(BAD_ARGS.into()),
    }
}

impl Query {
    fn run(&self, exists_only: bool, cancelled: &AtomicBool) -> Result<Value, String> {
        if exists_only && self.pid.is_none() && self.name.is_none() {
            return Err("请至少提供进程名称或 PID。".into());
        }
        if self.pid == Some(0)
            || self.name.as_deref().is_some_and(|name| {
                name.trim().is_empty()
                    || name.encode_utf16().count() >= 260
                    || name.contains(['\\', '/', ':', '*', '?'])
                    || name.chars().any(char::is_control)
            })
        {
            return Err(BAD_ARGS.into());
        }
        let wanted = self
            .name
            .as_ref()
            .map(|s| s.encode_utf16().collect::<Vec<_>>());
        let (mut count, mut processes) = (0usize, Vec::new());
        // SAFETY: only the local snapshot owns this handle. Keep it alive for the whole iteration.
        let snapshot = unsafe {
            let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|_| SNAPSHOT)?;
            OwnedHandle::from_raw_handle(h.0)
        };
        let handle = HANDLE(snapshot.as_raw_handle());
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = unsafe { Process32FirstW(handle, &mut entry) };
        loop {
            check(cancelled)?;
            match next {
                Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
                Err(_) => return Err(SNAPSHOT.into()),
                Ok(()) => {}
            }
            let pid = entry.th32ProcessID;
            let name = entry
                .szExeFile
                .split(|c| *c == 0)
                .next()
                .unwrap_or_default();
            if pid != 0
                && self.pid.is_none_or(|id| id == pid)
                && wanted
                    .as_ref()
                    .is_none_or(|s| unsafe { CompareStringOrdinal(s, name, true) == CSTR_EQUAL })
            {
                if exists_only {
                    return Ok(json!({"exists":true}));
                }
                count += 1;
                if processes.len() < LIMIT {
                    let name = String::from_utf16_lossy(name);
                    let mut item = json!({"pid":pid,"name":name});
                    if let Some(process) = Process::open(pid)
                        && process.name == name
                    {
                        item["process_id"] = json!(process.id());
                    }
                    processes.push(item);
                }
            }
            next = unsafe { Process32NextW(handle, &mut entry) };
        }
        if exists_only {
            Ok(json!({"exists":false}))
        } else {
            Ok(json!({"processes":processes,"count":count,"truncated":count>LIMIT}))
        }
    }
}

struct Process {
    handle: OwnedHandle,
    pid: u32,
    created: u64,
    name: String,
}

impl Process {
    fn open(pid: u32) -> Option<Self> {
        // All identity fields come from one live handle, even if the snapshot became stale.
        unsafe {
            let h = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
            .ok()?;
            let handle = OwnedHandle::from_raw_handle(h.0);
            let [mut started, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
            GetProcessTimes(h, &mut started, &mut end, &mut kernel, &mut user).ok()?;
            let created =
                (u64::from(started.dwHighDateTime) << 32) | u64::from(started.dwLowDateTime);
            let mut path = [0u16; 1024];
            let mut len = path.len() as u32;
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len)
                .ok()?;
            let name =
                String::from_utf16(path[..len as usize].rsplit(|c| *c == b'\\' as u16).next()?)
                    .ok()?;
            Some(Self {
                handle,
                pid,
                created,
                name,
            })
        }
    }

    fn id(&self) -> String {
        format!("{}:{}:{}", self.pid, self.created, self.name)
    }

    fn eligible(&self) -> bool {
        let host = std::env::var("RMT_HOST_PID")
            .ok()
            .and_then(|s| s.parse::<u32>().ok());
        if self.pid <= 4
            || self.pid == std::process::id()
            || Some(self.pid) == host
            || matches!(
                self.name.to_ascii_lowercase().as_str(),
                "rmt-workbench.exe"
                    | "rmt-terminal.exe"
                    | "explorer.exe"
                    | "shellexperiencehost.exe"
                    | "startmenuexperiencehost.exe"
                    | "applicationframehost.exe"
                    | "taskmgr.exe"
                    | "dwm.exe"
            )
        {
            return false;
        }
        let handle = HANDLE(self.handle.as_raw_handle());
        let mut critical = BOOL::default();
        unsafe {
            IsProcessCritical(handle, &mut critical).is_ok()
                && !critical.as_bool()
                && login_id(GetCurrentProcess()).is_some_and(|id| Some(id) == login_id(handle))
                && owner(GetShellWindow()).0 != self.pid
        }
    }
}

fn login_id(process: HANDLE) -> Option<LUID> {
    let mut token = HANDLE::default();
    let mut info = TOKEN_STATISTICS::default();
    // SAFETY: TokenStatistics uses a fixed-size TOKEN_STATISTICS output buffer.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let _owned = OwnedHandle::from_raw_handle(token.0);
        GetTokenInformation(
            token,
            TokenStatistics,
            Some((&raw mut info).cast()),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut 0,
        )
        .ok()?;
    }
    Some(info.AuthenticationId)
}

fn owner(window: HWND) -> (u32, u32) {
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    (pid, thread)
}

fn main_window(window: HWND) -> bool {
    unsafe { IsWindowVisible(window).as_bool() && GetWindow(window, GW_OWNER).is_err() }
}

struct Windows {
    pid: u32,
    found: Vec<(HWND, u32)>,
}

unsafe extern "system" fn collect(window: HWND, param: LPARAM) -> BOOL {
    // SAFETY: EnumWindows calls synchronously with the stack reference in close().
    let state = unsafe { &mut *(param.0 as *mut Windows) };
    let (pid, thread) = owner(window);
    if pid == state.pid && main_window(window) {
        state.found.push((window, thread));
    }
    BOOL(1)
}

fn close(id: &str, cancelled: &AtomicBool) -> Result<Value, String> {
    let pid = id
        .split_once(':')
        .and_then(|(s, _)| s.parse::<u32>().ok())
        .ok_or(BAD_ARGS)?;
    let process = Process::open(pid).ok_or(STALE)?;
    if process.id() != id {
        return Err(STALE.into());
    }
    if !process.eligible() {
        return Err(PROTECTED.into());
    }
    let mut state = Windows {
        pid,
        found: Vec::new(),
    };
    unsafe { EnumWindows(Some(collect), LPARAM((&raw mut state) as isize)) }.map_err(|_| STALE)?;
    let [(window, thread)] = state.found[..] else {
        return Err("未找到唯一可见主窗口，未请求关闭。可改用关闭窗口。".into());
    };
    check(cancelled)?;
    // Recheck PID, thread and liveness immediately before posting. No waiting
    // on another application's UI or bypassing a save/confirmation dialog.
    unsafe {
        if !main_window(window)
            || !IsWindowEnabled(window).as_bool()
            || WaitForSingleObject(HANDLE(process.handle.as_raw_handle()), 0) != WAIT_TIMEOUT
            || owner(window) != (pid, thread)
        {
            return Err(STALE.into());
        }
        PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0))
            .map_err(|_| "无法发送关闭请求。")?;
    }
    Ok(json!({"pid":pid,"requested":true}))
}
