//! A loopback port that reaches another computer's Zuse through SSH.
//!
//! The port is bound for as long as the [`Tunnel`] lives, whether or not the other computer is
//! reachable, so a saved pairing link can always point at it. Each accepted connection gets
//! its own `ssh -W host:port`; with connection sharing (see [`Ssh::system`]) only the first
//! one signs in, and the rest open a channel on the shared connection in milliseconds. A
//! dropped network therefore needs no supervisor: the paired link reconnects, and the next
//! connection dials SSH again.
//!
//! Anything that connects to the port only reaches the other computer's paired endpoint,
//! which still requires the Noise handshake of a valid pairing.
use std::net::Ipv4Addr;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use crate::command::{Ssh, classify};
use crate::target::SshTarget;

/// Connections carried at once. The paired link uses one, plus brief probes and takeovers.
const MAX_CONNECTIONS: usize = 16;
/// How long `ssh` gets to exit on its own once both sides are done.
const EXIT_GRACE: Duration = Duration::from_secs(2);
const STDERR_TAIL_BYTES: usize = 4096;
/// How long a connection whose local side is done may wait for the other computer's first byte.
/// Once anything arrives the reply streams for as long as it takes.
const FIRST_REPLY: Duration = Duration::from_secs(30);
/// The least time between two restarts of Zuse on the other computer.
const REVIVE_INTERVAL: Duration = Duration::from_secs(60);

/// Where a tunnel's connections go: `host:port` as the other computer sees it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Forward {
    pub target: SshTarget,
    pub host: String,
    pub port: u16,
}

/// How a tunnel is doing, from the connections it carried.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// Connections carried right now.
    pub open: usize,
    /// Why the last connection failed before anything came back; cleared by the next success.
    pub error: Option<String>,
    /// A connection has reached the other computer since the tunnel started.
    pub reached: bool,
}

/// A bound loopback port. Dropping it closes the port and every connection it carries, as
/// soon as the runtime next runs the aborted listener task.
pub struct Tunnel {
    port: u16,
    health: Arc<Mutex<Health>>,
    task: tokio::task::JoinHandle<()>,
}

impl Tunnel {
    /// Listen on `127.0.0.1:port` (0 picks a free port) and carry connections to `forward`.
    /// Binds before returning, so a link can connect right after; call inside a tokio runtime.
    pub fn bind(ssh: Ssh, forward: Forward, port: u16) -> std::io::Result<Self> {
        Self::listen(ssh, forward, port, false)
    }

    /// [`Tunnel::bind`] for the port Zuse itself listens on there. When Zuse there stops
    /// answering (that computer restarted, or Zuse quit), start it again in the background, at
    /// most once a minute, so the paired link's next reconnect finds it.
    pub fn bind_zuse(ssh: Ssh, forward: Forward, port: u16) -> std::io::Result<Self> {
        Self::listen(ssh, forward, port, true)
    }

    fn listen(ssh: Ssh, forward: Forward, port: u16, revive: bool) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        let port = listener.local_addr()?.port();
        let health = Arc::new(Mutex::new(Health::default()));
        let revive = revive.then(|| Arc::new(Revive::default()));
        let task = tokio::spawn(accept(listener, ssh, forward, health.clone(), revive));
        Ok(Self { port, health, task })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn health(&self) -> Health {
        self.health.lock().map(|h| h.clone()).unwrap_or_default()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        // Aborting the accept loop drops its JoinSet, which aborts every connection.
        self.task.abort();
    }
}

/// When Zuse on the other computer was last started by a tunnel.
#[derive(Default)]
struct Revive {
    last: Mutex<Option<std::time::Instant>>,
}

impl Revive {
    /// Claim the next restart, unless one ran within [`REVIVE_INTERVAL`].
    fn claim(&self) -> bool {
        let Ok(mut last) = self.last.lock() else {
            return false;
        };
        if last.is_some_and(|at| at.elapsed() < REVIVE_INTERVAL) {
            return false;
        }
        *last = Some(std::time::Instant::now());
        true
    }
}

