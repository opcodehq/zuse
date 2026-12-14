//! Engine-owned discovery/proxy lifecycle, independent of headed UI lifetimes.
use crate::{
    catalog::Catalog,
    discovery,
    login::{self, CallbackForwarder, CallbackRoutes, CallbackTunnels},
    mux::{self, BoxIo, Connector},
    peer::Peers,
    proxy, signaling,
};
use futures::{StreamExt, stream};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// Discovery must not turn into HTTP traffic against the user's dev servers.
/// A listening socket is probed until it answers HTTP once; that verdict then
/// holds for the socket's lifetime, because the process enumeration each
/// cycle already proves the same process still owns the same port. Sockets
/// that did not answer HTTP (a server bound but not yet serving) are retried
/// with a capped exponential backoff instead of on every cycle.
#[derive(Default)]
pub(crate) struct ProbeMemory {
    verdicts: HashMap<(u32, u64, SocketAddr), Verdict>,
}
enum Verdict {
    Http,
    NotHttp {
        retry_at: Instant,
        backoff: Duration,
    },
}
const NOT_HTTP_INITIAL_BACKOFF: Duration = Duration::from_secs(4);
const NOT_HTTP_MAX_BACKOFF: Duration = Duration::from_secs(60);
const ACTIVE_SCAN_CADENCE: Duration = Duration::from_secs(5);
const IDLE_WARM_SCAN_CADENCE: Duration = Duration::from_secs(15);
const IDLE_DEEP_SCAN_CADENCE: Duration = Duration::from_secs(30);
const IDLE_WARM_SCANS: u32 = 3;
const ROOTS_CACHE_TTL: Duration = Duration::from_secs(60);

pub(crate) fn scan_cadence(active_servers: bool, consecutive_empty_scans: u32) -> Duration {
    if active_servers {
        ACTIVE_SCAN_CADENCE
    } else if consecutive_empty_scans <= IDLE_WARM_SCANS {
        IDLE_WARM_SCAN_CADENCE
    } else {
        IDLE_DEEP_SCAN_CADENCE
    }
}

/// (servers already confirmed HTTP, listeners to probe this cycle)
type Planned<T> = (Vec<(T, discovery::Listener)>, Vec<(T, discovery::Listener)>);

fn probe_key(listener: &discovery::Listener) -> (u32, u64, SocketAddr) {
    (listener.pid, listener.started_at, listener.address)
}

impl ProbeMemory {
    /// Splits this cycle's candidates into servers already known to speak
    /// HTTP and listeners that need a probe now. Verdicts for sockets that
    /// are no longer listed are forgotten so a reused port is probed afresh.
    pub(crate) fn plan<T>(
        &mut self,
        candidates: Vec<(T, discovery::Listener)>,
        now: Instant,
    ) -> Planned<T> {
        let present: std::collections::HashSet<_> =
            candidates.iter().map(|(_, l)| probe_key(l)).collect();
        self.verdicts.retain(|key, _| present.contains(key));
        let mut known = Vec::new();
        let mut probe = Vec::new();
        for candidate in candidates {
            match self.verdicts.get(&probe_key(&candidate.1)) {
                Some(Verdict::Http) => known.push(candidate),
                Some(Verdict::NotHttp { retry_at, .. }) if *retry_at > now => {}
                _ => probe.push(candidate),
            }
        }
        (known, probe)
    }
    pub(crate) fn record(&mut self, listener: &discovery::Listener, http: bool, now: Instant) {
        let key = probe_key(listener);
        let verdict = if http {
            Verdict::Http
        } else {
            let backoff = match self.verdicts.get(&key) {
                Some(Verdict::NotHttp { backoff, .. }) => (*backoff * 2).min(NOT_HTTP_MAX_BACKOFF),
                _ => NOT_HTTP_INITIAL_BACKOFF,
            };
            Verdict::NotHttp {
                retry_at: now + backoff,
                backoff,
            }
        };
        self.verdicts.insert(key, verdict);
    }
}
pub type AccessAuthority = Arc<
    dyn Fn(
            bool,
            Option<String>,
        ) -> futures::future::BoxFuture<'static, anyhow::Result<CancellationToken>>
        + Send
        + Sync,
