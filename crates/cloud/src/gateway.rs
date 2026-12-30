//! One leased transport supervisor per workspace. Payloads never become API history.
use crate::{error::ApiError, inference::relay::OpenRequests, runtime::RuntimeControl};
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{SinkExt, StreamExt};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use zuse_protocol::cloud_gateway::{
    Direction, Frame, InferenceRequest, LEGACY_PROTOCOL, Payload, supports_availability,
};

pub const MIGRATION: &str = include_str!("../migrations/0002_gateway_leases.sql");
const UNAVAILABLE: (u16, &str) = (4100, "workspace runtime unavailable");
const FENCED: (u16, &str) = (4101, "workspace generation changed");
const EXPIRED: (u16, &str) = (4102, "workspace authorization expired");
/// The lease ended because the computer paused or slept, not because its
/// generation changed. Clients reconnect as for any close; the distinct code
/// keeps a normal sleep from reading as a failure in their logs.
const PAUSED: (u16, &str) = (4103, "workspace paused");
const PRESSURE: (u16, &str) = (4104, "workspace gateway backpressure");
/// This API process is stopping (a deploy or restart). The standard "service
/// restart" code: peers reconnect at once and reach the process that
/// replaces this one, which can lease the workspace because this one gave its
/// lease up on the way out.
const RESTARTING: (u16, &str) = (1012, "service restarting");
/// How long a relayed frame may wait for room in its destination's queue.
/// While it waits the source socket is not read, so a large transcript
/// replay slows the runtime down instead of disconnecting the client
/// (2026-12-10: a full 128-frame queue closed the desktop every few seconds,
/// and each reconnect replayed again). Matches the socket write timeout: a
/// destination that drains nothing for this long is gone anyway.
const FORWARD_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Grant {
    pub workspace: String,
    pub generation: i64,
    pub epoch: i64,
    pub runtime: bool,
    pub protocol: String,
    pub actor: String,
    pub permission: String,
    pub expires_at: i64,
}
pub struct Hub {
    rooms: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Weak<Room>>>>>,
    bytes: Arc<Semaphore>,
    sockets: Arc<Semaphore>,
}
impl Default for Hub {
    fn default() -> Self {
        Self::with_capacity(256, 32 * 1024 * 1024).expect("valid default gateway capacity")
    }
}
impl Hub {
    /// Queued bytes are a global routing budget, not a bound on total process RSS.
    pub fn with_capacity(sockets: usize, queued_bytes: usize) -> Result<Self, ApiError> {
        if !(1..=16_384).contains(&sockets)
            || !(zuse_protocol::cloud_gateway::MAX_PAYLOAD + 1..=1024 * 1024 * 1024)
                .contains(&queued_bytes)
        {
            return Err(ApiError::bad_request("invalid_gateway_capacity"));
        }
        Ok(Self {
            rooms: Default::default(),
            bytes: Arc::new(Semaphore::new(queued_bytes)),
            sockets: Arc::new(Semaphore::new(sockets)),
        })
    }
}
struct Buffered {
    message: Message,
    _budget: OwnedSemaphorePermit,
}
struct Peer {
    grant: Grant,
    tx: mpsc::Sender<Buffered>,
    close: watch::Sender<Option<(u16, &'static str)>>,
    pending_until: Option<i64>,
    ready: bool,
    detached: bool,
}
struct State {
    peers: HashMap<String, Peer>,
    runtime: Option<String>,
    closed: bool,
    /// The close every peer was sent when the room closed, repeated as the
    /// final close so a later one never overwrites it.
    reason: Option<(u16, &'static str)>,
    /// Connections holding this room: attached, or between being given the
    /// room and attaching. The room is not empty while there is one.
    handles: usize,
}
struct Room {
    control: Option<Arc<RuntimeControl>>,
    activity: tokio::sync::Mutex<Option<Instant>>,
    /// This room tells its runtime "you have a command" (push_command_hints).
    command_hints: bool,
    workspace: String,
    token: String,
    fence: (i64, i64),
    lease_valid_until: Mutex<Instant>,
    state: Mutex<State>,
    bytes: Arc<Semaphore>,
    /// Set once the room's supervisor has given its database lease up.
    released: watch::Sender<bool>,
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
// Keep the database lease contract narrow so cancellation at an uncertain
// commit can be exercised without weakening gateway authentication.
#[async_trait::async_trait]
trait LeaseControl: Send + Sync + 'static {
    async fn gateway_lease(
        &self,
        workspace: &str,
        token: &str,
        fence: (i64, i64),
    ) -> Result<(), ApiError>;
    async fn release_gateway(&self, workspace: &str, token: &str);
    async fn revalidate_gateway_peer(&self, _grant: &Grant) -> Result<(), ApiError> {
        Ok(())
    }
    fn runtime_control(self: &Arc<Self>) -> Option<Arc<RuntimeControl>> {
        None
    }
    /// Mailbox changes committed in this process (and, where the database
    /// forwards them, in others). None: this control sends no command hints.
    fn mailbox_changes(&self) -> Option<tokio::sync::broadcast::Receiver<Arc<str>>> {
        None
    }
    async fn mailbox_revision(&self, _workspace: &str) -> Result<i64, ApiError> {
        Ok(0)
    }
}
#[async_trait::async_trait]
impl LeaseControl for RuntimeControl {
    async fn gateway_lease(
        &self,
        workspace: &str,
        token: &str,
        fence: (i64, i64),
    ) -> Result<(), ApiError> {
        RuntimeControl::gateway_lease(self, workspace, token, fence).await
    }
    async fn release_gateway(&self, workspace: &str, token: &str) {
        RuntimeControl::release_gateway(self, workspace, token).await
    }
    async fn revalidate_gateway_peer(&self, grant: &Grant) -> Result<(), ApiError> {
        RuntimeControl::revalidate_gateway_peer(self, grant).await
    }
    fn runtime_control(self: &Arc<Self>) -> Option<Arc<RuntimeControl>> {
        Some(self.clone())
    }
    fn mailbox_changes(&self) -> Option<tokio::sync::broadcast::Receiver<Arc<str>>> {
        Some(self.mailbox_changes.subscribe())
    }
    async fn mailbox_revision(&self, workspace: &str) -> Result<i64, ApiError> {
        RuntimeControl::mailbox_revision(self, workspace).await
    }
}

/// How often a room re-reads its mailbox revision when no change event
/// arrives. Commands committed by another process are seen within this.
const COMMAND_HINT_RECHECK: Duration = Duration::from_secs(10);
const COMMAND_HINT: &str = "runtime.command";

/// Tells the room's runtime "you have a command" whenever its mailbox
/// revision moves. The hint carries nothing: the runtime still leases.
async fn push_command_hints<C: LeaseControl>(
    room: Weak<Room>,
    control: Arc<C>,
    mut changes: tokio::sync::broadcast::Receiver<Arc<str>>,
) {
    use tokio::sync::broadcast::error::{RecvError, TryRecvError};
    let mut hinted: Option<i64> = None;
    let mut fallback = tokio::time::interval_at(
        tokio::time::Instant::now() + COMMAND_HINT_RECHECK,
        COMMAND_HINT_RECHECK,
    );
    fallback.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let mut matched = false;
        let workspace = room.upgrade().map(|r| r.workspace.clone());
        let Some(workspace) = workspace else { break };
        tokio::select! {
            change = changes.recv() => match change {
                Err(RecvError::Closed) => break,
                Err(RecvError::Lagged(_)) => matched = true,
                Ok(ws) => {
                    if ws.is_empty() || ws.as_ref() == workspace.as_str() {
                        matched = true;
                    }
                }
            },
            _ = fallback.tick() => {
                matched = true;
            }
        }
        // Drain any queued changes (bounded per iteration); one read covers every matching change so far.
        for _ in 0..256 {
            match changes.try_recv() {
                Ok(ws) => {
                    if ws.is_empty() || ws.as_ref() == workspace.as_str() {
                        matched = true;
                    }
                }
                Err(TryRecvError::Lagged(_)) => matched = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        if !matched {
            continue;
        }
        let Some(room) = room.upgrade() else { break };
        if lock(&room.state).closed {
            break;
        }
        if !room.has_command_runtime() {
            continue;
        }
        let revision = match tokio::time::timeout(
            Duration::from_secs(3),
            control.mailbox_revision(&room.workspace),
        )
        .await
        {
            Ok(Ok(revision)) => revision,
            _ => continue,
        };
        if hinted != Some(revision) && room.hint_command() {
            hinted = Some(revision);
        }
    }
}

impl Hub {
    /// Ask the runtime attached to this process's room for `workspace` to
    /// poll for an update now. Best effort: false when no runtime is attached
    /// here (it may be on another gateway process, or asleep); it then learns
    /// the urgency on its next poll. Callers must only nudge computers whose
    /// stored capabilities include the update capability: older runtimes treat
    /// an unknown control type as an error and reconnect.
    pub fn nudge_runtime_update(&self, workspace: &str) -> bool {
        let entry = lock(&self.rooms).get(workspace).cloned();
        let Some(room) =
            entry.and_then(|entry| entry.try_lock().ok().and_then(|slot| slot.upgrade()))
        else {
            return false;
        };
        let state = lock(&room.state);
        if state.closed {
            return false;
        }
        match state.runtime.as_ref().and_then(|id| state.peers.get(id)) {
            Some(runtime) => room.control(
                runtime,
                json!({"type": zuse_protocol::cloud_runtime_updates::POLL_NOW_METHOD}),
            ),
            None => false,
        }
    }
    /// Close every room this process holds and give up their leases, for a
    /// process that is stopping. Without it a deploy left each workspace
    /// leased to the stopped process for up to `GATEWAY_LEASE_MS`, and the
    /// new process refused every desktop and runtime with
    /// `workspace_gateway_owned_elsewhere` until it ran out (2026-12-16 on
    /// staging: 20 s of refusals after a 13 s restart, so every open cloud
    /// chat showed "Reconnecting" on every deploy). Returns once every room
    /// has released, or after `limit`.
    pub async fn shutdown(&self, limit: Duration) {
        let close = async {
            let entries: Vec<_> = lock(&self.rooms).values().cloned().collect();
            let mut released = Vec::new();
            for entry in entries {
                // A room still taking its lease finishes first, so it is
                // closed (and released) rather than missed.
                let Some(room) = entry.lock().await.upgrade() else {
                    continue;
                };
                released.push(room.released.subscribe());
                room.close_all(RESTARTING);
            }
            for mut released in released {
                let _ = released.wait_for(|done| *done).await;
            }
        };
        if tokio::time::timeout(limit, close).await.is_err() {
            tracing::warn!("Gateway rooms did not all release their leases before shutdown");
        }
    }
    pub fn permit(&self) -> Result<OwnedSemaphorePermit, ApiError> {
        self.sockets
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApiError::unavailable("workspace_gateway_capacity"))
    }
    pub async fn room(
        &self,
        control: Arc<RuntimeControl>,
        grant: &Grant,
    ) -> Result<Arc<SessionRoom>, ApiError> {
        self.room_with_control(control, grant).await
    }
    async fn room_with_control<C: LeaseControl>(
        &self,
        control: Arc<C>,
        grant: &Grant,
    ) -> Result<Arc<SessionRoom>, ApiError> {
        let entry = {
            let mut rooms = lock(&self.rooms);
            rooms.retain(|_, entry| {
                Arc::strong_count(entry) > 1
                    || entry.try_lock().is_ok_and(|room| room.strong_count() > 0)
            });
            rooms.entry(grant.workspace.clone()).or_default().clone()
        };
        let mut slot = entry.lock_owned().await;
        if let Some(room) = slot.upgrade() {
            if room.fence != (grant.generation, grant.epoch) {
                return Err(ApiError::conflict("workspace_gateway_reconnecting"));
            }
            return SessionRoom::join(room)
                .map(Arc::new)
                .ok_or_else(|| ApiError::conflict("workspace_gateway_reconnecting"));
        }
        let workspace = grant.workspace.clone();
        let fence = (grant.generation, grant.epoch);
        let bytes = self.bytes.clone();
        // A disconnected upgrade must not cancel a possibly committed lease.
        // The owned task finishes registration and starts its release owner;
        // an unused room is then reclaimed by the existing supervisor.
        tokio::spawn(async move {
            let token = uuid::Uuid::new_v4().to_string();
            let lease_requested_at = Instant::now();
            control
                .gateway_lease(&workspace, &token, fence)
                .await
                .map_err(|error| {
                    // An upgrade refusal keeps its established code.
                    if error.code == crate::runtime::GATEWAY_PAUSED {
                        ApiError::unauthorized("workspace_runtime_fenced")
                    } else {
                        error
                    }
                })?;
            let changes = control.mailbox_changes();
            let room = Arc::new(Room {
                control: control.runtime_control(),
                activity: tokio::sync::Mutex::new(None),
                command_hints: changes.is_some(),
                workspace,
                token,
                fence,
                lease_valid_until: Mutex::new(lease_requested_at + LEASE_CONFIRMED_FOR),
                bytes,
                state: Mutex::new(State {
                    peers: HashMap::new(),
                    runtime: None,
                    closed: false,
                    reason: None,
                    // The connection this room is being made for.
                    handles: 1,
                }),
                released: watch::channel(false).0,
            });
            *slot = Arc::downgrade(&room);
            if let Some(changes) = changes {
                tokio::spawn(push_command_hints(
                    Arc::downgrade(&room),
                    control.clone(),
                    changes,
                ));
            }
            let supervisor = room.clone();
            tokio::spawn(async move {
                // Local checks (empty room, expired peers) run every second;
                // the database renewal and peer revalidation every 5s.
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                tick.tick().await;
                let mut renewed_at = Instant::now();
                // The final close repeats the reason a break already sent, so
                // it cannot overwrite it before a peer has read it.
                let mut end = FENCED;
                loop {
                    tick.tick().await;
                    let room = &supervisor;
                    {
                        let mut state = lock(&room.state);
                        // A connection that was given the room and has not
                        // attached yet keeps it open: closing under it
                        // refused that connection as expired.
                        if state.peers.is_empty() && state.handles == 0 {
                            state.closed = true;
                            break;
                        }
                        // Closed from outside (this process is stopping):
                        // renew nothing more and give the lease up now.
                        if state.closed {
                            end = state.reason.unwrap_or(end);
                            break;
                        }
                    }
                    room.expire();
                    if renewed_at.elapsed() < LEASE_RENEW_EVERY {
                        continue;
                    }
                    renewed_at = Instant::now();
                    let peers: Vec<_> = {
                        lock(&room.state)
                            .peers
                            .iter()
                            .map(|(id, peer)| (id.clone(), peer.grant.clone()))
                            .collect()
                    };
                    let checks = futures::stream::iter(peers.into_iter().map(|(id, grant)| {
                        let control = control.clone();
                        async move { (id, control.revalidate_gateway_peer(&grant).await) }
                    }))
                    .buffer_unordered(16)
                    .collect::<Vec<_>>();
                    match tokio::time::timeout(Duration::from_secs(3), checks).await {
                        Ok(results) => {
                            for (id, result) in results {
                                if result.is_err() {
                                    if let Some(peer) = lock(&room.state).peers.get(&id) {
                                        let _ = peer.close.send(Some(EXPIRED));
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            end = EXPIRED;
                            room.close_all(end);
                            break;
                        }
                    }
                    let requested_at = Instant::now();
                    let lease = tokio::time::timeout(
                        Duration::from_secs(3),
                        control.gateway_lease(&room.workspace, &room.token, room.fence),
                    )
                    .await;
                    match lease {
                        Ok(Ok(())) => {
                            *lock(&room.lease_valid_until) = requested_at + LEASE_CONFIRMED_FOR;
                        }
                        failure => {
                            let transient = match &failure {
                                Err(_) => true,
                                Ok(Err(error)) => error.code == "cloud_database_unavailable",
                                _ => false,
                            };
                            if !retain_lease(
                                transient,
                                *lock(&room.lease_valid_until),
                                Instant::now(),
                            ) {
                                end = lease_end_close(&failure);
                                room.close_all(end);
                                break;
                            }
                            // Never extend a lease on an ambiguous database response. Forwarding
                            // also checks this deadline, independently of the renewal task.
                            tracing::warn!(
                                "Gateway lease renewal deferred within confirmed validity"
                            );
                        }
                    }
                }
                supervisor.close_all(end);
                control
                    .release_gateway(&supervisor.workspace, &supervisor.token)
                    .await;
                supervisor.released.send_replace(true);
            });
            Ok(Arc::new(SessionRoom(room)))
        })
        .await
        .map_err(|_| ApiError::unavailable("workspace_gateway_setup_failed"))?
    }
}
/// How often a room renews its gateway lease and revalidates its peers. Each
/// renewal locks the workspace row, so it stays well below the lease length.
const LEASE_RENEW_EVERY: Duration = Duration::from_secs(5);
/// How long a successful renewal is trusted locally. It ends before the
/// database lease (`GATEWAY_LEASE_MS`) so another process can never forward
/// for the same workspace at the same time.
const LEASE_CONFIRMED_FOR: Duration = Duration::from_secs(20);

/// The close sent when lease renewal ends a room: paused for a computer that
/// paused or slept, otherwise a generation change.
fn lease_end_close<T>(failure: &Result<Result<(), ApiError>, T>) -> (u16, &'static str) {
    match failure {
        Ok(Err(error)) if error.code == crate::runtime::GATEWAY_PAUSED => PAUSED,
        _ => FENCED,
    }
}

/// What the gateway does with a peer on each keepalive tick.
#[derive(Debug, PartialEq, Eq)]
enum Keepalive {
    /// Send a ping: an idle peer (no running message) is kept alive by it.
    Ping,
    /// Nothing heard for the silence limit: the socket is half-open.
    Drop,
}
/// A peer is dropped only after `SILENCE_LIMIT` without any frame (pongs
/// count); otherwise it is pinged, however long it has been idle.
fn keepalive(since_received: Duration) -> Keepalive {
    if since_received >= zuse_protocol::cloud_gateway::SILENCE_LIMIT {
        Keepalive::Drop
    } else {
        Keepalive::Ping
    }
}
fn retain_lease(transient: bool, confirmed_until: Instant, now: Instant) -> bool {
    transient && now < confirmed_until
}

#[cfg(test)]
mod capacity_tests {
    use super::*;

    /// Every frame must decode on its own. A poorly compressible frame (a
    /// chat with images) used to leave its tail for the next frame, and the
    /// desktop dropped the channel on it.
    #[test]
    fn each_gateway_frame_is_complete_even_for_large_image_like_payloads() {
        let mut enc = DeflateStreamEncoder::new();
        let mut dec = DeflateStreamDecoder::new(zuse_protocol::cloud_gateway::MAX_FRAME + 1);
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut seed = 7u64;
        for size in [559usize, 283, 150_678, 722, 400_000, 1895, 90_000] {
            let mut text = String::new();
            while text.len() < size / 2 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                text.push_str(&format!(
                    r#"{{"id":"msg_{seed:x}","text":"step {} of the plan","ts":{}}},"#,
                    seed % 97,
                    seed % 100_000
                ));
            }
            while text.len() < size {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                text.push(alphabet[(seed % 64) as usize] as char);
            }
            let Message::Binary(frame) =
                encode_compressed_ws_message(&mut enc, Message::Text(text.clone().into())).unwrap()
            else {
                panic!("a large frame is compressed");
            };
            assert!(
                matches!(decode_compressed_ws_bytes(&mut dec, &frame).unwrap(), Some(Payload::Text(t)) if t == text),
                "frame of {size} bytes"
            );
        }
    }

    #[test]
    fn transient_failure_cannot_extend_ownership_or_mask_fencing() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(9);
        assert!(retain_lease(true, deadline, now));
        assert!(!retain_lease(false, deadline, now));
        assert!(!retain_lease(true, deadline, deadline));
        assert!(!retain_lease(
            true,
            deadline,
            deadline + Duration::from_millis(1)
        ));
    }

    #[test]
    fn a_paused_computer_closes_as_paused_not_as_a_generation_change() {
        let paused: Result<Result<(), ApiError>, ()> =
            Ok(Err(ApiError::unauthorized(crate::runtime::GATEWAY_PAUSED)));
        assert_eq!(lease_end_close(&paused), PAUSED);
        let fenced: Result<Result<(), ApiError>, ()> =
            Ok(Err(ApiError::unauthorized("workspace_runtime_fenced")));
        assert_eq!(lease_end_close(&fenced), FENCED);
        assert_eq!(lease_end_close::<()>(&Err(())), FENCED);
    }

    #[test]
    fn gateway_deflate_codec_preserves_text_and_binary_and_rejects_oversize() {
        let mut enc = DeflateStreamEncoder::new();
        let mut dec = DeflateStreamDecoder::new(zuse_protocol::cloud_gateway::MAX_FRAME + 1);

        // Small frame stays uncompressed on `encode_compressed_ws_message`.
        let small = Message::Text(r#"{"_zuseGateway":"availability","state":"available"}"#.into());
        assert!(matches!(
            encode_compressed_ws_message(&mut enc, small).unwrap(),
            Message::Text(_)
        ));

        // Large Text RPC reply compresses with KIND_TEXT = 0.
        let large_text = json!({
            "id": 7,
            "ok": {
                "entries": (0..20).map(|i| json!({"id": i, "text": "Repeated streaming gateway RPC delta payload"})).collect::<Vec<_>>()
            }
        })
        .to_string();
        let raw_text_len = large_text.len();
        let Message::Binary(comp_text) =
            encode_compressed_ws_message(&mut enc, Message::Text(large_text.clone().into()))
                .unwrap()
        else {
            panic!("expected compressed binary frame");
        };
        assert!(comp_text.len() < raw_text_len / 2);
        assert_eq!(
            decode_compressed_ws_bytes(&mut dec, &comp_text).unwrap(),
            Some(Payload::Text(large_text))
        );

        // Large Binary ZUSE frame compresses with KIND_BINARY = 1.
        let zuse_frame = Frame {
            direction: Direction::Runtime,
            connection_id: "conn-1".into(),
            payload: Payload::Text("Repeated gateway ZUSE runtime frame ".repeat(20)),
        }
        .encode()
        .unwrap();
        let raw_bin_len = zuse_frame.len();
        let Message::Binary(comp_bin) =
            encode_compressed_ws_message(&mut enc, Message::Binary(zuse_frame.clone().into()))
                .unwrap()
        else {
            panic!("expected compressed binary frame");
        };
        assert!(comp_bin.len() < raw_bin_len / 2);
        assert_eq!(
            decode_compressed_ws_bytes(&mut dec, &comp_bin).unwrap(),
            Some(Payload::Binary(zuse_frame))
        );

        // Raw ZUSE frame passes through untouched (`Ok(None)`).
        let raw_zuse = Frame {
            direction: Direction::Client,
            connection_id: "c1".into(),
            payload: Payload::Text("hi".into()),
        }
        .encode()
        .unwrap();
        assert_eq!(
            decode_compressed_ws_bytes(&mut dec, &raw_zuse).unwrap(),
            None
        );

        // Lying header exceeding MAX_FRAME is rejected cleanly.
        let mut bomb_dec = DeflateStreamDecoder::new(zuse_protocol::cloud_gateway::MAX_FRAME + 1);
        let mut bad = comp_bin.to_vec();
        bad[2..6]
            .copy_from_slice(&((zuse_protocol::cloud_gateway::MAX_FRAME as u32) + 2).to_le_bytes());
        assert!(decode_compressed_ws_bytes(&mut bomb_dec, &bad).is_err());
    }
}
// Public wrapper prevents access to routing state outside the socket owner.
pub struct SessionRoom(Arc<Room>);
impl Drop for SessionRoom {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.handles = state.handles.saturating_sub(1);
    }
}
impl SessionRoom {
    /// One more connection for an open room; `None` once it has closed.
    fn join(room: Arc<Room>) -> Option<Self> {
        {
            let mut state = lock(&room.state);
            if state.closed {
                return None;
            }
            state.handles += 1;
        }
        Some(Self(room))
    }
    /// `requests` are the inference requests of this connection.
    async fn forward_received(&self, id: &str, payload: Payload, requests: &OpenRequests) {
        if let Payload::Text(text) = &payload {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
                if value["type"] == zuse_protocol::cloud_gateway::INFERENCE_CANCEL {
                    if let Some(request) = value["id"].as_str() {
                        requests.cancel(request);
                    }
                    return;
                }
                if value["type"] == zuse_protocol::cloud_gateway::INFERENCE_REQUEST {
                    let runtime = {
                        let state = lock(&self.0.state);
                        state
                            .peers
                            .get(id)
                            .filter(|p| {
                                p.grant.runtime
                                    && !p.detached
                                    && state.runtime.as_deref() == Some(id)
                                    && !state.closed
                                    && *lock(&self.0.lease_valid_until) > Instant::now()
                            })
                            .map(|p| (p.grant.clone(), p.tx.clone()))
                    };
                    if let (Some((grant, sender)), Some(control)) =
                        (runtime, self.0.control.clone())
                    {
                        if text.len() <= crate::inference::BODY_LIMIT {
                            if let Ok(request) =
                                serde_json::from_value::<InferenceRequest>(value["request"].clone())
                            {
                                let bytes = self.0.bytes.clone();
                                // On the list before anything else is read
                                // from this connection, so a cancel finds it.
                                let open = requests.open(&request.id);
                                tokio::spawn(async move {
                                    crate::inference::relay::serve(control, grant, request, open, move |reply| {
                                        let sender = sender.clone();
                                        let bytes = bytes.clone();
                                        async move {
                                            let text = json!({"type":zuse_protocol::cloud_gateway::INFERENCE_REPLY,"reply":reply}).to_string();
                                            let Ok(budget) = bytes.acquire_many_owned(text.len() as u32).await else {return false};
                                            // A busy socket slows the reply (backpressure); only a
                                            // closed or long-stuck one ends it.
                                            matches!(tokio::time::timeout(crate::inference::CONSUMER_IDLE, sender.send(Buffered {message:Message::Text(text.into()), _budget:budget})).await, Ok(Ok(())))
                                        }
                                    }).await;
                                });
                            }
                        }
                    }
                    return;
                }
            }
        }
        let grant = {
            let state = lock(&self.0.state);
            state
                .peers
                .get(id)
                .filter(|peer| {
                    !state.closed
                        && state.runtime.is_some()
                        && peer.ready
                        && !peer.detached
                        && !peer.grant.runtime
                        && peer.grant.permission == "edit"
                        && peer.grant.protocol == zuse_protocol::cloud_gateway::RUST_PROTOCOL
                })
                .map(|peer| peer.grant.clone())
        };
        // Runtime output and passive transports remain opaque. Only a client
        // editing this Rust task has request method metadata inspected.
        if let (Some(grant), Some(control)) = (grant, &self.0.control) {
            if crate::runtime::activity::meaningful_rpc(&payload) {
                // Serialize the first write after quiet so concurrent clients
                // cannot forward around an uncommitted inactivity update.
                let mut last = self.0.activity.lock().await;
                if last.is_none_or(|at| {
                    at.elapsed()
                        >= Duration::from_millis(crate::runtime::activity::COALESCE_MS as u64)
                }) {
                    let recorded = tokio::time::timeout(
                        Duration::from_secs(2),
                        control.record_gateway_activity(&grant, now()),
                    )
                    .await;
                    match recorded {
                        Ok(Ok(true)) => *last = Some(Instant::now()),
                        // Viewers, other protocols and machines that are not
                        // ready carry no idle deadline. Forward unchanged.
                        Ok(Ok(false)) => {}
                        _ => {
                            // The request was never forwarded. Close rather than
                            // silently discard it; mutation retry policy stays at
                            // the existing client layer, never blind server replay.
                            if let Some(peer) = lock(&self.0.state).peers.get(id) {
                                let _ = peer.close.send(Some(UNAVAILABLE));
                            }
                            return;
                        }
                    }
                }
            }
        }
        self.0.forward(id, payload).await;
    }

    pub async fn serve(
        self: Arc<Self>,
        grant: Grant,
        socket: WebSocket,
        permit: OwnedSemaphorePermit,
    ) {
        self.serve_with_compression(grant, socket, permit, false)
            .await;
    }

    pub async fn serve_with_compression(
        self: Arc<Self>,
        grant: Grant,
        socket: WebSocket,
        _permit: OwnedSemaphorePermit,
        compressed: bool,
    ) {
        let id = uuid::Uuid::new_v4().to_string();
        let runtime_peer = grant.runtime;
        // Initial chat/files/Git subscriptions arrive together; bytes remain globally bounded.
        let (tx, mut rx) = mpsc::channel(128);
        let (close, mut closed) = watch::channel(None);
        self.0.attach(
            id.clone(),
            Peer {
                grant,
                tx,
                close,
                pending_until: None,
                ready: false,
                detached: false,
            },
        );
        let _connection = ConnectionGuard {
            room: self.0.clone(),
            id: id.clone(),
        };
        let (mut sink, mut source) = socket.split();
        let (controls, mut control_rx) = mpsc::channel(8);
        let mut writer_closed = closed.clone();
        let workspace = self.0.workspace.clone();
        let role = if runtime_peer { "runtime" } else { "client" };
        let mut writer = SocketWriter(tokio::spawn(async move {
            let mut encoder = compressed.then(DeflateStreamEncoder::new);
            loop {
                let message = tokio::select! {
                    biased;
                    changed = writer_closed.changed() => {
                        if changed.is_ok() {
                            let value = *writer_closed.borrow();
                            if let Some((code, reason)) = value {
                                // Stable code and fixed reason only; never a grant.
                                tracing::info!(workspace = %workspace, role, code, reason, "Gateway closed socket");
                                let _ = tokio::time::timeout(Duration::from_secs(1), sink.send(
                                    Message::Close(Some(CloseFrame { code, reason: reason.into() }))
                                )).await;
                            }
                        }
                        return;
                    }
                    control = control_rx.recv() => {
                        let Some(control) = control else { return; };
                        control
                    }
                    out = rx.recv() => {
                        let Some(out) = out else { return; };
                        let message = match &mut encoder {
                            Some(enc) => match encode_compressed_ws_message(enc, out.message) {
                                Ok(message) => message,
                                Err(()) => return,
                            },
                            None => out.message,
                        };
                        // Keep the byte-budget permit alive until the write completes.
                        if !matches!(tokio::time::timeout(Duration::from_secs(10), sink.send(message)).await, Ok(Ok(()))) {
                            tracing::info!(workspace = %workspace, role, reason = "write_timeout_or_error", "Gateway socket closed");
                            return;
                        }
                        continue;
                    }
                };
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(2), sink.send(message)).await,
                    Ok(Ok(()))
                ) {
                    tracing::info!(
                        workspace = %workspace,
                        role,
                        reason = "control_write_timeout_or_error",
                        "Gateway socket closed"
                    );
                    return;
                }
            }
        }));
        let mut heartbeat = tokio::time::interval(zuse_protocol::cloud_gateway::PING_EVERY);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        heartbeat.tick().await;
        let mut last_received = Instant::now();
        let requests = OpenRequests::default();
        let mut decoder = compressed
            .then(|| DeflateStreamDecoder::new(zuse_protocol::cloud_gateway::MAX_FRAME + 1));
        loop {
            tokio::select! {
                _ = &mut writer.0 => break,
                changed = closed.changed() => { if changed.is_err() { break; } },
                _ = heartbeat.tick() => {
                    if keepalive(last_received.elapsed()) == Keepalive::Drop {
                        tracing::info!(workspace = %self.0.workspace, role, reason = "heartbeat_timeout", "Gateway socket closed");
                        break;
                    }
                    if controls.try_send(Message::Ping(Vec::new().into())).is_err() { break; }
                }
                incoming = source.next() => {
                    last_received = Instant::now();
                    match incoming {
                        Some(Ok(Message::Text(text))) => self.forward_received(&id, Payload::Text(text.to_string()), &requests).await,
                        Some(Ok(Message::Binary(bytes))) => {
                            let payload = if let Some(dec) = &mut decoder {
                                match decode_compressed_ws_bytes(dec, &bytes) {
                                    Ok(Some(payload)) => payload,
                                    Ok(None) => Payload::Binary(bytes.to_vec()),
                                    Err(()) => {
                                        tracing::info!(workspace = %self.0.workspace, role, reason = "invalid_compressed_frame", "Gateway socket closed");
                                        break;
                                    }
                                }
                            } else {
                                Payload::Binary(bytes.to_vec())
                            };
                            self.forward_received(&id, payload, &requests).await;
                        }
                        // Axum/tungstenite automatically queues the matching Pong.
                        // Sending another from the independent writer duplicates it.
                        Some(Ok(Message::Ping(_))) => {},
                        Some(Ok(Message::Pong(_))) => {},
                        Some(Ok(Message::Close(frame))) => {
                            // The peer's close code only; its reason text is the peer's.
                            let code = frame.map(|frame| u16::from(frame.code));
                            tracing::info!(workspace = %self.0.workspace, role, reason = "peer_closed", code = ?code, "Gateway socket closed");
                            break;
                        }
                        _ => {
                            tracing::info!(workspace = %self.0.workspace, role, reason = "read_error_or_eof", "Gateway socket closed");
                            break;
                        }
                    }
                }
            }
        }
    }
}
// Canceling a request must retire its writer rather than detach a socket task.
struct SocketWriter(tokio::task::JoinHandle<()>);
impl Drop for SocketWriter {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct ConnectionGuard {
    room: Arc<Room>,
    id: String,
}
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.room.detach(&self.id);
    }
}
impl Room {
    fn send(&self, peer: &Peer, message: Message) -> bool {
        let size = match &message {
            Message::Text(s) => s.len(),
            Message::Binary(b) => b.len(),
            _ => 0,
        };
        let permit = self.bytes.clone().try_acquire_many_owned((size + 1) as u32);
        let ok = match permit {
            Ok(budget) => peer
                .tx
                .try_send(Buffered {
                    message,
                    _budget: budget,
                })
                .is_ok(),
            Err(_) => false,
        };
        if !ok {
            tracing::info!(
                workspace = %self.workspace,
                code = PRESSURE.0,
                runtime = peer.grant.runtime,
                "Gateway control queue full"
            );
            let _ = peer.close.send(Some(PRESSURE));
        }
        ok
    }
    fn control(&self, peer: &Peer, value: serde_json::Value) -> bool {
        self.send(peer, Message::Text(value.to_string().into()))
    }
    /// Every Rust runtime understands command hints; older protocols do not.
    fn takes_command_hints(peer: &Peer) -> bool {
        peer.grant.protocol == zuse_protocol::cloud_gateway::RUST_PROTOCOL
    }
    fn has_command_runtime(&self) -> bool {
        let state = lock(&self.state);
        state
            .runtime
            .as_ref()
            .and_then(|id| state.peers.get(id))
            .is_some_and(Self::takes_command_hints)
    }
    fn hint_command(&self) -> bool {
        let state = lock(&self.state);
        if state.closed {
            return false;
        }
        match state.runtime.as_ref().and_then(|id| state.peers.get(id)) {
            Some(runtime) if Self::takes_command_hints(runtime) => {
                self.control(runtime, json!({"type": COMMAND_HINT}))
            }
            _ => false,
        }
    }
    fn pending(&self, peer: &mut Peer) {
        if !supports_availability(&peer.grant.protocol) {
            let _ = peer.close.send(Some(UNAVAILABLE));
            return;
        }
        peer.pending_until = Some(peer.pending_until.unwrap_or_else(|| now() + 30000));
        self.control(
            peer,
            json!({"_zuseGateway":"availability","state":"pending"}),
        );
    }
    fn open(&self, runtime: &Peer, id: &str, client: &mut Peer) {
        if client.detached {
            return;
        }
        if supports_availability(&client.grant.protocol) && client.ready {
            self.control(
                client,
                json!({"_zuseGateway":"availability","state":"available","reset":true}),
            );
            client.detached = true;
            client.pending_until = None;
            return;
        }
        let opened=self.control(runtime,json!({"type":"client.open","connectionId":id,"actorId":client.grant.actor,"permission":client.grant.permission}));
        if opened {
            if supports_availability(&client.grant.protocol) {
                self.control(
                    client,
                    json!({"_zuseGateway":"availability","state":"available","reset":false}),
                );
            }
            client.ready = true;
            client.pending_until = None;
        } else {
            let _ = client.close.send(Some(PRESSURE));
        }
    }
    fn attach(&self, id: String, mut peer: Peer) {
        let mut state = lock(&self.state);
        if state.closed
            || *lock(&self.lease_valid_until) <= Instant::now()
            || peer.grant.expires_at <= now()
        {
            let _ = peer.close.send(Some(EXPIRED));
            return;
        }
        if state.peers.len() >= 65 {
            let _ = peer.close.send(Some(PRESSURE));
            return;
        }
        if peer.grant.runtime {
            if let Some(old) = state.runtime.take().and_then(|id| state.peers.remove(&id)) {
                let _ = old.close.send(Some((4001, "runtime replaced")));
            }
            for (client_id, client) in &mut state.peers {
                if !client.grant.runtime {
                    if !supports_availability(&client.grant.protocol) && client.ready {
                        let _ = client.close.send(Some(UNAVAILABLE));
                    } else {
                        self.open(&peer, client_id, client);
                    }
                }
            }
            state.runtime = Some(id.clone());
            // The first hint tells the runtime this gateway pushes commands,
            // and makes it lease anything that waited for it.
            if self.command_hints && Self::takes_command_hints(&peer) {
                self.control(&peer, json!({"type": COMMAND_HINT}));
            }
        } else if let Some(runtime) = state.runtime.as_ref().and_then(|id| state.peers.get(id)) {
            self.open(runtime, &id, &mut peer);
        } else {
            self.pending(&mut peer);
        }
        state.peers.insert(id, peer);
    }
    /// Relays one application frame from peer `id` to its destination,
    /// waiting (up to [`FORWARD_WAIT`]) for room in the destination's queue
    /// and in the byte budget instead of dropping the destination. The caller
    /// is the source socket's read loop, so waiting here is flow control
    /// toward that socket. Control messages keep their immediate `send`.
    async fn forward(&self, id: &str, payload: Payload) {
        let Some((to, tx, message)) = self.route(id, payload) else {
            return;
        };
        let size = match &message {
            Message::Text(s) => s.len(),
            Message::Binary(b) => b.len(),
            _ => 0,
        };
        let reserved = tokio::time::timeout(FORWARD_WAIT, async {
            let budget = self
                .bytes
                .clone()
                .acquire_many_owned((size + 1) as u32)
                .await
                .ok()?;
            let slot = tx.reserve().await.ok()?;
            Some((budget, slot))
        })
        .await;
        let state = lock(&self.state);
        // Re-check the route under the lock so a frame never lands after
        // the destination detached or another runtime took over.
        let still_routed = !state.closed
            && state.peers.get(&to).is_some_and(|p| !p.detached)
            && state
                .peers
                .get(id)
                .is_some_and(|p| !p.grant.runtime || state.runtime.as_deref() == Some(id));
        match reserved {
            Ok(Some((budget, slot))) if still_routed => slot.send(Buffered {
                message,
                _budget: budget,
            }),
            // Destination gone (its writer ended) or route changed.
            Ok(_) => {}
            Err(_) => {
                if let Some(peer) = state.peers.get(&to) {
                    tracing::info!(
                        workspace = %self.workspace,
                        code = PRESSURE.0,
                        runtime = peer.grant.runtime,
                        "Gateway destination did not drain in time"
                    );
                    let _ = peer.close.send(Some(PRESSURE));
                }
            }
        }
    }
    /// Where a frame from `id` goes: destination id, its queue, and the
    /// message; or `None` when it is not routable.
    fn route(
        &self,
        id: &str,
        payload: Payload,
    ) -> Option<(String, mpsc::Sender<Buffered>, Message)> {
        let state = lock(&self.state);
        if state.closed || *lock(&self.lease_valid_until) <= Instant::now() {
            return None;
        }
        let peer = state.peers.get(id)?;
        if peer.detached {
            return None;
        }
        if peer.grant.runtime {
            if state.runtime.as_deref() != Some(id) {
                return None;
            }
            // Only runtime-directed binary frames are routable upward. Runtime text
            // cannot inject control messages or impersonate client routing authority.
            let frame = if peer.grant.protocol == LEGACY_PROTOCOL {
                decode_legacy(payload)
            } else {
                match payload {
                    Payload::Binary(bytes) => Frame::decode(&bytes),
                    _ => None,
                }
            }?;
            if frame.direction != Direction::Runtime {
                return None;
            }
            let client = state
                .peers
                .get(&frame.connection_id)
                .filter(|p| !p.grant.runtime && !p.detached)?;
            let message = match frame.payload {
                Payload::Text(s) => Message::Text(s.into()),
                Payload::Binary(b) => Message::Binary(b.into()),
            };
            Some((frame.connection_id, client.tx.clone(), message))
        } else {
            // Pending transports hold no application frames. The client retries its
            // connection after availability; mutations are never buffered or replayed.
            let runtime_id = state.runtime.as_ref()?;
            let runtime = state.peers.get(runtime_id)?;
            let frame = Frame {
                direction: Direction::Client,
                connection_id: id.into(),
                payload,
            };
            let encoded = if runtime.grant.protocol == LEGACY_PROTOCOL {
                encode_legacy(&frame)
            } else {
                frame.encode().map(|b| Message::Binary(b.into()))
            };
            match encoded {
                Some(message) => Some((runtime_id.clone(), runtime.tx.clone(), message)),
                None => {
                    let _ = peer.close.send(Some(PRESSURE));
                    None
                }
            }
        }
    }
    fn detach(&self, id: &str) {
        let mut state = lock(&self.state);
        let Some(peer) = state.peers.remove(id) else {
            return;
        };
        if state.closed {
            return;
        }
        if peer.grant.runtime && state.runtime.as_deref() == Some(id) {
            state.runtime = None;
            for client in state.peers.values_mut() {
                if !client.grant.runtime {
                    self.pending(client);
                }
            }
        } else if !peer.grant.runtime
            && !peer.detached
            && let Some(runtime) = state.runtime.as_ref().and_then(|id| state.peers.get(id))
        {
            self.control(runtime, json!({"type":"client.close","connectionId":id}));
        }
    }
    fn expire(&self) {
        let state = lock(&self.state);
        for peer in state.peers.values() {
            if peer.pending_until.is_some_and(|at| at <= now()) {
                let _ = peer.close.send(Some(UNAVAILABLE));
            }
        }
    }
    fn close_all(&self, reason: (u16, &'static str)) {
        let mut state = lock(&self.state);
        state.closed = true;
        let reason = *state.reason.get_or_insert(reason);
        for peer in state.peers.values() {
            let _ = peer.close.send(Some(reason));
        }
    }
}

fn encode_legacy(frame: &Frame) -> Option<Message> {
    if frame.connection_id.is_empty() || frame.connection_id.len() > 512 {
        return None;
    }
    let (encoding, payload) = match &frame.payload {
        Payload::Text(s) if s.len() <= zuse_protocol::cloud_gateway::MAX_PAYLOAD => {
            ("text", s.clone())
        }
        Payload::Binary(b) if b.len() <= zuse_protocol::cloud_gateway::MAX_PAYLOAD => {
            ("base64", STANDARD.encode(b))
        }
        _ => return None,
    };
    Some(Message::Text(json!({"type":"client.frame","connectionId":frame.connection_id,"encoding":encoding,"payload":payload}).to_string().into()))
}
fn decode_legacy(payload: Payload) -> Option<Frame> {
    let Payload::Text(text) = payload else {
        return None;
    };
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    if value["type"] != "runtime.frame" {
        return None;
    }
    let connection = value["connectionId"].as_str()?;
    if connection.is_empty() || connection.len() > 512 {
        return None;
    }
    let payload = value["payload"].as_str()?;
    let payload = match value["encoding"].as_str()? {
        "text" if payload.len() <= zuse_protocol::cloud_gateway::MAX_PAYLOAD => {
            Payload::Text(payload.into())
        }
        "base64" => {
            let bytes = STANDARD.decode(payload).ok()?;
            if bytes.len() > zuse_protocol::cloud_gateway::MAX_PAYLOAD {
                return None;
            }
            Payload::Binary(bytes)
        }
        _ => return None,
    };
    Some(Frame {
        direction: Direction::Runtime,
        connection_id: connection.into(),
        payload,
    })
}

const MIN_COMPRESS_BYTES: usize = 256;
const KIND_TEXT: u8 = 0;
const KIND_BINARY: u8 = 1;

struct DeflateStreamEncoder {
    compress: flate2::Compress,
}

impl DeflateStreamEncoder {
    fn new() -> Self {
        Self {
            compress: flate2::Compress::new(flate2::Compression::new(3), true),
        }
    }

