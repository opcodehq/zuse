//! Local wake delivery. A parked guest waits for an explicit lifecycle dispatch,
//! not API polling or keepalive traffic. Authority still validates the operation.
use crate::DataLock;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};
use tokio_util::sync::CancellationToken;
const LIMIT: u64 = 2048;
const DIRECTORY: &str = ".runtime-memory";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Wake {
    pub workspace_id: String,
    pub generation: i64,
    pub storage_incarnation_id: String,
    pub operation_id: String,
}
impl Wake {
    fn valid(&self) -> bool {
        self.generation > 0
            && [
                &self.workspace_id,
                &self.storage_incarnation_id,
                &self.operation_id,
            ]
            .iter()
            .all(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
    }
}
/// The parked core's wake socket. A background task accepts every
/// connection for as long as the listener lives, acknowledges each valid
/// wake at once and queues it for [`WakeListener::wait`]. The core keeps
/// answering while it is busy authorizing an earlier wake: the server
/// re-delivers a resume until the core reports it, and a re-delivery that
/// met a socket nobody accepted on failed as
/// `runtime_supervisor_resume_unconfirmed`, which rolled two production
/// computers back to an old runtime (2026-12-22, ZUSE-302).
pub struct WakeListener {
    wakes: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<Wake>>,
    acceptor: tokio::task::JoinHandle<()>,
    path: PathBuf,
    device: u64,
    inode: u64,
    _lock: DataLock,
}
fn path(data: &Path) -> PathBuf {
    data.join(DIRECTORY).join("wake.sock")
}
fn private_socket(path: &Path) -> Result<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(path)?;
    ensure!(
        m.file_type().is_socket() && m.mode() & 0o077 == 0 && m.uid() == unsafe { libc::geteuid() },
        "runtime_wake_socket_invalid"
    );
    Ok(m)
}
/// Wakes queued while the core handles an earlier one. Repeats of the same
/// operation are all a re-delivery can add; a full queue still acknowledges.
const QUEUED: usize = 8;
/// Read, check and acknowledge one wake. `None` for a malformed client or a
/// wake for another binding; such a client gets no acknowledgement.
async fn receive(mut stream: UnixStream, binding: &Wake) -> Option<Wake> {
    let read = async {
        let mut bytes = Vec::new();
        (&mut stream)
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(bytes.len() <= LIMIT as usize, "runtime_wake_too_large");
        let wake: Wake = serde_json::from_slice(&bytes)?;
        ensure!(
            wake.valid()
                && wake.workspace_id == binding.workspace_id
                && wake.generation == binding.generation
                && wake.storage_incarnation_id == binding.storage_incarnation_id,
            "runtime_wake_binding_mismatch"
        );
        stream.write_all(b"1").await?;
        Ok::<_, anyhow::Error>(wake)
    };
    // Ignore malformed local clients without logging their frame. The
    // authority, not this notification, authorizes admission reopening.
    tokio::time::timeout(std::time::Duration::from_secs(1), read)
        .await
        .ok()?
        .ok()
}
impl WakeListener {
    pub fn bind(data: &Path, workspace: &str, generation: i64, incarnation: &str) -> Result<Self> {
        let binding = Wake {
            workspace_id: workspace.into(),
            generation,
            storage_incarnation_id: incarnation.into(),
            operation_id: "validation".into(),
        };
        ensure!(binding.valid(), "runtime_wake_binding_invalid");
        let directory = data.join(DIRECTORY);
        std::fs::create_dir_all(&directory)?;
        let metadata = std::fs::symlink_metadata(&directory)?;
        ensure!(
            metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == unsafe { libc::geteuid() },
            "runtime_wake_directory_invalid"
        );
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        // Independent lock forbids unlinking another live listener, even within
        // the same guest process. A crashed process releases its kernel lock.
        let lock = DataLock::acquire(&directory, None)?;
        let path = path(data);
        if path.symlink_metadata().is_ok() {
            private_socket(&path)?;
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let m = private_socket(&path)?;
        let (queue, wakes) = tokio::sync::mpsc::channel(QUEUED);
        // Connections are handled one at a time, each bounded by its read
        // timeout, exactly as when the core accepted them itself.
        let acceptor = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if let Some(wake) = receive(stream, &binding).await {
                    if let Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) =
                        queue.try_send(wake)
                    {
                        return;
                    }
                }
            }
        });
        Ok(Self {
            wakes: tokio::sync::Mutex::new(wakes),
            acceptor,
            path,
            device: m.dev(),
            inode: m.ino(),
            _lock: lock,
        })
    }
    /// The next acknowledged wake, or `None` once cancelled. Cancel-safe.
    pub async fn wait(&self, cancel: &CancellationToken) -> Result<Option<Wake>> {
        let mut wakes =
            tokio::select! {_=cancel.cancelled()=>return Ok(None),wakes=self.wakes.lock()=>wakes};
        tokio::select! {
            _ = cancel.cancelled() => Ok(None),
            wake = wakes.recv() => wake
                .map(Some)
                .ok_or_else(|| anyhow::anyhow!("runtime_wake_listener_closed")),
        }
    }
}
impl Drop for WakeListener {
    fn drop(&mut self) {
        self.acceptor.abort();
        if let Ok(m) = std::fs::symlink_metadata(&self.path) {
            if m.file_type().is_socket() && m.dev() == self.device && m.ino() == self.inode {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}
/// False means no parked listener exists: the caller may start the retained guest
/// normally. A delivered notification is not a ready/executed-command receipt.
pub async fn notify(data: &Path, wake: &Wake) -> Result<bool> {
    ensure!(wake.valid(), "runtime_wake_binding_invalid");
    let path = path(data);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(_) => {
            private_socket(&path)?;
        }
    }
    let dispatch = async {
        let mut stream = match UnixStream::connect(&path).await {
            Ok(stream) => stream,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(false);
            }
            Err(e) => return Err(e.into()),
        };
        let bytes = serde_json::to_vec(wake)?;
        ensure!(bytes.len() <= LIMIT as usize, "runtime_wake_too_large");
        stream.write_all(&bytes).await?;
        stream.shutdown().await?;
        let mut ack = [0];
        stream.read_exact(&mut ack).await?;
        ensure!(ack == *b"1", "runtime_wake_not_acknowledged");
        Ok(true)
    };
    tokio::time::timeout(std::time::Duration::from_secs(2), dispatch)
        .await
        .map_err(|_| anyhow::anyhow!("runtime_wake_delivery_timed_out"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wake(operation: &str) -> Wake {
        Wake {
            workspace_id: "workspace".into(),
            generation: 1,
            storage_incarnation_id: "disk".into(),
            operation_id: operation.into(),
        }
    }

    /// REGRESSION GUARD (2026-12-22, ZUSE-302): the server re-delivers a
    /// resume until the core reports it. The core had taken the first wake
    /// and stopped accepting while it authorized it, so the re-delivery hit a
    /// socket nobody answered, the supervisor reported
    /// `runtime_supervisor_resume_unconfirmed` and the server rolled the
    /// runtime back. A re-delivery is acknowledged while the core is busy.
    #[tokio::test]
    async fn a_redelivered_wake_is_acknowledged_while_the_core_handles_the_first() {
        let data = tempfile::tempdir().unwrap();
        let listener = WakeListener::bind(data.path(), "workspace", 1, "disk").unwrap();
        let cancel = CancellationToken::new();
        assert!(notify(data.path(), &wake("op-1")).await.unwrap());
        let first = listener.wait(&cancel).await.unwrap().unwrap();
        assert_eq!(first.operation_id, "op-1");
        // Nobody waits now (the core is authorizing op-1); the re-delivery
        // and a wake for another binding are still answered at once.
        let started = std::time::Instant::now();
        assert!(notify(data.path(), &wake("op-1")).await.unwrap());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        let mut other = wake("op-1");
        other.generation = 2;
        assert!(notify(data.path(), &other).await.is_err());
        // The re-delivery is queued for a core whose first attempt failed.
        let again = listener.wait(&cancel).await.unwrap().unwrap();
        assert_eq!(again.operation_id, "op-1");
        // A resumed core drops the listener: no parked core is left.
        drop(listener);
        assert!(!notify(data.path(), &wake("op-1")).await.unwrap());
        cancel.cancel();
    }

    #[tokio::test]
    async fn waiting_stops_when_cancelled() {
        let data = tempfile::tempdir().unwrap();
        let listener = WakeListener::bind(data.path(), "workspace", 1, "disk").unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(listener.wait(&cancel).await.unwrap(), None);
    }
}
