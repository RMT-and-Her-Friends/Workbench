//! Every managed command starts in its own group. Termination is requested
//! once. Only a verified empty group can release a service for replacement.
use std::{
    process::{Child, Command},
    time::{Duration, Instant},
};

pub(super) struct Tree {
    pub child: Child,
    group: Option<platform::Group>,
}

impl Tree {
    pub fn spawn(command: &mut Command) -> Result<Self, String> {
        platform::configure(command);
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let group = platform::Group::attach(&child).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;
        Ok(Self {
            child,
            group: Some(group),
        })
    }

    // A wait on the direct child says nothing about helpers that inherited
    // neither pipe. Keep the group alive until its count reaches zero.
    pub fn reap(mut self) -> bool {
        let group = self.group.take().expect("owned process group");
        group.stop();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => match group.empty() {
                    Ok(true) => return true,
                    Ok(false) => {}
                    Err(()) => return false,
                },
                Ok(None) => {}
                Err(_) => return false,
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        // Unwinding and short-lived build jobs need cleanup too. In particular
        // never signal a numeric process group a second time after reaping.
        if let Some(group) = &self.group {
            group.stop();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    };
    use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};

    pub fn configure(command: &mut Command) {
        // Every managed command has explicit stdio. CREATE_NO_WINDOW still
        // allocates an attachable console, unlike a detached MCP transport.
        command.creation_flags(windows::Win32::System::Threading::DETACHED_PROCESS.0);
    }

    pub struct Group(OwnedHandle);
    impl Group {
        pub fn attach(child: &Child) -> Result<Self, String> {
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // The job is a fresh, non-inheritable kernel handle. OwnedHandle
            // also closes it if configuring or attaching the process fails.
            unsafe {
                let job = CreateJobObjectW(None, None).map_err(|_| "无法建立进程组")?;
                let group = Self(OwnedHandle::from_raw_handle(job.0));
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as _,
                    std::mem::size_of_val(&info) as _,
                )
                .and_then(|_| AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())))
                .map_err(|_| "无法托管服务进程")?;
                Ok(group)
            }
        }
        pub fn stop(&self) {
            unsafe {
                let _ = TerminateJobObject(HANDLE(self.0.as_raw_handle()), 1);
            }
        }
        pub fn empty(&self) -> Result<bool, ()> {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            unsafe {
                QueryInformationJobObject(
                    Some(HANDLE(self.0.as_raw_handle())),
                    JobObjectBasicAccountingInformation,
                    &mut info as *mut _ as _,
                    std::mem::size_of_val(&info) as _,
                    None,
                )
                .map_err(|_| ())?;
            }
            Ok(info.ActiveProcesses == 0)
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::process::CommandExt;

    pub fn configure(command: &mut Command) {
        command.process_group(0);
    }

    pub struct Group(libc::pid_t);
    impl Group {
        pub fn attach(child: &Child) -> Result<Self, String> {
            // process_group(0) uses the child PID. Reject the special
            // signal destinations 0 and -1 even if the PID was unexpected.
            libc::pid_t::try_from(child.id())
                .ok()
                .filter(|pid| *pid > 1)
                .map(Self)
                .ok_or_else(|| "无法确认进程组".into())
        }
        pub fn stop(&self) {
            unsafe {
                libc::kill(-self.0, libc::SIGKILL);
            }
        }
        pub fn empty(&self) -> Result<bool, ()> {
            // Signal zero checks membership without delivering a signal.
            // Permission errors do not constitute evidence of termination.
            if unsafe { libc::kill(-self.0, 0) } == 0 {
                return Ok(false);
            }
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ESRCH) => Ok(true),
                _ => Err(()),
            }
        }
    }
}