>;
#[derive(Clone)]
pub struct PreviewService(Arc<Inner>);
struct Inner {
    catalog: Catalog,
    stop: CancellationToken,
    started: AtomicBool,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Sign-in callbacks peers may reach on this device (see [`login`]).
    callback_routes: CallbackRoutes,
    /// Sign-in callbacks this device forwards to the device running them.
    callback_tunnels: CallbackTunnels,
    peers: std::sync::OnceLock<Peers>,
    authority: std::sync::OnceLock<AccessAuthority>,
    dynamic_port: AtomicBool,
}
pub type Projects = Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>;
impl PreviewService {
    pub fn new(file: PathBuf, device_id: String, device_name: String) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Inner {
            catalog: Catalog::open(file, device_id, device_name)?,
            stop: CancellationToken::new(),
            started: AtomicBool::new(false),
            tasks: Mutex::new(Vec::new()),
            callback_routes: CallbackRoutes::default(),
            callback_tunnels: CallbackTunnels::default(),
            peers: std::sync::OnceLock::new(),
            authority: std::sync::OnceLock::new(),
            dynamic_port: AtomicBool::new(false),
        })))
    }
    pub fn set_access_authority(&self, authority: AccessAuthority) {
        let _ = self.0.authority.set(authority);
    }
    pub fn use_dynamic_proxy_port(&self) {
        self.0.dynamic_port.store(true, Ordering::Release);
        self.0.catalog.set_proxy_status(0, None);
    }
    /// A loopback ingress restricted to one discovered app, with its own cancellation.
    pub async fn cloud_ingress(
        &self,
        service: String,
        stop: CancellationToken,
    ) -> anyhow::Result<u16> {
        anyhow::ensure!(
            self.0.catalog.local_route(&service).is_some(),
            "preview service unavailable"
        );
        let connector = Arc::new(LocalConnector(
            self.0.catalog.clone(),
            CallbackRoutes::default(),
            self.0.authority.get().cloned(),
        ));
        let local = mux::local(connector.clone(), stop.child_token());
        let (peers, _) = Peers::new(
            self.0.catalog.device_id().into(),
            connector,
            stop.child_token(),
        );
        let router = proxy::Router {
            catalog: self.0.catalog.clone(),
            local,
            peers,
        };
        proxy::serve_cloud(router, service, stop).await
    }
    pub fn catalog(&self) -> &Catalog {
        &self.0.catalog
    }
    /// The registry the agent-login flows publish their callback ports to.
    pub fn callback_routes(&self) -> CallbackRoutes {
        self.0.callback_routes.clone()
    }
    /// Forward loopback `port` on this device to login `login_id`'s callback
    /// on `device` until [`Self::close_login_tunnel`] or `lifetime` passes.
    /// Idempotent per login; a port taken here is an error.
    pub async fn open_login_tunnel(
        &self,
        login_id: &str,
        device: &str,
        port: u16,
        lifetime: Duration,
    ) -> anyhow::Result<()> {
        if self.0.callback_tunnels.contains(login_id) {
            return Ok(());
        }
        let peers = self.0.peers.get().cloned().ok_or_else(|| {
            anyhow::anyhow!(
                "Direct connections to other devices aren't available yet — try again in a moment."
            )
        })?;
        let device = device.to_owned();
        let service = login::service_id(login_id);
        let open: login::Opener = Arc::new(move || {
            let (peers, device, service) = (peers.clone(), device.clone(), service.clone());
            Box::pin(
                async move { Ok(Box::new(peers.open(&device, &service, false).await?) as BoxIo) },
            )
        });
        let forwarder = CallbackForwarder::bind(port, lifetime, open).await?;
        self.0.callback_tunnels.insert(login_id, forwarder);
        Ok(())
    }
    pub fn close_login_tunnel(&self, login_id: &str) {
        self.0.callback_tunnels.close(login_id);
    }
    pub async fn start(&self, projects: Projects, signaling: Option<signaling::Config>) {
        if self.0.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let connector = Arc::new(LocalConnector(
            self.0.catalog.clone(),
            self.0.callback_routes.clone(),
            self.0.authority.get().cloned(),
        ));
        let local = mux::local(connector.clone(), self.0.stop.child_token());
        let (peers, output) = Peers::new(
            self.0.catalog.device_id().into(),
            connector,
            self.0.stop.child_token(),
        );
        let _ = self.0.peers.set(peers.clone());
        let router = proxy::Router {
            catalog: self.0.catalog.clone(),
            local,
            peers: peers.clone(),
        };
        let proxy_catalog = self.0.catalog.clone();
        let proxy_stop = self.0.stop.clone();
        let proxy_port = if self.0.dynamic_port.load(Ordering::Acquire) {
            0
        } else {
            zuse_protocol::PREVIEW_PROXY_PORT
        };
        let listener_task = tokio::spawn(async move {
            loop {
                let binding = tokio::select! {
                    _ = proxy_stop.cancelled() => break,
                    binding = proxy::serve(router.clone(), proxy_port, proxy_stop.child_token()) => binding,
                };
                match binding {
                    Ok((port, tasks)) => {
                        proxy_catalog.set_proxy_status(port, None);
                        for task in tasks {
                            let _ = task.await;
                        }
                        break;
                    }
                    Err(error) => proxy_catalog.set_proxy_status(
                        zuse_protocol::PREVIEW_PROXY_PORT,
                        Some(format!(
                            "Local previews could not listen on port 7331: {error}"
                        )),
                    ),
                }
                tokio::select! { _ = proxy_stop.cancelled() => break, _ = tokio::time::sleep(Duration::from_secs(2)) => {} }
            }
        });
        self.0.tasks.lock().unwrap().push(listener_task);
        let catalog = self.0.catalog.clone();
        let stop = self.0.stop.clone();
        let scanner = tokio::spawn(async move {
            let mut memory = ProbeMemory::default();
            let mut discovery_cache = discovery::DiscoveryCache::default();
            let mut cached_roots: Option<(Vec<PathBuf>, Vec<PathBuf>, Instant)> = None;
            let mut empty_scans: u32 = 0;
            loop {
                let memory = &mut memory;
                let blocking = {
                    let projects = projects.clone();
                    tokio::task::spawn_blocking(move || {
                        let raw: Vec<_> = projects()
                            .into_iter()
                            .collect::<std::collections::BTreeSet<_>>()
                            .into_iter()
                            .collect();
                        let roots = match cached_roots {
                            Some((prev_raw, prev_roots, checked_at))
                                if prev_raw == raw && checked_at.elapsed() < ROOTS_CACHE_TTL =>
                            {
                                cached_roots = Some((prev_raw, prev_roots.clone(), checked_at));
                                prev_roots
                            }
                            _ => {
                                let mut roots: Vec<_> = raw
                                    .iter()
                                    .filter_map(|p| p.canonicalize().ok())
                                    .collect::<std::collections::BTreeSet<_>>()
                                    .into_iter()
                                    .collect();
                                roots.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
                                cached_roots = Some((raw, roots.clone(), Instant::now()));
                                roots
                            }
                        };
                        let candidates =
                            discovery::listeners_for_roots(&roots, &mut discovery_cache)
                                .into_iter()
                                .filter(|l| {
                                    l.address.port() != zuse_protocol::PREVIEW_PROXY_PORT
                                        && l.pid != std::process::id()
                                        && !l.is_authentication_command()
                                })
                                .filter_map(|listener| {
                                    roots
                                        .iter()
                                        .find(|root| listener.belongs_to(root))
                                        .cloned()
                                        .map(|root| (root, listener))
                                })
                                .collect::<Vec<_>>();
                        (candidates, discovery_cache, cached_roots)
                    })
                };
                let (candidates, next_cache, next_roots) = tokio::select! {
                    _ = stop.cancelled() => break,
                    out = blocking => out.unwrap_or_default(),
                };
                discovery_cache = next_cache;
                cached_roots = next_roots;
                let scan = async {
                    let (mut servers, probe) = memory.plan(candidates, Instant::now());
                    let probed: Vec<_> = stream::iter(probe)
                        .map(|(root, listener)| async move {
                            let http = discovery::is_http(listener.address).await;
                            (root, listener, http)
                        })
                        .buffer_unordered(12)
                        .collect()
                        .await;
                    let now = Instant::now();
                    for (root, listener, http) in probed {
                        memory.record(&listener, http, now);
                        if http {
                            servers.push((root, listener));
                        }
                    }
                    let active_servers = !servers.is_empty();
                    if let Err(error) = catalog.replace_local(servers) {
                        tracing::warn!(%error, "could not update preview services");
                    }
                    active_servers
                };
                let active_servers =
                    tokio::select! { _ = stop.cancelled() => break, active = scan => active };
                empty_scans = if active_servers {
                    0
                } else {
                    empty_scans.saturating_add(1)
                };
                let cadence = scan_cadence(active_servers, empty_scans);
                tokio::select! { _ = stop.cancelled() => break, _ = tokio::time::sleep(cadence) => {} }
            }
        });
        let mut tasks = self.0.tasks.lock().unwrap();
        tasks.push(scanner);
        if let Some(config) = signaling {
            tasks.push(tokio::spawn(signaling::run(
                config,
                self.0.catalog.clone(),
                peers,
                output,
                self.0.stop.child_token(),
            )));
        }
    }
    pub fn stop(&self) {
        self.0.stop.cancel();
        self.0.catalog.clear_remote();
    }
    pub async fn shutdown(&self) {
        self.stop();
        let tasks = std::mem::take(&mut *self.0.tasks.lock().unwrap());
        for task in tasks {
            let _ = task.await;
        }
    }
}
struct LocalConnector(Catalog, CallbackRoutes, Option<AccessAuthority>);
#[async_trait::async_trait]
impl Connector for LocalConnector {
    async fn connect(&self, id: &str) -> anyhow::Result<BoxIo> {
        self.connect_from(None, id).await
    }
    async fn connect_from(&self, peer: Option<&str>, id: &str) -> anyhow::Result<BoxIo> {
        // A sign-in callback: only the registered port, only for the device
        // that started the login, only while it runs.
        if let Some(port) = self.1.target(peer, id) {
            let lease = match &self.2 {
                Some(authority) => Some(authority(true, peer.map(str::to_owned)).await?),
                None => None,
            };
            let socket = CallbackRoutes::connect(port?).await?;
            return Ok(guarded(socket, lease));
        }
        let lease = match &self.2 {
            Some(authority) => Some(authority(false, peer.map(str::to_owned)).await?),
            None => None,
        };
        let route = self
            .0
            .local_route(id)
            .ok_or_else(|| anyhow::anyhow!("preview service stopped"))?;
        // Recheck process identity before dialing: a stopped dev server's port
        // may have been reused since the last scan. Checking the one pid is
        // cheap; enumerating every listener here spawned lsof and ps for each
        // asset a remote page requested, which showed up as memory and CPU
        // churn on the hosting Mac.
        let (pid, started_at) = (route.listener.pid, route.listener.started_at);
        let valid =
            tokio::task::spawn_blocking(move || discovery::same_process(pid, started_at)).await?;
        anyhow::ensure!(valid, "preview process changed; waiting for rediscovery");
        Ok(guarded(
            Box::new(tokio::net::TcpStream::connect(route.listener.address).await?),
            lease,
        ))
    }
}

