//! The relay: finds the computer a paired device asks for and passes sealed
//! records between them. It has no pairing keys and stores nothing.
use super::{
    HostToken,
    accounts::{Account, Accounts},
    standby::{self, Standby},
};
use crate::TlsConfig;
use axum::{
    Router,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
    serve::ListenerExt,
};
use futures::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc, oneshot},
    time::{Instant, timeout},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tower_http::set_header::SetResponseHeaderLayer;
use uuid::Uuid;
use zuse_protocol::phone_relay::{ANSWER_PATH, FromHost, HOST_PATH, MAX_PAIRS, ToHost};
use zuse_remote::{MAX_RECORD_BYTES, PairId};

/// Computers and sessions one relay takes.
const HOSTS: usize = 8192;
const SESSIONS: usize = 4096;
/// Devices waiting for their computer to dial in, in total and per pairing.
const CALLS: usize = 1024;
const CALLS_PER_PAIR: usize = 32;
const ANSWER: Duration = Duration::from_secs(10);
/// Every socket has a read buffer of its own, used or not. A computer's quiet
/// connection only carries short messages.
const HOST_BUFFER: usize = 4 * 1024;
const SESSION_BUFFER: usize = 32 * 1024;
const PING: Duration = Duration::from_secs(25);
const SILENCE: Duration = Duration::from_secs(75);
/// Both ends of a session check on each other more often than this.
const QUIET: Duration = Duration::from_secs(100);
/// A computer shows a new ticket this often, so one whose account is gone
/// doesn't stay.
const LONGEST: Duration = Duration::from_secs(12 * 3600);

/// The account a credential belongs to, or `None` for a bad one.
pub type Admit = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

struct Host {
    account: Arc<Account>,
    tell: mpsc::Sender<ToHost>,
}
struct Calling {
    pair: String,
    answer: oneshot::Sender<WebSocket>,
}
#[derive(Default)]
struct Hub {
    hosts: HashMap<Uuid, Host>,
    pairs: HashMap<String, Uuid>,
    calls: HashMap<Uuid, Calling>,
}
#[derive(Clone)]
pub struct RelayBroker {
    admit: Admit,
    accounts: Arc<Accounts>,
    hub: Arc<Mutex<Hub>>,
    pub(super) standby: Standby,
    pub(super) hosts: Arc<Semaphore>,
    sessions: Arc<Semaphore>,
    pub(super) shutdown: CancellationToken,
    pub(super) tasks: TaskTracker,
}
impl RelayBroker {
    /// `daily` is how many bytes one account may pass through per day.
    pub fn new(admit: Admit, daily: Option<u64>) -> Self {
        Self {
            admit,
            accounts: Arc::new(Accounts::new(daily)),
            hub: Arc::default(),
            standby: Standby::default(),
            hosts: Arc::new(Semaphore::new(HOSTS)),
            sessions: Arc::new(Semaphore::new(SESSIONS)),
            shutdown: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }
    }
    /// One operator's own computers, without a limit.
    pub fn for_operator(token: HostToken) -> Self {
        Self::new(token.admit(), None)
    }
    pub(super) fn admitted(&self, headers: &HeaderMap) -> Option<String> {
        let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
        (self.admit)(value.strip_prefix("Bearer ")?)
    }
    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn router(self, assets: PathBuf) -> Router {
        Router::new()
            .route("/health", get(|| async { "Zuse relay" }))
            .route(HOST_PATH, get(host))
            .route(&format!("{ANSWER_PATH}/{{call}}"), get(answer))
            .route("/api/paired-rpc/{pair_id}", get(client))
            .route("/api/paired-host/{pair_id}", get(standby::register))
            .fallback_service(crate::assets::router(assets))
            .with_state(self)
            .layer(SetResponseHeaderLayer::overriding(
                header::X_CONTENT_TYPE_OPTIONS,
                header::HeaderValue::from_static("nosniff"),
            ))
            .layer(SetResponseHeaderLayer::overriding(
                header::REFERRER_POLICY,
                header::HeaderValue::from_static("no-referrer"),
            ))
            .layer(SetResponseHeaderLayer::overriding(
                header::HeaderName::from_static("cross-origin-opener-policy"),
                header::HeaderValue::from_static("same-origin"),
            ))
            .layer(SetResponseHeaderLayer::if_not_present(
                header::HeaderName::from_static("cross-origin-embedder-policy"),
                header::HeaderValue::from_static("require-corp"),
            ))
    }
    pub async fn serve_with_shutdown<F>(
        self,
        listener: TcpListener,
        assets: PathBuf,
        tls: Option<TlsConfig>,
        signal: F,
    ) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let shutdown = self.shutdown.clone();
        let _guard = shutdown.clone().drop_guard();
        let tasks = self.tasks.clone();
        let signal = async move {
            signal.await;
            shutdown.cancel();
        };
        let router = self.router(assets);
        match tls {
            Some(tls) => {
                axum::serve(crate::tls::Listener::new(listener, tls), router)
                    .with_graceful_shutdown(signal)
                    .await?
            }
            None => {
                axum::serve(listener.tap_io(crate::no_delay), router)
                    .with_graceful_shutdown(signal)
                    .await?
            }
        }
        tasks.close();
        tasks.wait().await;
        Ok(())
    }
}