    /// One frame: `ZD`, the uncompressed length, then everything the
    /// compressor emits up to a completed sync flush. zlib finishes a sync
    /// flush only when a call takes all input and leaves output space unused.
    /// The streaming writer stopped earlier on poorly compressible frames
    /// (images), so a frame's tail arrived in the next frame and the
    /// receiver rejected it.
    fn encode(&mut self, data: &[u8]) -> Result<Vec<u8>, ()> {
        let length = u32::try_from(data.len()).map_err(|_| ())?;
        let mut bytes = Vec::with_capacity(6 + data.len() / 2 + 1024);
        bytes.extend_from_slice(b"ZD");
        bytes.extend_from_slice(&length.to_le_bytes());
        let mut input = data;
        loop {
            if bytes.capacity() - bytes.len() < 1024 {
                bytes.reserve(bytes.len().max(64 * 1024));
            }
            let before = self.compress.total_in();
            self.compress
                .compress_vec(input, &mut bytes, flate2::FlushCompress::Sync)
                .map_err(|_| ())?;
            let taken = usize::try_from(self.compress.total_in() - before).map_err(|_| ())?;
            input = input.get(taken..).ok_or(())?;
            if input.is_empty() && bytes.len() < bytes.capacity() {
                return Ok(bytes);
            }
        }
    }
}

struct DeflateStreamDecoder {
    decompress: flate2::Decompress,
    max_bytes: usize,
}

impl DeflateStreamDecoder {
    fn new(max_bytes: usize) -> Self {
        Self {
            decompress: flate2::Decompress::new(true),
            max_bytes,
        }
    }