struct GuardedIo {
    inner: BoxIo,
    lease: CancellationToken,
    cancelled: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
}
fn guarded(inner: BoxIo, lease: Option<CancellationToken>) -> BoxIo {
    match lease {
        Some(lease) => Box::new(GuardedIo {
            inner,
            cancelled: Box::pin(lease.clone().cancelled_owned()),
            lease,
        }),
        None => inner,
    }
}
impl Drop for GuardedIo {
    fn drop(&mut self) {
        self.lease.cancel();
    }
}
impl GuardedIo {
    fn denied(&mut self, cx: &mut std::task::Context<'_>) -> bool {
        self.cancelled.as_mut().poll(cx).is_ready()
    }
}
impl tokio::io::AsyncRead for GuardedIo {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.denied(cx) {
            return std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Preview authority expired",
            )));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buffer)
    }
}
impl tokio::io::AsyncWrite for GuardedIo {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buffer: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.denied(cx) {
            return std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Preview authority expired",
            )));
        }
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buffer)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.denied(cx) {
            return std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Preview authority expired",
            )));
        }
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    #[tokio::test]
    async fn guarded_preview_stream_stops_when_its_authority_is_revoked() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (reader, mut writer) = tokio::io::duplex(32);
        let parent = CancellationToken::new();
        let lease = parent.child_token();
        let mut stream = guarded(Box::new(reader), Some(lease.clone()));
        writer.write_all(b"a").await.unwrap();
        let mut data = [0; 1];
        stream.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"a");
        lease.cancel();
        assert_eq!(
            stream.read_exact(&mut data).await.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        drop(stream);
        assert!(
            !parent.is_cancelled(),
            "ending one preview never revokes the actor"
        );
    }

    #[test]
    fn scan_cadence_backs_off_when_no_servers_are_active() {
        assert_eq!(scan_cadence(true, 0), ACTIVE_SCAN_CADENCE);
        assert_eq!(scan_cadence(true, 10), ACTIVE_SCAN_CADENCE);
        assert_eq!(scan_cadence(false, 1), IDLE_WARM_SCAN_CADENCE);
        assert_eq!(scan_cadence(false, 2), IDLE_WARM_SCAN_CADENCE);
        assert_eq!(scan_cadence(false, 3), IDLE_WARM_SCAN_CADENCE);
        assert_eq!(scan_cadence(false, 4), IDLE_DEEP_SCAN_CADENCE);
        assert_eq!(scan_cadence(false, 50), IDLE_DEEP_SCAN_CADENCE);
    }

    #[tokio::test]
    async fn retained_workspace_previews_bind_distinct_ports() {
        let root = tempfile::tempdir().unwrap();
        let a = PreviewService::new(
            root.path().join("a.json"),
            "device".into(),
            "Fixture".into(),
        )
        .unwrap();
        let b = PreviewService::new(
            root.path().join("b.json"),
            "device".into(),
            "Fixture".into(),
        )
        .unwrap();
        a.use_dynamic_proxy_port();
        b.use_dynamic_proxy_port();
        assert_eq!(a.catalog().snapshot().proxy_port, 0);
        a.start(Arc::new(Vec::new), None).await;
        b.start(Arc::new(Vec::new), None).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if a.catalog().snapshot().proxy_port != 0 && b.catalog().snapshot().proxy_port != 0
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_ne!(
            a.catalog().snapshot().proxy_port,
            b.catalog().snapshot().proxy_port
        );
        a.shutdown().await;
        b.shutdown().await;
    }
}
