//! A per-user lock elects the only UI owner before touching the selected
//! data directory, which still has its own writer guard. A second launch can only
//! ask its native event loop to show the existing window.
use crate::{host::Event, startup_fault as fault};
use rmt_workbench::{
    config::{HOST_QUEUE, WAKE_POLL_MS, WAKE_TIMEOUT_MS},
    platform::transport,
    storage,
};
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};
use tao::event_loop::EventLoopProxy;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::Builder,
    sync::{Semaphore, oneshot},
    time::{sleep, timeout},
};

const ENDPOINT: &str = "window.endpoint";
const TIMEOUT: Duration = Duration::from_millis(WAKE_TIMEOUT_MS as u64);
const RETRY: Duration = Duration::from_millis(WAKE_POLL_MS as u64);

fn startup_error(stage: &str, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{stage} ({e})"))
}

// The lease owns a byte-range lock. Its contents are never written.
#[cfg(windows)]
fn open_lease(path: &Path) -> io::Result<File> {
    match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => match File::create_new(path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => File::open(path),
            result => result,
        },
        result => result,
    }
}

#[cfg(not(windows))]
fn open_lease(path: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

pub struct Owner {
    directory: PathBuf,
    _lease: File,
}

pub fn acquire(root: PathBuf) -> io::Result<Option<Owner>> {
    fs::create_dir_all(&root).map_err(|e| startup_error("Create instance directory", e))?;
    let lock =
        open_lease(&root.join("owner.lock")).map_err(|e| startup_error("Open owner.lock", e))?;
    let attempt = || match lock.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(startup_error("Lock owner.lock", e)),
    };
    if !attempt()? {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let elected = runtime.block_on(async {
            timeout(TIMEOUT, async {
                loop {
                    // During startup the endpoint may not exist yet. On exit
                    // another process can take over only once the lock is free.
                    if activate(&root).await.is_ok() {
                        return Ok::<_, io::Error>(false);
                    }
                    if attempt()? {
                        return Ok(true);
                    }
                    sleep(RETRY).await;
                }
            })
            .await
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Workbench is already running and did not respond",
                )
            })?
        })?;
        if !elected {
            return Ok(None);
        }
    }
    Ok(Some(Owner {
        directory: root,
        _lease: lock,
    }))
}

async fn activate(root: &Path) -> io::Result<()> {
    let bytes = storage::read(&root.join(ENDPOINT), 64).map_err(fault)?;
    let name = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
    if name.len() != 32
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut stream = transport::connect(root, name).await?;
    let pid = stream.read_u32_le().await?;
    #[cfg(windows)]
    unsafe {
        // Windows normally grants foreground activation to the foreground
        // launcher. Pass that opportunity to the existing window owner.
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
    }
    #[cfg(not(windows))]
    let _ = pid;
    // Signal that the foreground grant is ready before the owner takes focus.
    stream.write_u8(0).await?;
    if stream.read_u8().await? != 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

pub struct Endpoint {
    owner: Owner,
    stop: Option<oneshot::Sender<()>>,
}
impl Owner {
    pub fn listen(self, proxy: EventLoopProxy<Event>) -> io::Result<Endpoint> {
        let file = self.directory.join(ENDPOINT);
        let name = rmt_workbench::token().map_err(fault)?;
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let mut listener = {
            let _entered = runtime.enter();
            transport::Listener::bind(&self.directory, &name)
                .map_err(|e| startup_error("Bind window listener", e))?
        };
        let (stop, mut closed) = oneshot::channel();
        thread::Builder::new()
            .name("rmt-wake".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let slots = Arc::new(Semaphore::new(HOST_QUEUE));
                    loop {
                        let mut stream = tokio::select! {
                            _ = &mut closed => break,
                            result = listener.accept() => match result {
                                Ok(stream) => stream,
                                Err(_) => { sleep(RETRY).await; continue; }
                            }
                        };
                        let Ok(slot) = slots.clone().try_acquire_owned() else {
                            continue;
                        };
                        let proxy = proxy.clone();
                        tokio::spawn(async move {
                            let _slot = slot;
                            let _ = timeout(TIMEOUT, async move {
                                stream.write_u32_le(std::process::id()).await?;
                                if stream.read_u8().await? != 0 {
                                    return Err(io::ErrorKind::InvalidData.into());
                                }
                                let (shown, done) = oneshot::channel();
                                proxy
                                    .send_event(Event::Activate(shown))
                                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
                                done.await.map_err(|_| io::ErrorKind::BrokenPipe)?;
                                stream.write_u8(1).await
                            })
                            .await;
                        });
                    }
                });
            })?;
        storage::write(&file, name.as_bytes())
            .map_err(|e| startup_error("Publish window endpoint", fault(e)))?;
        Ok(Endpoint {
            owner: self,
            stop: Some(stop),
        })
    }
}

impl Endpoint {
    pub fn close(&mut self) {
        // Retire the address first, but hold the account lock through native
        // teardown. A launcher racing with quit must not enter a second UI.
        if let Some(stop) = self.stop.take() {
            let _ = fs::remove_file(self.owner.directory.join(ENDPOINT));
            let _ = stop.send(());
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn existing_readonly_lease_remains_exclusive() {
        let root = std::env::temp_dir().join(format!("rmt-election-{}", storage::unique()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("owner.lock");
        fs::write(&path, b"unchanged").unwrap();
        let original = fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();
        let owner = acquire(root.clone()).unwrap().unwrap();
        let contender = open_lease(&path).unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        drop(owner);
        contender.try_lock().unwrap();
        drop(contender);
        assert_eq!(fs::read(&path).unwrap(), b"unchanged");
        fs::set_permissions(path, original).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn launcher_waiting_for_a_closing_owner_can_take_over_only_after_release() {
        let root = std::env::temp_dir().join(format!("rmt-election-{}", storage::unique()));
        let owner = acquire(root.clone()).unwrap().unwrap();
        // A stale or missing endpoint never grants an extra lease.
        fs::write(root.join(ENDPOINT), b"stale").unwrap();
        let waiting = root.clone();
        let contender = thread::spawn(move || acquire(waiting).unwrap().unwrap());
        thread::sleep(RETRY * 2);
        assert!(!contender.is_finished());
        drop(owner);
        let successor = contender.join().unwrap();
        assert_eq!(successor.directory, root);
        drop(successor);
        fs::remove_dir_all(root).unwrap();
    }
}
