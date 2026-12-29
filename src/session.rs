//! The native window and workbench host share one lease on the data directory.
use crate::Result;
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

// The lease owns a byte-range lock. Its contents are never written.
#[cfg(windows)]
pub fn open_lease(path: &Path) -> io::Result<File> {
    match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => match File::create_new(path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => File::open(path),
            result => result,
        },
        result => result,
    }
}

#[cfg(not(windows))]
pub fn open_lease(path: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

pub struct Session {
    pub root: PathBuf,
    lease: Arc<File>,
}

impl Session {
    pub fn acquire(root: PathBuf) -> Result<Self> {
        let step = |action: &'static str| {
            let path = &root;
            move |error: std::io::Error| {
                let mut fault = crate::Fault::from(error);
                fault.detail = Some(format!(
                    "{action} {}: {}",
                    path.display(),
                    fault.detail.unwrap_or_default()
                ));
                fault
            }
        };
        fs::create_dir_all(&root).map_err(step("创建数据目录"))?;
        // WebView2 also uses this path as the parent of its profile directory.
        let root = dunce::canonicalize(&root).map_err(step("定位数据目录"))?;
        let lock = open_lease(&root.join("session.lock")).map_err(step("打开会话锁，数据目录"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self {
                root,
                lease: Arc::new(lock),
            }),
            Err(TryLockError::WouldBlock) => Err("alreadyRunning".into()),
            Err(TryLockError::Error(e)) => Err(step("锁定会话，数据目录")(e)),
        }
    }

    /// Keep the directory locked until the native window has also closed.
    pub fn hold_lease(&self) -> impl Send + 'static + use<> {
        self.lease.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn existing_session_lock_needs_no_write_access() {
        let root = std::env::temp_dir().join(format!("rmt-session-{}", crate::storage::unique()));
        fs::create_dir(&root).unwrap();
        let path = root.join("session.lock");
        fs::write(&path, b"unchanged").unwrap();
        let original = fs::metadata(&path).unwrap().permissions();
        let mut flags = original.clone();
        flags.set_readonly(true);
        fs::set_permissions(&path, flags).unwrap();
        let session = Session::acquire(root.clone()).unwrap();
        assert_eq!(
            Session::acquire(root.clone()).err().unwrap().code,
            "alreadyRunning"
        );
        drop(session);
        assert_eq!(fs::read(&path).unwrap(), b"unchanged");
        fs::set_permissions(path, original).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_data_directory_stays_locked_until_both_owners_exit() {
        let root = std::env::temp_dir().join(format!("rmt-session-{}", crate::storage::unique()));
        let session = Session::acquire(root.clone()).unwrap();
        assert_eq!(session.root, dunce::canonicalize(&root).unwrap());
        let lease = session.hold_lease();
        let busy = || {
            assert_eq!(
                Session::acquire(root.join(".")).err().unwrap().code,
                "alreadyRunning"
            );
        };
        busy();
        drop(session);
        busy();
        drop(lease);
        drop(Session::acquire(root.clone()).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}
