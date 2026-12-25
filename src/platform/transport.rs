//! Local-only transport. The endpoint name and challenge rotate at every election.
use std::{io, path::Path};

#[cfg(windows)]
mod os {
    use super::*;
    use tokio::net::windows::named_pipe::*;
    use windows::{
        Win32::{
            Foundation::{HLOCAL, LocalFree},
            Security::{Authorization::*, *},
            System::JobObjects::*,
        },
        core::w,
    };
    fn address(name: &str) -> String {
        format!(r"\\.\pipe\rmt-{name}")
    }
    pub struct Listener {
        pipe: NamedPipeServer,
        name: String,
    }
    fn pipe(name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let mut desc = PSECURITY_DESCRIPTOR::default();
        // Protected owner-only DACL, no remote clients or inherited handles.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;GA;;;OW)"),
                SDDL_REVISION_1,
                &mut desc,
                None,
            )
            .map_err(io::Error::other)?;
            let mut attr = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: desc.0,
                ..Default::default()
            };
            let server = ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(address(name), (&raw mut attr).cast());
            let _ = LocalFree(Some(HLOCAL(desc.0)));
            server
        }
    }
    impl Listener {
        pub fn bind(_: &Path, name: &str) -> io::Result<Self> {
            Ok(Self {
                pipe: pipe(name, true)?,
                name: name.into(),
            })
        }
        pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
            self.pipe.connect().await?;
            Ok(std::mem::replace(&mut self.pipe, pipe(&self.name, false)?))
        }
    }
    pub async fn connect(_: &Path, name: &str) -> io::Result<NamedPipeClient> {
        ClientOptions::new().open(address(name))
    }
    pub struct Tree(windows::Win32::Foundation::HANDLE);
    impl Drop for Tree {
        fn drop(&mut self) {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
    pub fn protect(child: &tokio::process::Child) -> io::Result<Tree> {
        use windows::Win32::Foundation::HANDLE;
        let handle = child.raw_handle().ok_or(io::ErrorKind::BrokenPipe)?;
        unsafe {
            let job = Tree(CreateJobObjectW(None, None).map_err(io::Error::other)?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
            .map_err(io::Error::other)?;
            AssignProcessToJobObject(job.0, HANDLE(handle)).map_err(io::Error::other)?;
            Ok(job)
        }
    }
}
#[cfg(unix)]
mod os {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
    use tokio::net::{UnixListener, UnixStream};
    pub struct Listener(UnixListener, PathBuf);
    fn path(root: &Path, name: &str) -> PathBuf {
        root.join(format!(".{}.sock", &name[..16]))
    }
    fn same(stream: UnixStream) -> io::Result<UnixStream> {
        if stream.peer_cred()?.uid() != unsafe { libc::geteuid() } {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(stream)
    }
    impl Listener {
        pub fn bind(root: &Path, name: &str) -> io::Result<Self> {
            let p = path(root, name);
            let l = UnixListener::bind(&p)?;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o600))?;
            Ok(Self(l, p))
        }
        pub async fn accept(&mut self) -> io::Result<UnixStream> {
            same(self.0.accept().await?.0)
        }
    }
    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.1);
        }
    }
    pub async fn connect(root: &Path, name: &str) -> io::Result<UnixStream> {
        same(UnixStream::connect(path(root, name)).await?)
    }
    pub struct Tree(u32);
    pub fn protect(child: &tokio::process::Child) -> io::Result<Tree> {
        Ok(Tree(child.id().ok_or(io::ErrorKind::BrokenPipe)?))
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            unsafe {
                libc::kill(-(self.0 as i32), libc::SIGKILL);
            }
        }
    }
}
pub use os::*;