async fn accept(
    listener: TcpListener,
    ssh: Ssh,
    forward: Forward,
    health: Arc<Mutex<Health>>,
    revive: Option<Arc<Revive>>,
) {
    let forward = Arc::new(forward);
    let mut connections = JoinSet::new();
    loop {
        let accepted = listener.accept().await;
        while connections.try_join_next().is_some() {}
        let socket = match accepted {
            Ok((socket, _)) => socket,
            Err(error) => {
                // Out of file descriptors and the like: back off instead of spinning.
                tracing::warn!(%error, "ssh tunnel accept failed");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        if connections.len() >= MAX_CONNECTIONS {
            continue;
        }
        connections.spawn(carry(
            socket,
            ssh.clone(),
            forward.clone(),
            health.clone(),
            revive.clone(),
        ));
    }
}

/// Pipe one local connection through `ssh -W` until the other computer's side closes, or the
/// local side closes and the other computer has flushed what it had.
async fn carry(
    socket: TcpStream,
    ssh: Ssh,
    forward: Arc<Forward>,
    health: Arc<Mutex<Health>>,
    revive: Option<Arc<Revive>>,
) {
    let _ = socket.set_nodelay(true);
    let mut command = ssh.stdio_forward(&forward.target, &forward.host, forward.port);
    command.stdin(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let message = match error.kind() {
                std::io::ErrorKind::NotFound => crate::SshError::Missing.to_string(),
                _ => format!("Couldn't start ssh: {error}"),
            };
            update(&health, |h| h.error = Some(message));
            return;
        }
    };
    let (Some(mut stdin), Some(mut stdout), stderr) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return;
    };
    update(&health, |h| h.open += 1);
    let tail = tokio::spawn(stderr_tail(stderr));
    let (mut local_read, mut local_write) = socket.into_split();
    // Dropping `stdin` (not shutting it down, which leaves the pipe open) is what tells
    // `ssh -W` the local side is done.
    let upload = async move {
        let _ = tokio::io::copy(&mut local_read, &mut stdin).await;
    };
    let reached = health.clone();
    let answered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let first_byte = answered.clone();
    let download = async move {
        // The first bytes back mean the other computer answered: say so right away, not when
        // the connection ends, so Settings is accurate while it is open.
        let mut first = [0u8; 8192];
        let received = match stdout.read(&mut first).await {
            Ok(0) | Err(_) => 0,
            Ok(read) => {
                first_byte.store(true, std::sync::atomic::Ordering::Relaxed);
                update(&reached, |h| {
                    h.reached = true;
                    h.error = None;
                });
                if local_write.write_all(&first[..read]).await.is_ok() {
                    let rest = tokio::io::copy(&mut stdout, &mut local_write).await;
                    read as u64 + rest.unwrap_or(0)
                } else {
                    read as u64
                }
            }
        };
        let _ = local_write.shutdown().await;
        received
    };
    tokio::pin!(upload, download);
    // A reply that never starts must not hold one of the tunnel's few connections forever.
    let mut stalled = false;
    let received = tokio::select! {
        received = &mut download => received,
        () = &mut upload => match tokio::time::timeout(FIRST_REPLY, &mut download).await {
            Ok(received) => received,
            Err(_) if answered.load(std::sync::atomic::Ordering::Relaxed) => (&mut download).await,
            Err(_) => {
                stalled = true;
                0
            }
        },
    };
    let status = if stalled {
        let _ = child.kill().await;
        None
    } else {
        match tokio::time::timeout(EXIT_GRACE, child.wait()).await {
            Ok(status) => status.ok(),
            Err(_) => {
                let _ = child.kill().await;
                None
            }
        }
    };
    let stderr = tail.await.unwrap_or_default();
    let failure = if stalled {
        Some(crate::SshError::NotAnswering {
            destination: forward.target.display(),
        })
    } else {
        (received == 0 && status.is_some_and(|status| !status.success()))
            .then(|| classify(&forward.target, &stderr))
    };
    let stopped = matches!(failure, Some(crate::SshError::NotAnswering { .. }));
    update(&health, |h| {
        h.open = h.open.saturating_sub(1);
        if let Some(failure) = failure {
            h.error = Some(failure.to_string());
        }
    });
    // Signed in, but nothing listens where Zuse should: start it again.
    if stopped && revive.is_some_and(|revive| revive.claim()) {
        tracing::info!(target = %forward.target.display(), "restarting Zuse over ssh");
        let start = crate::remote::start(&ssh, &forward.target, crate::remote::Start::Background);
        if let Err(error) = start.await {
            tracing::warn!(%error, "Zuse over ssh did not restart");
        }
    }
}

async fn stderr_tail(stderr: Option<impl AsyncRead + Unpin>) -> String {
    let Some(mut stderr) = stderr else {
        return String::new();
    };
    let mut tail = Vec::new();
    let mut chunk = [0u8; 1024];
    while let Ok(read) = stderr.read(&mut chunk).await {
        if read == 0 {
            break;
        }
        tail.extend_from_slice(&chunk[..read]);
        if tail.len() > STDERR_TAIL_BYTES {
            tail.drain(..tail.len() - STDERR_TAIL_BYTES);
        }
    }
    String::from_utf8_lossy(&tail).into_owned()
}

fn update(health: &Mutex<Health>, change: impl FnOnce(&mut Health)) {
    if let Ok(mut health) = health.lock() {
        change(&mut health);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zuse_restarts_at_most_once_a_minute() {
        let revive = Revive::default();
        assert!(revive.claim());
        assert!(!revive.claim());
        *revive.last.lock().unwrap() = std::time::Instant::now().checked_sub(REVIVE_INTERVAL);
        assert!(revive.claim());
    }
}
