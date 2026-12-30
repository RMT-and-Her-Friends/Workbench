//! One owner per MCP connection, independent of the process killed by the
//! client. Losing the relay closes its private stdin even on TerminateProcess.
//! In the other direction, one anonymous mapping holds confirmed,
//! unattempted SendInput releases in case the owner itself exits mid-hold.
use std::{
    io::{self, Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    thread,
};
use windows::Win32::{
    Foundation::{
        CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE,
    },
    System::{Memory::*, Threading::GetCurrentProcess},
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};

struct Shared(MEMORY_MAPPED_VIEW_ADDRESS);
// SAFETY: the view owns 256 aligned words for its lifetime. Both processes
// access it solely through AtomicU32; no references outlive the view.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}
impl Shared {
    fn map(handle: HANDLE) -> io::Result<Self> {
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, 1024) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(view))
    }

    fn word(&self, code: u8) -> &AtomicU32 {
        unsafe { AtomicU32::from_ptr(self.0.Value.cast::<u32>().add(code as usize)) }
    }
}
impl Drop for Shared {
    fn drop(&mut self) {
        let _ = unsafe { UnmapViewOfFile(self.0) };
    }
}

fn share(child: &mut Child) -> io::Result<Shared> {
    // No named object, file or environment variable that can outlive this
    // connection. The handle is valid only in the newly created child.
    let handle =
        unsafe { CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, 1024, None)? };
    let mut remote = HANDLE::default();
    let result = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle,
            HANDLE(child.as_raw_handle()),
            &mut remote,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    };
    let shared = Shared::map(handle);
    let _ = unsafe { CloseHandle(handle) };
    result?;
    let shared = shared?;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&(remote.0 as usize).to_le_bytes())?;
    Ok(shared)
}

static PENDING: OnceLock<Shared> = OnceLock::new();

pub(super) fn attach() -> io::Result<()> {
    let mut bytes = [0; size_of::<usize>()];
    io::stdin().read_exact(&mut bytes)?;
    let handle = HANDLE(usize::from_le_bytes(bytes) as *mut _);
    let shared = Shared::map(handle);
    let _ = unsafe { CloseHandle(handle) };
    PENDING
        .set(shared?)
        .map_err(|_| io::Error::other("重复初始化键鼠输入。"))
}

pub(super) fn remember(key: u8, held: bool) {
    static ORDER: AtomicU32 = AtomicU32::new(1);
    if let Some(shared) = PENDING.get() {
        let order = if held {
            ORDER.fetch_add(1, Ordering::Relaxed).max(1)
        } else {
            0
        };
        shared.word(key).store(order, Ordering::Release);
    }
}

pub(super) fn relay(command: &mut Command) -> io::Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let mut owner = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .spawn()?;
    let shared = share(&mut owner)?;
    let mut input = owner.stdin.take().expect("private pipe");
    let pid = owner.id();
    // Wait independently so an owner failure also ends this connection
    // when the client isn't writing. Never restart or replay a request.
    thread::Builder::new().spawn(move || {
        let mut client = io::stdin().lock();
        let mut buf = [0; 8192];
        while let Ok(n) = client.read(&mut buf)
            && n > 0
        {
            // The foreground host grants its child permission before each
            // foreground call. Pass the grant only to this connection's owner.
            if std::env::var_os("RMT_HOST_PID").is_some() {
                let _ = unsafe { AllowSetForegroundWindow(pid) };
            }
            if input.write_all(&buf[..n]).is_err() {
                break;
            }
        }
        // EOF is cancellation, including if the client closes stdin normally.
    })?;
    let status = owner.wait()?;
    // A confirmed exit is the only handoff. A live or unresponsive owner
    // can still release its own inputs and must never race the relay.
    let mut pending: Vec<_> = (1..=u8::MAX)
        .filter_map(|code| {
            let order = shared.word(code).swap(0, Ordering::AcqRel);
            (order != 0).then_some((order, code))
        })
        .collect();
    pending.sort_unstable_by(|a, b| b.cmp(a));
    for group in pending.chunks(4) {
        let mut keys = [0; 4];
        for (slot, (_, code)) in keys.iter_mut().zip(group) {
            *slot = *code;
        }
        crate::input::recover(keys);
    }
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("键鼠输入进程异常退出。"))
    }
}
