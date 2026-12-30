//! The two ends of a shared chat, and the requests that make and stop one.
use super::{
    SharedChats,
    relay::{Held, HostPlace, Over, Pass, Place},
    watching::{Step, Watching},
};
use crate::{access::AccessKind, error::ApiError, routes::AppState};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, State, WebSocketUpgrade,
        rejection::JsonRejection,
        ws::{Message, WebSocket},
    },
    http::HeaderMap,
    response::Response,
    routing::{delete, get, post},
};
use futures::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use std::{
    collections::HashSet,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
    time::{Instant, MissedTickBehavior, timeout},
};
use uuid::Uuid;
use zuse_protocol::shared_chats::{
    Create, Created, ENVELOPE, FromHost, HOST_PATH, HOST_PROTOCOL, Header, Hello, Kind, MAX_FRAME,
    MAX_SHARES, Op, PIECE, ToHost, ToViewer, Update, Updated, VIEW_PROTOCOL, open_envelope,
    open_piece, pieces,
};

/// Connections of each kind this process takes.
const SOCKETS: usize = 1024;
static HOSTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(SOCKETS)));
static VIEWERS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(SOCKETS)));

/// Viewers that haven't shown a token yet: a few, and not for long, so they
/// can't keep out those who have one.
const GREETINGS: usize = 128;
static GREETING: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(GREETINGS)));
const HELLO: Duration = Duration::from_secs(5);
/// Every socket has a read buffer of its own, used or not. A viewer sends one
/// short message; a computer sends pieces.
const VIEWER_BUFFER: usize = 2 * 1024;
const HOST_BUFFER: usize = 16 * 1024;
/// Keeps proxies from closing a quiet connection.
const PING: Duration = Duration::from_secs(25);
/// Nothing for this long, not even an answer to a ping: the other end is gone.
const SILENCE: Duration = Duration::from_secs(75);
/// How long one message may take, and one frame with all its pieces.
const WRITE: Duration = Duration::from_secs(30);
const FRAME: Duration = Duration::from_secs(120);
/// Shares a computer may ask for in vain, or in total, on one connection.
/// One that was away long may find all of its links ended.
const REFUSALS: usize = MAX_SHARES;
const OPENS: usize = 4 * MAX_SHARES;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/shared-chats",
            post(create).layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/v1/shared-chats/{id}",
            delete(stop)
                .patch(update)
                .layer(DefaultBodyLimit::max(8192)),
        )
        .route("/v1/shared-chats/{id}/watch", get(watch))
        .route(HOST_PATH, get(host))
}
fn shared(state: &AppState) -> Result<&Arc<SharedChats>, ApiError> {
    state
        .store
        .shared_chats
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("shared_chats_disabled"))
}
fn open(state: &AppState) -> Result<&Arc<SharedChats>, ApiError> {
    let shared = shared(state)?;
    if !shared.is_open() {
        return Err(ApiError::unavailable("shared_chats_disabled"));
    }
    Ok(shared)
}
async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<Create>, JsonRejection>,
) -> Result<Json<Created>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(request) = body.map_err(|_| ApiError::bad_request("invalid_shared_chat"))?;
    Ok(Json(
        open(&state)?
            .create(&access.actor.account_id, request)
            .await?,
    ))
}
async fn update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    body: Result<Json<Update>, JsonRejection>,
) -> Result<Json<Updated>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let Json(update) = body.map_err(|_| ApiError::bad_request("invalid_shared_chat"))?;
    Ok(Json(
        open(&state)?
            .update(&access.actor.account_id, id, update)
            .await?,
    ))
}
async fn stop(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    shared(&state)?.stop(&access.actor.account_id, id).await?;
    Ok(Json(serde_json::json!({"stopped": true})))
}
fn permit(sockets: &Arc<Semaphore>) -> Result<OwnedSemaphorePermit, ApiError> {
    sockets
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::unavailable("shared_chat_capacity"))
}

