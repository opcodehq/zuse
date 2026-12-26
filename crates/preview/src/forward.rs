//! Loopback listeners that hand every accepted connection to a tunnel.
use futures::future::BoxFuture;
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// Connections one forwarded port carries at once. A page opens a handful;
/// past this they are closed rather than queued.
const MAX_CONNECTIONS: usize = 64;
/// How long a local server gets to accept while we check whether one is there.
const PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const EPHEMERAL_ATTEMPTS: usize = 8;

/// Carries one accepted connection until it ends.
pub type Carry = Arc<dyn Fn(TcpStream) -> BoxFuture<'static, ()> + Send + Sync>;

/// Listen on `port` in both loopback families: `localhost` may resolve to
/// either. A host without IPv6 loopback listens on IPv4 alone.
pub(crate) async fn bind_loopback(port: u16) -> std::io::Result<(u16, Vec<TcpListener>)> {
    let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let port = v4.local_addr()?.port();
    let mut listeners = vec![v4];
    match TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await {
        Ok(v6) => listeners.push(v6),
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => return Err(error),
        Err(_) => {}
    }
    Ok((port, listeners))
}

/// Accept on `listeners` until `stop`, which also cuts open connections.
/// Connections past `limit` are closed at once.
pub(crate) fn serve(
    listeners: Vec<TcpListener>,
    limit: usize,
    stop: CancellationToken,
    carry: Carry,
) {
    let slots = Arc::new(tokio::sync::Semaphore::new(limit));
    for listener in listeners {
        let (stop, slots, carry) = (stop.clone(), slots.clone(), carry.clone());
        tokio::spawn(async move {
            loop {
                let socket = tokio::select! {
                    _ = stop.cancelled() => return,
                    accepted = listener.accept() => match accepted {
                        Ok((socket, _)) => socket,
                        Err(_) => {
                            // Out of descriptors, or the client already left.
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                    },
                };
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let (stop, carry) = (stop.clone(), carry.clone());
                tokio::spawn(async move {
                    let _permit = permit;
                    tokio::select! { _ = stop.cancelled() => {}, _ = carry(socket) => {} }
                });
            }
        });
    }
}

/// Whether something here already answers `localhost:port`. Binding alone
/// does not tell: some systems let a loopback bind sit in front of a server
/// listening on every address, which would hide that server.
async fn served_here(port: u16) -> bool {
    let answers = |address: std::net::IpAddr| async move {
        matches!(
            tokio::time::timeout(PROBE_TIMEOUT, TcpStream::connect((address, port))).await,
            Ok(Ok(_))
        )
    };
    let (v4, v6) = tokio::join!(
        answers(Ipv4Addr::LOCALHOST.into()),
        answers(Ipv6Addr::LOCALHOST.into())
    );
    v4 || v6
}

/// Another computer's port, listening on this one. Dropping it stops
/// listening and closes the connections it carries.
pub struct PortForward {
    local: u16,
    stop: CancellationToken,
}

impl Drop for PortForward {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl PortForward {
    /// Listen on `remote`'s own number when it is free here, so links and
    /// pages that name it keep working, or on any free port.
    pub async fn bind(remote: u16, carry: Carry) -> std::io::Result<Self> {
        let mut bound = Err(std::io::ErrorKind::AddrInUse.into());
        if !served_here(remote).await {
            bound = bind_loopback(remote).await;
        }
        for _ in 0..EPHEMERAL_ATTEMPTS {
            if bound.is_ok() {
                break;
            }
            // The free IPv4 port may be taken on IPv6; ask for another.
            bound = bind_loopback(0).await;
        }
        let (local, listeners) = bound?;
        Ok(Self::start(local, listeners, carry))
    }

    /// Listen on exactly `local`, or fail when something here uses it.
    pub async fn bind_at(local: u16, carry: Carry) -> std::io::Result<Self> {
        if served_here(local).await {
            return Err(std::io::ErrorKind::AddrInUse.into());
        }
        let (local, listeners) = bind_loopback(local).await?;
        Ok(Self::start(local, listeners, carry))
    }

    fn start(local: u16, listeners: Vec<TcpListener>, carry: Carry) -> Self {
        let stop = CancellationToken::new();
        serve(listeners, MAX_CONNECTIONS, stop.clone(), carry);
        Self { local, stop }
    }

    pub fn local_port(&self) -> u16 {
        self.local
    }
}
