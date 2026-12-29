//! Where the commands and the supervisor meet: `service.json` says what to
//! run, `state.json` what is running, a `stop` file asks the supervisor to
//! end, and `running.lock` is held while it lives.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::ServiceState;
use anyhow::Context;
use serde::{Deserialize, Serialize};

/// What the service runs, as it was installed.
#[derive(Serialize, Deserialize)]
pub struct Definition {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
    pub log: PathBuf,
}

/// Left behind only by a supervisor that was killed.
#[derive(Serialize, Deserialize)]
pub struct State {
    pub supervisor: u32,
    pub engine: Option<u32>,
    pub restarts: u32,
    pub last_exit: Option<i32>,
}

/// Read from the files alone: the scheduled task only starts the supervisor.
pub(super) fn service_state() -> anyhow::Result<ServiceState> {
    let folder = Folder::of_this_user()?;
    if folder.definition()?.is_none() {
        return Ok(ServiceState::NotInstalled);
    }
    let state = folder.state()?.filter(|_| folder.is_running());
    Ok(match state {
        Some(State {
            engine: Some(_), ..
        }) => ServiceState::Running,
        Some(State {
            last_exit: Some(code),
            ..
        }) if code != 0 => ServiceState::Failed,
        _ => ServiceState::Stopped,
    })
}

pub struct Folder(PathBuf);

impl Folder {
    /// One place per account, whatever data directory the service uses.
    pub fn of_this_user() -> anyhow::Result<Self> {
        let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
        Ok(Self(PathBuf::from(local).join("Zuse").join("service")))
    }

    /// `None` when the service is not installed.
    pub fn definition(&self) -> anyhow::Result<Option<Definition>> {
        read_json(&self.definition_file())
    }

    pub fn define(&self, definition: &Definition) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.0)?;
        write_json(&self.definition_file(), definition)
    }

    pub fn state(&self) -> anyhow::Result<Option<State>> {
        read_json(&self.state_file())
    }

    pub fn set_state(&self, state: &State) -> anyhow::Result<()> {
        write_json(&self.state_file(), state)
    }

    pub fn clear_state(&self) -> anyhow::Result<()> {
        remove_file(&self.state_file())
    }

    pub fn request_stop(&self) -> anyhow::Result<()> {
        std::fs::write(self.stop_file(), "").context("asking the service to stop")
    }

    pub fn stop_requested(&self) -> bool {
        self.stop_file().exists()
    }

    pub fn clear_stop(&self) -> anyhow::Result<()> {
        remove_file(&self.stop_file())
    }

    /// The supervisor's lock, unless another one has it. A command that looks
    /// whether it is held has it for a moment, so ask more than once.
    pub fn claim(&self) -> anyhow::Result<Option<File>> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.lock_file())?;
        let claimed = wait_until(Duration::from_secs(2), || lock.try_lock().is_ok());
        Ok(claimed.then_some(lock))
    }

    /// Whether a supervisor lives.
    pub fn is_running(&self) -> bool {
        OpenOptions::new()
            .write(true)
            .open(self.lock_file())
            .is_ok_and(|lock| matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
    }

    pub fn remove(&self) -> anyhow::Result<()> {
        std::fs::remove_dir_all(&self.0).with_context(|| format!("removing {}", self.0.display()))
    }

    fn definition_file(&self) -> PathBuf {
        self.0.join("service.json")
    }

    fn state_file(&self) -> PathBuf {
        self.0.join("state.json")
    }

    fn stop_file(&self) -> PathBuf {
        self.0.join("stop")
    }

    fn lock_file(&self) -> PathBuf {
        self.0.join("running.lock")
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> anyhow::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("reading {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

fn write_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let folder = path.parent().context("no parent folder")?;
    let mut pending = tempfile::NamedTempFile::new_in(folder)?;
    pending.write_all(&serde_json::to_vec_pretty(value)?)?;
    // A reader, or a virus scan, can be in the way for a moment.
    let deadline = Instant::now() + Duration::from_secs(2);
    while let Err(blocked) = pending.persist(path) {
        if Instant::now() > deadline {
            return Err(blocked.error).with_context(|| format!("writing {}", path.display()));
        }
        pending = blocked.file;
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub fn remove_file(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

pub fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    const POLL: Duration = Duration::from_millis(500);
    let deadline = Instant::now().checked_add(limit);
    while !done() {
        let left = deadline.map_or(POLL, |end| end.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(POLL));
    }
    true
}