/// A computer's connection. The account signs in here, and the computer then
/// proves share by share that it made it.
async fn host(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let account = state
        .access(&headers, AccessKind::Content)
        .await?
        .actor
        .account_id;
    let shared = open(&state)?.clone();
    let place = shared
        .hub
        .host(&account)
        .ok_or_else(|| ApiError::conflict("shared_chat_capacity"))?;
    let permit = permit(&HOSTS)?;
    Ok(ws
        .protocols([HOST_PROTOCOL])
        .max_message_size(PIECE + 1)
        .max_frame_size(PIECE + 1)
        .read_buffer_size(HOST_BUFFER)
        .write_buffer_size(0)
        .on_upgrade(move |socket| async move {
            serve_host(shared, account, place, socket).await;
            drop(permit);
        }))
}
async fn watch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let shared = open(&state)?.clone();
    let greeting = permit(&GREETING)?;
    Ok(ws
        .protocols([VIEW_PROTOCOL])
        .max_message_size(1024)
        .max_frame_size(1024)
        .read_buffer_size(VIEWER_BUFFER)
        .write_buffer_size(0)
        .on_upgrade(move |socket| serve_viewer(shared, id, headers, greeting, socket)))
}

type Sink = SplitSink<WebSocket, Message>;
/// `None` when the other end is gone or takes nothing.
async fn send(sink: &mut Sink, message: Message) -> Option<()> {
    timeout(WRITE, sink.send(message)).await.ok()?.ok()
}
/// Stops halfway when the link is over: the next step says why.
async fn send_frame(sink: &mut Sink, frame: &Held, watching: &Watching) -> Option<()> {
    timeout(FRAME, async {
        for piece in pieces(&frame.bytes) {
            // Counted one by one, as many leave before the last.
            if !watching.may_send(piece.len()) {
                break;
            }
            send(sink, Message::Binary(piece.into())).await?;
        }
        Some(())
    })
    .await
    .ok()?
}
fn text(value: &impl serde::Serialize) -> Message {
    Message::Text(
        serde_json::to_string(value)
            .expect("relay messages are plain data")
            .into(),
    )
}

/// A frame whose pieces are still arriving.
struct Arriving {
    op: Op,
    share: Uuid,
    since: Instant,
    size: usize,
    bytes: Vec<u8>,
    /// `None` once there was no memory for it: the rest is read and dropped.
    memory: Option<Vec<OwnedSemaphorePermit>>,
}
impl Arriving {
    fn new(piece: &[u8]) -> Option<Self> {
        let (op, share, _) = open_envelope(piece)?;
        Some(Self {
            op,
            share,
            since: Instant::now(),
            size: 0,
            bytes: Vec::new(),
            memory: Some(Vec::new()),
        })
    }
    /// `None` when it is larger than any frame may be.
    fn add(&mut self, piece: &[u8], limits: &[Arc<Semaphore>]) -> Option<()> {
        self.size += piece.len();
        if self.size > MAX_FRAME + ENVELOPE {
            return None;
        }
        let Some(memory) = &mut self.memory else {
            return Some(());
        };
        for limit in limits {
            let Ok(more) = limit.clone().try_acquire_many_owned(piece.len() as u32) else {
                self.memory = None;
                self.bytes = Vec::new();
                return Some(());
            };
            memory.push(more);
        }
        self.bytes.extend_from_slice(piece);
        Some(())
    }
    fn finish(mut self) -> Option<Arc<Held>> {
        let memory = self.memory?;
        self.bytes.shrink_to_fit();
        Some(Held::new(Bytes::from(self.bytes).slice(ENVELOPE..), memory))
    }
}

