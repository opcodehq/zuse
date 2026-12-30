//! The computer's side of Zuse Relay.
use super::HostToken;
use crate::BrowserServer;
use axum::extract::ws::Message;
use futures::{SinkExt, StreamExt};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::watch,
    task::JoinSet,
    time::{Instant, timeout},
};
use tokio_tungstenite::tungstenite::{
    self, client::IntoClientRequest, http::Uri, protocol::WebSocketConfig,
};
use zuse_protocol::phone_relay::{ANSWER_PATH, FromHost, HOST_PATH, Problem, TICKET_MS, ToHost};
use zuse_remote::{MAX_RECORD_BYTES, PairId, authority::Authority};

/// Where to connect, and what admits this computer there.
#[derive(Clone)]
pub struct Admission {
    pub origin: String,
    pub bearer: String,
}
/// Who this computer is to the relay.
#[async_trait::async_trait]
pub trait Login: Send + Sync {
    async fn login(&self) -> Result<Admission, Problem>;
    /// False once the last login no longer stands, as after signing out.
    fn stands(&self) -> bool {
        true
    }
}
/// A relay someone runs for their own computers.
pub struct Operator {
    pub origin: String,
    pub token: HostToken,
}
#[async_trait::async_trait]
impl Login for Operator {
    async fn login(&self) -> Result<Admission, Problem> {
        Ok(Admission {
            origin: self.origin.clone(),
            bearer: self.token.expose().to_owned(),
        })
    }
}

/// How this computer stands with the relay. Not whether a phone can use it:
/// only the phone knows that.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The relay's address, once it is known.
    pub origin: Option<String>,
    pub connected: bool,
    /// There is no paired device, so nobody to connect for.
    pub idle: bool,
    pub sessions: usize,
    pub problem: Option<Problem>,
    /// Set while the day's traffic is used up.
    pub paused_until: Option<i64>,
}
#[derive(Clone, Default)]
pub struct HostStatus(Arc<watch::Sender<Report>>);
impl HostStatus {
    pub fn report(&self) -> Report {
        let mut report = self.0.borrow().clone();
        report.paused_until = report.paused_until.filter(|until| *until > super::now_ms());
        report
    }
    pub fn watch(&self) -> watch::Receiver<Report> {
        self.0.subscribe()
    }
    /// Turned off: what was learned about the relay no longer counts.
    pub fn forget(&self) {
        self.set(|report| {
            *report = Report {
                sessions: report.sessions,
                ..Report::default()
            }
        });
    }
    fn set(&self, change: impl FnOnce(&mut Report)) {
        self.0.send_if_modified(|report| {
            let before = report.clone();
            change(report);
            *report != before
        });
    }
}
struct InSession(HostStatus);
impl InSession {
    fn new(status: &HostStatus) -> Self {
        status.set(|report| report.sessions += 1);
        Self(status.clone())
    }
}
impl Drop for InSession {
    fn drop(&mut self) {
        self.0.set(|report| report.sessions -= 1);
    }
}

/// The relay pings every 25 seconds.
const SILENCE: Duration = Duration::from_secs(75);
const RETRY: Duration = Duration::from_secs(1);
const RETRY_LIMIT: Duration = Duration::from_secs(60);
/// How often the pairings and the sign-in are looked at, both in memory.
const LOOK: Duration = Duration::from_secs(1);

