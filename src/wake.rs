//! Hidden windows advertise a live lease. A second launch can request a restore
//! without a listening socket, a global hotkey or a permanently running worker.
use rmt_workbench::{
    config::{PROFILES, WAKE_MS, WAKE_POLL_MS, WAKE_TIMEOUT_MS},
    storage,
};
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const LEASE: &str = "hidden.lock";
const REQUEST: &str = "show.request";
const ACK: &str = "show.ack";
const TIMEOUT: Duration = Duration::from_millis(WAKE_TIMEOUT_MS as u64);

pub enum Launch {
    New,
    Restored,
    Unconfirmed,
}

pub fn request(root: &Path) -> Launch {
    for n in 1..=PROFILES {
        let slot = if n == 1 {
            root.to_owned()
        } else {
            root.join(format!("window-{n}"))
        };
        let Ok(lease) = File::options()
            .read(true)
            .write(true)
            .open(slot.join(LEASE))
        else {
            continue;
        };
        if matches!(lease.try_lock(), Err(TryLockError::WouldBlock)) {
            // Concurrent launches can share the same restore. Only the hidden
            // owner can acknowledge it, after its WebView has answered.
            if let Err(e) = File::create_new(slot.join(REQUEST))
                && e.kind() != io::ErrorKind::AlreadyExists
            {
                return Launch::Unconfirmed;
            }
            let ack = slot.join(ACK);
            let until = Instant::now() + TIMEOUT;
            loop {
                if ack.is_file() {
                    return Launch::Restored;
                }
                if Instant::now() >= until {
                    return Launch::Unconfirmed;
                }
                std::thread::sleep(Duration::from_millis(WAKE_POLL_MS as u64));
            }
        }
    }
    Launch::New
}

pub struct Hidden {
    _lease: File,
    request: PathBuf,
    ack: PathBuf,
    token: Option<String>,
    pub deadline: Instant,
}

impl Hidden {
    const INTERVAL: Duration = Duration::from_millis(WAKE_MS as u64);
    pub fn begin(slot: &Path) -> io::Result<Self> {
        let request = slot.join(REQUEST);
        let ack = slot.join(ACK);
        for marker in [&request, &ack] {
            if marker.try_exists()? {
                fs::remove_file(marker)?
            }
        }
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(slot.join(LEASE))?;
        file.try_lock()?;
        Ok(Self {
            _lease: file,
            request,
            ack,
            token: None,
            deadline: Instant::now() + Self::INTERVAL,
        })
    }
    pub fn requested(&mut self) -> bool {
        let now = Instant::now();
        if self.token.is_some() || now < self.deadline {
            return false;
        }
        self.deadline = now + Self::INTERVAL;
        self.request.try_exists().unwrap_or(true)
    }
    pub fn restoring(&self) -> bool {
        self.token.is_some()
    }
    pub fn challenge(&mut self) -> String {
        let token = storage::unique();
        let script = format!(
            "if (document.documentElement.dataset.ready==='true') window.rmtPost('wake:{token}')"
        );
        self.token = Some(token);
        self.deadline = Instant::now() + TIMEOUT;
        script
    }
    pub fn confirm(&self, token: &str) -> bool {
        self.token.as_deref() == Some(token) && File::create_new(&self.ack).is_ok()
    }
}
impl Drop for Hidden {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.request);
    }
}