async fn serve_host(
    shared: Arc<SharedChats>,
    account: String,
    place: HostPlace,
    socket: WebSocket,
) {
    static CONNECTION: AtomicU64 = AtomicU64::new(1);
    let mut host = Host {
        shared,
        account,
        place,
        connection: CONNECTION.fetch_add(1, Ordering::Relaxed),
        open: HashSet::new(),
        opens: 0,
        refusals: 0,
    };
    host.run(socket).await;
    for share in host.open {
        host.shared.hub.close(share, host.connection);
    }
}
struct Host {
    shared: Arc<SharedChats>,
    account: String,
    place: HostPlace,
    connection: u64,
    open: HashSet<Uuid>,
    opens: usize,
    refusals: usize,
}
impl Host {
    /// Until the computer leaves or does something no computer of ours does.
    async fn run(&mut self, socket: WebSocket) -> Option<()> {
        let (mut sink, mut stream) = socket.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<ToHost>();
        let mut ping = tokio::time::interval(PING);
        ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut heard = Instant::now();
        // A connection that shares nothing keeps no place.
        let mut used = Instant::now();
        let mut arriving: Option<Arriving> = None;
        loop {
            tokio::select! {
                message = rx.recv() => {
                    let message = message?;
                    if let ToHost::Ended { share } = &message {
                        self.open.remove(share);
                    }
                    send(&mut sink, text(&message)).await?;
                }
                _ = ping.tick() => {
                    if !self.open.is_empty() {
                        used = Instant::now();
                    }
                    let stalled = arriving
                        .as_ref()
                        .is_some_and(|frame| frame.since.elapsed() > FRAME);
                    if stalled || heard.elapsed() > SILENCE || used.elapsed() > SILENCE {
                        return None;
                    }
                    send(&mut sink, Message::Ping(Bytes::new())).await?;
                }
                message = stream.next() => {
                    heard = Instant::now();
                    match message?.ok()? {
                        Message::Text(body) => {
                            self.told(serde_json::from_str(&body).ok()?, &tx).await?;
                        }
                        Message::Binary(message) => {
                            let (more, piece) = open_piece(&message)?;
                            let mut frame = match arriving.take() {
                                Some(frame) => frame,
                                None => Arriving::new(piece)?,
                            };
                            if !self.open.contains(&frame.share) {
                                // On its way when the link was closed or stopped.
                                frame.memory = None;
                                frame.bytes = Vec::new();
                            }
                            frame.add(piece, &self.place.memory)?;
                            if more {
                                arriving = Some(frame);
                            } else {
                                self.arrived(frame, &tx)?;
                            }
                        }
                        Message::Close(_) => return None,
                        Message::Ping(_) | Message::Pong(_) => {}
                    }
                }
            }
        }
    }

    async fn told(&mut self, message: FromHost, tx: &mpsc::UnboundedSender<ToHost>) -> Option<()> {
        match message {
            FromHost::Open { share, .. } if self.open.contains(&share) => {}
            FromHost::Open { share, token } => {
                self.opens += 1;
                if self.open.len() >= MAX_SHARES || self.opens > OPENS {
                    return None;
                }
                // A database that can't answer isn't a wrong token.
                let admitted = self.shared.admit_host(&self.account, share, &token).await;
                if admitted.ok()? {
                    self.open.insert(share);
                    self.shared.hub.open(share, self.connection, tx.clone());
                } else {
                    self.refusals += 1;
                    if self.refusals > REFUSALS {
                        return None;
                    }
                    let _ = tx.send(ToHost::Ended { share });
                }
            }
            FromHost::Close { share } => {
                self.open.remove(&share);
                self.shared.hub.close(share, self.connection);
            }
        }
        Some(())
    }

    fn arrived(&self, frame: Arriving, tx: &mpsc::UnboundedSender<ToHost>) -> Option<()> {
        let (op, share, size) = (frame.op, frame.share, frame.size);
        if !self.open.contains(&share) {
            return Some(());
        }
        let hub = &self.shared.hub;
        let within = hub.count(share, size);
        let frame = frame.finish();
        let header = match &frame {
            Some(frame) => Some(Header::decode(&frame.bytes)?),
            None => None,
        };
        match (op, frame) {
            _ if !within && op == Op::Live => {}
            (Op::Live, Some(frame)) => hub.accept(share, self.connection, frame),
            (Op::Live, None) => hub.missed(share, self.connection),
            (Op::Save, Some(frame)) if within => {
                if header?.kind != Kind::Snapshot {
                    return None;
                }
                let saving = hub.begin_save(share, self.connection);
                let (shared, tx) = (self.shared.clone(), tx.clone());
                tokio::spawn(async move {
                    let saved = match saving {
                        Some(saving) => shared.save(saving, &frame).await.is_ok(),
                        None => false,
                    };
                    let _ = tx.send(if saved {
                        ToHost::Saved { share }
                    } else {
                        ToHost::SaveFailed { share }
                    });
                });
            }
            (Op::Save, _) => {
                let _ = tx.send(ToHost::SaveFailed { share });
            }
        }
        Some(())
    }
}