/// A computer's quiet connection.
async fn host(
    State(broker): State<RelayBroker>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(name) = broker.admitted(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let account = broker.accounts.get(&name);
    let Ok(place) = account.hosts.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let Ok(permit) = broker.hosts.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(HOST_BUFFER)
        .max_frame_size(HOST_BUFFER)
        .read_buffer_size(HOST_BUFFER)
        .write_buffer_size(0)
        .on_upgrade(move |socket| {
            broker.tasks.clone().track_future(async move {
                let _places = (place, permit);
                serve_host(broker, account, socket).await;
            })
        })
}
struct Registration {
    broker: RelayBroker,
    id: Uuid,
}
impl Drop for Registration {
    fn drop(&mut self) {
        let mut hub = self.broker.hub();
        hub.hosts.remove(&self.id);
        hub.pairs.retain(|_, host| *host != self.id);
    }
}
impl Registration {
    fn answer_for(&self, account: &Arc<Account>, ids: Vec<String>) {
        let mut hub = self.broker.hub();
        let ids: HashSet<String> = ids
            .into_iter()
            .filter(|id| PairId::parse(id).is_ok())
            .take(MAX_PAIRS)
            .collect();
        hub.pairs
            .retain(|pair, host| *host != self.id || ids.contains(pair));
        for id in ids {
            // A computer that reconnects takes over from its old connection.
            // Nobody takes over from another account.
            let taken = hub
                .pairs
                .get(&id)
                .and_then(|host| hub.hosts.get(host))
                .is_some_and(|host| !Arc::ptr_eq(&host.account, account));
            if !taken {
                hub.pairs.insert(id, self.id);
            }
        }
    }
}
async fn serve_host(
    broker: RelayBroker,
    account: Arc<Account>,
    mut socket: WebSocket,
) -> Option<()> {
    let id = Uuid::new_v4();
    let (tell, mut news) = mpsc::channel(CALLS_PER_PAIR * 2);
    if let Some(until) = account.paused_until() {
        let _ = tell.try_send(ToHost::Paused { until });
    }
    broker.hub().hosts.insert(
        id,
        Host {
            account: account.clone(),
            tell,
        },
    );
    let registration = Registration {
        broker: broker.clone(),
        id,
    };
    let mut ping = tokio::time::interval(PING);
    let mut heard = Instant::now();
    let end = heard + LONGEST;
    loop {
        tokio::select! {
            _ = broker.shutdown.cancelled() => return None,
            _ = tokio::time::sleep_until(end) => return None,
            news = news.recv() => {
                let text = serde_json::to_string(&news?).ok()?;
                super::send(&mut socket, Message::Text(text.into())).await?;
            }
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE {
                    return None;
                }
                super::send(&mut socket, Message::Ping(Vec::new().into())).await?;
            }
            message = socket.next() => {
                heard = Instant::now();
                match message?.ok()? {
                    Message::Text(text) => match serde_json::from_str(&text).ok()? {
                        FromHost::Pairs { ids } => registration.answer_for(&account, ids),
                        FromHost::Unknown => {}
                    },
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => return None,
                }
            }
        }
    }
}

/// The computer dials in for one session. Only it was told the call.
async fn answer(
    State(broker): State<RelayBroker>,
    Path(call): Path<Uuid>,
    ws: WebSocketUpgrade,
) -> Response {
    if !broker.hub().calls.contains_key(&call) {
        return StatusCode::NOT_FOUND.into_response();
    }
    session_socket(ws).on_upgrade(move |socket| async move {
        let calling = broker.hub().calls.remove(&call);
        if let Some(calling) = calling {
            let _ = calling.answer.send(socket);
        }
    })
}
fn session_socket(ws: WebSocketUpgrade) -> WebSocketUpgrade {
    ws.max_message_size(MAX_RECORD_BYTES)
        .max_frame_size(MAX_RECORD_BYTES)
        .read_buffer_size(SESSION_BUFFER)
        .write_buffer_size(0)
}