/// Keeps this computer reachable for its paired devices until the server
/// shuts down. Ends nothing it doesn't own: sessions stay while the quiet
/// connection is replaced.
pub async fn serve_host(
    server: BrowserServer,
    login: Arc<dyn Login>,
    status: HostStatus,
) -> anyhow::Result<()> {
    let (authority, device) = server
        .pairings
        .clone()
        .ok_or_else(|| anyhow::anyhow!("Pairing authority is unavailable"))?;
    let mut host = Host {
        server: server.clone(),
        authority,
        device,
        login,
        status,
        sessions: JoinSet::new(),
    };
    let mut network = zuse_sync::wake::subscribe_network_changed();
    let mut woke = zuse_sync::wake::subscribe();
    let mut wait = RETRY;
    loop {
        let started = Instant::now();
        let result = tokio::select! { biased;
            _ = server.shutdown.cancelled() => break,
            // The old connection may be dead without knowing it.
            _ = network.recv() => Ok(()),
            _ = woke.recv() => Ok(()),
            result = host.connection() => result,
        };
        host.status.set(|report| {
            report.connected = false;
            report.problem = result.err();
        });
        wait = match result {
            Ok(()) => RETRY,
            // Answered without asking anyone.
            Err(Problem::SignedOut) => RETRY,
            Err(_) if started.elapsed() > RETRY_LIMIT => RETRY,
            Err(_) => (wait * 2).min(RETRY_LIMIT),
        };
        // Everyone reconnects when the relay restarts, so not all at once.
        let spread = wait.mul_f64(0.5 + f64::from(uuid::Uuid::new_v4().as_bytes()[0]) / 256.0);
        tokio::select! { biased;
            _ = server.shutdown.cancelled() => break,
            _ = network.recv() => {}
            _ = tokio::time::sleep(spread) => {}
        }
    }
    host.status.set(|report| report.connected = false);
    // Sessions follow the same shutdown; none of them outlives this.
    let drained = timeout(Duration::from_secs(5), async {
        while host.sessions.join_next().await.is_some() {}
    });
    if drained.await.is_err() {
        host.sessions.shutdown().await;
    }
    Ok(())
}

struct Host {
    server: BrowserServer,
    authority: Authority,
    device: String,
    login: Arc<dyn Login>,
    status: HostStatus,
    sessions: JoinSet<()>,
}
impl Host {
    /// Pairings that can still be used. Asking also ends expired invitations.
    fn pairs(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .authority
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter(|peer| {
                PairId::parse(&peer.id).is_ok_and(|id| self.authority.credentials(&id).is_ok())
            })
            .map(|peer| peer.id)
            .collect();
        ids.sort();
        ids
    }
    /// One connection, from signing in to its end. `Ok` asks for another.
    async fn connection(&mut self) -> Result<(), Problem> {
        let admission = self.login.login().await?;
        let admitted = Instant::now();
        self.status.set(|report| {
            report.origin = Some(admission.origin.clone());
            report.problem = None;
        });
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Without a paired device there is nobody to wait for.
        while self.pairs().is_empty() {
            self.status.set(|report| report.idle = true);
            look.tick().await;
            if !self.login.stands() {
                return Ok(());
            }
        }
        self.status.set(|report| report.idle = false);
        if admitted.elapsed() > Duration::from_millis(TICKET_MS as u64 / 2) {
            return Ok(());
        }
        let mut socket = dial(&admission.origin, HOST_PATH, Some(&admission.bearer)).await?;
        self.status.set(|report| report.paused_until = None);
        look.reset_immediately();
        let mut told = None;
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                _ = look.tick() => {
                    if !self.login.stands() {
                        // These were another account's.
                        self.sessions.shutdown().await;
                        return Ok(());
                    }
                    if heard.elapsed() > SILENCE {
                        return Err(Problem::Unreachable);
                    }
                    let ids = self.pairs();
                    if ids.is_empty() {
                        return Ok(());
                    }
                    if told.as_ref() != Some(&ids) {
                        let pairs = FromHost::Pairs { ids: ids.clone() };
                        let text = serde_json::to_string(&pairs).map_err(|_| Problem::Unknown)?;
                        timeout(Duration::from_secs(10), socket.send(tungstenite::Message::Text(text)))
                            .await
                            .map_err(|_| Problem::Unreachable)?
                            .map_err(|_| Problem::Unreachable)?;
                        told = Some(ids);
                        // Until now the relay couldn't have found anyone here.
                        self.status.set(|report| report.connected = true);
                    }
                }
                Some(_) = self.sessions.join_next(), if !self.sessions.is_empty() => {}
                message = socket.next() => {
                    heard = Instant::now();
                    let Some(Ok(message)) = message else {
                        return Err(Problem::Unreachable);
                    };
                    let tungstenite::Message::Text(text) = message else { continue };
                    match serde_json::from_str(&text) {
                        Ok(ToHost::Call { call, pair }) => self.answer(&admission.origin, call, &pair),
                        Ok(ToHost::Paused { until }) => {
                            self.status.set(|report| report.paused_until = Some(until));
                        }
                        Ok(ToHost::Unknown) | Err(_) => {}
                    }
                }
            }
        }
    }
    /// Dials in for one session with a paired device.
    fn answer(&mut self, origin: &str, call: uuid::Uuid, pair: &str) {
        let Some(credentials) = PairId::parse(pair)
            .ok()
            .and_then(|id| self.authority.credentials(&id).ok())
        else {
            return;
        };
        let Ok(permit) = self.server.paired_slots.clone().try_acquire_owned() else {
            return;
        };
        let (server, authority, device) = (
            self.server.clone(),
            self.authority.clone(),
            self.device.clone(),
        );
        let (origin, status) = (origin.to_owned(), self.status.clone());
        self.sessions.spawn(async move {
            let _permit = permit;
            let Ok(socket) = dial(&origin, &format!("{ANSWER_PATH}/{call}"), None).await else {
                return;
            };
            let _session = InSession::new(&status);
            // Only the framing differs from a direct connection: the same
            // session does all encryption and authorization.
            let socket = socket
                .with(|message: Message| {
                    futures::future::ready(Ok::<_, tungstenite::Error>(match message {
                        Message::Binary(data) => tungstenite::Message::Binary(data.to_vec()),
                        Message::Ping(data) => tungstenite::Message::Ping(data.to_vec()),
                        Message::Pong(data) => tungstenite::Message::Pong(data.to_vec()),
                        _ => tungstenite::Message::Close(None),
                    }))
                })
                .map(|frame| {
                    frame.map(|message| match message {
                        tungstenite::Message::Binary(data) => Message::Binary(data.into()),
                        tungstenite::Message::Ping(data) => Message::Ping(data.into()),
                        tungstenite::Message::Pong(data) => Message::Pong(data.into()),
                        _ => Message::Close(None),
                    })
                });
            crate::paired::session(server, authority, device, Arc::new(credentials), socket).await;
        });
    }
}