fn place(hello: &Hello) -> Option<Place> {
    let have = hello.have.as_ref()?;
    let stream = u64::from_str_radix(&have.stream, 16).ok()?;
    Some((stream.to_be_bytes(), have.seq))
}

async fn serve_viewer(
    shared: Arc<SharedChats>,
    share: Uuid,
    headers: HeaderMap,
    greeting: OwnedSemaphorePermit,
    mut socket: WebSocket,
) {
    let hello = match timeout(HELLO, socket.recv()).await {
        Ok(Some(Ok(Message::Text(body)))) => serde_json::from_str::<Hello>(&body).ok(),
        _ => None,
    };
    let Some(hello) = hello else { return };
    let (mut sink, stream) = socket.split();
    let now = Instant::now();
    let refusal = match shared.admit_viewer(share, &hello, &headers).await {
        // Closing without a word makes the page try again.
        Err(_) => return,
        Ok(Err(refusal)) => refusal,
        Ok(Ok(admitted)) => match permit(&VIEWERS).ok().and_then(|place| {
            let left = admitted.expires_at - super::now();
            let pass = Pass {
                name: admitted.name,
                admitted: now,
                until: now + Duration::from_millis(left.max(0) as u64),
            };
            let viewer = shared.hub.watch(share, admitted.saved.clone(), pass)?;
            Some((place, viewer))
        }) {
            None => ToViewer::Busy,
            Some((_place, viewer)) => {
                drop(greeting);
                // The first copy may have been kept just before the viewer
                // was there to hear of it.
                if admitted.saved.is_none()
                    && let Ok(saved) = shared.saved(share).await
                {
                    viewer.found(saved);
                }
                let objects = shared.objects.clone();
                let watching = Watching::new(viewer, objects, admitted.account, place(&hello));
                serve_steps(watching, &mut sink, stream).await;
                let _ = timeout(HELLO, sink.close()).await;
                return;
            }
        },
    };
    let _ = send(&mut sink, text(&refusal)).await;
    let _ = timeout(HELLO, sink.close()).await;
}
/// Writes what [`Watching`] says, for as long as the viewer is there.
async fn serve_steps(
    mut watching: Watching,
    sink: &mut Sink,
    mut stream: SplitStream<WebSocket>,
) -> Option<()> {
    let mut ping = tokio::time::interval_at(Instant::now() + PING, PING);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut heard = Instant::now();
    // Nothing is read while a frame is written, so that time isn't silence.
    let mut writing = Duration::ZERO;
    let mut said = None;
    loop {
        let step = {
            // Kept across pings, so a slow read of the kept copy isn't restarted.
            let next = watching.next();
            tokio::pin!(next);
            loop {
                tokio::select! {
                    step = &mut next => break step?,
                    _ = ping.tick() => {
                        if heard.elapsed() > SILENCE + writing {
                            return None;
                        }
                        send(sink, Message::Ping(Bytes::new())).await?;
                        // Said again, as the page can't see pings.
                        if let Some(said) = &said {
                            send(sink, text(said)).await?;
                        }
                    }
                    message = stream.next() => {
                        heard = Instant::now();
                        writing = Duration::ZERO;
                        match message?.ok()? {
                            Message::Ping(_) | Message::Pong(_) => {}
                            // A viewer has nothing more to say.
                            _ => return None,
                        }
                    }
                }
            }
        };
        match step {
            Step::Say(state) => {
                send(sink, text(&state)).await?;
                said = Some(state);
            }
            Step::Frame(frame) => {
                let started = Instant::now();
                send_frame(sink, &frame, &watching).await?;
                writing += started.elapsed();
            }
            Step::Over(Over::Said(last)) => return send(sink, text(&last)).await,
            // Closing without a word makes the page come back.
            Step::Over(Over::Again) => return None,
        }
    }
}