    fn decode(&mut self, frame: &[u8]) -> Result<Vec<u8>, ()> {
        if frame.len() < 6 || &frame[..2] != b"ZD" {
            return Err(());
        }
        let expected_len = u32::from_le_bytes([frame[2], frame[3], frame[4], frame[5]]) as usize;
        if expected_len > self.max_bytes {
            return Err(());
        }
        let compressed = &frame[6..];
        let mut out = vec![0u8; expected_len];
        let start_in = self.decompress.total_in();
        let start_out = self.decompress.total_out();
        let mut consumed = 0usize;
        let mut written = 0usize;
        let mut overflow_probe = [0u8; 1];

        loop {
            let in_slice = &compressed[consumed..];
            let prev_in = self.decompress.total_in();
            let prev_out = self.decompress.total_out();
            let status = if written < expected_len {
                self.decompress
                    .decompress(in_slice, &mut out[written..], flate2::FlushDecompress::Sync)
                    .map_err(|_| ())?
            } else {
                self.decompress
                    .decompress(in_slice, &mut overflow_probe, flate2::FlushDecompress::Sync)
                    .map_err(|_| ())?
            };
            let delta_in = (self.decompress.total_in() - prev_in) as usize;
            let delta_out = (self.decompress.total_out() - prev_out) as usize;
            if written == expected_len && delta_out > 0 {
                return Err(());
            }
            consumed += delta_in;
            written += delta_out;
            if consumed == compressed.len() && delta_out == 0 {
                break;
            }
            if delta_in == 0 && delta_out == 0 {
                return Err(());
            }
            if status == flate2::Status::StreamEnd && consumed < compressed.len() {
                return Err(());
            }
        }

        if written != expected_len
            || consumed != compressed.len()
            || (self.decompress.total_out() - start_out) as usize != expected_len
            || (self.decompress.total_in() - start_in) as usize != compressed.len()
        {
            return Err(());
        }
        Ok(out)
    }
}

fn encode_compressed_ws_message(
    encoder: &mut DeflateStreamEncoder,
    message: Message,
) -> Result<Message, ()> {
    let (kind, payload): (u8, &[u8]) = match &message {
        Message::Text(text) if text.len() >= MIN_COMPRESS_BYTES => (KIND_TEXT, text.as_bytes()),
        // Raw binary tunnel frames (e.g. Poof H.264/video) bypass deflate so
        // the gateway does not waste CPU re-compressing video payloads.
        Message::Binary(bytes)
            if bytes.starts_with(zuse_protocol::cloud_gateway::BINARY_TUNNEL_MAGIC) =>
        {
            return Ok(message);
        }
        Message::Binary(bytes) if bytes.len() >= MIN_COMPRESS_BYTES => {
            (KIND_BINARY, bytes.as_ref())
        }
        _ => return Ok(message),
    };
    let mut framed = Vec::with_capacity(1 + payload.len());
    framed.push(kind);
    framed.extend_from_slice(payload);
    let compressed = encoder.encode(&framed)?;
    Ok(Message::Binary(compressed.into()))
}

fn decode_compressed_ws_bytes(
    decoder: &mut DeflateStreamDecoder,
    bytes: &[u8],
) -> Result<Option<Payload>, ()> {
    if !bytes.starts_with(b"ZD") {
        return Ok(None);
    }
    let raw = decoder.decode(bytes)?;
    match raw.split_first() {
        Some((&KIND_TEXT, rest)) => {
            let text = std::str::from_utf8(rest).map_err(|_| ())?;
            Ok(Some(Payload::Text(text.to_owned())))
        }
        Some((&KIND_BINARY, rest)) => Ok(Some(Payload::Binary(rest.to_vec()))),
        _ => Err(()),
    }
}

#[cfg(test)]
mod backpressure_tests {
    use super::*;
    use zuse_protocol::cloud_gateway::RUST_PROTOCOL;