type Socket = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<zuse_sync::socket::ProgressIo<tokio::net::TcpStream>>,
>;
async fn dial(origin: &str, path: &str, bearer: Option<&str>) -> Result<Socket, Problem> {
    // `http` becomes `ws` and `https` becomes `wss`.
    let url: Uri = format!("ws{}{path}", origin.strip_prefix("http").unwrap_or(origin))
        .parse()
        .map_err(|_| Problem::Unreachable)?;
    let mut request = url
        .into_client_request()
        .map_err(|_| Problem::Unreachable)?;
    if let Some(bearer) = bearer {
        request.headers_mut().insert(
            tungstenite::http::header::AUTHORIZATION,
            format!("Bearer {bearer}")
                .parse()
                .map_err(|_| Problem::Rejected)?,
        );
    }
    let limits = WebSocketConfig {
        max_message_size: Some(MAX_RECORD_BYTES),
        max_frame_size: Some(MAX_RECORD_BYTES),
        ..Default::default()
    };
    let dialed = timeout(
        Duration::from_secs(10),
        zuse_sync::dial::connect_ws_with_config(request, Some(limits)),
    );
    match dialed.await.map_err(|_| Problem::Unreachable)? {
        Ok(connection) => Ok(connection.socket),
        Err(tungstenite::Error::Http(response)) => Err(match response.status().as_u16() {
            401 | 403 => Problem::Rejected,
            404 | 405 => Problem::Outdated,
            429 | 503 => Problem::Full,
            _ => Problem::Unreachable,
        }),
        Err(_) => Err(Problem::Unreachable),
    }
}
