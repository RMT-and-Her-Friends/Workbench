//! The native window and workbench host share one lease on the data directory.
use crate::Result;
use std::{
    fs::{self, File, TryLockError},
    path::PathBuf,
    sync::Arc,
};

pub struct Session {
    pub root: PathBuf,
    lease: Arc<File>,
}

impl Session {
    pub fn acquire(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)?;
        // WebView2 also uses this path as the parent of its profile directory.
        let root = dunce::canonicalize(root)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("session.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self {
                root,
                lease: Arc::new(lock),
            }),
            Err(TryLockError::WouldBlock) => Err("alreadyRunning".into()),
            Err(TryLockError::Error(e)) => Err(e.into()),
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