    fn room() -> Room {
        Room {
            control: None,
            activity: tokio::sync::Mutex::new(None),
            command_hints: false,
            workspace: "ws-backpressure".into(),
            token: "lease".into(),
            fence: (1, 1),
            lease_valid_until: Mutex::new(Instant::now() + Duration::from_secs(60)),
            state: Mutex::new(State {
                peers: HashMap::new(),
                runtime: None,
                closed: false,
                reason: None,
                handles: 0,
            }),
            bytes: Arc::new(Semaphore::new(32 * 1024 * 1024)),
            released: watch::channel(false).0,
        }
    }
    type Ends = (
        mpsc::Receiver<Buffered>,
        watch::Receiver<Option<(u16, &'static str)>>,
    );
    fn peer(runtime: bool) -> (Peer, Ends) {
        let (tx, rx) = mpsc::channel(128);
        let (close, closed) = watch::channel(None);
        let grant = Grant {
            workspace: "ws-backpressure".into(),
            generation: 1,
            epoch: 1,
            runtime,
            protocol: RUST_PROTOCOL.into(),
            actor: "actor".into(),
            permission: "edit".into(),
            expires_at: now() + 60_000,
        };
        let peer = Peer {
            grant,
            tx,
            close,
            pending_until: None,
            ready: false,
            detached: false,
        };
        (peer, (rx, closed))
    }
    fn to_client(client: &str, n: usize) -> Payload {
        Payload::Binary(
            Frame {
                direction: Direction::Runtime,
                connection_id: client.into(),
                payload: Payload::Text(format!("frame-{n}")),
            }
            .encode()
            .unwrap(),
        )
    }

    /// REGRESSION GUARD (2026-12-10): a transcript replay larger than the
    /// client's 128-frame queue closed the desktop with 4104 every few
    /// seconds. The relay now waits for the client to drain.
    #[tokio::test]
    async fn a_replay_burst_larger_than_the_queue_waits_instead_of_closing_the_client() {
        let room = Arc::new(room());
        let (runtime, (mut runtime_rx, _runtime_closed)) = peer(true);
        room.attach("runtime".into(), runtime);
        let (client, (mut client_rx, client_closed)) = peer(false);
        room.attach("client".into(), client);
        // client.open to the runtime, availability to the client.
        assert!(runtime_rx.try_recv().is_ok());
        let mut received = Vec::new();
        while let Ok(buffered) = client_rx.try_recv() {
            received.push(buffered.message);
        }
        let controls = received.len();

        let burst = 500;
        let relay = {
            let room = room.clone();
            tokio::spawn(async move {
                for n in 0..burst {
                    room.forward("runtime", to_client("client", n)).await;
                }
            })
        };
        // The queue fills and the relay waits; the client drains slowly.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!relay.is_finished(), "the relay waits on the full queue");
        while received.len() < controls + burst {
            let buffered = tokio::time::timeout(Duration::from_secs(5), client_rx.recv())
                .await
                .expect("frames keep flowing")
                .expect("queue open");
            received.push(buffered.message);
        }
        relay.await.unwrap();
        assert_eq!(*client_closed.borrow(), None, "the client was never closed");
        let texts: Vec<_> = received[controls..]
            .iter()
            .map(|m| match m {
                Message::Text(t) => t.to_string(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        let expected: Vec<_> = (0..burst).map(|n| format!("frame-{n}")).collect();
        assert_eq!(texts, expected, "every frame arrives, in order");
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_never_drains_is_closed_with_the_backpressure_code() {
        let room = Arc::new(room());
        let (runtime, _runtime_ends) = peer(true);
        room.attach("runtime".into(), runtime);
        let (client, (_client_rx, client_closed)) = peer(false);
        room.attach("client".into(), client);
        for n in 0..200 {
            room.forward("runtime", to_client("client", n)).await;
        }
        assert_eq!(*client_closed.borrow(), Some(PRESSURE));
    }

    #[tokio::test]
    async fn a_waiting_frame_is_dropped_when_its_client_detaches() {
        let room = Arc::new(room());
        let (runtime, _runtime_ends) = peer(true);
        room.attach("runtime".into(), runtime);
        let (client, (client_rx, client_closed)) = peer(false);
        room.attach("client".into(), client);
        for n in 0..200 {
            let _ = tokio::time::timeout(
                Duration::from_millis(5),
                room.forward("runtime", to_client("client", n)),
            )
            .await;
        }
        let waiting = {
            let room = room.clone();
            tokio::spawn(async move { room.forward("runtime", to_client("client", 999)).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        room.detach("client");
        drop(client_rx);
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("a gone client releases the relay")
            .unwrap();
        assert_eq!(*client_closed.borrow(), None);
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Leases {
        renewals: AtomicUsize,
        released: Mutex<Vec<String>>,
    }
    #[async_trait::async_trait]
    impl LeaseControl for Leases {
        async fn gateway_lease(&self, _: &str, _: &str, _: (i64, i64)) -> Result<(), ApiError> {
            self.renewals.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn release_gateway(&self, workspace: &str, _: &str) {
            lock(&self.released).push(workspace.to_owned());
        }
    }

    fn client() -> Grant {
        Grant {
            workspace: "ws-empty".into(),
            generation: 1,
            epoch: 1,
            runtime: false,
            protocol: zuse_protocol::cloud_gateway::RUST_PROTOCOL.into(),
            actor: "actor".into(),
            permission: "edit".into(),
            expires_at: now() + 60_000,
        }
    }
    /// Attaches the way a socket does once its upgrade completes; returns the
    /// close the room sent it, if any.
    fn attach(room: &SessionRoom, id: &str) -> Option<(u16, &'static str)> {
        let (tx, _rx) = mpsc::channel(8);
        let (close, closed) = watch::channel(None);
        room.0.attach(
            id.into(),
            Peer {
                grant: client(),
                tx,
                close,
                pending_until: None,
                ready: false,
                detached: false,
            },
        );
        *closed.borrow()
    }

    /// REGRESSION GUARD (2026-12-23): the room's supervisor closes an empty
    /// room once a second. A connection given the room just before that
    /// attached just after it, to a closed room, and was refused with
    /// "workspace authorization expired" although its upgrade had succeeded
    /// (the client saw its new connection closed). A room someone is
    /// connecting to now stays open, and one nobody holds still closes.
    #[tokio::test(start_paused = true)]
    async fn a_room_is_not_closed_under_a_connection_that_has_not_attached_yet() {
        let hub = Hub::default();
        let leases = Arc::new(Leases::default());
        let first = hub
            .room_with_control(leases.clone(), &client())
            .await
            .unwrap();
        assert_eq!(attach(&first, "first"), None);
        // The last peer leaves; the room is empty but still open.
        first.0.detach("first");
        drop(first);
        // The next connection is given the room, and the supervisor looks at
        // it before that connection's upgrade completes.
        let next = hub
            .room_with_control(leases.clone(), &client())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(attach(&next, "next"), None);
        // Once nobody holds it, the empty room closes and gives its lease up.
        next.0.detach("next");
        drop(next);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(*lock(&leases.released), vec!["ws-empty".to_owned()]);
        // A connection after that gets a new room.
        let again = hub
            .room_with_control(leases.clone(), &client())
            .await
            .unwrap();
        assert_eq!(attach(&again, "again"), None);
    }

    /// REGRESSION GUARD (2026-12-16): a deploy stopped the API without
    /// giving up its gateway leases, so the new process refused every
    /// desktop and runtime for the rest of the 25 s lease and every open
    /// cloud chat showed "Reconnecting". Stopping now closes each peer with
    /// "service restart" and releases the lease before the process exits.
    #[tokio::test(start_paused = true)]
    async fn stopping_closes_peers_as_restarting_and_releases_the_lease() {
        let hub = Hub::default();
        let leases = Arc::new(Leases::default());
        let grant = Grant {
            workspace: "ws-shutdown".into(),
            generation: 1,
            epoch: 1,
            runtime: false,
            protocol: zuse_protocol::cloud_gateway::RUST_PROTOCOL.into(),
            actor: "actor".into(),
            permission: "edit".into(),
            expires_at: now() + 60_000,
        };
        let room = hub.room_with_control(leases.clone(), &grant).await.unwrap();
        let (tx, _rx) = mpsc::channel(1);
        let (close, mut closed) = watch::channel(None);
        lock(&room.0.state).peers.insert(
            "desktop".into(),
            Peer {
                grant,
                tx,
                close,
                pending_until: None,
                ready: true,
                detached: false,
            },
        );
        hub.shutdown(Duration::from_secs(5)).await;
        assert_eq!(*lock(&leases.released), vec!["ws-shutdown".to_owned()]);
        assert_eq!(*closed.borrow_and_update(), Some(RESTARTING));
        // The released lease is never taken again by this process.
        let renewals = leases.renewals.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(leases.renewals.load(Ordering::SeqCst), renewals);
    }
}

#[cfg(test)]
mod keepalive_tests {
    use super::*;
    use zuse_protocol::cloud_gateway::{PING_EVERY, SILENCE_LIMIT};

    /// INVARIANT: an idle stream is kept alive by ping. A desktop chat with
    /// no running message sends nothing for minutes; the gateway keeps
    /// pinging it and only drops a peer that has answered nothing (not even
    /// a pong) for the silence limit.
    #[test]
    fn an_idle_peer_that_answers_pings_is_never_dropped() {
        // A peer that answers every ping is heard from at most one ping
        // interval ago on every tick, however long it stays idle.
        assert_eq!(keepalive(PING_EVERY), Keepalive::Ping);
        assert_eq!(keepalive(Duration::ZERO), Keepalive::Ping);
        assert_eq!(
            keepalive(SILENCE_LIMIT - Duration::from_millis(1)),
            Keepalive::Ping
        );
    }

    #[test]
    fn a_silent_peer_is_dropped_at_the_limit() {
        assert_eq!(keepalive(SILENCE_LIMIT), Keepalive::Drop);
        assert_eq!(keepalive(SILENCE_LIMIT * 2), Keepalive::Drop);
    }
}