struct Call {
    broker: RelayBroker,
    id: Uuid,
}
impl Drop for Call {
    fn drop(&mut self) {
        self.broker.hub().calls.remove(&self.id);
    }
}
impl RelayBroker {
    /// Asks the computer behind `pair` to dial in.
    fn call(
        &self,
        pair: &str,
    ) -> Result<(Arc<Account>, Call, oneshot::Receiver<WebSocket>), StatusCode> {
        let mut hub = self.hub();
        let host = hub
            .pairs
            .get(pair)
            .and_then(|host| hub.hosts.get(host))
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        let (account, tell) = (host.account.clone(), host.tell.clone());
        if let Some(until) = account.paused_until() {
            let _ = tell.try_send(ToHost::Paused { until });
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let waiting = hub.calls.values().filter(|call| call.pair == pair).count();
        if hub.calls.len() >= CALLS || waiting >= CALLS_PER_PAIR {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let id = Uuid::new_v4();
        tell.try_send(ToHost::Call {
            call: id,
            pair: pair.to_owned(),
        })
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let (answer, answered) = oneshot::channel();
        hub.calls.insert(
            id,
            Calling {
                pair: pair.to_owned(),
                answer,
            },
        );
        drop(hub);
        let call = Call {
            broker: self.clone(),
            id,
        };
        Ok((account, call, answered))
    }
    /// The computer's end of a session, before the device's own upgrade: a
    /// device never sends anything until its computer is there.
    async fn reach(&self, pair: &str) -> Result<(Arc<Account>, WebSocket), StatusCode> {
        let gone = StatusCode::SERVICE_UNAVAILABLE;
        if !self.hub().pairs.contains_key(pair) && self.standby.has(pair) {
            let socket = timeout(ANSWER, self.standby.take(pair)).await;
            let account = Arc::new(Account::new(None));
            return Ok((account, socket.ok().flatten().ok_or(gone)?));
        }
        let (account, _call, answered) = self.call(pair)?;
        let socket = timeout(ANSWER, answered).await;
        Ok((account, socket.ok().and_then(Result::ok).ok_or(gone)?))
    }
}

/// A paired device.
async fn client(
    State(broker): State<RelayBroker>,
    Path(pair): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    if PairId::parse(&pair).is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(permit) = broker.sessions.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let reached = tokio::select! { biased;
        _ = broker.shutdown.cancelled() => Err(StatusCode::SERVICE_UNAVAILABLE),
        reached = broker.reach(&pair) => reached,
    };
    let (account, host) = match reached {
        Ok(reached) => reached,
        Err(status) => return status.into_response(),
    };
    let Ok(place) = account.sessions.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    session_socket(ws).on_upgrade(move |device| {
        broker.tasks.clone().track_future(async move {
            let _places = (place, permit);
            let (mut to_host, mut from_host) = host.split();
            let (mut to_device, mut from_device) = device.split();
            // Each way on its own: a large download to a slow phone must not
            // hold up what the phone sends.
            tokio::select! {
                _ = broker.shutdown.cancelled() => {}
                _ = pass(&mut from_host, &mut to_device, &account) => {}
                _ = pass(&mut from_device, &mut to_host, &account) => {}
            }
            // The computer says why its phones can't connect.
            if let Some(until) = account.paused_until() {
                for host in broker.hub().hosts.values() {
                    if Arc::ptr_eq(&host.account, &account) {
                        let _ = host.tell.try_send(ToHost::Paused { until });
                    }
                }
            }
        })
    })
}
/// Passes records on until either end is gone or the day is used up.
async fn pass(
    from: &mut SplitStream<WebSocket>,
    to: &mut SplitSink<WebSocket, Message>,
    account: &Account,
) -> Option<()> {
    loop {
        match timeout(QUIET, from.next()).await.ok()??.ok()? {
            Message::Binary(record) => {
                if !account.take(record.len()) {
                    return None;
                }
                timeout(Duration::from_secs(30), to.send(Message::Binary(record)))
                    .await
                    .ok()?
                    .ok()?;
            }
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return None,
        }
    }
}
