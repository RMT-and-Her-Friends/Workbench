//! A connection owns a process tree. Dropping the last job handle also
//! cleans up grandchildren after an abnormal host exit.
use std::process::Child;
#[cfg(windows)]
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::*,
};
pub(super) struct Tree {
    pub child: Child,
    #[cfg(windows)]
    job: isize,
}
impl Tree {
    pub fn new(mut child: Child) -> Result<Self, String> {
        #[cfg(windows)]
        let job = unsafe {
            use std::os::windows::io::AsRawHandle;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let Ok(job) = CreateJobObjectW(None, None) else {
                let _ = child.kill();
                let _ = child.wait();
                return Err("无法建立进程组".into());
            };
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as _,
                std::mem::size_of_val(&info) as _,
            )
            .is_err()
                || AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())).is_err()
            {
                let _ = CloseHandle(job);
                let _ = child.kill();
                let _ = child.wait();
                return Err("无法托管服务进程".into());
            }
            job.0 as isize
        };
        Ok(Self {
            child,
            #[cfg(windows)]
            job,
        })
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            let _ = CloseHandle(HANDLE(self.job as _));
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
