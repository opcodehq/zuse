//! App state: the engine connection, entity lists, and the selected chat's
//! transcript — one gpui [`Entity`] the whole shell renders from.
//!
//! ## EngineHandle
//! The UI talks the same typed RPC whether the engine is in-process or a separate
//! daemon (ARCHITECTURE §1). [`EngineHandle::bootstrap`] probes the localhost IPC
//! port, mirroring zuse: if an engine is listening it connects over WebSocket
//! ([`RemoteEngine`]); otherwise it embeds one via [`EngineCore::assemble`] and an
//! in-memory RPC transport ([`InProcessEngine`]) — same envelopes, same dispatch.
//!
//! ## Async bridging
//! `bootstrap` runs on tokio via `gpui_tokio::Tokio::spawn`. Once an [`RpcClient`]
//! exists, its `call`/`subscribe` futures are runtime-agnostic (tokio channels),
//! so subscription pumps run on gpui's own executor via `cx.spawn` and fold each
//! frame into the entity with `this.update(...)` + `cx.notify()`.
//!
//! Pure logic (sort order, staleness, gate phase) lives in free functions with
//! unit tests; rendering reads them.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use gpui::{App, Context, Entity, Task};
use gpui_tokio::Tokio;
use serde::de::DeserializeOwned;

use crate::comments::ReviewComment;
use zuse_doc::{SessionMessageEntry, TranscriptDesync, TranscriptFrame};
use zuse_engine::{Engine, EngineConfig, EngineRuntime, InstanceLock, rpc::AuthRpc};
use zuse_protocol::{
    AuthState, ChangeRequestSummary, Chat, ChatIndicator, CheckoutChangeRequestStatus, Device,
    EngineInfo, HarnessId, Session, SidebarPreferencesState, Space, WorkspaceScope,
};
use zuse_rpc::{RpcClient, RpcError, RpcReply, RpcService, connect_ws, memory_client, methods};

use crate::change_requests::{
    ChangeRequestClientState, ChangeRequestWatchKey, desired_watch_targets, watch_params,
};

// Recently viewed transcripts stay renderable while a fresh watch opens. Move
// ownership on navigation; never clone whale payloads or retain live watches.
const TRANSCRIPT_CACHE_CAP: usize = 12;
const TRANSCRIPT_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Startup attempts to reach another computer. A failed one on the network
/// shows the computer offline with Retry and tries again on its own
/// ([`AppState::retry_boot_later`]); a refusal or a sleeping computer waits
/// for the user.
#[derive(Default)]
struct BootAttempt {
    in_flight: Option<uuid::Uuid>,
    /// The last attempt failed on the network, not a refusal.
    unreachable: bool,
    /// The other computer this workspace opens (paired, account, routed or
    /// cloud), kept for Retry.
    remote: Option<EngineBootConfig>,
    /// Network failures in a row since the last attach: paces the retries.
    failures: u32,
    /// The retry scheduled after the last failure; another attempt (or an
    /// attach) supersedes it.
    retry_scheduled: Option<uuid::Uuid>,
    /// The cloud computer this workspace opens, kept for Wake.
    cloud: Option<EngineBootConfig>,
    /// A sleeping cloud computer is being woken.
    waking: Option<uuid::Uuid>,
    wake_error: Option<String>,
    /// The woken computer's status watch, held until the attach that
    /// follows the wake ends. The controller keeps a computer's connection
    /// only while someone watches it: dropped at "ready", it closed the
    /// connection the wake had just opened, and the attach opened another
    /// (prod 2026-12-21, gateway `peer_closed` 2 s after the resume).
    wake_hold: Option<zuse_rpc::RpcSubscription>,
    /// The attempt in flight opens a computer that woke on its own
    /// ([`AppState::cloud_computer_changed`]): nobody asked, so a failure
    /// leaves it shown as it was, with no wake error.
    quiet: bool,
    /// What this offline cloud computer shows from its saved history
    /// ([`AppState::read_saved_history`]).
    saved: cloud_computer_changes::SavedHistory,
    /// Whether this cloud computer is still coming up
    /// ([`AppState::computer_starting`]).
    startup: Startup,
}

/// A cloud computer coming up, as this window saw it: from the moment it
/// is opened (a new Intern's computer allocating, booting and joining) or
/// woken, until a connection to it has lasted [`UP_AFTER`]. Until then a
/// connection that fails or drops is the computer starting, never
/// "offline": the gateway ends the first connection when the runtime
/// becomes available, and the runtime joins a while after the computer is
/// allocated. Prod 0.28.2/0.28.3 (2026-12-18): a new cloud Intern read
/// "GTM is offline" with Retry for ~30 s before its hello arrived.
#[derive(Default)]
struct Startup {
    /// When it began starting here: opened, or woken.
    since: Option<std::time::Instant>,
    /// When its current connection opened, while it has one.
    connected_at: Option<std::time::Instant>,
    /// A connection to it lasted [`UP_AFTER`]: it has been up, and a
    /// connection lost from now on is offline.
    up: bool,
}

/// A connection to a cloud computer that lasts this long means the
/// computer is up (the controller's own `STABLE_AFTER`). A shorter one that
/// drops is its runtime still joining.
pub(crate) const UP_AFTER: std::time::Duration = std::time::Duration::from_secs(30);
/// How long a cloud computer may take to come up before a connection that
/// still fails reads as offline, with Retry. A new computer is up in well
/// under a minute; one that cannot start says why (a typed stop) long before.
pub(crate) const STARTING_LIMIT: std::time::Duration = std::time::Duration::from_secs(5 * 60);

impl Startup {
    /// It is starting (opened, or woken when `restart`), unless it already
    /// was.
    fn begin(&mut self, now: std::time::Instant, restart: bool) {
        if restart || self.since.is_none() {
            *self = Self {
                since: Some(now),
                ..Self::default()
            };
        }
    }
    fn connected(&mut self, now: std::time::Instant) {
        self.connected_at.get_or_insert(now);
    }
    /// Its connection ended: it was up if the connection lasted.
    fn lost(&mut self, now: std::time::Instant) {
        if let Some(at) = self.connected_at.take()
            && now.saturating_duration_since(at) >= UP_AFTER
        {
            self.up = true;
        }
    }
    /// Still coming up at `now`: never up yet (or connected only briefly),
    /// and within [`STARTING_LIMIT`] of when it began.
    fn starting(&self, now: std::time::Instant) -> bool {
        let lasted = self
            .connected_at
            .is_some_and(|at| now.saturating_duration_since(at) >= UP_AFTER);
        !self.up
            && !lasted
            && self
                .since
                .is_some_and(|since| now.saturating_duration_since(since) < STARTING_LIMIT)
    }
}

/// A cloud computer's connection ended because the computer is asleep or
/// going to sleep, not because access changed.
pub(crate) fn asleep_error(error: &str) -> bool {
    use zuse_engine::cloud::environment::{PAUSED_MESSAGE, PAUSING_MESSAGE};
    error.contains(PAUSED_MESSAGE) || error.contains(PAUSING_MESSAGE)
}

/// The failure is the network, not the computer refusing: it reads as offline.
fn unreachable_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<RpcError>(),
            Some(RpcError::Transport(_) | RpcError::Closed)
        )
    })
}

/// A failed boot that retries on its own rather than waiting for the user.
/// For a cloud computer that is every failure but a refusal
/// ([`cloud_connection::CloudRefusal`]): 0.28.6 showed a new cloud
/// Intern's computer as refused ("Couldn't connect: Computer identity
/// unavailable") and held a message sent to it as "Sends when this
/// computer is back" while the computer was up, because a failure that was
/// neither a closed connection nor a transport error counted as a refusal.
fn boot_unreachable(target: BootTarget, error: &anyhow::Error) -> bool {
    match target {
        BootTarget::Cloud => !error
            .chain()
            .any(|cause| cause.is::<cloud_connection::CloudRefusal>()),
        BootTarget::ThisComputer | BootTarget::Other | BootTarget::Wsl => unreachable_error(error),
    }
}

/// WSL only was on and this launch runs on Windows: say so, and turn it off
/// when the next launch could not use it either.
fn wsl_only_fell_back(reason: &str, refused: bool, cx: &mut App) {
    let message = if refused {
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
            settings.wsl_only = None;
        });
        format!("{reason} Zuse is running on Windows, and WSL only is off now.")
    } else {
        format!("{reason} Zuse is running on Windows until you restart it.")
    };
    crate::toast::error(cx, message);
}

/// How long opening another computer may take before it shows as offline.
const REMOTE_CONNECT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(20);

/// The same for a WSL distribution, which may have to start Linux itself and
/// put the engine there first. The steps inside have their own, shorter
/// limits; this only bounds them all.
const WSL_CONNECT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(480);

/// Which computer an engine boot opens. One answer for every boot, so a
/// cloud computer is "another computer" exactly like a paired one: its
/// failed start shows offline with Retry and retries on its own. 0.28.0
/// left cloud out of that, so a new cloud Intern whose first connection
/// failed showed an empty chat and a model picker loading forever.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BootTarget {
    /// The engine on this machine (embedded, or the daemon on the port).
    ThisComputer,
    /// A cloud computer, through this machine's controller.
    Cloud,
    /// A paired, account or routed computer.
    Other,
    /// A WSL distribution on this computer.
    Wsl,
}

impl BootTarget {
    pub(crate) fn of(config: &EngineBootConfig) -> Self {
        match &config.target {
            None | Some(RemoteTarget::WslOnly(_)) => Self::ThisComputer,
            Some(RemoteTarget::Cloud(_)) => Self::Cloud,
            Some(RemoteTarget::Routes(routes)) if routes.wsl().is_some() => Self::Wsl,
            Some(RemoteTarget::Paired(_) | RemoteTarget::Account(_) | RemoteTarget::Routes(_)) => {
                Self::Other
            }
        }
    }

    pub(crate) fn another_computer(self) -> bool {
        self != Self::ThisComputer
    }

    /// How long the first connection may take before the computer reads as
    /// offline. A cloud computer has none here: its controller reports ready
    /// or a typed stop, and a new one can take minutes to start.
    pub(crate) fn deadline(self) -> Option<std::time::Duration> {
        match self {
            Self::ThisComputer | Self::Cloud => None,
            Self::Other => Some(REMOTE_CONNECT_DEADLINE),
            Self::Wsl => Some(WSL_CONNECT_DEADLINE),
        }
    }
}

/// The wait before retrying another computer that failed to open, after
/// `failures` failures in a row: 2 s doubling to a minute, never stopping.
pub(crate) fn boot_retry_delay(failures: u32) -> std::time::Duration {
    let exponent = failures.saturating_sub(1).min(5);
    std::time::Duration::from_secs((2u64 << exponent).min(60))
}

struct CachedTranscript {
    prepared: Option<Arc<crate::transcript::PreparedTranscript>>,
    chat_id: String,
    entries: Vec<SessionMessageEntry>,
    context_usage: Option<zuse_protocol::ContextUsage>,
    thread_goal: Option<zuse_protocol::ThreadGoal>,
    rewind: Option<zuse_protocol::rewind::RewindMark>,
    bytes: usize,
    history: NativeHistory,
}

// A cancelled GPUI watch may own a whale's mirror between updates. Its
// destructor must not free that entire object graph on the UI thread either.
struct WatchPreparation {
    worker: Option<crate::transcript::TranscriptPreparation>,
    executor: gpui::BackgroundExecutor,
}
impl WatchPreparation {
    fn prepare(
        &mut self,
        update: &zuse_doc::TranscriptUpdate,
    ) -> Result<Arc<crate::transcript::PreparedTranscript>, TranscriptDesync> {
        self.worker.as_mut().unwrap().prepare(update)
    }
}
impl Drop for WatchPreparation {
    fn drop(&mut self) {
        let worker = self.worker.take();
        self.executor
            .spawn(async move {
                drop(worker);
            })
            .detach();
    }
}

// ---------------------------------------------------------------------------
// Engine handle
// ---------------------------------------------------------------------------

mod history_window;
use history_window::{HistoryFrame, NativeHistory, WatchSeed};

mod account_connection;
pub(crate) mod change_feed;
pub(crate) mod cloud_account;
mod cloud_availability;
mod cloud_computer_changes;
mod cloud_connection;
mod cloud_plan;
mod cloud_sidebar;
mod compact_idle;
pub(crate) mod connection_health;
mod controller;
mod foreground;
mod keep_awake;
pub(crate) use foreground::{status_in, workspace_name};
mod conversation_end;
pub(crate) use conversation_end::Ended;
mod overlay;
mod pull_request_route;
pub(crate) use cloud_availability::{
    Access, CloudAvailability, Controls, Lifecycle, Tools, refused_start, woke_on_its_own,
};
pub(crate) use cloud_computer_changes::CloudComputersChanged;
pub use cloud_connection::CloudTarget;
pub use cloud_plan::CloudAccess;
pub(crate) use cloud_sidebar::{CloudArchive, CloudChatActivity, CloudLiveActivity, ProjectLabels};
pub use controller::Controller;
pub(crate) use pull_request_route::{PullRequestRoute, observe_pull_request_routes};
mod remote_connection;
mod wsl_connection;
pub use account_connection::{AccountTarget, ComputerRoutes, RemoteTarget, RouteTarget};
pub use wsl_connection::WslOnly;

/// Everything needed to reach (or start) an engine.
#[derive(Debug, Clone)]
pub struct EngineBootConfig {
    /// An explicit paired connection never falls back to a local engine.
    pub target: Option<RemoteTarget>,
    /// Data directory for the embedded engine (`~/.zuse`).
    pub data_dir: PathBuf,
    /// Localhost IPC port to probe / serve.
    pub ipc_port: u16,
    /// Edge base URL for the embedded engine.
    pub edge_url: String,
    /// Bearer for edge room joins; `None` runs offline.
    pub edge_token: Option<String>,
    /// Workspace org override for explicit dev-mode runs.
    pub org_id: Option<String>,
    /// WorkOS client id for production authentication.
    pub workos_client_id: Option<String>,
    /// Harness for doc-command runs until per-chat config lands (M4).
    pub default_harness: HarnessId,
}

/// How this UI reached its engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineMode {
    /// Engine embedded in this process (in-memory RPC transport).
    InProcess,
    /// Connected to a separate daemon over localhost WebSocket.
    Remote { url: String },
}

/// One of the two ways to own an engine connection. Both end at an [`RpcClient`]
/// speaking the identical protocol — the trait only differs in provenance and
/// teardown.
#[async_trait]
trait EngineBackend: Send + Sync {
    fn client(&self) -> &RpcClient;
    fn cloud_workspace(&self) -> Option<String> {
        None
    }
    fn cloud_target(&self) -> Option<CloudTarget> {
        None
    }
    fn initial_chat(&self) -> Option<String> {
        None
    }
    fn mode(&self) -> EngineMode;
    /// Whether account sign-in is served by an engine on this machine, so a
    /// browser opened here can reach its loopback callback.
    fn signs_in_on_this_machine(&self) -> bool {
        false
    }
    fn remote_status(&self) -> Option<tokio::sync::watch::Receiver<remote_connection::Status>> {
        None
    }
    fn link_status(&self) -> Option<remote_connection::LinkWatch> {
        None
    }
    fn retry_connection(&self) -> bool {
        false
    }
    /// The distribution, when this is this computer's own engine in WSL.
    fn wsl_only(&self) -> Option<&str> {
        None
    }
    /// The connection ended for good and will not reconnect on its own.
    fn connection_stopped(&self) -> bool {
        false
    }
    fn connection_revision(&self) -> u64 {
        0
    }
    /// What the computer says about itself now, when it can update while
    /// this app stays connected to it.
    fn latest_info(&self) -> Option<EngineInfo> {
        None
    }
    async fn media_client(&self) -> Result<RpcClient, RpcError> {
        Err(RpcError::Failed("voice media unavailable".into()))
    }
    fn prepare_update_restart(&self) -> Result<(), String> {
        Ok(())
    }
    fn cancel_update_restart(&self) {}
    /// Agent turns an app restart would interrupt. A remote engine outlives
    /// this app, so none of its turns are.
    fn interrupted_by_restart(&self) -> usize {
        0
    }
    /// Graceful teardown (drains runs / flushes docs for the in-process engine).
    async fn shutdown(&self);
}

/// Embedded engine: owns the [`EngineCore`] and an in-memory RPC loop.
struct InProcessEngine {
    ipc_port: u16,
    host: Arc<std::sync::OnceLock<Arc<zuse_engine::runtime_host::NativeRuntimeHost>>>,
    service: Arc<dyn RpcService>,
    runtime: Arc<tokio::sync::Mutex<Option<EngineRuntime>>>,
    boot_task: tokio::task::JoinHandle<()>,
    refresh_task: tokio::task::JoinHandle<()>,
    /// Serves this engine to other viewports over the IPC port. `None` when the
    /// port was already taken — the window still works over its own transport.
    ipc_task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    client: RpcClient,
}

fn embedded_owners()
-> &'static std::sync::Mutex<std::collections::BTreeMap<u16, Arc<InProcessEngine>>> {
    static OWNERS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<u16, Arc<InProcessEngine>>>,
    > = std::sync::OnceLock::new();
    OWNERS.get_or_init(Default::default)
}
#[async_trait]
impl EngineBackend for InProcessEngine {
    async fn media_client(&self) -> Result<RpcClient, RpcError> {
        let client = memory_client(self.service.clone());
        let _ = query_engine_info(&client).await?;
        Ok(client)
    }
    fn client(&self) -> &RpcClient {
        &self.client
    }
    fn mode(&self) -> EngineMode {
        EngineMode::InProcess
    }
    fn signs_in_on_this_machine(&self) -> bool {
        true
    }
    fn prepare_update_restart(&self) -> Result<(), String> {
        if let Some(host) = self.host.get() {
            return host.checkpoint_for_update();
        }
        let runtime = self
            .runtime
            .try_lock()
            .map_err(|_| "The engine is busy. Try restarting again in a moment.".to_owned())?;
        if let Some(runtime) = runtime.as_ref() {
            let sessions = &runtime.core().sessions;
            if let Err(error) = sessions.checkpoint_for_update() {
                sessions.cancel_update_restart();
                return Err(error.to_string());
            }
        }
        Ok(())
    }
    fn interrupted_by_restart(&self) -> usize {
        if let Some(host) = self.host.get() {
            return host.active_turn_count_now();
        }
        match self.runtime.try_lock() {
            Ok(runtime) => runtime
                .as_ref()
                .map_or(0, |runtime| runtime.core().sessions.active_turn_count()),
            // Busy for a moment: count as active so a restart re-checks.
            Err(_) => 1,
        }
    }
    fn cancel_update_restart(&self) {
        if let Some(host) = self.host.get() {
            host.cancel_update_restart();
            return;
        }
        if let Ok(runtime) = self.runtime.try_lock()
            && let Some(runtime) = runtime.as_ref()
        {
            runtime.core().sessions.cancel_update_restart();
        }
    }
    async fn shutdown(&self) {
        self.boot_task.abort();
        // Stop accepting first: a viewport must not connect midway through the
        // drain and queue work against stores that are closing.
        let ipc_task = self.ipc_task.lock().await.take();
        if let Some(ipc) = ipc_task {
            ipc.abort();
            // `abort` only requests cancellation. Observe task completion so the
            // listener is closed before bootstrap reports an assembly failure.
            let _ = ipc.await;
        }
        if let Some(host) = self.host.get() {
            host.shutdown().await;
        }
        if let Some(runtime) = self.runtime.lock().await.take() {
            runtime.shutdown().await;
        }
        self.refresh_task.abort();
        let mut owners = embedded_owners()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if owners
            .get(&self.ipc_port)
            .is_some_and(|owner| std::ptr::eq(owner.as_ref(), self))
        {
            owners.remove(&self.ipc_port);
        }
    }
}

#[derive(Clone)]
enum DeferredEngineState {
    Waiting,
    Ready,
    Failed(String),
}

/// Serves engine identity and AuthRpc immediately, then holds data calls only
/// while a captured synced profile still needs organization onboarding.
/// Existing subscriptions attach to the assembled service without reconnecting.
struct DeferredEngineRpc {
    auth: AuthRpc,
    engine_info: EngineInfo,
    state: tokio::sync::watch::Receiver<DeferredEngineState>,
    service: Arc<tokio::sync::OnceCell<Arc<dyn RpcService>>>,
}

#[async_trait]
impl RpcService for DeferredEngineRpc {
    async fn capture_connection(&self) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        match self.service.get() {
            Some(service) => service.capture_connection().await,
            None => Ok(None),
        }
    }
    async fn capture_operation(
        &self,
        binding: Option<String>,
    ) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        self.service
            .get()
            .ok_or(RpcError::Closed)?
            .capture_operation(binding)
            .await
    }
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method == methods::ENGINE_INFO
            && !matches!(*self.state.borrow(), DeferredEngineState::Ready)
        {
            return RpcReply::value(&self.engine_info);
        }
        if method == methods::ENGINE_READY {
            let mut state = self.state.clone();
            return match wait_for_deferred_engine(&mut state).await {
                Ok(()) => RpcReply::value(&serde_json::json!({ "ready": true })),
                Err(message) => Err(RpcError::Failed(message)),
            };
        }
        // Launch files belong to the resolved profile upload store. Account-only
        // controls remain available during onboarding; file launches wait for it.
        let launch_files = method == methods::CLOUD_CREATE
            && params["attachmentTransfers"]
                .as_array()
                .is_some_and(|files| !files.is_empty());
        // The early AuthRpc only knows the workspace session. Once the engine is
        // assembled, its AuthRpc also carries the signed-in account, which cloud
        // calls need when workspace sync is off.
        if AuthRpc::handles(method) && !launch_files {
            if matches!(*self.state.borrow(), DeferredEngineState::Ready)
                && let Some(service) = self.service.get()
            {
                return service.handle(method, params).await;
            }
            return self.auth.handle(method, params).await;
        }

        let mut state = self.state.clone();
        loop {
            let current = { state.borrow().clone() };
            match current {
                DeferredEngineState::Waiting => {}
                DeferredEngineState::Ready => {
                    let service = self.service.get().ok_or_else(|| {
                        RpcError::Failed(
                            "embedded engine became ready without an RPC service".into(),
                        )
                    })?;
                    return service.handle(method, params).await;
                }
                DeferredEngineState::Failed(message) => return Err(RpcError::Failed(message)),
            }
            state.changed().await.map_err(|_| RpcError::Closed)?;
        }
    }
}

async fn wait_for_deferred_engine(
    state: &mut tokio::sync::watch::Receiver<DeferredEngineState>,
) -> Result<(), String> {
    loop {
        let current = { state.borrow().clone() };
        match current {
            DeferredEngineState::Waiting => {}
            DeferredEngineState::Ready => return Ok(()),
            DeferredEngineState::Failed(message) => return Err(message),
        }
        state
            .changed()
            .await
            .map_err(|_| "embedded engine assembly ended without a result".to_string())?;
    }
}

/// External daemon over `ws://127.0.0.1:{port}`.
struct RemoteEngine {
    owner: Option<Arc<InProcessEngine>>,
    client: Arc<RpcClient>,
    url: String,
    lifecycle_task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[async_trait]
impl EngineBackend for RemoteEngine {
    async fn media_client(&self) -> Result<RpcClient, RpcError> {
        if let Some(owner) = &self.owner {
            return owner.media_client().await;
        }
        let client = connect_ws(&self.url).await?;
        query_engine_info(&client).await?;
        Ok(client)
    }
    fn client(&self) -> &RpcClient {
        &self.client
    }
    fn mode(&self) -> EngineMode {
        if self.owner.is_some() {
            return EngineMode::InProcess;
        }
        EngineMode::Remote {
            url: self.url.clone(),
        }
    }
    fn prepare_update_restart(&self) -> Result<(), String> {
        self.owner
            .as_ref()
            .map_or(Ok(()), |owner| owner.prepare_update_restart())
    }
    fn interrupted_by_restart(&self) -> usize {
        self.owner
            .as_ref()
            .map_or(0, |owner| owner.interrupted_by_restart())
    }
    fn cancel_update_restart(&self) {
        if let Some(owner) = &self.owner {
            owner.cancel_update_restart();
        }
    }
    /// The daemon behind the local IPC port.
    fn signs_in_on_this_machine(&self) -> bool {
        true
    }
    async fn shutdown(&self) {
        if let Some(owner) = &self.owner {
            owner.shutdown().await;
        }
        // The external daemon outlives this viewport; stop our readiness probe.
        if let Some(task) = self.lifecycle_task.lock().await.take() {
            task.abort();
        }
    }
}

enum DesktopAnalyticsMessage {
    Interval,
    Events(String, Vec<zuse_analytics::desktop::Event>),
    Drain(tokio::sync::oneshot::Sender<()>),
}

/// Cheaply clonable handle to whichever backend won the probe.
#[derive(Clone)]
pub struct EngineHandle {
    inner: Arc<dyn EngineBackend>,
    engine_info: EngineInfo,
    deferred_state: Option<tokio::sync::watch::Receiver<DeferredEngineState>>,
    connection_revision: u64,
}

impl EngineHandle {
    pub(crate) fn same_connection(&self, other: &Self) -> bool {
        self.same_engine(other) && self.connection_revision == other.connection_revision
    }
    pub(crate) fn same_engine(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
    /// A fresh binding key for cached view subscriptions, retaining the client.
    fn current_connection(&self) -> Self {
        let mut current = self.clone();
        current.connection_revision = self.inner.connection_revision();
        if let Some(info) = self.inner.latest_info() {
            current.engine_info = info;
        }
        current
    }

    /// Probe the IPC port and connect (daemon listening) or embed (nothing there).
    /// Must run on the tokio runtime (`Tokio::spawn`): both transports spawn
    /// tokio tasks.
    pub async fn bootstrap(mut config: EngineBootConfig) -> anyhow::Result<EngineHandle> {
        if let Some(RemoteTarget::WslOnly(engine)) = &config.target {
            if let Some(handle) = engine.bootstrap().await? {
                return Ok(handle);
            }
            config.target = None;
        }
        if let Some(target) = config.target {
            return match target {
                RemoteTarget::Cloud(target) => cloud_connection::bootstrap(target).await,
                // Every other computer has one connection owner over its
                // ordered routes, a single route included.
                computer => {
                    let routes = computer.routes().unwrap_or_default();
                    remote_connection::routes::connect(routes, &config.data_dir).await
                }
            };
        }
        // Invariant: at most one bootstrap in this process runs probe+embed at
        // a time. The winner binds the deferred IPC listener before releasing
        // the gate, so a concurrent viewport's probe finds it and attaches as
        // Remote instead of racing it for the data dir.
        static BOOTSTRAP_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _gate = BOOTSTRAP_GATE.lock().await;
        let mut boot = zuse_engine::boot_timing::BootPhases::start("desktop embed");

        if let Some(handle) = Self::attach_to_daemon(config.ipc_port).await {
            return Ok(handle);
        }
        boot.mark("probe");

        tracing::info!(data_dir = %config.data_dir.display(), "no daemon on port; embedding engine");
        let engine_config = EngineConfig {
            data_dir: config.data_dir,
            edge_url: config.edge_url,
            edge_token: config.edge_token,
            ipc_port: config.ipc_port,
            default_harness: config.default_harness,
            org_id: config.org_id,
            workos_client_id: config.workos_client_id,
        };

        // Own the data dir before opening anything under it or binding IPC —
        // the lock, not the port bind, is the ownership decision. A failed
        // acquire means an out-of-process engine holds the dir but was not
        // serving IPC at probe time (a daemon mid-start): wait for its
        // listener, re-trying the lock in case it dies instead.
        std::fs::create_dir_all(&engine_config.data_dir)?;
        // A desktop that just closed can still be draining agents and stores.
        // Outlast its bounded runtime teardown before reporting contention.
        let lock_deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let lock = loop {
            match InstanceLock::acquire(&engine_config.data_dir) {
                Ok(lock) => break lock,
                Err(err) => {
                    if std::time::Instant::now() >= lock_deadline {
                        return Err(err.into());
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    if let Some(handle) = Self::attach_to_daemon(engine_config.ipc_port).await {
                        return Ok(handle);
                    }
                }
            }
        };

        boot.mark("instance_lock");
        let auth = Engine::build_auth(&engine_config).await;
        // The account's selected workspace (the local one when signed out);
        // older profile folders move into workspace folders first, once.
        let profile = Engine::resolve_profile(&engine_config)?;
        let mut engine_info = Engine::engine_info(&engine_config)?;
        engine_info
            .capabilities
            .push(zuse_engine::runtime_host::CAPABILITY.into());
        let refresh_task = auth.spawn_refresh_loop();
        let (state_tx, mut state_rx) = tokio::sync::watch::channel(DeferredEngineState::Waiting);
        let assembled_service = Arc::new(tokio::sync::OnceCell::new());
        let service: Arc<dyn RpcService> = Arc::new(DeferredEngineRpc {
            auth: AuthRpc::new(auth.clone()),
            engine_info: engine_info.clone(),
            state: state_rx.clone(),
            service: assembled_service.clone(),
        });
        let client = memory_client(service.clone());

        boot.mark("auth_profile");
        // Serve the same service on the IPC port so a terminal viewport can
        // attach to this window's engine with no setup. Deliberately the
        // *deferred* service, not the assembled one: a viewport that connects
        // during cloud onboarding gets EngineInfo and AuthRpc immediately, and
        // its data subscriptions wait exactly as this window's do.
        //
        // Best-effort — losing the bind race with another engine costs other
        // viewports, not this one.
        let ipc_task = match zuse_engine::serve_ipc(engine_config.ipc_port, service.clone()).await {
            Ok(task) => Some(task),
            Err(err) => {
                tracing::warn!(
                    port = engine_config.ipc_port,
                    error = %err,
                    "IPC port unavailable; other viewports cannot attach to this window"
                );
                None
            }
        };
        let runtime = Arc::new(tokio::sync::Mutex::new(None));
        let host = Arc::new(std::sync::OnceLock::new());
        let host_for_boot = host.clone();
        let service_for_boot = assembled_service.clone();
        // Agents only learn a port THIS window serves: a lost bind race must
        // not point their injected MCP server at some other engine.
        // Each profile receives its own private IPC listener from the host.
        // The instance lock rides into the boot task and is consumed by
        // assembly — held through sign-in onboarding too, because this process
        // owns the data dir from the moment it decided to embed.
        let owned_ipc_port = engine_config.ipc_port;
        let boot_task = tokio::spawn(async move {
            match Engine::assemble_runtime_with_lock(&engine_config, auth.clone(), profile, lock)
                .await
            {
                Ok(engine_runtime) => {
                    let runtime_host = match zuse_engine::runtime_host::NativeRuntimeHost::new(
                        engine_config.clone(),
                        auth.clone(),
                        engine_runtime,
                    )
                    .await
                    {
                        Ok(host) => host,
                        Err(error) => {
                            state_tx.send_replace(DeferredEngineState::Failed(error.to_string()));
                            return;
                        }
                    };
                    let service: Arc<dyn RpcService> = runtime_host.clone();
                    let _ = host_for_boot.set(runtime_host);
                    if service_for_boot.set(service).is_err() {
                        state_tx.send_replace(DeferredEngineState::Failed(
                            "embedded engine RPC service was assembled more than once".into(),
                        ));
                        return;
                    }
                    state_tx.send_replace(DeferredEngineState::Ready);
                }
                Err(err) => {
                    tracing::error!(error = %err, "embedded engine assembly failed");
                    state_tx.send_replace(DeferredEngineState::Failed(format!("{err:#}")));
                }
            }
        });
        let owner = Arc::new(InProcessEngine {
            ipc_port: owned_ipc_port,
            service,
            host,
            runtime,
            boot_task,
            refresh_task,
            ipc_task: tokio::sync::Mutex::new(ipc_task),
            client,
        });
        embedded_owners()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(owned_ipc_port, owner.clone());
        let mut handle = EngineHandle {
            inner: owner,
            engine_info,
            deferred_state: Some(state_rx.clone()),
            connection_revision: 0,
        };
        boot.mark("ipc");
        // Keep the viewport Connecting until the workspace's stores and
        // journals are actually open, and surface a boot failure through the
        // existing bootstrap error path.
        if let Err(message) = wait_for_deferred_engine(&mut state_rx).await {
            handle.shutdown().await;
            return Err(anyhow::anyhow!(message));
        }
        boot.mark("assembly");
        handle.engine_info = query_engine_info(handle.client()).await?;
        boot.mark("engine_info");
        boot.finish();
        Ok(handle)
    }

    /// A connection to a running engine, ready once that engine is.
    fn attached(
        client: RpcClient,
        engine_info: EngineInfo,
        owner: Option<Arc<InProcessEngine>>,
        ipc_port: u16,
    ) -> Self {
        let client = Arc::new(client);
        let (state_tx, state_rx) = tokio::sync::watch::channel(DeferredEngineState::Waiting);
        let lifecycle_client = client.clone();
        let lifecycle_task = tokio::spawn(async move {
            let state = match lifecycle_client
                .call(methods::ENGINE_READY, serde_json::json!({}))
                .await
            {
                Ok(_) => DeferredEngineState::Ready,
                // EngineReady was added after EngineInfo. An older daemon
                // that does not expose the barrier is already assembled.
                Err(RpcError::UnknownMethod(method)) if method == methods::ENGINE_READY => {
                    DeferredEngineState::Ready
                }
                Err(err) => DeferredEngineState::Failed(err.to_string()),
            };
            state_tx.send_replace(state);
        });
        Self {
            inner: Arc::new(RemoteEngine {
                owner,
                client,
                url: format!("ws://127.0.0.1:{ipc_port}"),
                lifecycle_task: tokio::sync::Mutex::new(Some(lifecycle_task)),
            }),
            engine_info,
            deferred_state: Some(state_rx),
            connection_revision: 0,
        }
    }

    /// Probe the IPC port and, if a live engine answers, attach as a remote
    /// viewport. `None` means embed: nothing listening, a non-engine listener,
    /// or a listener without an identity.
    async fn attach_to_daemon(ipc_port: u16) -> Option<EngineHandle> {
        // This window's own engine: talk to it in memory. Dialing its port
        // would leave a probe the listener logs as a failed handshake, and
        // could reach another engine holding the port.
        let own = (ipc_port != 0)
            .then(|| {
                embedded_owners()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&ipc_port)
                    .cloned()
            })
            .flatten();
        if let Some(owner) = own {
            let client = memory_client(owner.service.clone());
            return match query_engine_info(&client).await {
                Ok(info) => Some(Self::attached(client, info, Some(owner), ipc_port)),
                Err(error) => {
                    tracing::warn!(%error, "this window's engine did not answer");
                    None
                }
            };
        }
        let url = format!("ws://127.0.0.1:{ipc_port}");
        let probe = tokio::time::timeout(
            std::time::Duration::from_millis(750),
            tokio::net::TcpStream::connect(("127.0.0.1", ipc_port)),
        )
        .await;
        if !matches!(probe, Ok(Ok(_))) {
            return None;
        }
        tracing::info!(%url, "engine daemon detected; connecting");
        match connect_ws(&url).await {
            Ok(client) => match query_engine_info(&client).await {
                Ok(engine_info) => Some(Self::attached(client, engine_info, None, ipc_port)),
                Err(err) => {
                    tracing::warn!(
                        %url,
                        error = %err,
                        "listener did not provide engine identity; embedding instead"
                    );
                    None
                }
            },
            // Something is on the port but it is not an engine (or it is
            // wedged). Fall through and embed: a stranger holding 27654
            // should cost other viewports, not this window.
            Err(err) => {
                tracing::warn!(%url, error = %err, "not an engine; embedding instead");
                None
            }
        }
    }

    #[cfg(any(test, feature = "appshots-fixture"))]
    pub(crate) fn from_test_client(client: RpcClient) -> Self {
        Self {
            inner: Arc::new(RemoteEngine {
                owner: None,
                client: Arc::new(client),
                url: "memory://test".into(),
                lifecycle_task: tokio::sync::Mutex::new(None),
            }),
            engine_info: EngineInfo {
                profile_id: None,
                device_id: "local".into(),
                device_name: None,
                workspace_scope: WorkspaceScope::Local,
                cursor_sdk_version: None,
                capabilities: Vec::new(),
            },
            deferred_state: None,
            connection_revision: 0,
        }
    }

    /// A test engine that reports `capabilities`.
    #[cfg(test)]
    pub(crate) fn with_test_capabilities(mut self, capabilities: &[&str]) -> Self {
        self.engine_info.capabilities = capabilities.iter().map(|c| (*c).to_owned()).collect();
        self
    }

    pub(crate) fn retry_connection(&self) -> bool {
        self.inner.retry_connection()
    }

    pub(crate) fn connection_stopped(&self) -> bool {
        self.inner.connection_stopped()
    }

    pub(crate) fn cloud_workspace(&self) -> Option<String> {
        self.inner.cloud_workspace()
    }
    pub(crate) fn cloud_target(&self) -> Option<CloudTarget> {
        self.inner.cloud_target()
    }
    pub fn client(&self) -> &RpcClient {
        self.inner.client()
    }

    /// Params for `CloudAccountSignIn`: an engine on this machine signs in
    /// through the browser's loopback redirect; a remote one uses a device code.
    pub(crate) fn account_sign_in_params(&self) -> serde_json::Value {
        serde_json::json!({ "browser": self.inner.signs_in_on_this_machine() })
    }
    /// Starts the account's browser sign-in and returns the secure link to
    /// open, if the engine gave one.
    pub(crate) async fn start_account_sign_in(&self) -> Result<Option<String>, String> {
        let value = self
            .client()
            .call_scoped(
                zuse_rpc::methods::CLOUD_ACCOUNT_SIGN_IN,
                self.account_sign_in_params(),
            )
            .await
            .map_err(|error| error.to_string())?;
        Ok(zuse_viewport::onboarding::sign_in_url(&value).map(str::to_owned))
    }
    pub fn mode(&self) -> EngineMode {
        self.inner.mode()
    }
    pub(crate) fn on_this_machine(&self) -> bool {
        self.inner.remote_status().is_none()
    }
    /// The WSL distribution this computer's own engine runs in, if it does.
    /// It is this computer's engine in every way but its files.
    pub(crate) fn wsl_only(&self) -> Option<&str> {
        self.inner.wsl_only()
    }

    pub async fn media_client(&self) -> Result<RpcClient, RpcError> {
        self.inner.media_client().await
    }

    /// The route and latency of a paired connection, when this is one.
    pub fn link_status(&self) -> Option<zuse_rpc::paired_link::LinkStatus> {
        self.inner.link_status()?.borrow().clone()
    }

    pub fn profile_id(&self) -> Option<&str> {
        self.engine_info.profile_id.as_deref()
    }
    pub fn engine_info(&self) -> &EngineInfo {
        &self.engine_info
    }

    fn deferred_state(&self) -> Option<tokio::sync::watch::Receiver<DeferredEngineState>> {
        self.deferred_state.clone()
    }

    pub fn prepare_update_restart(&self) -> Result<(), String> {
        self.inner.prepare_update_restart()
    }

    pub fn cancel_update_restart(&self) {
        self.inner.cancel_update_restart();
    }

    pub fn interrupted_by_restart(&self) -> usize {
        self.inner.interrupted_by_restart()
    }

    pub async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

/// Query the current protocol first, with a conservative fallback for daemons
/// from before `EngineInfo` existed. Old daemons are always treated as synced.
async fn query_engine_info(client: &RpcClient) -> Result<EngineInfo, RpcError> {
    client.bind_workspace_profile(None);
    match client
        .call_as(methods::ENGINE_INFO, serde_json::json!({}))
        .await
    {
        Ok(info) => {
            let info: EngineInfo = info;
            client.bind_workspace_profile(info.capabilities.iter().find_map(|value| {
                value
                    .strip_prefix("workspace-runtime-binding:")
                    .map(str::to_owned)
            }));
            Ok(info)
        }
        Err(RpcError::UnknownMethod(method)) if method == methods::ENGINE_INFO => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct LocalDevice {
                device_id: String,
            }
            let legacy: LocalDevice = client
                .call_as(methods::LOCAL_DEVICE, serde_json::json!({}))
                .await?;
            Ok(EngineInfo {
                profile_id: None,
                device_id: legacy.device_id,
                device_name: None,
                workspace_scope: WorkspaceScope::Synced,
                cursor_sdk_version: None,
                capabilities: Vec::new(),
            })
        }
        Err(err) => Err(err),
    }
}

// ---------------------------------------------------------------------------
// Pure state + reducers
// ---------------------------------------------------------------------------

// The frontend-agnostic derivations (sort orders, staleness gating, sidebar
// grouping, the boot gate, relative times) live in `zuse_protocol::view`, pure
// and with their own test suite. Re-exported here because every call site in
// this crate reads them as `state::…`.
pub use zuse_protocol::view::{
    ChatGroup, ConnectionStatus, GatePhase, Indicator, SESSION_STALE_MS, attention_rank,
    chat_location, display_status, effective_indicator, format_time_ago, gate_phase, group_chats,
    parse_auth_state, project_label, running_subagents, sort_active, sort_chats, sort_spaces,
    sort_tabs,
};

/// What a session row shows that ticks with the clock rather than with its
/// content: the staleness-checked indicator, running-subagent count and
/// background work count. A change in any must repaint even when the row
/// itself is untouched.
fn session_presence(session: &Session, now: DateTime<Utc>) -> (Indicator, u32, u32) {
    (
        effective_indicator(Some(session), now),
        running_subagents(Some(session), now),
        zuse_protocol::view::background_work(Some(session), now),
    )
}

// ---------------------------------------------------------------------------
// AppState entity
// ---------------------------------------------------------------------------

/// A chat named from a delegated thread's prompt (before engines and servers
/// named it for its task) shows the task in every list, tab and notification.
pub(crate) fn readable_title(chat: &mut Chat) {
    if let Some(title) = &chat.title {
        let read = zuse_protocol::presentation::intern_threads::without_delegation_header(title);
        if read != title {
            chat.title = (!read.trim().is_empty()).then(|| read.to_owned());
        }
    }
}

/// What the transcript says under one sent message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MessageNote {
    /// It ran on the chat's own settings, not the ones it named.
    pub settings_kept: bool,
    /// It ended badly: without running, or a newer message came after it.
    /// The newest one that ran is the notice over the composer instead.
    pub failed: Option<FailedNote>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailedNote {
    pub said: String,
    pub can_retry: bool,
    /// Not dismissed yet: it can be.
    pub open: bool,
}

/// A composer send whose doc command is queued but not yet executed by the
/// chat's host device — cleared when the host writes the user message back
/// into the transcript (same client-minted id as the [`AppState::echoes`]
/// dedup); past [`UNDELIVERED_GRACE_MS`] it surfaces as the explicit
/// failed/retry state instead.
///
/// Its delivery clock runs only while its computer can take it: a cloud
/// computer asleep, waking, starting or reconnecting stops the clock, and
/// its return starts the grace again from that moment
/// ([`AppState::sync_delivery_clocks`]). A wake is never "Not delivered"
/// (prod 2026-12-21: a ~2 minute wake used up the grace that started at
/// Send, so the message read "Not delivered" as the computer came back).
#[derive(Debug, Clone)]
struct RejectedPendingSend {
    command_id: String,
    reason: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingSend {
    message_id: String,
    /// When Send was pressed: the working line's timer base.
    started: DateTime<Utc>,
    rejected: Option<RejectedPendingSend>,
    retried_command_id: Option<String>,
    /// Where the delivery clock starts: Send, or the moment its computer
    /// last came back up.
    clock_from: DateTime<Utc>,
    /// Its computer has been coming up since then: the clock is stopped.
    away_since: Option<DateTime<Utc>>,
}

/// How long an unadopted send reads as Working/Sending (or Queued when the
/// path is degraded) before flipping to the EXPLICIT failed state with a
/// retry affordance. The old 30s overlay silently expired back to Idle with
/// no visible trace of the send at all — the exact hole the 2026-08-19
/// incident fell into.
pub const UNDELIVERED_GRACE_MS: i64 = 120_000;
/// How long a cloud computer may stay coming up (asleep, waking, starting,
/// reconnecting) while a message waits for it: the wake's own limit (150 s,
/// see `wake_cloud_computer`) plus [`UNDELIVERED_GRACE_MS`]. Only a computer
/// that never comes back reads as "Not delivered" with Retry, never
/// "Sending" forever; once it is back, the message gets its full grace.
pub const COMING_UP_GRACE_MS: i64 = 150_000 + UNDELIVERED_GRACE_MS;
/// How long a turn that completed keeps its working line while its reply
/// is still on its way here. A computer read through a relay (another
/// computer, a cloud Intern's) reports the turn settled before its
/// transcript frame lands; the line bridges that, never longer than this.
pub const REPLY_LANDING_MS: i64 = 15_000;
/// How long a message the computer has not answered yet keeps the working
/// line before its session says anything: the time a turn takes to start
/// (wake, admission, the agent starting). Past it, the session decides.
pub const REPLY_AWAIT_MS: i64 = 30_000;

/// The one-shot timer behind [`AppState::watch_clock_transitions`].
#[derive(Default)]
struct ClockTransitions {
    /// Re-arms the timer after every notify.
    observation: Option<gpui::Subscription>,
    /// The last time observers saw current state (a notify or a wake).
    checked_at: Option<DateTime<Utc>>,
    wake_at: Option<DateTime<Utc>>,
    task: Option<Task<()>>,
}

#[cfg(test)]
thread_local! {
    static TEST_CLOCK: std::cell::Cell<Option<DateTime<Utc>>> = const { std::cell::Cell::new(None) };
}

/// Wall-clock time for clock-driven state derivations. Tests pin it to the
/// simulated executor's timeline with [`TestClock`].
pub(crate) fn clock_now() -> DateTime<Utc> {
    #[cfg(test)]
    if let Some(now) = TEST_CLOCK.with(std::cell::Cell::get) {
        return now;
    }
    Utc::now()
}

/// A send's attachment-upload leg in flight. `done` is bumped by the upload
/// task per completed chunk (binary bytes); the working label reads it every
/// paint (the spinner already animates each frame), so no notify plumbing is
/// needed. A slow upload renders as "Uploading… N%" instead of a
/// hang-indistinguishable "Sending…" (2026-08-18 user report).
pub struct UploadProgress {
    done: std::sync::Arc<std::sync::atomic::AtomicU64>,
    total: u64,
}

pub(crate) const CANVAS_PANEL_PREFIX: &str = "space-canvas:";

/// Per-space key for new-session-canvas chrome (terminal tabs, panel flags).
pub fn canvas_panel_key(space_id: Option<&str>) -> String {
    format!("{CANVAS_PANEL_PREFIX}{}", space_id.unwrap_or(""))
}

/// What opening a prompt link gave: its draft, or why there is none.
pub(crate) type OpenedPromptLink =
    Result<zuse_protocol::prompt_link::PromptLink, zuse_protocol::prompt_link::PromptLinkError>;

/// The comparison key is lossy (case, port, transport). Never use it as
/// the clone endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MissingRepository {
    pub key: String,
    pub clone_url: String,
}

impl MissingRepository {
    pub(crate) fn new(identity: &str, endpoint: Option<&str>) -> Option<Self> {
        use zuse_protocol::presentation::repository_key;
        let key = repository_key(identity)?;
        let source = endpoint
            .filter(|url| repository_key(url).as_ref() == Some(&key))
            .unwrap_or(identity)
            .trim();
        let clone_url = if source.contains("://") || source.starts_with("git@") {
            source.to_owned()
        } else {
            let path = source.trim_end_matches('/');
            let suffix = if path.to_ascii_lowercase().ends_with(".git") {
                ""
            } else {
                ".git"
            };
            format!("https://{path}{suffix}")
        };
        Some(Self { key, clone_url })
    }
}

/// The new-session canvas's project/device pick, see [`AppState::canvas_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CanvasTarget {
    missing_repository: Option<MissingRepository>,
    space: Option<String>,
    no_project: bool,
    device: Option<String>,
}

/// How long a row removed here stays hidden from older queue frames.
const REMOVED_QUEUED_GRACE_MS: i64 = 10_000;
/// How long an echo a transcript frame confirmed comes back if a newer
/// transcript copy lacks its message.
const CONFIRMED_ECHO_GRACE_MS: i64 = 30_000;

/// A message the user queued in a cloud chat, shown in the queue the moment
/// it is sent, until the server's records know it: its record then says
/// whether it still waits.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OptimisticQueued {
    pub item: zuse_doc::QueuedMessage,
    /// The transcript id the message takes when it is sent.
    pub message_id: String,
}

/// Registry frames arrive in order and never lag for good: a change holds
/// until a frame agrees.
impl overlay::Record for Chat {
    const POLICY: overlay::Policy = overlay::Policy {
        created: None,
        archived: None,
    };
    fn key(&self) -> &str {
        &self.id
    }
    fn archived(&self) -> bool {
        self.archived
    }
    fn set_archived(&mut self, archived: bool, _: &Self) {
        self.archived = archived;
    }
}

/// Root application state. Reducer methods (`apply_*`, [`Self::session_for`], …)
/// are plain `&mut self` functions so tests construct the struct directly; gpui
/// glue ([`Self::bootstrap`], [`Self::select_chat`]) layers subscriptions on top.
pub struct AppState {
    /// The workspace on screen and every workspace's last look.
    foreground: foreground::Foreground,
    pub workspace_switch_requested: bool,
    pub workspace_content_revoked: bool,
    pub interns: Vec<zuse_protocol::interns::Intern>,
    intern_watches: HashMap<String, Task<()>>,
    pub(crate) cloud_intern_workspaces: HashMap<String, String>,
    pub(crate) cloud_intern_snapshots: HashMap<String, zuse_protocol::interns::InternSnapshot>,
    /// Each cloud Intern's own computer (its workspace row), by Intern. These
    /// are never chats: the cloud sidebar never lists them.
    pub(crate) cloud_intern_computers: HashMap<String, serde_json::Value>,
    cloud_intern_watch: Option<Task<()>>,
    cloud_intern_scope: Option<foreground::WorkspaceKey>,
    /// The account's cloud Intern computers have been listed for the current
    /// scope at least once; until then the account may have cloud Interns
    /// this app has not seen yet.
    cloud_interns_listed: bool,
    /// The cloud conversations and Interns this app learned are gone (see
    /// [`Self::conversation_gone`]).
    ended: conversation_end::EndedConversations,
    /// Devices whose Intern list has arrived since the runtime started.
    interns_loaded: HashSet<String>,
    /// When the Intern watches started, bounding how long unloaded lists
    /// may hide `intern-` conversations.
    interns_watching_since: Option<std::time::Instant>,
    pub connection: ConnectionStatus,
    /// An attached remote workspace remains readable during transport recovery.
    pub(crate) remote_reconnecting: bool,
    boot_attempt: BootAttempt,
    /// Fixed data boundary of the attached engine. Authentication may change
    /// in place, but changing this scope requires assembling a new runtime.
    pub workspace_scope: Option<WorkspaceScope>,
    /// Auth stream value; `None` until the engine reports one (M4).
    pub auth: Option<AuthState>,
    /// The app's signed-in Zuse account, shared by every state: identity for
    /// cloud features, independent of device/workspace auth (see
    /// [`cloud_account`]).
    account: cloud_account::SignedInAccount,
    /// The last account update this state applied.
    account_seen: u64,
    /// Applies account updates to this state (see
    /// [`Self::follow_cloud_account`]).
    account_observation: Option<gpui::Subscription>,
    /// This computer's way into the app's shared cloud catalogs.
    cloud_feed: cloud_sidebar::Feed,
    /// The signed-in account's Cloud subscription; see [`Self::cloud_access`].
    cloud_plan: cloud_plan::Plan,
    /// The account watches (status, cloud sidebar, plan) and the engine they
    /// run on. Only this computer's state runs them, on its own engine.
    cloud_watches: Option<(EngineHandle, Vec<Task<()>>)>,
    /// When this computer's projects, chats and transcript were last kept
    /// current by a live connection, once it is not (see
    /// `crate::computers::Freshness`). Losing the connection keeps them.
    pub(crate) cached_as_of: Option<DateTime<Utc>>,
    /// What this window calls the computer this state belongs to, for one
    /// that is not this computer. Names its own device until the device
    /// list says otherwise (an offline computer may never send it).
    pub(crate) computer_label: Option<String>,
    pub devices: Vec<Device>,
    pub project_creations: HashMap<String, Vec<zuse_protocol::project_creation::ProjectCreation>>,
    project_creation_watches: HashMap<String, Option<Task<()>>>,
    // Last published device presentation. Heartbeats refresh the underlying
    // timestamps without invalidating every view when no displayed value changed.
    device_presentation: Option<Vec<(Device, bool, String)>>,
    // Presence ticks also retire stale remote session indicators. Remember
    // their last published appearance even when the device rows stay online.
    session_presence_presentation: Vec<(Indicator, u32, u32)>,
    /// Live edge posture (WatchConnectivity): drives the connection pill,
    /// composer honesty ("will queue"), and the Queued send badges.
    pub connectivity: zuse_protocol::Connectivity,
    /// Whether this runtime's connectivity watch has delivered its first
    /// frame. The default `Disabled` value is only a placeholder and must not
    /// seed notification decisions before the watch is authoritative.
    pub(crate) connectivity_observed: bool,
    /// Sorted (see [`sort_spaces`]).
    pub spaces: Vec<Space>,
    /// Sorted (see [`sort_chats`]); includes archived rows — views filter.
    pub chats: Vec<Chat>,
    /// Chats created, archived or restored here that the registry has not
    /// confirmed: a new conversation awaiting its first registry frame, a
    /// fork whose RPC beat its row, a cloud conversation its computer has
    /// not installed yet, an archive in flight. Each shows over
    /// [`Self::chats`] until a frame confirms it.
    chat_changes: overlay::Overlay<Chat>,
    pub(crate) runtime_generation: u64,
    /// Foreground namespace admitted by a confirmed workspace switch. Initial
    /// identity discovery and reconnects must not rekey live drafts or panes.
    /// Retained through runtime replacement until the next workspace switch.
    pub(crate) workspace_presentation_scope: Option<String>,
    pub(crate) chat_configuration: crate::chat_configuration::ChatConfiguration,
    /// This side chat's state holds its chat as created and it was started
    /// by hand: nothing has minted it, no registry row, no doc, until its
    /// first send.
    unsaved_side_chat: bool,
    /// Whose drafts these are, when this state can't tell itself (a side
    /// chat's; see `composer::draft_disk`).
    pub(crate) draft_home: Option<crate::composer::draft_disk::Home>,
    pub sessions: Vec<Session>,
    keep_awake: Option<zuse_protocol::keep_awake::KeepAwakeStatus>,
    compact_idle: compact_idle::CompactIdle,
    /// Chats whose background work finished while they were not open: they
    /// read as done until opened, like a turn that finished out of sight.
    background_settled: HashSet<String>,
    /// Synced user/org sidebar pin state. Local workspaces deliberately ignore
    /// this and continue reading their device-local settings entry.
    pub sidebar_preferences: SidebarPreferencesState,
    /// Optimistic attention writes awaiting engine confirmation, keyed by
    /// target. Each is shown at once, overlaid on [`Self::sidebar_preferences`],
    /// and cleared when the engine confirms it, rejects it, or its base moves.
    attention_overlay: std::collections::HashMap<zuse_protocol::AttentionTarget, PendingAttention>,
    /// Watch entries with the overlay applied: what every attention query reads.
    attention_entries: Vec<zuse_protocol::AttentionEntry>,
    /// The engine delivered attention state for this scope at least once.
    /// Until then alerts stay silent (baselines still advance) so a quiet
    /// thread can't chime in the gap after connecting.
    attention_ready: bool,
    session_presentation: Option<Vec<Session>>,
    /// The project the new-session canvas mints into. Healed by
    /// [`Self::apply_spaces`] when the row vanishes; selecting a chat implies
    /// its project.
    pub selected_space: Option<String>,
    /// Deliberate "Don't work in a project" pick: while set, the canvas mints
    /// project-less sessions (cwd `~` on the picked device) and
    /// [`Self::selected_space_row`] reads as `None` — healing must NOT
    /// re-select a project underneath it.
    pub no_project: bool,
    /// The composer's device pick — where project-less sessions run, and the
    /// device whose projects the project picker lists. `None` falls back to
    /// the local device.
    pub selected_device: Option<String>,
    /// The new-session canvas's own target, set aside while a chat is open
    /// (a chat implies ITS project/device) and put back on return, so the
    /// canvas always reopens where the user left it.
    pub(crate) canvas_target: Option<CanvasTarget>,
    pub(crate) cloud_project: Option<serde_json::Value>,
    /// A repository picked on a device without a checkout. No cwd is safe yet.
    pub(crate) missing_repository: Option<MissingRepository>,
    /// This state renders a cloud computer's chat: its engine runs on that
    /// computer, so the paths it names are never on this desktop's disk even
    /// though they match the engine's own device id.
    pub(crate) hosted_on_cloud_computer: bool,
    /// This state talks to another paired/remote computer's engine: the paths
    /// it names live on that computer, never on this desktop's disk, even
    /// though `local_device_id` matches that engine's own device id.
    pub(crate) hosted_on_remote_computer: bool,
    /// Wake requests for this cloud computer from views that need it awake
    /// (a file tab opened while it sleeps). The conversation that owns the
    /// computer answers each new request once.
    pub(crate) cloud_wake_requests: u64,
    /// Retry requests for this cloud conversation's computer (the
    /// composer's Retry or Refresh access). Its connection belongs to the
    /// conversation, which opens it again on each new request.
    pub(crate) cloud_retry_requests: u64,
    /// The computer's availability, as the conversation that owns it
    /// publishes it. Online with its tools unconnected (the connection is
    /// opening, or closed meanwhile), a file waiting on it is loading, never
    /// waking.
    pub(crate) cloud_computer: CloudAvailability,
    initial_cloud_chat: Option<String>,
    pub(crate) pending_cloud_resume: Option<(String, String, bool)>,
    /// Where chats of this computer were handed off, once read (`None`:
    /// they weren't). A chat that moved takes no messages here.
    pub(crate) chat_moves: HashMap<String, Option<zuse_protocol::handoff::LocalMove>>,
    pub selected_chat: Option<String>,
    /// Boot auto-select happened (or a manual selection superseded it).
    pub auto_selected: bool,
    /// First chats / spaces watch frame has landed — device-local state that
    /// prunes against the doc (open tabs, the sidebar space filter) must not
    /// judge by the empty pre-sync lists.
    pub chats_synced: bool,
    pub(crate) vanished_chats: HashSet<String>,
    pub spaces_synced: bool,
    pending_deep_link: Option<crate::links::ConversationDeepLink>,
    cloud_deep_link: Option<String>,
    deep_link_notice: Option<String>,
    /// A prompt link that was opened, for the window to turn into a draft.
    pending_prompt_link: Option<OpenedPromptLink>,
    /// Joined transcript of the selected chat (continuations folded engine-side).
    pub transcript: Vec<SessionMessageEntry>,
    /// The selected chat's pending-message queue — what was typed while the
    /// agent was busy, in the order it will be sent. Device-agnostic: the
    /// chat's doc holds them (every device sees the same queue).
    pub queue: Vec<zuse_doc::QueuedMessage>,
    /// The queue the chat's host last reported (a cloud chat's: the server's
    /// records of its waiting messages); [`Self::queue`] adds the messages
    /// this app sent that it doesn't list yet.
    host_queue: Vec<zuse_doc::QueuedMessage>,
    /// Those of its rows nobody wrote: delivered like the others, never
    /// listed as this person's.
    internal_queued: HashSet<String>,
    /// Cloud messages queued from this app, per chat, until the server's
    /// records know them (see [`OptimisticQueued`]).
    optimistic_queue: HashMap<String, Vec<OptimisticQueued>>,
    /// Rows this app just removed, by id and removal time: a queue frame
    /// read before the removal can't bring them back.
    removed_queued: HashMap<String, i64>,
    /// The transcript message id of each row the cloud queue lists, by queue
    /// id. A cloud row's queue id can differ from the message it sends.
    queued_message_ids: HashMap<String, String>,
    /// Whether Stop holds the chat's queue, as its host reports it:
    /// `(chat id, paused)`. Hosts that don't report it leave this unset.
    queue_paused: Option<(String, bool)>,
    /// What the chat in front says under a sent message, by message id. The
    /// server's records say so.
    pub(crate) message_notes: HashMap<String, MessageNote>,
    pub context_usage: Option<zuse_protocol::ContextUsage>,
    pub(crate) thread_goal: Option<zuse_protocol::ThreadGoal>,
    /// The last time the selected chat went back to an earlier message, while
    /// its computer can still undo it.
    pub(crate) rewind: Option<zuse_protocol::rewind::RewindMark>,
    /// The message "Edit from here" is working on.
    pub(crate) going_back_to: Option<String>,
    /// The selected chat has a transcript from a `WatchDocMessages` reset
    /// (including a retained reset from an earlier visit). An
    /// empty transcript is otherwise indistinguishable from the pre-replay
    /// gap after selection, where optimistic echoes may already be visible.
    pub transcript_replayed: bool,
    transcript_history: NativeHistory,
    transcript_baselines: HashMap<String, Arc<zuse_doc::TranscriptBaseline>>,
    transcript_cache: std::collections::VecDeque<CachedTranscript>,
    pub(crate) prepared_transcripts: HashMap<String, Arc<crate::transcript::PreparedTranscript>>,
    /// Changes only when transcript/optimistic content changes. Presence,
    /// catalogs and other app-state notifications need no row derivation.
    pub(crate) transcript_revision: u64,
    /// An answer the composer is moving into the transcript: the transcript
    /// lays out its landing row from the click (`crate::question_card`).
    pub(crate) answer_in_flight: Option<crate::question_card::AnswerInFlight>,
    /// Changes whenever an input of [`Self::file_link_roots`] does — chat
    /// rows, projects, this device's id — so views can memoize the roots.
    pub(crate) link_roots_revision: u64,
    /// Messages of the chat in front that ended without running: only the
    /// server's records have them ([`Self::unrun`]).
    unrun: Vec<SessionMessageEntry>,
    /// Optimistic user echoes per chat id, shown until the doc frame carrying
    /// the same message id arrives (client-minted ids make dedup exact).
    echoes: HashMap<String, Vec<SessionMessageEntry>>,
    /// Echoes a transcript frame confirmed, with the time it did, kept
    /// briefly in case a newer copy of the transcript lacks them (see
    /// [`Self::settle_echoes`]).
    confirmed_echoes: HashMap<String, Vec<(SessionMessageEntry, i64)>>,
    /// Send-in-flight overlay per chat id: a queued doc command the host
    /// hasn't executed yet (see [`Self::begin_pending_send`]).
    pending_sends: HashMap<String, PendingSend>,
    pending_send_tasks: HashMap<String, Task<()>>,
    /// The in-flight send's attachment upload, when it has one.
    upload_progress: Option<UploadProgress>,
    /// Engine-side queued-attachment transfers by uploadId (`WatchTransfers`
    /// snapshots): real relay-leg progress for the sending thumbnail's
    /// percent ring, present exactly while bytes are moving.
    transfers: HashMap<String, (u64, u64)>,
    /// Written by the changes pane, read by the composer.
    review_comments: HashMap<String, Vec<ReviewComment>>,
    /// File surfaces whose editor-backed comments currently cite a buffer
    /// revision that has not reached disk yet. A chat remains blocked until
    /// every surface waiting on a workspace write has finished or cancelled.
    review_comment_flushes: HashMap<String, HashSet<u64>>,
    /// Context items staged per composer draft key, sent ahead of the text.
    context_items: HashMap<String, Vec<crate::context_items::ContextItem>>,
    /// This engine's device id (best-effort `LocalDevice` probe; `None` until
    /// the engine serves it — views degrade gracefully).
    pub local_device_id: Option<String>,
    /// Device-local agent CLI update lifecycle. Unlike `ListHarnesses`, this
    /// standing stream may be backed by subprocess and network probes.
    pub harness_updates: Vec<zuse_protocol::HarnessUpdateStatus>,
    /// Data directory (`ui-settings.json`, `composer-defaults.json`); set at
    /// bootstrap so child views can persist small preference files.
    pub data_dir: Option<PathBuf>,
    /// Notifies at clock-driven transitions (see [`Self::watch_clock_transitions`]).
    clock: ClockTransitions,
    engine: Option<EngineHandle>,
    /// The engine as long-lived cloud work holds it (see [`Controller`]).
    controller: Option<Controller>,
    pub(crate) desktop_analytics: zuse_analytics::desktop::Lifecycle,
    desktop_events: Option<tokio::sync::mpsc::Sender<DesktopAnalyticsMessage>>,
    pub(crate) desktop_epoch: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    desktop_delivery: Option<Task<()>>,
    connection_tasks: Vec<Task<()>>,
    watch_tasks: Vec<Task<()>>,
    /// Only listed remote computers enter this mode, never local or cloud tabs.
    pub(crate) sidebar_only: bool,
    /// Side chats and attached cloud tabs follow a single conversation rather
    /// than owning global catalog, desktop analytics, auth, or workspace-wide watches.
    pub(crate) single_chat_only: bool,
    detail_tasks: Vec<Task<()>>,
    deferred_git: Option<Task<()>>,
    transcript_task: Option<Task<()>>,
    change_requests: ChangeRequestClientState,
    /// Line totals of the checkout diffs the Changes pane has watched, kept
    /// without their patches so sidebar rows can show a session's size.
    pub checkout_diff_stats: Vec<CheckoutDiffStat>,
    change_request_tasks: HashMap<ChangeRequestWatchKey, Task<()>>,
    diff_stat_tasks: HashMap<Option<String>, Task<()>>,
    queue_task: Option<Task<()>>,
    /// SUBAGENT transcripts keyed by subagent doc id (the right pane's
    /// subagent tabs read these). Independent of `selected_chat`: a tab's
    /// feed must survive chat switches — the tab itself is what scopes it.
    sub_transcripts: HashMap<String, Vec<SessionMessageEntry>>,
    sub_history: HashMap<String, NativeHistory>,
    /// One watch task per live subagent doc (single-flight per key).
    /// Dropping a task cancels the engine-side watch and unpins the doc from
    /// the engine LRU — closing a tab MUST go through
    /// [`Self::unwatch_subagent_doc`].
    sub_watch_tasks: HashMap<String, Option<Task<()>>>,
}

/// Text/reasoning growth changes the transcript without changing session
/// status, tools, navigation, or composer state. Keep those frames local to
/// the affected transcript instead of rebuilding every app-state observer.
pub(crate) struct TranscriptTextChanged {
    pub doc_id: String,
}

/// Context-window occupancy updates only rebuild the composer/usage ring for
/// the affected conversation instead of forcing every AppState observer to redraw.
pub(crate) struct ContextUsageChanged {
    pub doc_id: String,
}

impl gpui::EventEmitter<TranscriptTextChanged> for AppState {}
impl gpui::EventEmitter<ContextUsageChanged> for AppState {}
impl gpui::EventEmitter<crate::links::GithubConfirmLink> for AppState {}
impl gpui::EventEmitter<crate::links::PairDeepLink> for AppState {}

/// The status a thread row shows when its conversations disagree: whichever
/// asks more of the user (input, then live work, then a failure, then an
/// unseen finish).
fn louder_indicator(a: ChatIndicator, b: ChatIndicator) -> ChatIndicator {
    let rank = |status| match status {
        ChatIndicator::AwaitingInput => 4,
        ChatIndicator::Working => 3,
        ChatIndicator::Errored => 2,
        ChatIndicator::Completed => 1,
        ChatIndicator::Idle => 0,
    };
    if rank(b) > rank(a) { b } else { a }
}

fn frame_touches_shell_state(frame: &TranscriptFrame) -> bool {
    match frame {
        TranscriptFrame::Reset { .. } => true,
        TranscriptFrame::Delta { upsert, .. } => upsert.iter().any(|entry| {
            entry.entry.parts.iter().any(|part| {
                matches!(
                    part,
                    zuse_doc::MessagePart::Input { .. } | zuse_doc::MessagePart::Error { .. }
                )
            })
        }),
    }
}

/// Each session's presence at `now` (the lease-dependent part of a frame).
fn session_presence_at(sessions: &[Session], now: DateTime<Utc>) -> Vec<(Indicator, u32, u32)> {
    sessions
        .iter()
        .map(|session| session_presence(session, now))
        .collect()
}

/// Device rows as rendered at `now`: the heartbeat timestamp only through its
/// online state and last-seen label.
fn device_presentation_at(devices: &[Device], now: DateTime<Utc>) -> Vec<(Device, bool, String)> {
    devices
        .iter()
        .map(|device| {
            let mut metadata = device.clone();
            metadata.last_seen_at = None;
            (
                metadata,
                crate::settings::devices::device_online(device.last_seen_at, now),
                crate::settings::devices::format_last_seen(device.last_seen_at, now),
            )
        })
        .collect()
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        let account = cloud_account::SignedInAccount::app();
        Self {
            account_seen: account.last_change().revision,
            account,
            account_observation: None,
            foreground: Default::default(),
            interns: Vec::new(),
            intern_watches: HashMap::new(),
            cloud_intern_workspaces: HashMap::new(),
            cloud_intern_snapshots: HashMap::new(),
            cloud_intern_computers: HashMap::new(),
            cloud_intern_watch: None,
            cloud_intern_scope: None,
            cloud_interns_listed: false,
            ended: Default::default(),
            interns_loaded: HashSet::new(),
            interns_watching_since: None,
            connection: ConnectionStatus::Connecting,
            remote_reconnecting: false,
            boot_attempt: BootAttempt::default(),
            workspace_scope: None,
            workspace_switch_requested: false,
            workspace_content_revoked: false,
            auth: None,
            cloud_feed: Default::default(),
            cloud_plan: Default::default(),
            cloud_watches: None,
            cached_as_of: None,
            computer_label: None,
            devices: Vec::new(),
            project_creations: HashMap::new(),
            project_creation_watches: HashMap::new(),
            device_presentation: None,
            session_presence_presentation: Vec::new(),
            connectivity: zuse_protocol::Connectivity::default(),
            connectivity_observed: false,
            spaces: Vec::new(),
            chats: Vec::new(),
            chat_changes: Default::default(),
            runtime_generation: 0,
            workspace_presentation_scope: None,
            chat_configuration: Default::default(),
            unsaved_side_chat: false,
            draft_home: None,
            sessions: Vec::new(),
            keep_awake: None,
            compact_idle: Default::default(),
            background_settled: HashSet::new(),
            sidebar_preferences: SidebarPreferencesState::default(),
            attention_overlay: std::collections::HashMap::new(),
            attention_entries: Vec::new(),
            attention_ready: false,
            session_presentation: None,
            selected_space: None,
            no_project: false,
            selected_device: None,
            canvas_target: None,
            cloud_project: None,
            missing_repository: None,
            hosted_on_cloud_computer: false,
            hosted_on_remote_computer: false,
            cloud_wake_requests: 0,
            cloud_retry_requests: 0,
            cloud_computer: CloudAvailability::default(),
            initial_cloud_chat: None,
            selected_chat: None,
            pending_cloud_resume: None,
            chat_moves: HashMap::new(),
            transcript: Vec::new(),
            queue: Vec::new(),
            host_queue: Vec::new(),
            internal_queued: HashSet::new(),
            optimistic_queue: HashMap::new(),
            message_notes: HashMap::new(),
            removed_queued: HashMap::new(),
            queued_message_ids: HashMap::new(),
            queue_paused: None,
            context_usage: None,
            thread_goal: None,
            rewind: None,
            going_back_to: None,
            transcript_replayed: false,
            transcript_history: NativeHistory::default(),
            transcript_baselines: HashMap::new(),
            transcript_cache: Default::default(),
            prepared_transcripts: HashMap::new(),
            transcript_revision: 0,
            answer_in_flight: None,
            link_roots_revision: 0,
            unrun: Vec::new(),
            echoes: HashMap::new(),
            confirmed_echoes: HashMap::new(),
            pending_sends: HashMap::new(),
            pending_send_tasks: HashMap::new(),
            upload_progress: None,
            transfers: HashMap::new(),
            review_comments: HashMap::new(),
            review_comment_flushes: HashMap::new(),
            context_items: HashMap::new(),
            local_device_id: None,
            harness_updates: Vec::new(),
            data_dir: None,
            clock: ClockTransitions::default(),
            engine: None,
            controller: None,
            desktop_analytics: Default::default(),
            desktop_events: None,
            desktop_epoch: Default::default(),
            desktop_delivery: None,
            connection_tasks: Vec::new(),
            watch_tasks: Vec::new(),
            sidebar_only: false,
            single_chat_only: false,
            detail_tasks: Vec::new(),
            deferred_git: None,
            transcript_task: None,
            change_requests: ChangeRequestClientState::default(),
            checkout_diff_stats: Vec::new(),
            change_request_tasks: HashMap::new(),
            diff_stat_tasks: HashMap::new(),
            queue_task: None,
            sub_transcripts: HashMap::new(),
            sub_history: HashMap::new(),
            sub_watch_tasks: HashMap::new(),
            auto_selected: false,
            chats_synced: false,
            vanished_chats: HashSet::new(),
            spaces_synced: false,
            pending_deep_link: None,
            cloud_deep_link: None,
            deep_link_notice: None,
            pending_prompt_link: None,
        }
    }

    /// The selected chat, or `""` on the new-chat canvas. Identical to the
    /// composer's own attachment/draft key, so a comment written before the
    /// first send survives the chat being minted.
    pub fn composer_key(&self) -> String {
        self.selected_chat.clone().unwrap_or_default()
    }

    /// Per-session chrome key (terminal tabs, panel open flags). Real chats
    /// use the chat id; the new-session canvas is per-space so two projects
    /// don't share one drawer.
    pub fn panel_session_key(&self) -> String {
        match self.selected_chat.as_deref() {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => canvas_panel_key(self.selected_space.as_deref()),
        }
    }

    /// Optional `OpenTerminal` cwd. Existing chats leave this unset so the
    /// engine reads the chat row. The canvas has no row yet — pass the
    /// selected project's folder. When the project id is known but the
    /// WatchSpaces row has not landed, leave cwd unset: `chatId` is
    /// `space-canvas:{spaceId}` and the engine resolves the folder. Only
    /// a deliberate project-less canvas sends `~`.
    pub fn terminal_open_cwd(&self) -> Option<String> {
        self.terminal_open_cwd_for(&self.panel_session_key())
    }

    /// [`Self::terminal_open_cwd`] for a specific panel key (the tab being
    /// opened, which matches the selected session).
    pub fn terminal_open_cwd_for(&self, session_key: &str) -> Option<String> {
        let Some(space_id) = session_key.strip_prefix(CANVAS_PANEL_PREFIX) else {
            return None;
        };
        if space_id.is_empty() || self.no_project {
            return Some("~".to_string());
        }
        self.spaces
            .iter()
            .find(|space| space.id == space_id)
            .map(|space| space.path.clone())
            .filter(|path| !path.trim().is_empty())
    }

    pub(crate) fn project_blocks_execution(&self) -> bool {
        self.missing_repository.is_some()
            || self
                .selected_project_creation()
                .is_some_and(|op| op.blocks_execution())
    }

    /// Creation state belongs to the conversation's project, or the new-thread canvas.
    pub fn selected_project_creation(
        &self,
    ) -> Option<&zuse_protocol::project_creation::ProjectCreation> {
        let space = if let Some(chat) = self.selected_chat_row() {
            let id = chat.space_id.as_ref()?;
            self.spaces.iter().find(|space| &space.id == id)?
        } else {
            self.selected_space_row()?
        };
        self.project_creations
            .get(&space.device_id)?
            .iter()
            .find(|op| op.destination == space.path)
    }

    pub fn watch_project_creations(&mut self, device: String, cx: &mut Context<Self>) {
        if self.project_creation_watches.contains_key(&device) {
            return;
        }
        let Some(engine) = self.engine.clone().filter(|_| !self.sidebar_only) else {
            self.project_creation_watches.insert(device, None);
            return;
        };
        let params = if self.local_device_id.as_ref() == Some(&device) {
            serde_json::json!({})
        } else {
            serde_json::json!({"targetDeviceId": device})
        };
        let target = device.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut backoff = WatchBackoff::default();
            loop {
                if !engine.same_connection(&engine.current_connection()) {
                    return;
                }
                match engine
                    .client()
                    .subscribe_checked(zuse_protocol::project_creation::WATCH, params.clone())
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            let Ok(operations) = serde_json::from_value::<
                                Vec<zuse_protocol::project_creation::ProjectCreation>,
                            >(value) else {
                                continue;
                            };
                            backoff.received_frame();
                            if this
                                .update(cx, |state, cx| {
                                    if state
                                        .engine()
                                        .is_some_and(|current| current.same_connection(&engine))
                                        && state.project_creations.get(&target) != Some(&operations)
                                    {
                                        state.project_creations.insert(target.clone(), operations);
                                        Self::apply_clone_remotes(
                                            &mut state.spaces,
                                            &state.project_creations,
                                        );
                                        cx.notify();
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Err(RpcError::UnknownMethod(_)) => return,
                    Err(_) => {}
                }
                if !backoff.retry(&engine, cx.background_executor()).await {
                    return;
                }
            }
        });
        self.project_creation_watches.insert(device, Some(task));
    }

    /// Device to address terminal RPCs at, when it isn't this engine.
    /// Canvas keys resolve through the project row or the projectless device pick.
    pub fn terminal_target_device(&self, session_key: &str) -> Option<String> {
        let device = if let Some(space_id) = session_key.strip_prefix(CANVAS_PANEL_PREFIX) {
            if space_id.is_empty() {
                self.selected_device
                    .clone()
                    .or_else(|| self.local_device_id.clone())?
            } else {
                self.spaces
                    .iter()
                    .find(|space| space.id == space_id)?
                    .device_id
                    .clone()
            }
        } else {
            self.chats
                .iter()
                .find(|chat| chat.id == session_key)?
                .device_id
                .clone()
        };
        (self.local_device_id.as_deref() != Some(device.as_str())).then_some(device)
    }

    pub fn review_comments(&self, key: &str) -> &[ReviewComment] {
        self.review_comments
            .get(key)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn add_review_comment(&mut self, key: &str, comment: ReviewComment) {
        self.review_comments
            .entry(key.to_string())
            .or_default()
            .push(comment);
    }

    pub fn remove_review_comment(&mut self, key: &str, id: &str) {
        if let Some(list) = self.review_comments.get_mut(key) {
            list.retain(|c| c.id != id);
            if list.is_empty() {
                self.review_comments.remove(key);
                self.review_comment_flushes.remove(key);
            }
        }
    }

    /// Update only a staged comment's body. A stale editor must never recreate
    /// a comment that has already been removed or sent to the agent.
    pub fn update_review_comment_body(&mut self, key: &str, id: &str, body: String) {
        if let Some(comment) = self
            .review_comments
            .get_mut(key)
            .and_then(|comments| comments.iter_mut().find(|comment| comment.id == id))
        {
            comment.body = body;
        }
    }

    pub fn update_review_comment_line(&mut self, key: &str, id: &str, line: u32) {
        if let Some(comment) = self
            .review_comments
            .get_mut(key)
            .and_then(|comments| comments.iter_mut().find(|comment| comment.id == id))
        {
            comment.line = line;
        }
    }

    pub fn rename_review_comment_path(&mut self, key: &str, old_path: &str, new_path: &str) {
        if let Some(comments) = self.review_comments.get_mut(key) {
            for comment in comments
                .iter_mut()
                .filter(|comment| comment.is_file() && comment.path == old_path)
            {
                comment.path = new_path.to_string();
            }
        }
    }

    pub fn take_review_comments(&mut self, key: &str) -> Vec<ReviewComment> {
        self.review_comment_flushes.remove(key);
        self.review_comments.remove(key).unwrap_or_default()
    }

    pub(crate) fn draft_item_keys(&self) -> impl Iterator<Item = &str> {
        self.review_comments
            .keys()
            .chain(self.context_items.keys())
            .map(String::as_str)
    }

    pub fn context_items(&self, key: &str) -> &[crate::context_items::ContextItem] {
        self.context_items
            .get(key)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Stage `item` on `key`'s draft; an item from the same source replaces
    /// the earlier one in place.
    pub fn add_context_item(&mut self, key: &str, item: crate::context_items::ContextItem) {
        crate::context_items::upsert(self.context_items.entry(key.to_string()).or_default(), item);
    }

    pub fn remove_context_item(&mut self, key: &str, id: &str) {
        if let Some(list) = self.context_items.get_mut(key) {
            list.retain(|item| item.id != id);
            if list.is_empty() {
                self.context_items.remove(key);
            }
        }
    }

    pub fn take_context_items(&mut self, key: &str) -> Vec<crate::context_items::ContextItem> {
        self.context_items.remove(key).unwrap_or_default()
    }

    /// The draft under `from` moved to `to`: its notes go with it.
    pub(crate) fn rekey_draft_items(&mut self, from: &str, to: &str) {
        if let Some(comments) = self.review_comments.remove(from) {
            self.review_comments
                .entry(to.to_owned())
                .or_default()
                .extend(comments);
        }
        for item in self.take_context_items(from) {
            self.add_context_item(to, item);
        }
    }

    pub fn purge_review_comments(&mut self, key: &str) {
        self.review_comment_flushes.remove(key);
        self.review_comments.remove(key);
        self.context_items.remove(key);
    }

    pub fn begin_review_comment_flush(&mut self, key: &str, source: u64) {
        self.review_comment_flushes
            .entry(key.to_string())
            .or_default()
            .insert(source);
    }

    pub fn finish_review_comment_flush(&mut self, key: &str, source: u64) {
        let remove_key = self
            .review_comment_flushes
            .get_mut(key)
            .is_some_and(|sources| {
                sources.remove(&source);
                sources.is_empty()
            });
        if remove_key {
            self.review_comment_flushes.remove(key);
        }
    }

    pub fn review_comment_flush_pending(&self, key: &str) -> bool {
        self.review_comment_flushes.contains_key(key)
    }

    // ---- reducers (pure) ----

    pub(crate) fn apply_sidebar_preferences(&mut self, value: SidebarPreferencesState) -> bool {
        let first = !self.attention_ready;
        self.attention_ready = true;
        if value.revision < self.sidebar_preferences.revision {
            return false;
        }
        let changed = value != self.sidebar_preferences || first;
        self.sidebar_preferences = value;
        let reconciled = self.reconcile_attention_overlay();
        self.refresh_attention_entries();
        changed || reconciled
    }

    // ---- attention (Snooze/Settle) ----

    /// Forget pins and attention when the runtime (account/organization
    /// scope) is replaced: nothing carries across, and alerts stay silent
    /// until the new scope's state arrives.
    fn clear_sidebar_preferences(&mut self) {
        self.sidebar_preferences = SidebarPreferencesState::default();
        self.attention_overlay.clear();
        self.attention_entries.clear();
        self.attention_ready = false;
    }

    fn refresh_attention_entries(&mut self) {
        let mut entries = self.sidebar_preferences.attention.clone();
        for (target, pending) in &self.attention_overlay {
            match entries.iter_mut().find(|e| &e.target == target) {
                Some(entry) => entry.policy = pending.policy.clone(),
                None => entries.push(zuse_protocol::AttentionEntry {
                    target: target.clone(),
                    policy: pending.policy.clone(),
                }),
            }
        }
        self.attention_entries = entries;
    }

    /// Drop optimistic writes the engine has settled: an entry survives only
    /// while the stored policy still matches the base it was written against
    /// (so a confirmed write, a rejection learned from a snapshot, or a change
    /// from another device all clear it). Returns whether anything changed.
    fn reconcile_attention_overlay(&mut self) -> bool {
        let stored = &self.sidebar_preferences.attention;
        let before = self.attention_overlay.len();
        self.attention_overlay.retain(|target, pending| {
            zuse_protocol::attention::policy_for(stored, target).map(|p| p.change_id().to_owned())
                == pending.expected
        });
        self.attention_overlay.len() != before
    }

    /// Show a new choice at once and return the conditional change to send.
    /// It is written against the engine's stored base, so a reply or a later
    /// snapshot can always settle it.
    pub(crate) fn begin_attention_change(
        &mut self,
        target: &zuse_protocol::AttentionTarget,
        policy: zuse_protocol::AttentionPolicy,
    ) -> zuse_protocol::AttentionChange {
        let expected =
            zuse_protocol::attention::policy_for(&self.sidebar_preferences.attention, target)
                .map(|p| p.change_id().to_owned());
        self.attention_overlay.insert(
            target.clone(),
            PendingAttention {
                change_id: policy.change_id().to_owned(),
                expected: expected.clone(),
                policy: policy.clone(),
            },
        );
        self.refresh_attention_entries();
        zuse_protocol::AttentionChange {
            target: target.clone(),
            policy,
            expected_change_id: expected,
        }
    }

    /// Record the engine's answer to an optimistic change. `keep` holds the
    /// overlay (an unknown outcome that may still land); otherwise it clears,
    /// reverting to whatever the engine shows. A confirmed reply's snapshot is
    /// applied here.
    pub(crate) fn resolve_attention_change(
        &mut self,
        change_id: &str,
        keep: bool,
        reply: Option<SidebarPreferencesState>,
    ) {
        if let Some(value) = reply {
            self.apply_sidebar_preferences(value);
        }
        if !keep {
            self.attention_overlay
                .retain(|_, pending| pending.change_id != change_id);
        }
        self.refresh_attention_entries();
    }

    /// Whether an optimistic change for this target is still in flight.
    pub(crate) fn attention_change_pending(&self, target: &zuse_protocol::AttentionTarget) -> bool {
        self.attention_overlay.contains_key(target)
    }

    /// Whether this exact optimistic change is still in flight. Matching the
    /// change id (not just the target) avoids a stale timer reporting a newer
    /// change for the same target as unconfirmed.
    pub(crate) fn attention_change_is_pending(
        &self,
        target: &zuse_protocol::AttentionTarget,
        change_id: &str,
    ) -> bool {
        self.attention_overlay
            .get(target)
            .is_some_and(|pending| pending.change_id == change_id)
    }

    /// This scope's attention state arrived; writes are based on it.
    pub fn attention_ready(&self) -> bool {
        self.attention_ready
    }

    /// The stored (engine-confirmed) policies, without pending choices.
    pub fn stored_attention(&self) -> &[zuse_protocol::AttentionEntry] {
        &self.sidebar_preferences.attention
    }

    /// The stored policy for a target as this client currently shows it.
    pub fn attention_policy(
        &self,
        target: &zuse_protocol::AttentionTarget,
    ) -> Option<&zuse_protocol::AttentionPolicy> {
        zuse_protocol::attention::policy_for(&self.attention_entries, target)
    }

    pub fn attention_entries(&self) -> &[zuse_protocol::AttentionEntry] {
        &self.attention_entries
    }

    /// Whether the connected engine stores attention choices.
    pub fn attention_supported(&self) -> bool {
        self.engine().is_some_and(|engine| {
            engine
                .engine_info()
                .supports(zuse_protocol::capabilities::THREAD_ATTENTION_V1)
        })
    }

    pub fn attention_view(&self) -> zuse_protocol::AttentionView<'_> {
        zuse_protocol::AttentionView {
            chats: &self.chats,
            interns: &self.interns,
            entries: &self.attention_entries,
            bindings: &self.sidebar_preferences.intern_bindings,
            sessions: &self.sessions,
        }
    }

    /// An explicit choice (own, captain's or parent's) silences this chat.
    pub fn attention_quiet(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        self.attention_view().quiet(chat_id, now)
    }

    /// The stable target a chat's Snooze/Settle/Reopen acts on.
    pub fn attention_target(&self, chat_id: &str) -> Option<zuse_protocol::AttentionTarget> {
        self.attention_view().target(chat_id)
    }

    /// The one human-alert gate (sounds, banners, badges), with the
    /// fingerprint notification baselines reseed on. Silent until this
    /// scope's attention state arrived.
    pub fn attention_alert_gate(
        &self,
        chat_id: &str,
        now: DateTime<Utc>,
    ) -> zuse_protocol::notifications::AlertGate {
        let mut gate = self.attention_view().alert_gate(chat_id, now);
        if !self.attention_ready && self.attention_supported() {
            gate.allowed = false;
        }
        gate
    }

    pub fn attention_alerts(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        self.attention_alert_gate(chat_id, now).allowed
    }

    /// The quiet label a chat shows in its header and in search, if any.
    pub fn attention_label(&self, chat_id: &str, now: DateTime<Utc>) -> Option<String> {
        let source = self.attention_view().quiet_source(chat_id, now)?;
        let policy = self.attention_policy(&source)?;
        Some(attention_label(policy.state(now), now))
    }

    /// Show `chat_id` archived (or restored) at once. Returns the write to
    /// send, or `None` when nothing needs sending; one writer per chat sends
    /// rapid toggles in turn (see [`Self::finish_chat_archive`]), and
    /// archiving different chats never cancels an earlier request.
    pub(crate) fn begin_chat_archive(
        &mut self,
        chat_id: &str,
        archived: bool,
    ) -> Option<overlay::Write> {
        self.chat_changes
            .archive(&mut self.chats, chat_id, archived)
    }

    /// A restore on another surface supersedes this projection. Its own RPC
    /// and watch updates now own the row, including any failure recovery.
    pub(crate) fn clear_chat_archive_intent(&mut self, chat_id: &str) {
        self.chat_changes
            .take_back_archive(&mut self.chats, chat_id);
    }

    /// The engine answered `write`. Returns the newer write for the same
    /// writer to send next; a failure puts the row back.
    pub(crate) fn finish_chat_archive(
        &mut self,
        chat_id: &str,
        write: overlay::Write,
        succeeded: bool,
    ) -> Option<overlay::Write> {
        self.chat_changes
            .settle(&mut self.chats, chat_id, write, succeeded)
    }

    /// Whether `chat_id` shows restored before its computer has finished
    /// restoring it, which can take a while (its worktree is recreated) and
    /// refuses messages until then. A thread's chats are restored with it.
    pub(crate) fn chat_restoring(&self, chat_id: &str) -> bool {
        self.chat_changes.restoring(chat_id)
            || self
                .chats
                .iter()
                .find(|chat| chat.id == chat_id)
                .is_some_and(|chat| self.chat_changes.restoring(chat.thread_id()))
    }

    /// `chat` was created here: list it now and keep it listed until a
    /// registry frame has it.
    pub(crate) fn note_created_chat(&mut self, chat: Chat) {
        self.chat_changes.create(&mut self.chats, chat);
    }

    /// The chat created here, until a registry frame lists it.
    pub(crate) fn created_chat(&self, id: &str) -> Option<&Chat> {
        self.chat_changes.created(id)
    }

    /// Reconcile a pending row only with a direct read from its owning host.
    /// An omitted watch row alone may predate creation.
    pub(crate) fn reconcile_pending_thread_conversation(
        &mut self,
        id: &str,
        current: Option<Chat>,
    ) -> bool {
        let Some(pending) = self.chat_changes.created(id) else {
            return false;
        };
        if current
            .as_ref()
            .is_some_and(|chat| chat.thread_id == pending.thread_id && !chat.archived)
        {
            return false;
        }
        self.chat_changes.drop_created(|chat| chat.id == id);
        let mut chats = self.chats.clone();
        chats.retain(|chat| chat.id != id);
        if let Some(chat) = current {
            chats.push(chat);
        }
        self.apply_chats(chats)
    }

    /// Returns whether anything observable changed. The engine re-publishes
    /// identical lists (presence and sync churn elsewhere in the doc), and
    /// each notify re-renders the whole shell.
    pub fn apply_chats(&mut self, mut chats: Vec<Chat>) -> bool {
        if self.workspace_content_revoked {
            return false;
        }
        let mut changed = self.chat_changes.merge(&mut chats, true);
        self.overlay_chat_configuration(&mut chats);
        chats.iter_mut().for_each(readable_title);
        sort_chats(&mut chats);
        if !self.chats_synced || self.chats != chats {
            changed = true;
            let link_roots_changed =
                !self.chats_synced || chat_link_roots_changed(&self.chats, &chats);
            let live: HashSet<&str> = chats.iter().map(|chat| chat.id.as_str()).collect();
            self.vanished_chats.retain(|id| !live.contains(id.as_str()));
            self.vanished_chats.extend(
                self.chats
                    .iter()
                    .filter(|chat| !live.contains(chat.id.as_str()))
                    .map(|chat| chat.id.clone()),
            );
            self.pending_sends
                .retain(|id, _| !self.vanished_chats.contains(id));
            self.pending_send_tasks
                .retain(|id, _| !self.vanished_chats.contains(id));
            self.chats = chats;
            if link_roots_changed {
                self.link_roots_revision = self.link_roots_revision.wrapping_add(1);
            }
            self.chats_synced = true;
            self.transcript_cache
                .retain(|cached| self.chats.iter().any(|c| c.id == cached.chat_id));
        }
        // The chat a computer opens on is listed once the computer made it.
        if let Some(selected) = &self.selected_chat
            && !self.chats.iter().any(|c| &c.id == selected)
            && self.initial_cloud_chat.as_ref() != Some(selected)
        {
            changed = true;
            // Selected chat vanished (deleted elsewhere): drop selection + transcript.
            self.transcript_baselines.remove(selected);
            self.prepared_transcripts.remove(selected);
            self.selected_chat = None;
            self.restore_canvas_target();
            self.transcript.clear();
            self.context_usage = None;
            self.thread_goal = None;
            self.rewind = None;
            self.transcript_revision = self.transcript_revision.wrapping_add(1);
            self.transcript_replayed = false;
            self.transcript_history = NativeHistory::default();
            self.transcript_task = None;
            self.queue.clear();
            self.host_queue.clear();
            self.queue_task = None;
        }
        changed
    }

    pub fn apply_sessions(&mut self, sessions: Vec<Session>) -> bool {
        if self.workspace_content_revoked {
            return false;
        }
        self.apply_sessions_at(sessions, Utc::now())
    }

    fn apply_sessions_at(&mut self, sessions: Vec<Session>, now: DateTime<Utc>) -> bool {
        let presence = session_presence_at(&sessions, now);
        let presentation: Vec<_> = sessions
            .iter()
            .map(|session| {
                let mut metadata = session.clone();
                // The timestamp is a liveness lease, not visible text. Keep its
                // effective indicator in the key and retain the actual value below.
                metadata.updated_at = DateTime::<Utc>::UNIX_EPOCH;
                metadata
            })
            .collect();
        let mut changed = self.session_presentation.as_ref() != Some(&presentation)
            || self.session_presence_presentation != presence;
        // Background work that ended out of sight reads as done, like a turn
        // that did. A row gone stale is a dead engine, not finished work.
        let sessions_by_chat: HashMap<&str, &Session> = sessions
            .iter()
            .map(|session| (session.chat_id.as_str(), session))
            .collect();
        for previous in &self.sessions {
            if zuse_protocol::view::background_work(Some(previous), now) == 0
                || self.selected_chat.as_deref() == Some(previous.chat_id.as_str())
            {
                continue;
            }
            let settled = sessions_by_chat
                .get(previous.chat_id.as_str())
                .copied()
                .is_some_and(|session| {
                    now.signed_duration_since(session.updated_at)
                        .num_milliseconds()
                        <= SESSION_STALE_MS
                        && zuse_protocol::view::background_work(Some(session), now) == 0
                });
            if settled {
                changed |= self.background_settled.insert(previous.chat_id.clone());
            }
        }
        self.session_presentation = Some(presentation);
        self.session_presence_presentation = presence;
        self.sessions = sessions;
        changed
    }

    /// How much background work `chat_id` holds beside its turn (see
    /// [`zuse_protocol::view::background_work`]). The open chat also counts
    /// its transcript's running subagents, as its Background work row does.
    /// An offline host can't report its work ending, so it counts none
    /// rather than a loader stuck on cached state.
    pub fn background_work_for(&self, chat_id: &str, now: DateTime<Utc>) -> u32 {
        if self.chat_device_offline(chat_id, now) {
            return 0;
        }
        let session = self.session_for(chat_id);
        let listed = zuse_protocol::view::background_work(session, now);
        if self.selected_chat.as_deref() != Some(chat_id) {
            return listed;
        }
        let tasks = zuse_protocol::view::background_tasks(session, now);
        let shown = crate::background_work::running_work(&self.transcript, tasks).len() as u32;
        listed.max(shown)
    }

    // Only fill the optimistic row. A completed probe can legitimately
    // report no repository, even while the creation record still exists.
    pub(crate) fn apply_clone_remotes(
        spaces: &mut [Space],
        creations: &HashMap<String, Vec<zuse_protocol::project_creation::ProjectCreation>>,
    ) {
        use zuse_protocol::project_creation::ProjectSource;
        for space in spaces {
            if space.git_detected
                && space.git_checked_at.is_none()
                && space.checkout_id.is_none()
                && space.remote_repository.is_none()
                && space.repository_id.is_none()
                && let Some(op) = creations.get(&space.device_id).and_then(|ops| {
                    ops.iter()
                        .find(|op| op.id == space.id && op.destination == space.path)
                })
                && let ProjectSource::Clone { url } = &op.request.source
            {
                space.remote_repository = zuse_protocol::presentation::repository_key(url);
            }
        }
    }

    /// Returns whether the list or the healed selection changed.
    pub fn apply_spaces(&mut self, mut spaces: Vec<Space>) -> bool {
        if self.workspace_content_revoked {
            return false;
        }
        Self::apply_clone_remotes(&mut spaces, &self.project_creations);
        sort_spaces(&mut spaces);
        let previous_selection = self.selected_space.clone();
        let mut changed = false;
        if !self.spaces_synced || self.spaces != spaces {
            changed = true;
            let link_roots_changed =
                !self.spaces_synced
                    || self.spaces.len() != spaces.len()
                    || self.spaces.iter().zip(&spaces).any(|(a, b)| {
                        a.id != b.id || a.device_id != b.device_id || a.path != b.path
                    });
            self.spaces = spaces;
            if link_roots_changed {
                self.link_roots_revision = self.link_roots_revision.wrapping_add(1);
            }
            self.spaces_synced = true;
        }
        self.heal_space_selection();
        changed || self.selected_space != previous_selection
    }

    pub(crate) fn experiment_scope(&self) -> Option<String> {
        if let Some(id) = self
            .auth_user()
            .map(|user| user.id.as_str())
            .or_else(|| self.cloud_user_id())
        {
            return (!id.is_empty()).then(|| format!("user:{id}"));
        }
        if self.auth.is_none() && self.engine().is_some() {
            return None;
        }
        self.local_device_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(|id| format!("device:{id}"))
    }

    /// Whether this computer's engine said who uses it and which account is
    /// signed in (or that none is).
    pub(crate) fn sign_in_known(&self) -> bool {
        self.auth.is_some()
            && self
                .cloud_account()
                .is_some_and(|status| status.get("user").is_some())
    }

    pub fn interns_enabled(&self, cx: &gpui::App) -> bool {
        self.opted_in(crate::settings::interns_enabled, cx)
    }

    /// Whether the person turned the lead on.
    pub fn lead_enabled(&self, cx: &gpui::App) -> bool {
        self.opted_in(crate::settings::lead_enabled, cx)
    }

    /// The conversation of a lead that is turned off.
    pub(crate) fn hides_lead_chat(&self, chat: &str, cx: &gpui::App) -> bool {
        self.coordinator_for_chat(chat)
            .is_some_and(|intern| intern.lead.is_some())
            && !self.lead_enabled(cx)
    }

    fn opted_in(&self, experiment: fn(&str, &gpui::App) -> bool, cx: &gpui::App) -> bool {
        // A cloud conversation's state has no account of its own (and may
        // know its computer's device): the experiment is the signed-in
        // user's here, so it is this computer's.
        if self.hosted_on_cloud_computer {
            return crate::computers::this_computer_state(cx).is_some_and(|local| {
                let local = local.read(cx);
                !local.hosted_on_cloud_computer && local.opted_in(experiment, cx)
            });
        }
        self.experiment_scope()
            .is_some_and(|scope| experiment(&scope, cx))
    }

    pub(crate) fn is_intern_chat(&self, id: &str) -> bool {
        self.intern_chat_matches(id, self.chats.iter().find(|chat| chat.id == id))
    }

    pub(crate) fn is_intern_row(&self, chat: &Chat) -> bool {
        self.intern_chat_matches(&chat.id, Some(chat))
    }

    fn intern_chat_matches(&self, id: &str, chat: Option<&Chat>) -> bool {
        use zuse_protocol::presentation::intern_panel::{intern_chat_id, intern_keeps_chat};
        let parent = chat.and_then(|chat| chat.parent_chat_id.as_deref());
        let thread = chat.and_then(|chat| chat.thread_id.as_deref());
        intern_chat_id(id)
            || parent.is_some_and(intern_chat_id)
            || thread.is_some_and(intern_chat_id)
            || intern_keeps_chat(&self.interns, id, parent, thread)
    }

    /// Whether the selected chat is an Intern's coordinator, current or earlier.
    /// These run in the Intern's own folder, with no repository or checkout.
    pub fn selected_chat_is_intern_coordinator(&self) -> bool {
        self.selected_chat
            .as_deref()
            .and_then(|chat| self.coordinator_for_chat(chat))
            .is_some()
    }

    pub(crate) fn coordinator_for_chat(
        &self,
        chat: &str,
    ) -> Option<&zuse_protocol::interns::Intern> {
        self.interns.iter().find(|z| {
            z.coordinator_chat_id == chat
                || z.previous_coordinator_chats.iter().any(|id| id == chat)
        })
    }

    pub fn chat_is_archived(&self, chat_id: &str) -> bool {
        self.chats.iter().any(|c| c.id == chat_id && c.archived)
    }

    /// Whether the selected chat is an Intern thread still waiting for the
    /// worktree its first run creates. Until then its folder is the main repo.
    pub fn selected_chat_awaits_intern_worktree(&self) -> bool {
        self.selected_chat.as_ref().is_some_and(|id| {
            self.interns
                .iter()
                .any(|z| z.workers.iter().any(|w| &w.chat_id == id))
                && self
                    .chats
                    .iter()
                    .find(|c| &c.id == id)
                    .is_none_or(|c| c.branch.is_none())
        })
    }

    /// Whether a chat belongs under the Interns section rather than its
    /// project: an Intern's coordinator or thread, a side chat of one, a
    /// thread an Intern started in any state (running, finished, released,
    /// stopped or archived), or a coordinator id the Intern list hasn't
    /// reported yet (the list still loading after a reconnect).
    pub fn intern_hides_chat(&self, chat: &Chat) -> bool {
        use zuse_protocol::presentation::intern_panel::{intern_chat_id, intern_keeps_chat};
        if intern_keeps_chat(
            &self.interns,
            &chat.id,
            chat.parent_chat_id.as_deref(),
            chat.thread_id.as_deref(),
        ) {
            return true;
        }
        // An Intern's own conversation is never a plain chat: not while its
        // Intern's list loads, and not once the Intern is deleted
        // ([`Self::conversation_gone`]).
        intern_chat_id(&chat.id)
    }

    pub fn apply_interns(&mut self, interns: Vec<zuse_protocol::interns::Intern>) -> bool {
        if self.interns == interns {
            return false;
        }
        zuse_viewport::intern_avatar::remember_interns(&interns);
        self.interns = interns;
        true
    }

    /// The Interns whose home is `device`, as its engine lists them now.
    fn apply_device_interns(
        &mut self,
        device: &str,
        listed: Vec<zuse_protocol::interns::Intern>,
    ) -> bool {
        let mut next = self.interns.clone();
        // One opened while its computer started is known from its launch,
        // which names no home.
        next.retain(|z| {
            z.config.home_device_id != device && !listed.iter().any(|one| one.id == z.id)
        });
        next.extend(listed);
        self.order_interns(&mut next);
        self.apply_interns(next)
    }

    /// The order the Interns are listed in, whoever changed the list: those
    /// on this account's own devices by name, then the cloud ones by the age
    /// of their computers.
    fn order_interns(&self, interns: &mut [zuse_protocol::interns::Intern]) {
        let since: HashMap<&str, i64> = self
            .cloud_intern_computers
            .values()
            .filter_map(|row| Some((row["workspaceId"].as_str()?, row["createdAt"].as_i64()?)))
            .collect();
        interns.sort_by_cached_key(|z| {
            let cloud = self.cloud_intern_workspaces.get(&z.id).map(|workspace| {
                let since = since.get(workspace.as_str()).copied();
                (since.unwrap_or(i64::MAX), workspace.clone())
            });
            (cloud, z.config.name.clone(), z.id.clone())
        });
    }

    /// The account's Intern computers, read with what each one published
    /// (`snapshots`, by workspace; a computer that could not be read keeps
    /// what was shown). An Intern whose computer is gone is gone; one whose
    /// computer has not published it yet shows from its launch.
    pub(crate) fn apply_cloud_intern_computers(
        &mut self,
        listed: &serde_json::Value,
        mut snapshots: HashMap<String, Vec<zuse_protocol::interns::InternSnapshot>>,
    ) {
        use zuse_protocol::interns::{ComputerStatus, launch_placeholder};
        self.cloud_interns_listed = true;
        let computers: Vec<(String, &serde_json::Value, &serde_json::Value, bool)> =
            listed["internComputers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|computer| ComputerStatus::of(&computer["workspace"]).is_some())
                .filter_map(|computer| {
                    let id = computer["internId"].as_str().filter(|id| !id.is_empty())?;
                    computer["workspace"]["workspaceId"]
                        .as_str()
                        .filter(|workspace| !workspace.trim().is_empty())?;
                    Some((
                        id.to_owned(),
                        &computer["workspace"],
                        &computer["launch"],
                        computer["owned"] != false,
                    ))
                })
                .collect();
        let gone: Vec<String> = self
            .cloud_intern_computers
            .keys()
            .filter(|id| !computers.iter().any(|(listed, ..)| listed == *id))
            .cloned()
            .collect();
        for id in gone {
            // Every Intern that lived on that computer goes with it.
            let workspace = self.cloud_intern_workspaces.get(&id).cloned();
            let hosted: Vec<String> = self
                .cloud_intern_workspaces
                .iter()
                .filter(|(_, on)| Some(*on) == workspace.as_ref())
                .map(|(intern, _)| intern.clone())
                .collect();
            for intern in hosted.iter().chain([&id]) {
                self.forget_cloud_intern(intern);
            }
        }
        for (id, row, launch, owned) in computers {
            let workspace = row["workspaceId"].as_str().unwrap_or_default().to_owned();
            let mut row = row.clone();
            // Only the owner deletes a team Intern; servers from before
            // shared team Interns list only the caller's own.
            row["owned"] = serde_json::json!(owned);
            if !owned {
                // Its conversation's Hand off is the owner's too.
                row["sharing"]["canManage"] = serde_json::json!(false);
            }
            self.cloud_intern_computers.insert(id.clone(), row);
            self.cloud_intern_workspaces
                .insert(id.clone(), workspace.clone());
            for snapshot in snapshots.remove(&workspace).unwrap_or_default() {
                let intern = snapshot.intern.id.clone();
                if self
                    .interns
                    .iter()
                    .find(|z| z.id == intern)
                    .is_none_or(|z| {
                        (z.revision, z.activity_revision)
                            <= (snapshot.intern.revision, snapshot.intern.activity_revision)
                    })
                {
                    self.interns.retain(|z| z.id != intern);
                    self.interns.push(snapshot.intern.clone());
                }
                self.cloud_intern_workspaces
                    .insert(intern.clone(), workspace.clone());
                self.cloud_intern_snapshots.insert(intern, snapshot);
            }
            if !self.interns.iter().any(|z| z.id == id)
                && let Some(placeholder) = launch_placeholder(launch).filter(|z| z.id == id)
            {
                self.interns.push(placeholder);
            }
        }
        let mut interns = std::mem::take(&mut self.interns);
        self.order_interns(&mut interns);
        self.interns = interns;
    }

    /// The one answer to "is this conversation an Intern's thread, and whose":
    /// the sidebar leaves it out, the Intern's strip lists it and the chat
    /// chrome dresses it as a thread from this. A chat this app's computers
    /// hold is a thread when an Intern lists it among its workers. A cloud
    /// conversation is one when its computer's row carries an Intern link
    /// (`zuse_protocol::interns::THREAD_FIELD`, stamped by the server when it
    /// created the computer), else when a cloud Intern's published snapshot
    /// maps one of its threads to that computer (rows from older servers).
    /// `row` is the computer's listed row, when the app has it.
    pub(crate) fn intern_thread_owner(
        &self,
        conversation: ThreadConversation<'_>,
        row: Option<&serde_json::Value>,
    ) -> Option<InternThreadOwner> {
        intern_thread_owner_in(
            &self.interns,
            &self.cloud_intern_snapshots,
            conversation,
            row,
        )
    }

    /// The cloud Intern that conversation `session` on cloud computer
    /// `workspace` belongs to, with chat ids as that computer names them:
    /// the Intern whose coordinator it is, or the Intern one of whose
    /// threads it executes ([`Self::intern_thread_owner`]; that thread's
    /// logical chat id read as `session`). `row` is the computer's listed
    /// row, when the app has it. That computer's state starts out knowing
    /// it (`Shell::cloud_intern_computer`), so the Intern surface reads the
    /// conversation in front the same way wherever the Intern runs.
    pub(crate) fn cloud_intern_for_session(
        &self,
        workspace: &str,
        session: &str,
        row: Option<&serde_json::Value>,
    ) -> Option<zuse_protocol::interns::Intern> {
        if workspace.is_empty() || session.is_empty() {
            return None;
        }
        let coordinator = self.interns.iter().find(|z| {
            self.cloud_intern_workspaces.get(&z.id).map(String::as_str) == Some(workspace)
                && (z.coordinator_chat_id == session
                    || z.previous_coordinator_chats.iter().any(|id| id == session))
        });
        if let Some(intern) = coordinator {
            return Some(intern.clone());
        }
        let owner = self.intern_thread_owner(
            ThreadConversation::Cloud {
                workspace,
                session: Some(session),
            },
            row,
        )?;
        let mut intern = self
            .interns
            .iter()
            .find(|z| z.id == owner.intern_id)?
            .clone();
        match intern
            .workers
            .iter_mut()
            .find(|w| w.chat_id == owner.thread_id)
        {
            Some(worker) => worker.chat_id = session.to_owned(),
            // A thread the Intern's last snapshot does not list yet (or no
            // longer does) is still its thread.
            None => intern.workers.push(zuse_protocol::interns::InternWorker {
                chat_id: session.to_owned(),
                device_id: String::new(),
                space_id: String::new(),
                objective: owner.name.clone(),
                followups: 0,
                queue_position: None,
            }),
        }
        Some(intern)
    }

    /// A cloud Intern and its computer are gone, and with them every
    /// conversation on its computer and on its threads' computers.
    pub(crate) fn forget_cloud_intern(&mut self, id: &str) {
        let mut ended: Vec<String> = self
            .cloud_intern_workspaces
            .get(id)
            .cloned()
            .into_iter()
            .collect();
        if let Some(snapshot) = self.cloud_intern_snapshots.get(id) {
            ended.extend(
                snapshot
                    .threads
                    .values()
                    .map(|thread| thread.workspace_id.clone()),
            );
        }
        for workspace in ended {
            self.ended
                .end_workspace(&workspace, Ended::InternDeleted, Default::default());
        }
        self.ended.end_intern(id);
        self.interns.retain(|z| z.id != id);
        self.cloud_intern_workspaces.remove(id);
        self.cloud_intern_snapshots.remove(id);
        self.cloud_intern_computers.remove(id);
    }

    /// Intern `id` was deleted (on any computer): its panel and pages close.
    /// Its own conversations follow from its computer (cloud) or its list
    /// (a computer's own Interns).
    pub(crate) fn end_intern(&mut self, id: &str) -> bool {
        self.ended.end_intern(id)
    }

    /// A cloud conversation read that its computer ended (its row, or its
    /// controller's stop). Returns whether that is news.
    pub(crate) fn end_cloud_conversation(&mut self, workspace: &str, why: Ended, cx: &App) -> bool {
        self.ended
            .end_workspace(workspace, why, cloud_sidebar::newest_read(cx))
    }

    /// The user opens an archived cloud chat again (restored, or from its
    /// live row): it is no longer ended. A deleted one stays gone.
    pub(crate) fn reopen_cloud_conversation(&mut self, workspace: &str) -> bool {
        self.ended.reopen(workspace)
    }

    /// Whether Intern `id` was deleted while this app watched.
    pub(crate) fn intern_deleted(&self, id: &str) -> bool {
        self.ended.intern_deleted(id)
    }

    /// Moves whenever a conversation or Intern ends: surfaces reconcile then.
    pub(crate) fn ended_revision(&self) -> u64 {
        self.ended.revision()
    }

    /// THE answer to "is this conversation's owner gone?": its Intern was
    /// deleted, its cloud computer was deleted, or its chat was archived.
    /// Tabs, the conversation in front, the sidebar, Interns, recents and
    /// the connection strip all read this; none keeps a check of its own.
    pub(crate) fn conversation_gone(&self, conversation: Conversation<'_>) -> Option<Ended> {
        match conversation {
            Conversation::Cloud(workspace) => self.ended.workspace(workspace),
            Conversation::Chat(chat) => self
                .intern_conversation_gone(chat)
                .then_some(Ended::InternDeleted),
        }
    }

    /// An Intern's own conversation (its coordinator, current or earlier)
    /// whose Intern no list names anymore, once every list is in. A new
    /// coordinator its list has not reported yet is not gone.
    fn intern_conversation_gone(&self, chat_id: &str) -> bool {
        use zuse_protocol::presentation::intern_panel::intern_chat_id;
        if !intern_chat_id(chat_id) || self.coordinator_for_chat(chat_id).is_some() {
            return false;
        }
        let fresh = self
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .is_some_and(|chat| (Utc::now() - chat.created_at).num_minutes() < 5);
        !fresh && !self.intern_lists_loading()
    }

    /// Whether this computer's own Intern list has arrived.
    pub(crate) fn own_interns_loaded(&self) -> bool {
        self.local_device_id
            .as_ref()
            .is_some_and(|device| self.interns_loaded.contains(device))
    }

    /// Some watched computer's Intern list has not arrived yet (within a
    /// short grace: lists that never arrive stop counting).
    fn intern_lists_loading(&self) -> bool {
        !self
            .intern_watches
            .keys()
            .all(|device| self.interns_loaded.contains(device))
            && self
                .interns_watching_since
                .is_some_and(|since| since.elapsed() < std::time::Duration::from_secs(30))
    }

    /// This state's Interns, archived ones and a lead that is turned off left
    /// out, while its computer can run them.
    pub(crate) fn listed_interns(
        &self,
        cx: &gpui::App,
    ) -> impl Iterator<Item = &zuse_protocol::interns::Intern> {
        use zuse_protocol::interns::{CAPABILITY, InternStatus};
        let supported = self.replacing_foreground()
            || self
                .engine()
                .is_some_and(|engine| engine.engine_info().supports(CAPABILITY));
        let lead = self.lead_enabled(cx);
        self.interns.iter().filter(move |intern| {
            supported && intern.status != InternStatus::Archived && (lead || intern.lead.is_none())
        })
    }

    /// Whether this state's Intern list is complete, so an empty list means
    /// the account truly has no Interns here: every watched computer's list
    /// arrived (or its grace ran out), the account's cloud Intern computers
    /// were listed, and each listed cloud Intern's own record was read. A
    /// list still loading, or a cloud or team Intern known but not read yet,
    /// is never "no Interns" (ZAP-40).
    pub(crate) fn intern_list_settled(&self) -> bool {
        if self.replacing_foreground() {
            return false;
        }
        let watches_due = !self.sidebar_only
            && !self.single_chat_only
            && self.interns_watching_since.is_none()
            && self.engine.as_ref().is_some_and(|engine| {
                engine
                    .engine_info()
                    .supports(zuse_protocol::interns::CAPABILITY)
            });
        let cloud_pending = self.cloud_intern_watch.is_some()
            && self.cloud_user_id().is_some()
            && !self.cloud_interns_listed;
        let cloud_unread = self
            .cloud_intern_computers
            .keys()
            .any(|id| !self.interns.iter().any(|intern| &intern.id == id));
        !watches_due && !self.intern_lists_loading() && !cloud_pending && !cloud_unread
    }

    /// Test seam: the account's cloud Intern computers were (or were not)
    /// listed yet.
    #[cfg(test)]
    pub(crate) fn set_cloud_interns_listed(&mut self, listed: bool) {
        self.cloud_interns_listed = listed;
    }

    /// Whether the user may delete Intern `id`: every Intern except a team
    /// cloud Intern someone else owns, which teammates may only talk to.
    pub(crate) fn owns_intern(&self, id: &str) -> bool {
        self.cloud_intern_computers
            .get(id)
            .is_none_or(|row| row["owned"] != false)
    }

    /// What a cloud Intern's computer is doing; `None` for other Interns.
    pub(crate) fn cloud_intern_computer_status(
        &self,
        id: &str,
    ) -> Option<zuse_protocol::interns::ComputerStatus> {
        zuse_protocol::interns::ComputerStatus::of(self.cloud_intern_computers.get(id)?)
    }

    /// The cloud Interns shown belong to the open workspace: those of
    /// another one go, and this one's show as they were last listed, never
    /// an empty list. Everything that lists them goes through here.
    fn align_cloud_intern_scope(&mut self) -> bool {
        let scope = self.workspace_key();
        if self.cloud_intern_scope == scope {
            return false;
        }
        self.ended.clear();
        self.clear_cloud_interns();
        self.cloud_intern_scope = scope;
        self.show_saved_cloud_interns();
        true
    }

    fn clear_cloud_interns(&mut self) {
        self.interns
            .retain(|z| !self.cloud_intern_workspaces.contains_key(&z.id));
        self.cloud_intern_workspaces.clear();
        self.cloud_interns_listed = false;
        self.cloud_intern_snapshots.clear();
        self.cloud_intern_computers.clear();
    }

    pub(crate) fn reconcile_intern_watches(&mut self, cx: &mut Context<Self>) {
        self.align_cloud_intern_scope();
        if self.sidebar_only || self.single_chat_only {
            self.intern_watches.clear();
            self.interns_watching_since = None;
            return;
        }
        let Some(handle) = self.engine.clone() else {
            return;
        };
        if !handle
            .engine_info()
            .supports(zuse_protocol::interns::CAPABILITY)
        {
            return;
        }
        if self.cloud_intern_watch.is_none()
            && self.interns_enabled(cx)
            && crate::computers::is_this_computer(cx.entity_id(), cx)
        {
            let engine = handle.clone();
            self.cloud_intern_watch = Some(cx.spawn(async move |this, cx| {
                let mut feed: Option<change_feed::ChangeFeed> = None;
                loop {
                    let Ok((scope, enabled)) = this.update(cx, |state, cx| {
                        let scope = state.workspace_key();
                        if state.align_cloud_intern_scope() {
                            cx.notify();
                        }
                        (scope, state.interns_enabled(cx))
                    }) else {
                        return;
                    };
                    // Cloud Interns come from their own computers, never
                    // from the chat list.
                    let computers = if enabled {
                        engine
                            .client()
                            .call(
                                zuse_protocol::methods::CLOUD_INTERN_COMPUTERS,
                                serde_json::json!({}),
                            )
                            .await
                            .ok()
                    } else {
                        None
                    };
                    if let Some(listed) = computers {
                        let mut snapshots = HashMap::new();
                        for computer in listed["internComputers"].as_array().into_iter().flatten() {
                            let Some(workspace) = computer["workspace"]["workspaceId"].as_str()
                            else {
                                continue;
                            };
                            let read = engine
                                .client()
                                .call(
                                    zuse_protocol::methods::CLOUD_INTERNS,
                                    serde_json::json!({"workspaceId": workspace}),
                                )
                                .await
                                .ok()
                                // One Intern this app can't read (a newer
                                // computer's) never hides the others.
                                .and_then(|value| {
                                    value["interns"].is_array().then(|| {
                                        zuse_protocol::skew::known_items_of::<
                                            zuse_protocol::interns::InternSnapshot,
                                        >(&value["interns"])
                                    })
                                });
                            if let Some(read) = read {
                                snapshots.insert(workspace.to_owned(), read);
                            }
                        }
                        let _ = this.update(cx, |state, cx| {
                            // During a switch the engine may still answer for
                            // the workspace before: its list says nothing
                            // about this one's Interns.
                            if state.workspace_key() != scope
                                || listed["accountId"].as_str() != state.cloud_user_id()
                                || listed["organizationId"].as_str()
                                    != state.cloud_organization_id()
                                || !state.interns_enabled(cx)
                            {
                                return;
                            }
                            state.apply_cloud_intern_computers(&listed, snapshots);
                            cx.notify();
                        });
                    }
                    let Ok(owner) = this.update(cx, |state, _| {
                        state.cloud_user_id().map(|account| {
                            (
                                account.to_owned(),
                                state.cloud_organization_id().map(str::to_owned),
                            )
                        })
                    }) else {
                        return;
                    };
                    let executor = cx.background_executor().clone();
                    let Some((account, organization)) = owner.filter(|_| enabled) else {
                        feed = None;
                        executor.timer(std::time::Duration::from_secs(15)).await;
                        continue;
                    };
                    if !feed
                        .as_ref()
                        .is_some_and(|feed| feed.follows(&account, organization.as_deref()))
                    {
                        feed = Some(change_feed::ChangeFeed::new(account, organization));
                    }
                    // A working Intern makes many changes; read them together.
                    executor.timer(std::time::Duration::from_secs(5)).await;
                    if let Some(feed) = &mut feed {
                        // Not every change of an Intern's state is an event,
                        // so a quiet feed is still checked once a minute.
                        feed.changed(
                            &engine,
                            &executor,
                            &["workspace", "conversation", "task-command-progress"],
                            std::time::Duration::from_secs(10),
                            std::time::Duration::from_secs(55),
                        )
                        .await;
                    }
                }
            }));
        }
        let local = handle.engine_info().device_id.clone();
        let mut devices: Vec<String> = self.devices.iter().map(|d| d.id.clone()).collect();
        if !devices.contains(&local) {
            devices.push(local);
        }
        self.intern_watches.retain(|id, _| devices.contains(id));
        for device in devices {
            if self.intern_watches.contains_key(&device) {
                continue;
            }
            let engine = handle.clone();
            let target = device.clone();
            let task = cx.spawn(async move |this, cx| {
                loop {
                    let mut stream = match engine
                        .client()
                        .subscribe_scoped(
                            zuse_protocol::control::WATCH_INTERNS,
                            serde_json::json!({"targetDeviceId":target}),
                        )
                        .await
                    {
                        Ok(stream) => stream,
                        Err(_) => {
                            cx.background_executor()
                                .timer(std::time::Duration::from_secs(3))
                                .await;
                            continue;
                        }
                    };
                    while let Some(value) = stream.recv().await {
                        let Ok(interns) =
                            serde_json::from_value::<Vec<zuse_protocol::interns::Intern>>(value)
                        else {
                            continue;
                        };
                        if this
                            .update(cx, |state, cx| {
                                let loaded_changed = state.interns_loaded.insert(target.clone());
                                let list_changed = state.apply_device_interns(&target, interns);
                                if list_changed || loaded_changed {
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(3))
                        .await;
                }
            });
            self.interns_watching_since
                .get_or_insert_with(std::time::Instant::now);
            self.intern_watches.insert(device, task);
        }
    }

    fn heal_space_selection(&mut self) {
        if self.no_project {
            self.selected_space = None;
            return;
        }
        // Heal a vanished selection (project deleted elsewhere): fall back to
        // the first project; its chats died with it, so a matching chat
        // selection is healed by the accompanying chats frame (`apply_chats`).
        // The picker lists projects per-device, so healing prefers one on the
        // picked device — a global fallback would silently re-aim the canvas
        // at another machine.
        if let Some(selected) = &self.selected_space
            && !self.spaces.iter().any(|s| &s.id == selected)
        {
            self.selected_space = self.first_space_on_picked_device();
        }
        // First frame with no selection yet: pick the first project so the
        // canvas never boots project-less by accident — unless the user
        // deliberately opted out.
        if self.selected_space.is_none() && !self.no_project {
            self.selected_space = self.first_space_on_picked_device();
        }
    }

    /// The ordered checkouts a file link from `chat_id` may resolve against:
    /// the chat's own checkout, its parent chat's, then every project root on
    /// the linking chat's device — an agent's paths name its own disk, so a
    /// root on another device never owns them. Project roots have no owning
    /// chat — a link that matches one opens by absolute path through the
    /// linking chat. `local` marks roots whose files sit on this disk; a
    /// remote chat's worktree still resolves links (reads go through its own
    /// device) but cannot offer local file actions.
    pub(crate) fn file_link_roots(
        &self,
        chat_id: &str,
    ) -> Vec<crate::workspace_links::FileLinkRoot> {
        use crate::workspace_links::FileLinkRoot;
        // An unprobed device id means the chats on screen are the local
        // engine's — everything shown counts as local until sync says else.
        // A cloud computer's engine owns its own device id, never this disk.
        let same_device = |device: &str| {
            self.local_device_id
                .as_deref()
                .is_none_or(|local| device == local)
        };
        let on_this_device = |device: &str| !self.is_remote_host() && same_device(device);
        let mut roots: Vec<FileLinkRoot> = Vec::new();
        let mut push = |chat: Option<&Chat>, device: &str, root: Option<&str>| {
            let Some(root) = root.filter(|root| !root.is_empty()) else {
                return;
            };
            if roots.iter().any(|existing| existing.root == root) {
                return;
            }
            roots.push(FileLinkRoot {
                chat: chat.map(|chat| chat.id.clone()),
                local: on_this_device(device),
                root: root.to_owned(),
            });
        };
        let chat_row = |id: &str| self.chats.iter().find(|chat| chat.id == id);
        let linking = chat_row(chat_id);
        // Roots on the linking chat's device; an unknown chat row falls back
        // to the engine's own device (a cloud computer's, for its chats).
        let on_link_device = |device: &str| match linking {
            Some(chat) => chat.device_id == device,
            None => same_device(device),
        };
        if let Some(chat) = linking {
            push(Some(chat), &chat.device_id, chat.cwd.as_deref());
        }
        if let Some(parent) = linking
            .and_then(|chat| chat.parent_chat_id.as_deref())
            .and_then(chat_row)
            .filter(|parent| on_link_device(&parent.device_id))
        {
            push(Some(parent), &parent.device_id, parent.cwd.as_deref());
        }
        for space in self
            .spaces
            .iter()
            .filter(|space| on_link_device(&space.device_id))
        {
            push(None, &space.device_id, Some(space.path.as_str()));
        }
        roots
    }

    /// Whether `chat_id` lives on this device — an outside file link from it
    /// resolves to this disk, so its menu may offer local file actions. An
    /// unprobed device id (or an unknown chat row) counts as local, matching
    /// `file_link_roots`.
    /// Whether this state's engine runs on another computer (cloud or paired
    /// remote computer), so paths it names are never on this desktop's disk.
    pub(crate) fn is_remote_host(&self) -> bool {
        self.hosted_on_cloud_computer || self.hosted_on_remote_computer
    }

    /// A cloud chat's computer is asleep (or still connecting): its files
    /// can only be read once it is woken.
    pub(crate) fn cloud_computer_asleep(&self) -> bool {
        self.hosted_on_cloud_computer && self.engine().is_none()
    }

    /// Ask the conversation that owns this cloud computer to wake it.
    pub(crate) fn request_cloud_wake(&mut self, cx: &mut Context<Self>) {
        self.cloud_wake_requests = self.cloud_wake_requests.wrapping_add(1);
        self.cloud_computer.failure = None;
        cx.notify();
    }

    pub(crate) fn chat_is_local(&self, chat_id: &str) -> bool {
        if self.is_remote_host() {
            return false;
        }
        self.chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .is_none_or(|chat| {
                self.local_device_id
                    .as_deref()
                    .is_none_or(|local| chat.device_id == local)
            })
    }

    /// Optimistic local echo of a `setChatConfig` mutate: stamp the row now so
    /// the chips update on click; the next chats watch frame carries the same
    /// value once the engine applies the LWW write.
    pub fn apply_chat_config(&mut self, chat_id: &str, config: zuse_protocol::ChatConfig) {
        // A side chat held as created is re-listed, and an unsaved one
        // minted, from the copy held for it.
        self.chat_changes.edit(&mut self.chats, chat_id, |chat| {
            chat.config = Some(config.clone())
        });
    }

    /// Returns whether the posture changed. The first frame after attach always
    /// counts: it ends the bootstrap gap the shell's alert baseline waits on.
    pub fn apply_connectivity(&mut self, connectivity: zuse_protocol::Connectivity) -> bool {
        let changed = !self.connectivity_observed || self.connectivity != connectivity;
        self.connectivity = connectivity;
        self.connectivity_observed = true;
        changed
    }

    /// The computer hosting `chat_id` is unreachable: the attached remote
    /// workspace has been reconnecting for longer than the chat's session
    /// counts ([`SESSION_STALE_MS`]), or its device stopped checking in.
    /// Its transcript is a cached copy until the device returns.
    pub fn chat_device_offline(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        if self.remote_reconnecting {
            return self.session_for(chat_id).is_none_or(|session| {
                let age = now.signed_duration_since(session.updated_at);
                age.num_milliseconds() > SESSION_STALE_MS
            });
        }
        self.chats
            .iter()
            .find(|c| c.id == chat_id)
            .is_some_and(|chat| !self.device_online(&chat.device_id, now))
    }

    /// Is this chat's delivery path degraded — will a send QUEUE rather than
    /// reach its executor promptly? Locally-hosted chats are never degraded
    /// (a queued command executes on this device even fully offline). Remote
    /// chats degrade when the OS is offline, when registry recovery is needed
    /// to restore their delivery path, when an active room stays down, or when
    /// the host device has gone presence-dark. A Local sync state is normal
    /// dormancy while the global connection and remote host are healthy.
    pub fn chat_delivery_degraded(&self, chat_id: &str) -> bool {
        use zuse_protocol::ConnectivityState as S;
        // A cloud computer coming up takes the message once it is up: the
        // send is on its way, as a local chat's is.
        if self.cloud_computer_coming_up() {
            return false;
        }
        if self.connectivity.state == S::Disabled {
            return false;
        }
        let Some(chat) = self.chats.iter().find(|c| c.id == chat_id) else {
            // Unknown chat (a just-minted canvas send): only the global
            // state can speak.
            return self.connectivity.state != S::Connected;
        };
        if Some(chat.device_id.as_str()) == self.local_device_id.as_deref() {
            return false;
        }
        if self.connectivity.state == S::Offline || !self.device_online(&chat.device_id, Utc::now())
        {
            return true;
        }
        let net = self
            .connectivity
            .chats
            .iter()
            .find(|c| c.chat_id == chat_id);
        if self.connectivity.state == S::Reconnecting {
            // The registry can be down while this chat's room or HTTP fallback
            // still delivers. A dormant or unknown chat has no such proof.
            return !net.is_some_and(|net| net.delivery_live);
        }
        match net {
            Some(net) if net.sync_state == zuse_protocol::ChatSyncState::Local => false,
            Some(net) => !net.connected,
            None => false,
        }
    }

    /// A send is queued: in flight AND its delivery path is degraded — the
    /// honest badge is "Queued", not a Working spinner.
    pub fn send_queued(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        self.send_pending(chat_id, now) && self.chat_delivery_degraded(chat_id)
    }

    pub fn apply_devices(&mut self, devices: Vec<Device>) -> bool {
        if self.workspace_content_revoked {
            return false;
        }
        self.apply_devices_at(devices, Utc::now())
    }

    fn apply_devices_at(&mut self, mut devices: Vec<Device>, now: DateTime<Utc>) -> bool {
        // A local-only workspace has no remote device identity to distinguish.
        // Keep the engine's legacy sentinel out of the UI while preserving real
        // hostnames and user-assigned device names.
        if self.workspace_scope == Some(WorkspaceScope::Local)
            && let Some(local_id) = self.local_device_id.as_deref()
            && let Some(device) = devices.iter_mut().find(|device| device.id == local_id)
            && device.name == "unknown-device"
        {
            device.name = "Local".to_string();
        }
        for device in &devices {
            self.change_requests
                .clear_unsupported_on_version_change(&device.id, device.version.as_deref());
        }
        let presentation = device_presentation_at(&devices, now);
        let session_presence = session_presence_at(&self.sessions, now);
        let changed = self.device_presentation.as_ref() != Some(&presentation)
            || self.session_presence_presentation != session_presence;
        self.device_presentation = Some(presentation);
        self.session_presence_presentation = session_presence;
        // Freshness must advance even when the heartbeat does not redraw:
        // delivery gating and later renders still need the newest timestamp.
        self.devices = devices;
        changed
    }

    /// True when `device_id`'s engine (per its registry device row) is at
    /// least `min`. Unknown devices and unstamped versions are conservatively
    /// false — feature gates fall back to the legacy path rather than speak a
    /// protocol the peer may not understand.
    pub fn device_version_at_least(&self, device_id: &str, min: (u64, u64, u64)) -> bool {
        self.devices
            .iter()
            .find(|d| d.id == device_id)
            .and_then(|d| d.version.as_deref())
            .and_then(version_triple)
            .is_some_and(|v| v >= min)
    }

    /// Capability checks use the live EngineInfo for this device (including a
    /// localhost daemon that may not match the UI binary) and synced device
    /// rows for peers. Missing declarations are conservatively unsupported.
    pub fn device_supports(&self, device_id: &str, capability: &str) -> bool {
        if let Some(engine) = self.engine.as_ref()
            && engine.engine_info().device_id == device_id
        {
            return engine.engine_info().supports(capability);
        }
        self.devices
            .iter()
            .find(|device| device.id == device_id)
            .is_some_and(|device| device.supports(capability))
    }

    /// Whether the selected chat offers "Edit from here": its computer knows
    /// how, and the chat is that computer's to change. The server decides
    /// what a cloud chat holds, and an Intern keeps its own record.
    pub(crate) fn can_go_back(&self) -> bool {
        self.selected_chat_row().is_some_and(|chat| {
            !chat.archived
                && !self.hosted_on_cloud_computer
                && self.chat_moved(&chat.id).is_none()
                && self.coordinator_for_chat(&chat.id).is_none()
                && self.device_supports(&chat.device_id, zuse_protocol::rewind::CAPABILITY)
        })
    }

    pub fn chat_host_supports(&self, chat_id: &str, capability: &str) -> bool {
        self.chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .is_some_and(|chat| self.device_supports(&chat.device_id, capability))
    }

    /// First project on the composer's picked device (falling back through
    /// the local device, then any project at all — better a cross-device
    /// project than a surprise project-less canvas). Display order.
    fn first_space_on_picked_device(&self) -> Option<String> {
        let device = self
            .selected_device
            .as_deref()
            .or(self.local_device_id.as_deref());
        let sorted = self.spaces_sorted();
        device
            .and_then(|d| sorted.iter().find(|s| s.device_id == d).copied())
            .or_else(|| sorted.first().copied())
            .map(|s| s.id.clone())
    }

    pub fn apply_harness_updates(
        &mut self,
        statuses: Vec<zuse_protocol::HarnessUpdateStatus>,
    ) -> bool {
        if self.harness_updates == statuses {
            return false;
        }
        self.harness_updates = statuses;
        true
    }

    pub fn apply_auth(&mut self, auth: AuthState) -> bool {
        if self.auth.as_ref() == Some(&auth) {
            return false;
        }
        self.auth = Some(auth);
        true
    }

    /// Tolerant AuthStatus frame reducer (see [`parse_auth_state`]).
    pub fn apply_auth_value(&mut self, value: serde_json::Value) -> bool {
        match parse_auth_state(&value) {
            Some(auth) => self.apply_auth(auth),
            None => {
                tracing::warn!("dropping unrecognized AuthStatus frame");
                false
            }
        }
    }

    /// Record this computer's engine's account status for the whole app.
    /// Every state reads the result; only this computer's account watch
    /// calls this outside tests. Returns whether the status changed.
    pub fn apply_cloud_account(&mut self, value: serde_json::Value) -> bool {
        match self.account.apply(value) {
            Some(change) => {
                self.apply_account_change(change);
                true
            }
            None => false,
        }
    }

    /// The engine's last account status (signed in, signing in or signed
    /// out), the same for every state. `None` until it first reports.
    pub(crate) fn cloud_account(&self) -> Option<std::rc::Rc<serde_json::Value>> {
        self.account.status()
    }

    /// The signed-in cloud account, the same for every state. Local-only
    /// builds treat every profile as signed out, so cloud workspaces, plugins
    /// and cloud history stay hidden even when an earlier build left an
    /// account signed in.
    pub fn cloud_user_id(&self) -> Option<&str> {
        if !zuse_viewport::cloud_gate::enabled() {
            return None;
        }
        self.account.user_id()
    }

    pub fn cloud_organization_id(&self) -> Option<&str> {
        self.account.organization_id()
    }

    /// Stable setup/presentation identity, including account-scoped legacy personal
    /// workspaces. No identity during bootstrap: never mistake reconnecting for
    /// switching to a local workspace.
    /// The signed-in account and the name of the workspace it has open.
    pub(crate) fn workspace_name_open(&self) -> Option<(String, String)> {
        Some((
            self.cloud_user_id()?.to_owned(),
            workspace_name(self.cloud_organization_id()),
        ))
    }

    pub(crate) fn workspace_identity(&self) -> Option<String> {
        if let Some(user) = self.account.user_id() {
            return Some(match self.account.organization_id() {
                Some(org) => format!("workspace:{org}"),
                None => format!("personal:{user}"),
            });
        }
        (self.workspace_scope == Some(WorkspaceScope::Local)
            && (self.account.status().is_some() || !zuse_viewport::cloud_gate::enabled()))
        .then(|| "local".to_owned())
    }

    /// The signed-in user, if the engine reports one.
    pub fn auth_user(&self) -> Option<&zuse_protocol::UserProfile> {
        match self.auth.as_ref()? {
            AuthState::SignedIn { user, .. } | AuthState::NeedsOrganization { user } => Some(user),
            AuthState::SignedOut => None,
        }
    }

    pub fn apply_transcript(&mut self, entries: Vec<SessionMessageEntry>) {
        if let Some(id) = &self.selected_chat {
            self.prepared_transcripts.remove(id);
        }
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.transcript = entries;
        self.settle_echoes();
        self.transcript_replayed = true;
        self.ack_pending_send_from_transcript();
        self.prune_optimistic_queue();
    }

    /// Transcript frames supersede optimistic echoes carrying the same id.
    /// A superseded echo is kept out of sight for a moment: when a newer
    /// copy of the transcript doesn't have the message yet (a cloud chat's
    /// saved history lists it before its computer's live transcript does),
    /// the echo shows again instead of the message vanishing until that copy
    /// catches up.
    fn settle_echoes(&mut self) {
        let Some(chat) = self.selected_chat.clone() else {
            return;
        };
        let now = chrono::Utc::now().timestamp_millis();
        let transcript = &self.transcript;
        let has = |id: &str| transcript.iter().any(|entry| entry.id == id);
        let echoes = self.echoes.entry(chat.clone()).or_default();
        let confirmed = self.confirmed_echoes.entry(chat).or_default();
        confirmed.retain(|(_, at)| now - *at < CONFIRMED_ECHO_GRACE_MS);
        let mut changed = false;
        let (shown, hidden): (Vec<_>, Vec<_>) = std::mem::take(echoes)
            .into_iter()
            .partition(|echo| !has(&echo.id));
        *echoes = shown;
        confirmed.extend(hidden.into_iter().map(|echo| (echo, now)));
        let (kept, lost): (Vec<_>, Vec<_>) = std::mem::take(confirmed)
            .into_iter()
            .partition(|(echo, _)| has(&echo.id));
        *confirmed = kept;
        for (echo, _) in lost {
            if !echoes.iter().any(|e| e.id == echo.id) {
                echoes.push(echo);
                changed = true;
            }
        }
        if changed {
            echoes.sort_by_key(|echo| echo.created_at);
            self.transcript_revision = self.transcript_revision.wrapping_add(1);
        }
    }

    /// A queued cloud message that already reached the transcript leaves
    /// the queue, whether this app or the server's records listed it.
    fn prune_optimistic_queue(&mut self) {
        if !self.queued_message_ids.is_empty()
            || self
                .selected_chat
                .as_deref()
                .and_then(|chat| self.optimistic_queue.get(chat))
                .is_some_and(|rows| !rows.is_empty())
        {
            self.rebuild_queue();
        }
    }

    /// Apply a `WatchDocMessages` delta frame in place. `Err` = this copy has
    /// diverged; the watch task resubscribes for a fresh reset.
    pub fn apply_transcript_frame(
        &mut self,
        frame: TranscriptFrame,
    ) -> Result<(), TranscriptDesync> {
        if let Some(id) = &self.selected_chat {
            self.prepared_transcripts.remove(id);
        }
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        let is_reset = matches!(&frame, TranscriptFrame::Reset { .. });
        zuse_doc::apply_transcript_frame(&mut self.transcript, frame)?;
        if is_reset {
            self.transcript_replayed = true;
        }
        self.settle_echoes();
        self.ack_pending_send_from_transcript();
        self.prune_optimistic_queue();
        Ok(())
    }

    /// Apply an incoming frame and invalidate only its affected presentation.
    pub fn receive_transcript_frame(
        &mut self,
        frame: TranscriptFrame,
        cx: &mut Context<Self>,
    ) -> Result<(), TranscriptDesync> {
        let is_delta = matches!(&frame, TranscriptFrame::Delta { .. });
        let touches_shell = frame_touches_shell_state(&frame);
        let doc_id = self.selected_chat.clone();
        let had_pending_send = doc_id
            .as_deref()
            .is_some_and(|id| self.pending_sends.contains_key(id));
        let had_echoes = !self.pending_echoes().is_empty();
        let before_queue = self.queue.clone();
        let before_input = crate::composer::pending_input_request(&self.transcript);
        let before_error = crate::composer::tray::latest_transcript_error(&self.transcript);
        let result = self.apply_transcript_frame(frame);
        if result.is_ok()
            && is_delta
            && !touches_shell
            && !had_pending_send
            && !had_echoes
            && self.queue == before_queue
            && crate::composer::pending_input_request(&self.transcript) == before_input
            && crate::composer::tray::latest_transcript_error(&self.transcript) == before_error
            && let Some(doc_id) = doc_id
        {
            cx.emit(TranscriptTextChanged { doc_id });
        } else {
            cx.notify();
        }
        result
    }

    pub(crate) fn transcript_baseline(
        &self,
        doc_id: &str,
    ) -> Option<&Arc<zuse_doc::TranscriptBaseline>> {
        self.transcript_baselines.get(doc_id)
    }

    pub fn receive_transcript_update(
        &mut self,
        update: zuse_doc::TranscriptUpdate,
        cx: &mut Context<Self>,
    ) -> Result<(), TranscriptDesync> {
        // Going back takes messages out on purpose: they are not late.
        if update.rewind.is_some()
            && self.rewind != update.rewind
            && let Some(chat) = &self.selected_chat
        {
            self.confirmed_echoes.remove(chat);
        }
        self.receive_transcript_frame(update.frame, cx)?;
        if let Some(doc_id) = self.selected_chat.clone()
            && self.apply_rejected_sends(&doc_id, &update.rejected_sends)
        {
            cx.notify();
        }
        if let (Some(doc_id), Some(baseline)) = (&self.selected_chat, update.replay_baseline) {
            self.transcript_baselines
                .insert(doc_id.clone(), Arc::new(baseline));
        }
        if self.rewind != update.rewind {
            self.rewind = update.rewind;
            cx.notify();
        }
        if self.thread_goal != update.thread_goal {
            self.thread_goal = update.thread_goal;
            cx.notify();
        }
        if self.context_usage != update.context_usage {
            self.context_usage = update.context_usage;
            if let Some(doc_id) = self.selected_chat.clone() {
                cx.emit(ContextUsageChanged { doc_id });
            } else {
                cx.notify();
            }
        }
        Ok(())
    }

    /// The opt-in opening tail is provisional. Never replace a complete view
    /// with it, and don't treat it as a full reset for caching/scroll anchors.
    pub(crate) fn receive_opening_transcript_update(
        &mut self,
        update: zuse_doc::TranscriptUpdate,
        history_pending: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), TranscriptDesync> {
        if history_pending && self.transcript_replayed {
            return Ok(());
        }
        let old_prepared = self
            .selected_chat
            .as_ref()
            .and_then(|id| self.prepared_transcripts.remove(id));
        let old_entries = if matches!(&update.frame, TranscriptFrame::Reset { .. }) {
            std::mem::take(&mut self.transcript)
        } else {
            Vec::new()
        };
        cx.background_executor()
            .spawn(async move {
                drop((old_prepared, old_entries));
            })
            .detach();
        self.receive_transcript_update(update, cx)?;
        if history_pending {
            self.transcript_replayed = false;
        }
        Ok(())
    }

    /// A subagent doc's current transcript copy (empty until its watch's
    /// replay frame lands, or its frozen snapshot is set).
    pub fn sub_transcript(&self, doc_id: &str) -> &[SessionMessageEntry] {
        self.sub_transcripts
            .get(doc_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Watch a SUBAGENT doc (`WatchDocMessages` works for any doc id).
    /// Single-flight per key; a frozen snapshot already in place wins — the
    /// watch would race the (complete) blob with a possibly-purged live doc.
    pub fn watch_subagent_doc(&mut self, doc_id: String, cx: &mut Context<Self>) {
        if self.sub_watch_tasks.contains_key(&doc_id) {
            return;
        }
        self.sub_transcripts.entry(doc_id.clone()).or_default();
        let Some(handle) = self.engine.clone().filter(|_| !self.sidebar_only) else {
            self.sub_watch_tasks.insert(doc_id, None);
            return;
        };
        let history = self.sub_history.entry(doc_id.clone()).or_default();
        history.generation = uuid::Uuid::new_v4();
        let task = spawn_subagent_watch(cx, handle, doc_id.clone(), history.generation);
        self.sub_watch_tasks.insert(doc_id, Some(task));
    }

    /// Tab closed: drop the watch task (cancels the engine-side watch and
    /// unpins the doc from the engine LRU) and the rows.
    pub fn unwatch_subagent_doc(&mut self, doc_id: &str) {
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.sub_watch_tasks.remove(doc_id);
        self.sub_transcripts.remove(doc_id);
        self.sub_history.remove(doc_id);
        self.prepared_transcripts.remove(doc_id);
        self.transcript_baselines.remove(doc_id);
    }

    /// Frozen-blob path: the finished subagent's uploaded transcript, no
    /// watch needed (and any in-flight watch is superseded).
    pub fn set_subagent_snapshot(&mut self, doc_id: String, entries: Vec<SessionMessageEntry>) {
        self.prepared_transcripts.remove(&doc_id);
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.sub_watch_tasks.remove(&doc_id);
        self.sub_history.remove(&doc_id);
        self.transcript_baselines.insert(
            doc_id.clone(),
            Arc::new(zuse_doc::TranscriptBaseline::capture(&entries)),
        );
        self.sub_transcripts.insert(doc_id, entries);
    }

    pub(crate) fn set_prepared_subagent_snapshot(
        &mut self,
        doc_id: String,
        entries: Vec<SessionMessageEntry>,
        prepared: Arc<crate::transcript::PreparedTranscript>,
    ) {
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.sub_watch_tasks.remove(&doc_id);
        self.sub_history.remove(&doc_id);
        self.transcript_baselines
            .insert(doc_id.clone(), prepared.navigation_baseline.clone());
        self.prepared_transcripts.insert(doc_id.clone(), prepared);
        self.sub_transcripts.insert(doc_id, entries);
    }

    /// A message this app just sent, as the chat shows it until the host's
    /// copy arrives. Every echo is built here, so they all carry the same
    /// device: this state's own, where the message was written.
    pub(crate) fn user_echo(
        &self,
        id: &str,
        part_id: String,
        text: String,
        created_at: i64,
    ) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.to_owned(),
            role: zuse_doc::MessageRole::User,
            parts: vec![zuse_doc::MessagePart::Text { id: part_id, text }],
            created_at,
            device_id: self.local_device_id.clone().unwrap_or_default(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    /// Add an optimistic user echo (composer send path).
    pub fn push_echo(&mut self, chat_id: &str, entry: SessionMessageEntry) {
        let echoes = self.echoes.entry(chat_id.to_string()).or_default();
        if !echoes.iter().any(|e| e.id == entry.id) {
            echoes.push(entry);
            self.transcript_revision = self.transcript_revision.wrapping_add(1);
        }
    }

    /// Add an echo, or replace the one with the same id (same message, more
    /// of it known, e.g. its files).
    pub(crate) fn upsert_echo(&mut self, chat_id: &str, entry: SessionMessageEntry) {
        let echoes = self.echoes.entry(chat_id.to_string()).or_default();
        match echoes.iter_mut().find(|e| e.id == entry.id) {
            Some(existing) if *existing == entry => return,
            Some(existing) => *existing = entry,
            None => echoes.push(entry),
        }
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
    }

    /// The messages of the chat in front that ended without running. Each
    /// leaves the echoes; one that is no longer listed because it runs again
    /// (`again`) goes back to them until the transcript has it.
    pub(crate) fn set_unrun(
        &mut self,
        chat: &str,
        now: Vec<SessionMessageEntry>,
        again: impl Fn(&str) -> bool,
    ) -> bool {
        for entry in &now {
            self.remove_echo(chat, &entry.id);
        }
        if self.unrun == now {
            return false;
        }
        for entry in std::mem::replace(&mut self.unrun, now) {
            let listed = self.unrun.iter().any(|it| it.id == entry.id);
            if !listed && again(&entry.id) && !self.transcript.iter().any(|it| it.id == entry.id) {
                self.push_echo(chat, entry);
            }
        }
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        true
    }

    /// The messages that ended without running and that the transcript has no
    /// row for, in the order they were sent. With `earlier` history not
    /// loaded yet, those sent before the first row are part of it.
    pub(crate) fn unrun(&self, earlier: bool) -> Vec<&SessionMessageEntry> {
        let first = self.transcript.first().filter(|_| earlier);
        self.unrun
            .iter()
            .filter(|it| first.is_none_or(|first| it.created_at >= first.created_at))
            .filter(|it| !self.transcript.iter().any(|row| row.id == it.id))
            .collect()
    }

    /// Whether the chat itself holds the shown message `id`: not one still on
    /// its way, nor one that ended without running.
    pub(crate) fn holds_message(&self, id: &str) -> bool {
        let mut elsewhere = self.pending_echoes().iter().chain(&self.unrun);
        !elsewhere.any(|it| it.id == id) || self.transcript.iter().any(|row| row.id == id)
    }

    /// Drop an echo (send failed — the prompt returns to the draft).
    pub fn remove_echo(&mut self, chat_id: &str, message_id: &str) {
        if let Some(confirmed) = self.confirmed_echoes.get_mut(chat_id) {
            confirmed.retain(|(e, _)| e.id != message_id);
        }
        if let Some(echoes) = self.echoes.get_mut(chat_id) {
            let previous_len = echoes.len();
            echoes.retain(|e| e.id != message_id);
            if echoes.len() != previous_len {
                self.transcript_revision = self.transcript_revision.wrapping_add(1);
            }
        }
    }

    /// Give an echo a new message id in place: a message sent again under a
    /// new identity keeps its spot and time in the chat. False when absent.
    pub(crate) fn rekey_echo(&mut self, chat_id: &str, from: &str, to: &str) -> bool {
        let Some(echo) = self
            .echoes
            .get_mut(chat_id)
            .and_then(|echoes| echoes.iter_mut().find(|e| e.id == from))
        else {
            return false;
        };
        echo.id = to.to_owned();
        for part in &mut echo.parts {
            if let zuse_model::MessagePart::Text { id, .. } = part {
                *id = format!("text:{to}");
            }
        }
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        true
    }

    /// Composer send fired: overlay the chat as Working until the host writes
    /// the user message back into the transcript (or the TTL lapses). A remote
    /// send has no live session row until the host drains the queued command —
    /// that gap read as "no live run" and flashed the Completed dot, and any
    /// phantom Working→Idle edge in it rang the done-chime on send (user
    /// report 2026-08-05).
    pub fn begin_pending_send(&mut self, chat_id: &str, message_id: &str, now: DateTime<Utc>) {
        let away_since = self.cloud_computer_coming_up().then_some(now);
        self.pending_sends.insert(
            chat_id.to_string(),
            PendingSend {
                message_id: message_id.to_string(),
                started: now,
                rejected: None,
                retried_command_id: None,
                clock_from: now,
                away_since,
            },
        );
    }

    /// Stop every waiting send's delivery clock while its computer is coming
    /// up, and start its grace again from the moment the computer is back.
    /// Runs after every change ([`Self::watch_clock_transitions`]); the reads
    /// ([`Self::delivery_overdue`]) are already right before it runs.
    pub(crate) fn sync_delivery_clocks(&mut self, now: DateTime<Utc>) {
        let away = self.cloud_computer_coming_up();
        for pending in self.pending_sends.values_mut() {
            match (away, pending.away_since) {
                (true, None) => pending.away_since = Some(now),
                (false, Some(_)) => {
                    pending.away_since = None;
                    pending.clock_from = pending.clock_from.max(now);
                }
                _ => {}
            }
        }
    }

    /// Delivery receipts outlive navigation, but may only watch a saved chat.
    pub(crate) fn watch_pending_send(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_sends.get(chat_id).cloned() else {
            return;
        };
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let chat = chat_id.to_owned();
        let message = pending.message_id;
        let params = serde_json::json!({
            "chatId": chat, "tailLimit": 1, "tailAnchor": message,
        });
        let task = cx.spawn(async move |this, cx| {
            const RETRY: std::time::Duration = std::time::Duration::from_secs(2);
            while this
                .update(cx, |state, _| {
                    state
                        .pending_sends
                        .get(&chat)
                        .is_some_and(|p| p.message_id == message && p.rejected.is_none())
                })
                .unwrap_or(false)
            {
                let stream = engine
                    .client()
                    .subscribe_scoped(methods::WATCH_DOC_MESSAGES, params.clone())
                    .await;
                if let Ok(mut stream) = stream {
                    while let Some(value) = stream.recv().await {
                        let Ok(update) =
                            serde_json::from_value::<zuse_doc::TranscriptUpdate>(value)
                        else {
                            break;
                        };
                        let settled = this.update(cx, |state, cx| {
                            let waiting = state
                                .pending_sends
                                .get(&chat)
                                .is_some_and(|p| p.message_id == message && p.rejected.is_none());
                            if !waiting {
                                return true;
                            }
                            if state.ack_pending_send_frame(&chat, &update.frame)
                                || state.apply_rejected_sends(&chat, &update.rejected_sends)
                            {
                                cx.notify();
                                return true;
                            }
                            false
                        });
                        if settled.ok() != Some(false) {
                            return;
                        }
                    }
                }
                cx.background_executor().timer(RETRY).await;
            }
        });
        self.pending_send_tasks.insert(chat_id.to_owned(), task);
    }

    /// Host explicitly rejected or expired the queued command for this pending
    /// send before writing a user entry: stop showing "Sending…" immediately
    /// instead of waiting out the full undelivered grace window.
    fn apply_rejected_sends(
        &mut self,
        chat: &str,
        rejected_sends: &[zuse_doc::RejectedSend],
    ) -> bool {
        let Some(pending) = self.pending_sends.get_mut(chat) else {
            return false;
        };
        let Some(rejected) = rejected_sends.iter().find(|r| {
            r.message_id == pending.message_id
                && pending.retried_command_id.as_deref() != Some(r.command_id.as_str())
        }) else {
            return false;
        };
        let next = RejectedPendingSend {
            command_id: rejected.command_id.clone(),
            reason: rejected.reason.clone(),
        };
        let changed = pending
            .rejected
            .as_ref()
            .is_none_or(|prev| prev.command_id != next.command_id || prev.reason != next.reason);
        pending.rejected = Some(next);
        self.pending_send_tasks.remove(chat);
        changed
    }

    /// Only a persisted user entry with the exact id proves adoption. A
    /// newer session heartbeat or another turn completing is not a receipt.
    fn ack_pending_send_frame(&mut self, chat: &str, frame: &TranscriptFrame) -> bool {
        let Some(pending) = self.pending_sends.get(chat) else {
            return false;
        };
        let matches = |entry: &SessionMessageEntry| {
            entry.id == pending.message_id && entry.role == zuse_doc::MessageRole::User
        };
        let delivered = match frame {
            TranscriptFrame::Reset { reset } => reset.iter().any(matches),
            TranscriptFrame::Delta { upsert, .. } => upsert.iter().any(|row| matches(&row.entry)),
        };
        if delivered {
            self.pending_sends.remove(chat);
            self.pending_send_tasks.remove(chat);
        }
        delivered
    }

    /// Send failed — drop the overlay so the dot tells the truth again. Only
    /// removes the overlay this message started: a quick resend must not lose
    /// its own overlay to the first send's failure cleanup.
    /// Says whether it was there.
    pub fn end_pending_send(&mut self, chat_id: &str, message_id: &str) -> bool {
        let ours = self
            .pending_sends
            .get(chat_id)
            .is_some_and(|p| p.message_id == message_id);
        if ours {
            self.pending_sends.remove(chat_id);
            self.pending_send_tasks.remove(chat_id);
        }
        ours
    }

    /// Attachment upload starting: expose its progress to the working label.
    pub fn begin_upload_progress(
        &mut self,
        total: u64,
        done: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) {
        self.upload_progress = Some(UploadProgress { done, total });
    }

    /// Upload leg over (success or failure) — the label goes back to plain
    /// send/working wording.
    pub fn end_upload_progress(&mut self) {
        self.upload_progress = None;
    }

    /// Percent of the in-flight attachment upload, clamped to 99 — the last
    /// point belongs to the commit + queue, so "100% but still spinning"
    /// never shows. `None` when no upload is in flight (or it's empty).
    pub fn upload_progress_percent(&self) -> Option<u8> {
        let progress = self.upload_progress.as_ref()?;
        if progress.total == 0 {
            return None;
        }
        let done = progress
            .done
            .load(std::sync::atomic::Ordering::Relaxed)
            .min(progress.total);
        Some(((done * 100) / progress.total).min(99) as u8)
    }

    /// A `WatchTransfers` snapshot: the engine-side relay leg's in-flight
    /// queued-attachment transfers, replacing the whole set each frame.
    pub fn apply_transfers(&mut self, transfers: Vec<zuse_protocol::TransferProgress>) -> bool {
        let transfers: HashMap<_, _> = transfers
            .into_iter()
            .map(|t| (t.upload_id, (t.done, t.total)))
            .collect();
        if self.transfers == transfers {
            return false;
        }
        self.transfers = transfers;
        true
    }

    /// Percent of one queued attachment's relay transfer, by the uploadId
    /// its `pending://{uploadId}/…` ref names. Same 99-clamp as
    /// [`Self::upload_progress_percent`]: the last point belongs to the
    /// commit, so "100% but still spinning" never shows. `None` when no
    /// bytes are moving for that upload (staged-but-waiting, retry backoff,
    /// or done) — the thumbnail falls back to its indeterminate spinner.
    pub fn transfer_percent(&self, upload_id: &str) -> Option<u8> {
        let (done, total) = self.transfers.get(upload_id)?;
        if *total == 0 {
            return None;
        }
        Some(((done.min(total) * 100) / total).min(99) as u8)
    }

    /// Is a send still in flight for this chat (unacked)? Inside the grace
    /// window normally; while the chat's delivery path is degraded the
    /// overlay holds indefinitely — the truth IS "Queued", and silently
    /// expiring back to Idle left a queued send with no visible trace at
    /// all (the 30s→silence hole, 2026-08-19).
    pub fn send_pending(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        self.pending_sends.get(chat_id).is_some_and(|p| {
            p.rejected.is_none()
                && (!self.delivery_overdue(p, now) || self.chat_delivery_degraded(chat_id))
        }) && !self.cloud_wake_failed()
    }

    /// The send has sat unadopted past the grace window (or was explicitly
    /// rejected by the host): surface the EXPLICIT failed state ("Not
    /// delivered — retry") instead of either faking progress or silently
    /// forgetting the send ever happened.
    pub fn send_undelivered(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        self.pending_sends
            .get(chat_id)
            .is_some_and(|p| p.rejected.is_some() || self.delivery_overdue(p, now))
    }

    /// Why the pending send reads as not delivered, when that is known: the
    /// host's reason for rejecting it, or its cloud computer that could not
    /// be woken or never came up, with that reason's code and the message's
    /// reference. Never silent: the line it shows on has Retry.
    pub(crate) fn send_failure_reason(&self, chat_id: &str, now: DateTime<Utc>) -> Option<String> {
        let pending = self.pending_sends.get(chat_id)?;
        if let Some(rejected) = &pending.rejected {
            return rejected.reason.clone();
        }
        let code = zuse_protocol::messages::held::COMPUTER_NEEDS_ATTENTION;
        if let Some(error) = self
            .computer_wake_error()
            .filter(|_| self.cloud_wake_failed())
        {
            let tail = zuse_message_trace::reference::suffix(code, &pending.message_id);
            return Some(format!("{error}{tail}"));
        }
        (self.cloud_computer_coming_up() && self.delivery_overdue(pending, now))
            .then(|| zuse_message_trace::code::user_text(code, &pending.message_id))
    }

    /// The one delivery clock. A send is overdue when its computer's wake
    /// failed, when its computer stayed coming up past
    /// [`COMING_UP_GRACE_MS`], or when its computer could take it for longer
    /// than [`UNDELIVERED_GRACE_MS`]. Time spent coming up never counts
    /// toward the grace: a computer back after a long wake gives the message
    /// its full grace from then.
    fn delivery_overdue(&self, pending: &PendingSend, now: DateTime<Utc>) -> bool {
        let since = |at: DateTime<Utc>| now.signed_duration_since(at).num_milliseconds();
        if self.cloud_wake_failed() {
            return true;
        }
        if self.cloud_computer_coming_up() {
            return since(pending.away_since.unwrap_or(pending.clock_from)) > COMING_UP_GRACE_MS;
        }
        // Just back, and its clock not restarted yet: the grace starts now.
        if pending.away_since.is_some() {
            return false;
        }
        since(pending.clock_from) > UNDELIVERED_GRACE_MS
    }

    /// Retry pressed: restart the grace clock so the overlay returns to its
    /// Sending/Queued phase while the re-kicked delivery runs.
    pub fn retry_pending_send(&mut self, chat_id: &str, now: DateTime<Utc>) {
        let away_since = self.cloud_computer_coming_up().then_some(now);
        if let Some(p) = self.pending_sends.get_mut(chat_id) {
            if let Some(rejected) = p.rejected.take() {
                p.retried_command_id = Some(rejected.command_id);
            }
            p.started = now;
            p.clock_from = now;
            p.away_since = away_since;
        }
    }

    /// When the in-flight send (if any, inside the TTL) was fired — the
    /// elapsed-timer base while the overlay reads as Working. The session
    /// row's `started_at` still belongs to the PREVIOUS turn during this
    /// window, and showing it made a fresh send open at the old turn's
    /// half-hour mark.
    pub fn pending_send_started(&self, chat_id: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.pending_sends
            .get(chat_id)
            .filter(|p| {
                p.rejected.is_none()
                    && (!self.delivery_overdue(p, now) || self.chat_delivery_degraded(chat_id))
            })
            .filter(|_| !self.cloud_wake_failed())
            .map(|p| p.started)
    }

    /// The host executed the queued command iff the sent message's id showed
    /// up in the transcript (it writes the message before — causally with —
    /// the Working status; sessions.rs dispatch paths).
    fn ack_pending_send_from_transcript(&mut self) {
        if let Some(chat_id) = self.selected_chat.as_deref()
            && let Some(pending) = self.pending_sends.get(chat_id)
            && self.transcript.iter().any(|e| e.id == pending.message_id)
        {
            self.pending_sends.remove(chat_id);
            self.pending_send_tasks.remove(chat_id);
        }
    }

    /// A send the host held for the next turn shows as its queue row, not
    /// as an echo: drop echoes (and the pending-send overlay) for queued ids.
    pub fn apply_queue(&mut self, items: Vec<zuse_doc::QueuedMessage>) {
        // A device's queue has no origins: the id and the header tell.
        let internal = items.iter().filter(|row| is_internal_queued(row));
        let internal = internal.map(|row| row.id.clone()).collect();
        self.host_queue_read(items, HashMap::new(), internal);
    }

    /// [`Self::apply_queue`] for cloud chat `chat`, whose waiting messages
    /// are the server's records, in the order they will be sent.
    /// `message_ids` names the transcript message each row sends, by queue
    /// id: a row whose message is already in the transcript was sent and
    /// isn't shown, whichever of the two arrives first. `internal` are the
    /// rows whose record says nobody wrote them. `recorded` says
    /// whether the records know a message: one queued from this app then
    /// shows from its record alone. Nothing happens while another chat is
    /// selected.
    pub(crate) fn apply_cloud_queue(
        &mut self,
        chat: &str,
        items: Vec<zuse_doc::QueuedMessage>,
        message_ids: HashMap<String, String>,
        internal: HashSet<String>,
        recorded: impl Fn(&str) -> bool,
    ) {
        if self.selected_chat.as_deref() != Some(chat) {
            return;
        }
        if let Some(rows) = self.optimistic_queue.get_mut(chat) {
            rows.retain(|row| !recorded(&row.message_id));
        }
        self.host_queue_read(items, message_ids, internal);
    }

    /// The messages of `released` that the queue of `chat` shows leave it for
    /// the chat, in the queue's order, where each stands until the transcript
    /// has it.
    pub(crate) fn leave_queue_for_chat(&mut self, chat: &str, released: HashMap<String, String>) {
        if self.selected_chat.as_deref() != Some(chat) {
            return;
        }
        let rows = self.queue.iter().map(|row| row.id.clone());
        let leaving: Vec<_> = rows
            .filter(|id| !self.transcript.iter().any(|entry| entry.id == *id))
            .filter_map(|id| Some((released.get(&id)?.clone(), id)))
            .collect();
        // Echoes that come back are sorted by their time, so each gets its own.
        let now = chrono::Utc::now().timestamp_millis();
        for (at, (text, id)) in (now..).zip(leaving) {
            let echo = self.user_echo(&id, format!("text:{id}"), text, at);
            self.push_echo(chat, echo);
        }
    }

    fn host_queue_read(
        &mut self,
        items: Vec<zuse_doc::QueuedMessage>,
        message_ids: HashMap<String, String>,
        internal: HashSet<String>,
    ) {
        self.queued_message_ids = message_ids;
        self.internal_queued = internal;
        if let Some(chat_id) = self.selected_chat.as_deref() {
            if let Some(echoes) = self.echoes.get_mut(chat_id) {
                let before = echoes.len();
                echoes.retain(|echo| !items.iter().any(|q| q.id == echo.id));
                if echoes.len() != before {
                    self.transcript_revision = self.transcript_revision.wrapping_add(1);
                }
            }
            if self
                .pending_sends
                .get(chat_id)
                .is_some_and(|p| items.iter().any(|q| q.id == p.message_id))
            {
                self.pending_sends.remove(chat_id);
                self.pending_send_tasks.remove(chat_id);
            }
        }
        self.host_queue = items;
        self.rebuild_queue();
    }

    /// [`Self::queue`]: the host's rows, minus rows just removed here, then
    /// this app's queued cloud messages the server's records don't know yet,
    /// in the order they were sent. No timer drops a queued message.
    ///
    /// A queued row whose message is in the transcript was sent: it is not
    /// listed, whether the host still lists it or not. A cloud chat's
    /// transcript can be ahead of its records.
    fn rebuild_queue(&mut self) {
        let now = chrono::Utc::now().timestamp_millis();
        self.removed_queued
            .retain(|_, at| now - *at < REMOVED_QUEUED_GRACE_MS);
        let transcript = &self.transcript;
        // Newest first: a message just sent is at the end.
        let sent = |message: &str| transcript.iter().rev().any(|entry| entry.id == message);
        let message_ids = &self.queued_message_ids;
        let removed = &self.removed_queued;
        let hidden = |id: &str| {
            removed.contains_key(id) || message_ids.get(id).is_some_and(|message| sent(message))
        };
        let host = &self.host_queue;
        // An Intern's own deliveries (worker reports, wakes, schedules) wait
        // in the same queue behind the running turn, but nobody typed them:
        // they are delivered as usual and never listed as the user's.
        let mut queue: Vec<_> = host
            .iter()
            .filter(|row| !hidden(&row.id) && !self.internal_queued.contains(&row.id))
            .cloned()
            .collect();
        if let Some(chat) = self.selected_chat.as_deref()
            && let Some(rows) = self.optimistic_queue.get_mut(chat)
        {
            rows.retain(|row| {
                !sent(&row.message_id) && !host.iter().any(|item| item.id == row.item.id)
            });
            queue.extend(
                rows.iter()
                    .filter(|row| !removed.contains_key(&row.item.id))
                    .map(|row| row.item.clone()),
            );
        }
        if self.queue != queue {
            self.queue = queue;
        }
    }

    /// Where the host's queue holds the row shown at `index` in
    /// [`Self::queue`], which leaves out rows the host still lists (an
    /// Intern's own deliveries, rows just sent or removed). A move names the
    /// host's position; `index` itself when the host doesn't list the row.
    pub(crate) fn host_queue_index(&self, index: usize) -> usize {
        self.queue
            .get(index)
            .and_then(|shown| self.host_queue.iter().position(|row| row.id == shown.id))
            .unwrap_or(index)
    }

    /// Show a message the user just queued in a cloud chat at once.
    pub(crate) fn push_optimistic_queued(&mut self, chat_id: &str, row: OptimisticQueued) {
        let rows = self.optimistic_queue.entry(chat_id.to_owned()).or_default();
        if !rows.iter().any(|r| r.item.id == row.item.id) {
            rows.push(row);
        }
        self.rebuild_queue();
    }

    /// Drop an optimistic row (the user discarded a message that wasn't sent).
    pub(crate) fn drop_optimistic_queued(&mut self, chat_id: &str, id: &str) {
        if let Some(rows) = self.optimistic_queue.get_mut(chat_id) {
            rows.retain(|row| row.item.id != id);
        }
        self.rebuild_queue();
    }

    /// This app's not-yet-listed copy of a queued row, if it is one.
    pub(crate) fn optimistic_queued(&self, id: &str) -> Option<&OptimisticQueued> {
        let chat = self.selected_chat.as_deref()?;
        self.optimistic_queue
            .get(chat)?
            .iter()
            .find(|row| row.item.id == id)
    }

    /// A row the host confirmed removing leaves at once and stays gone.
    pub(crate) fn forget_queued(&mut self, id: &str) {
        self.removed_queued
            .insert(id.to_owned(), chrono::Utc::now().timestamp_millis());
        self.rebuild_queue();
    }

    /// Whether Stop holds the selected chat's queue (false when unknown).
    pub(crate) fn selected_queue_paused(&self) -> bool {
        self.queue_paused.as_ref().is_some_and(|(chat, paused)| {
            *paused && self.selected_chat.as_deref() == Some(chat.as_str())
        })
    }

    /// Record the host's pause state for `chat_id`.
    pub(crate) fn set_queue_paused(&mut self, chat_id: &str, paused: bool) {
        self.queue_paused = Some((chat_id.to_owned(), paused));
    }

    /// Unconfirmed echoes for the selected chat, in send order.
    pub fn pending_echoes(&self) -> &[SessionMessageEntry] {
        self.selected_chat
            .as_deref()
            .and_then(|id| self.echoes.get(id))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    // ---- queries ----

    /// Non-archived, top-level chats in sidebar order. Chats spawned by
    /// another chat (`parent_chat_id`, the Zuse MCP's orchestration link)
    /// are the parent's workers, not sessions the user started: they stay
    /// reachable by id/deep link but never take a sidebar row or jump slot.
    /// Voice orchestrator chats are hidden the same way.
    pub fn visible_chats(&self) -> impl Iterator<Item = &Chat> {
        self.chats
            .iter()
            .filter(|c| !c.archived && c.is_top_level() && !self.chat_continues_elsewhere(&c.id))
    }

    pub(crate) fn restore_composer_target(
        &mut self,
        defaults: &crate::settings::composer::ComposerDefaults,
    ) {
        if self.selected_chat.is_some() || self.no_project {
            return;
        }
        if self.selected_device.is_none() {
            self.selected_device = defaults.device.clone();
        }
        if self.selected_space.is_none() {
            self.no_project = defaults.no_project;
            self.selected_space = if defaults.no_project {
                None
            } else {
                defaults.project.clone()
            };
        }
    }

    pub(crate) fn current_canvas_target(&self) -> CanvasTarget {
        CanvasTarget {
            missing_repository: self.missing_repository.clone(),
            space: self.selected_space.clone(),
            no_project: self.no_project,
            device: self.selected_device.clone(),
        }
    }

    /// Put back the canvas target set aside when a chat opened. A project
    /// deleted meanwhile heals the way [`Self::apply_spaces`] would.
    fn restore_canvas_target(&mut self) {
        let Some(target) = self.canvas_target.take() else {
            return;
        };
        self.missing_repository = target.missing_repository;
        self.selected_device = target.device;
        self.no_project = target.no_project;
        self.selected_space = target.space;
        if self.spaces_synced
            && !self.no_project
            && self
                .selected_space
                .as_ref()
                .is_none_or(|id| !self.spaces.iter().any(|s| &s.id == id))
        {
            self.selected_space = self.first_space_on_picked_device();
        }
    }

    pub fn selected_space_row(&self) -> Option<&Space> {
        if self.no_project {
            return None;
        }
        let id = self.selected_space.as_deref()?;
        self.spaces.iter().find(|s| s.id == id)
    }

    /// The device the new-session canvas targets: the picked project's host
    /// when one is selected, else the explicit device pick, else this device.
    pub fn effective_device_id(&self) -> Option<String> {
        if let Some(space) = self.selected_space_row() {
            return Some(space.device_id.clone());
        }
        self.selected_device
            .clone()
            .or_else(|| self.local_device_id.clone())
    }

    /// Switching devices must never select an unrelated project.
    pub fn select_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let moving = self
            .selected_space_row()
            .filter(|s| s.device_id != device_id);
        if let Some(space) = moving {
            let first = self
                .project_members(space)
                .into_iter()
                .find(|s| s.device_id == device_id)
                .map(|s| s.id.clone());
            self.no_project = first.is_none();
            self.selected_space = first;
        }
        self.selected_device = Some(device_id);
        cx.notify();
    }

    pub fn space_row(&self, space_id: &str) -> Option<&Space> {
        self.spaces.iter().find(|s| s.id == space_id)
    }

    /// Spaces in display order — case-insensitive alphabetical, the order
    /// both space selectors (sidebar filter, composer picker) list rows in.
    /// Ties break on id so the order is stable across renders.
    pub fn spaces_sorted(&self) -> Vec<&Space> {
        let mut spaces: Vec<&Space> = self.spaces.iter().collect();
        spaces.sort_by_key(|s| (s.display_name().to_lowercase(), s.id.clone()));
        spaces
    }

    pub fn space_for_chat(&self, chat: &Chat) -> Option<&Space> {
        self.space_row(chat.space_id.as_deref()?)
    }

    /// The space whose name and color stand for `space`'s whole project
    /// ([`zuse_protocol::view::representative_space`]).
    pub fn representative_space<'a>(&'a self, space: &'a Space) -> &'a Space {
        zuse_protocol::view::representative_space(&self.spaces, space)
    }

    /// Every space of `space`'s project ([`zuse_protocol::view::project_key`]):
    /// this device's first, then by device name and path.
    pub fn project_members(&self, space: &Space) -> Vec<&Space> {
        let key = zuse_protocol::view::project_key(space);
        let local = self.local_device_id.as_deref();
        let mut members: Vec<&Space> = self
            .spaces
            .iter()
            .filter(|s| zuse_protocol::view::project_key(s) == key)
            .collect();
        members.sort_by_key(|s| {
            (
                local != Some(s.device_id.as_str()),
                self.device_name(&s.device_id)
                    .unwrap_or_default()
                    .to_lowercase(),
                s.path.clone(),
                s.id.clone(),
            )
        });
        members
    }

    /// Non-archived chats of a space in tab (creation) order. Chats with a
    /// dangling/missing `space_id` are invisible by construction.
    pub fn chats_in_space(&self, space_id: &str) -> Vec<&Chat> {
        let mut chats: Vec<&Chat> = self
            .visible_chats()
            .filter(|c| c.space_id.as_deref() == Some(space_id))
            .filter(|c| !self.intern_hides_chat(c))
            .collect();
        sort_tabs(&mut chats);
        chats
    }

    pub fn device_name(&self, device_id: &str) -> Option<&str> {
        self.devices
            .iter()
            .find(|d| d.id == device_id)
            .map(|d| d.name.as_str())
            .or_else(|| {
                (self.local_device_id.as_deref() == Some(device_id))
                    .then_some(self.computer_label.as_deref())
                    .flatten()
            })
    }

    /// Host-presence check: is this device's 15s presence heartbeat fresh?
    /// Distinguishes "host offline" (its queued work syncs when it returns)
    /// from slow sync. The local device is trivially online; unknown devices
    /// get the benefit of the doubt (no evidence — don't cry wolf).
    pub fn device_online(&self, device_id: &str, now: DateTime<Utc>) -> bool {
        if self.local_device_id.as_deref() == Some(device_id) {
            return true;
        }
        match self.devices.iter().find(|d| d.id == device_id) {
            Some(d) => crate::settings::devices::device_online(d.last_seen_at, now),
            None => true,
        }
    }

    /// The "@ device" tag for a space — shared by the space pickers' rows,
    /// the sidebar filter trigger, and the composer's space chip. Returns
    /// `(tag, offline)`; staleness renders as a disconnected GLYPH at the
    /// call sites (user request), never words in the tag.
    pub fn space_device_tag(&self, space: &Space, now: DateTime<Utc>) -> (String, bool) {
        let offline = !self.device_online(&space.device_id, now);
        let device = self
            .device_name(&space.device_id)
            .unwrap_or("Unknown device");
        (format!("@ {device}"), offline)
    }

    /// Does the selected space's folder have git? Drives the branch picker and
    /// the diff sidebar (owner-stamped, synced — no RPC).
    pub fn selected_space_git(&self) -> bool {
        self.selected_space_row().is_some_and(|s| s.git_detected)
    }

    /// Full display status for a chat (tab dots, sidebar rows): its turn
    /// activity while a turn runs or waits on the user (a send in flight
    /// counts, see [`Self::begin_pending_send`]), else whether it settled
    /// unseen or errored.
    pub fn display_status_for(&self, chat: &Chat, now: DateTime<Utc>) -> ChatIndicator {
        if let Some(live) =
            crate::turn_activity::TurnActivity::local(self, &chat.id, now).indicator()
        {
            return live;
        }
        // The session counts here as far as it does above: a turn that is not
        // live there is not live in a row either.
        let session = self
            .session_for(&chat.id)
            .filter(|_| self.session_indicator(&chat.id, now) != Indicator::None);
        match display_status(chat, session, now) {
            ChatIndicator::Idle if self.background_settled.contains(&chat.id) => {
                ChatIndicator::Completed
            }
            status => status,
        }
    }

    /// The sidebar's Sessions list: every non-archived chat of a LIVE space,
    /// on any device — idle included — in pure recency order (status drives
    /// the dot, never the position; see [`sort_active`]).
    pub fn overview_chats(&self, now: DateTime<Utc>) -> Vec<(ChatIndicator, &Chat)> {
        let attention = self.attention_view();
        let mut rows: Vec<(ChatIndicator, &Chat)> = self
            .visible_chats()
            // Snoozed and settled threads leave every sidebar route (pins,
            // sections, projects, jump slots) and keep their placement.
            .filter(|c| attention.sidebar_row(&c.id, now))
            .filter(|c| match c.space_id.as_deref() {
                // Project-less sessions are first-class rows.
                None => true,
                Some(id) => self.space_row(id).is_some(),
            })
            .map(|c| (self.display_status_for(c, now), c))
            .collect();
        sort_active(&mut rows);
        rows
    }

    /// The sidebar's active list exactly as it is drawn: [`Self::overview_chats`]
    /// narrowed to the current project filter. The jump shortcuts and their
    /// hints both count positions here, so neither can drift from the rows on
    /// screen.
    pub fn sidebar_chats(
        &self,
        now: DateTime<Utc>,
        space_filter: Option<&str>,
    ) -> Vec<(ChatIndicator, &Chat)> {
        let in_filter = self.project_filter(space_filter);
        let rows = self.overview_chats(now);
        // A row stands for its whole thread: a sibling conversation working
        // (or waiting on input) in another tab lights the row too. A sibling's
        // unseen finish badges its own tab only: opening the thread marks the
        // tab in front seen, so a rolled-up check would never clear.
        let mut thread_status: HashMap<&str, ChatIndicator> = HashMap::new();
        for (status, chat) in &rows {
            let status = if chat.thread_id.is_some() && *status == ChatIndicator::Completed {
                ChatIndicator::Idle
            } else {
                *status
            };
            thread_status
                .entry(chat.thread_id())
                .and_modify(|rolled| *rolled = louder_indicator(*rolled, status))
                .or_insert(status);
        }
        rows.into_iter()
            .filter(|(_, chat)| chat.thread_id.is_none() && in_filter(chat))
            // Interns list their own threads; projects don't repeat them.
            .filter(|(_, chat)| !self.intern_hides_chat(chat))
            .map(|(status, chat)| {
                (
                    thread_status
                        .get(chat.id.as_str())
                        .copied()
                        .unwrap_or(status),
                    chat,
                )
            })
            .collect()
    }

    /// Regular thread roots, including quiet entries, with rolled-up row status.
    /// Intern captains and workers retain their own sidebar section.
    pub fn activity_entries(
        &self,
        now: DateTime<Utc>,
        space_filter: Option<&str>,
    ) -> Vec<(ChatIndicator, &Chat)> {
        let in_filter = self.project_filter(space_filter);
        let attention = self.attention_view();
        let mut thread_status: HashMap<&str, ChatIndicator> = HashMap::new();
        for chat in self.visible_chats() {
            let status = self.display_status_for(chat, now);
            let status = if chat.thread_id.is_some() && status == ChatIndicator::Completed {
                ChatIndicator::Idle
            } else {
                status
            };
            thread_status
                .entry(chat.thread_id())
                .and_modify(|rolled| *rolled = louder_indicator(*rolled, status))
                .or_insert(status);
        }
        self.visible_chats()
            .filter(|chat| chat.thread_id.is_none())
            .filter(|chat| {
                let live_space = chat
                    .space_id
                    .as_deref()
                    .is_none_or(|id| self.space_row(id).is_some());
                // A coordinator stays with its Intern until Standard releases it
                // (`intern_hides_chat`); a true orphan is then a regular root.
                live_space
                    && in_filter(chat)
                    && !(zuse_protocol::attention::coordinator_shaped(&chat.id)
                        && self.intern_hides_chat(chat))
                    && attention.captain_target(&chat.id).is_none()
                    && !attention.is_worker(&chat.id)
            })
            .map(|chat| {
                (
                    thread_status
                        .get(chat.id.as_str())
                        .copied()
                        .unwrap_or_else(|| self.display_status_for(chat, now)),
                    chat,
                )
            })
            .collect()
    }

    /// The sidebar's project filter matches by repository: it stores one
    /// checkout's space id, and a chat in ANY checkout of that repository
    /// (clones and worktrees on every device, [`zuse_protocol::view::project_key`])
    /// matches. A filter naming a space not synced here matches its own id.
    pub fn project_filter<'a>(&'a self, filter: Option<&str>) -> impl Fn(&Chat) -> bool + 'a {
        let filter = filter.map(|id| {
            (
                id.to_owned(),
                self.space_row(id).map(zuse_protocol::view::project_key),
            )
        });
        move |chat| {
            let Some((id, key)) = &filter else {
                return true;
            };
            match chat.space_id.as_deref() {
                Some(space_id) if space_id == id => true,
                Some(space_id) => key.as_ref().is_some_and(|key| {
                    self.space_row(space_id)
                        .is_some_and(|space| zuse_protocol::view::project_key(space) == *key)
                }),
                None => false,
            }
        }
    }

    /// Every project — one per repository across devices — as its checkouts
    /// in [`Self::project_members`] order (this device's first), ordered by
    /// the project's name.
    pub fn projects(&self) -> Vec<Vec<&Space>> {
        let mut seen = std::collections::HashSet::new();
        let mut projects: Vec<Vec<&Space>> = self
            .spaces
            .iter()
            .filter(|space| seen.insert(zuse_protocol::view::project_key(space)))
            .map(|space| self.project_members(space))
            .collect();
        projects.sort_by_key(|members| {
            let representative = self.representative_space(members[0]);
            (
                representative.display_name().to_lowercase(),
                representative.id.clone(),
            )
        });
        projects
    }

    /// A project's host tag: its one device as in [`Self::space_device_tag`],
    /// else the devices holding a checkout. Offline only when every one is.
    pub fn project_device_tag(&self, members: &[&Space], now: DateTime<Utc>) -> (String, bool) {
        let mut devices: Vec<&str> = Vec::new();
        for member in members {
            if !devices.contains(&member.device_id.as_str()) {
                devices.push(member.device_id.as_str());
            }
        }
        match devices.as_slice() {
            [] => (String::new(), false),
            [_] => self.space_device_tag(members[0], now),
            _ => {
                let offline = devices.iter().all(|d| !self.device_online(d, now));
                let tag = if devices.len() == 2 {
                    devices
                        .iter()
                        .map(|d| self.device_name(d).unwrap_or("Unknown device"))
                        .collect::<Vec<_>>()
                        .join(" · ")
                } else {
                    format!("{} devices", devices.len())
                };
                (format!("@ {tag}"), offline)
            }
        }
    }

    pub fn session_for(&self, chat_id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.chat_id == chat_id)
    }

    /// The turn in `chat` completed (`last_completed_turn_at`, set only for
    /// a turn that finished, never for Stop or a failure) under
    /// [`REPLY_LANDING_MS`] ago, and the chat in front does not have all of
    /// its reply (`last_completed_turn` is the reply's id) nor any answer to
    /// the newest message. Its working line stays until the reply is drawn
    /// (ZAP-48): a relayed computer's session row settles before its
    /// transcript frame lands, and the line used to vanish for seconds.
    /// A turn whose reply is here says nothing about a message sent after
    /// it: one that was stopped or cut off is not on its way.
    pub(crate) fn reply_landing(&self, chat: &str, now: DateTime<Utc>) -> bool {
        if self.selected_chat.as_deref() != Some(chat) {
            return false;
        }
        let Some(session) = self.session_for(chat) else {
            return false;
        };
        if session.status != zuse_protocol::SessionStatus::Idle {
            return false;
        }
        let Some(completed) = session.last_completed_turn_at else {
            return false;
        };
        let here = self.transcript.iter().rev().any(|entry| {
            session.last_completed_turn.as_deref() == Some(entry.id.as_str())
                && entry.status != Some(zuse_model::MessageStatus::Streaming)
        });
        // A host clock ahead of this one counts as just now.
        let age = now
            .signed_duration_since(completed)
            .num_milliseconds()
            .max(0);
        age < REPLY_LANDING_MS && !here && !reply_drawn(&self.transcript)
    }

    /// The newest message in `chat` (the chat in front) was sent under
    /// [`REPLY_AWAIT_MS`] ago and its host has not reported anything since:
    /// no turn yet, none completed, no Stop, no failure, and no message of
    /// the agent that ended (an error is no reply, but it is the end). A
    /// turn is about to
    /// run for it, so the working line and Stop show from the moment it is
    /// sent until the session takes over, never an empty pane (ZAP-48,
    /// 2026-12-21: a team cloud Intern showed only the bubble for seconds).
    pub(crate) fn reply_awaited(&self, chat: &str, now: DateTime<Utc>) -> bool {
        if self.selected_chat.as_deref() != Some(chat) {
            return false;
        }
        let Some(newest) = self.newest_unanswered() else {
            return false;
        };
        // GitHub activity may be there only to be read (a note for the next
        // turn). Nobody waits on it: a turn it starts says so itself.
        if newest.parts.iter().any(|part| {
            matches!(
                part,
                zuse_model::MessagePart::MessageSource {
                    source: zuse_protocol::slack::MessageSource::GitHub { .. },
                    ..
                }
            )
        }) {
            return false;
        }
        if crate::turn_activity::cloud::turn_ended(&self.transcript, &newest.id, None) {
            return false;
        }
        let asked = newest.created_at;
        let age = now.timestamp_millis() - asked;
        if !(0..REPLY_AWAIT_MS).contains(&age.max(0)) || asked <= 0 {
            return false;
        }
        self.session_for(chat).is_none_or(|session| {
            session.status == zuse_protocol::SessionStatus::Idle
                && session.updated_at.timestamp_millis() <= asked
                && session
                    .last_completed_turn_at
                    .is_none_or(|at| at.timestamp_millis() <= asked)
        })
    }

    /// The chat in front's newest message with no reply drawn:
    /// a message shown before its host confirmed it (an echo), else the
    /// transcript's newest user message when nothing answers it yet.
    pub(crate) fn newest_unanswered(&self) -> Option<&SessionMessageEntry> {
        let echo = self
            .pending_echoes()
            .iter()
            .filter(|entry| entry.role == zuse_model::MessageRole::User)
            .max_by_key(|entry| entry.created_at);
        echo.or_else(|| {
            if reply_drawn(&self.transcript) {
                return None;
            }
            self.transcript
                .iter()
                .rev()
                .find(|entry| entry.role == zuse_model::MessageRole::User)
        })
    }

    /// Staleness-checked status dot for a chat row. A send in flight reads as
    /// Working (see [`Self::display_status_for`]).
    pub fn indicator_for(&self, chat_id: &str, now: DateTime<Utc>) -> Indicator {
        if self.send_pending(chat_id, now) {
            return Indicator::Working;
        }
        self.session_indicator(chat_id, now)
    }

    /// [`Self::indicator_for`] by the chat's session alone: a send in flight
    /// has no turn yet.
    pub(crate) fn session_indicator(&self, chat_id: &str, now: DateTime<Utc>) -> Indicator {
        let indicator = effective_indicator(self.session_for(chat_id), now);
        // An offline computer's sessions are what it last sent: they never
        // claim work is running now. One that is only reconnecting (a server
        // deploy) works on: its last word stands until it is back with a new
        // one, or for as long as any session does without an update.
        if self.computer_offline()
            && !self.remote_reconnecting
            && matches!(indicator, Indicator::Working | Indicator::AwaitingInput)
        {
            return Indicator::None;
        }
        indicator
    }

    /// The earliest moment after `now` at which a clock-derived value flips
    /// with no frame to announce it: a Working/AwaitingInput session going
    /// stale ([`SESSION_STALE_MS`]), a remote device leaving its online window
    /// (offline glyphs, degraded delivery, Queued badges), or a pending send's
    /// grace expiring into "Not delivered". Each deadline is the first instant
    /// the predicate reads differently. Relative-time labels are excluded:
    /// they advance on the views' minute heartbeat. Pure.
    pub fn next_clock_transition(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.clock_deadlines()
            .filter(|deadline| *deadline > now)
            .min()
    }

    /// Whether any clock-driven transition fell in `(from, to]`. Heartbeats
    /// that move a deadline later without notifying (session and device
    /// liveness leases) leave an armed timer early; this tells a real
    /// transition from such an obsolete wake. Pure.
    fn clock_transition_between(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> bool {
        self.clock_deadlines()
            .any(|deadline| from < deadline && deadline <= to)
    }

    /// Sessions working or waiting for an answer on this computer's own
    /// device: what stopping its engine now would interrupt.
    pub(crate) fn busy_sessions(&self) -> usize {
        self.sessions
            .iter()
            .filter(|session| {
                matches!(
                    session.status,
                    zuse_protocol::SessionStatus::Working
                        | zuse_protocol::SessionStatus::AwaitingInput
                )
            })
            .count()
    }

    fn clock_deadlines(&self) -> impl Iterator<Item = DateTime<Utc>> + '_ {
        let stale = self
            .sessions
            .iter()
            .filter(|session| {
                matches!(
                    session.status,
                    zuse_protocol::SessionStatus::Working
                        | zuse_protocol::SessionStatus::AwaitingInput
                ) || session.running_subagents > 0
                    || session.background_tasks.iter().any(|task| task.running())
            })
            // `age_ms > SESSION_STALE_MS` first holds one millisecond past it.
            .map(|session| {
                session.updated_at + chrono::TimeDelta::milliseconds(SESSION_STALE_MS + 1)
            });
        let offline = self
            .devices
            .iter()
            .filter(|device| self.local_device_id.as_deref() != Some(device.id.as_str()))
            .filter_map(|device| device.last_seen_at)
            // Whole seconds `<= DEVICE_ONLINE_WINDOW_SECS` stay online.
            .map(|at| {
                at + chrono::TimeDelta::seconds(
                    crate::settings::devices::DEVICE_ONLINE_WINDOW_SECS + 1,
                )
            });
        let grace = self
            .pending_sends
            .values()
            .filter(|pending| pending.rejected.is_none())
            .flat_map(|pending| {
                [
                    (pending.clock_from, UNDELIVERED_GRACE_MS),
                    (
                        pending.away_since.unwrap_or(pending.clock_from),
                        COMING_UP_GRACE_MS,
                    ),
                ]
                .map(|(from, grace)| from + chrono::TimeDelta::milliseconds(grace + 1))
            });
        // A completed turn's line bridging its reply goes at its deadline.
        let landing = self.sessions.iter().filter_map(|session| {
            session
                .last_completed_turn_at
                .map(|at| at + chrono::TimeDelta::milliseconds(REPLY_LANDING_MS))
        });
        let awaited = self
            .newest_unanswered()
            .and_then(|it| DateTime::from_timestamp_millis(it.created_at + REPLY_AWAIT_MS));
        stale
            .chain(offline)
            .chain(grace)
            .chain(landing)
            .chain(awaited)
    }

    /// Notify this entity at every clock-driven transition, so each state
    /// observer (composer interrupts, session sounds, views) sees a session
    /// go stale, a device go dark or a send's grace expire on time — no state
    /// frame announces those. Idempotent; every notify re-arms a single
    /// one-shot timer for the next deadline, so idle state never polls.
    pub fn watch_clock_transitions(&mut self, cx: &mut Context<Self>) {
        if self.clock.observation.is_none() {
            self.clock.observation =
                Some(cx.observe_self(|state, cx| state.arm_clock_transition(cx)));
        }
        self.arm_clock_transition(cx);
    }

    /// Re-evaluate the clock-dependent parts of the change-detection caches.
    fn refresh_clock_presentations(&mut self, now: DateTime<Utc>) {
        self.session_presence_presentation = session_presence_at(&self.sessions, now);
        if self.device_presentation.is_some() {
            self.device_presentation = Some(device_presentation_at(&self.devices, now));
        }
    }

    fn arm_clock_transition(&mut self, cx: &mut Context<Self>) {
        let now = clock_now();
        self.sync_delivery_clocks(now);
        self.clock.checked_at = Some(now);
        let wake = self.next_clock_transition(now);
        if wake == self.clock.wake_at && self.clock.task.is_some() {
            return;
        }
        self.clock.wake_at = wake;
        self.clock.task = wake.map(|wake| {
            let delay = (wake - now).to_std().unwrap_or_default();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |state, cx| {
                    state.clock.wake_at = None;
                    state.clock.task = None;
                    let now = clock_now();
                    let from = state.clock.checked_at.unwrap_or(now);
                    if state.clock_transition_between(from, now) {
                        // Record what this transition changed, so the frame
                        // that later reverts it (a heartbeat reviving the
                        // session or device) compares unequal and notifies.
                        state.refresh_clock_presentations(now);
                        // The self-observer re-arms for the next deadline.
                        cx.notify();
                    } else {
                        state.arm_clock_transition(cx);
                    }
                })
                .ok();
            })
        });
    }

    /// Where `chat` moved, when it was handed off (and moved back or not):
    /// it continues elsewhere and takes no messages here.
    pub(crate) fn chat_moved(&self, chat: &str) -> Option<&zuse_protocol::handoff::LocalMove> {
        self.chat_moves.get(chat).and_then(Option::as_ref)
    }

    /// A chat of this computer whose move finished: the chat it moved into
    /// (the cloud chat, or the chat that came back) is its row now, so the
    /// sidebar lists the chat once, where it continues.
    pub(crate) fn chat_continues_elsewhere(&self, chat: &str) -> bool {
        self.chat_moved(chat).is_some_and(|entry| {
            !entry.moving && (entry.returned_chat_id.is_some() || !entry.workspace_id.is_empty())
        })
    }

    /// Whether the cloud chat of `workspace` is a chat of this computer that
    /// is still moving there, or that moved back again: until the move
    /// finishes, and after it returns, the chat here stands for it.
    pub(crate) fn cloud_chat_shown_here(&self, workspace: &str) -> bool {
        !workspace.is_empty()
            && self.chat_moves.values().flatten().any(|entry| {
                entry.workspace_id == workspace
                    && (entry.moving || entry.returned_chat_id.is_some())
            })
    }

    pub fn selected_chat_row(&self) -> Option<&Chat> {
        let id = self.selected_chat.as_deref()?;
        self.chats.iter().find(|c| c.id == id)
    }

    /// Whether the selected chat is a conversation the window shows as one
    /// (its header, transcript and chrome), not the new-chat canvas: a chat
    /// this state lists, or an Intern's coordinator from the moment the
    /// Intern exists. A new Intern's coordinator has no chat row until its
    /// computer creates and lists it (a cloud computer still starting, or a
    /// local engine that has not reported it yet), and it is already the
    /// Intern's conversation, thinking: never a blank pane. (ZAP-30)
    pub(crate) fn selected_conversation_exists(&self) -> bool {
        self.selected_chat_row().is_some() || self.selected_chat_is_intern_coordinator()
    }

    /// The chat the Archive session shortcut acts on: the selected one, unless
    /// it is already archived. The shortcut archives and never unarchives, so
    /// an archived chat is left alone. Pure.
    pub fn archivable_selected_chat(&self) -> Option<&str> {
        self.selected_chat_row()
            .filter(|chat| !chat.archived)
            .map(|chat| chat.id.as_str())
    }

    /// Latest valid PR for a chat, rechecked against device, checkout, cwd and branch.
    pub fn change_request_for_chat(&self, chat: &Chat) -> Option<&ChangeRequestSummary> {
        self.change_requests
            .change_request_for_chat(chat, &self.spaces)
    }

    pub(crate) fn change_request_error_for_chat(&self, chat: &Chat) -> Option<&str> {
        self.change_requests.error_for_chat(chat, &self.spaces)
    }

    /// A chat's last known diff size as (additions, deletions), resolved
    /// like the Changes pane: checkout id first, then device + cwd, then cwd.
    /// `None` until a diff for its checkout has been watched, or when clean.
    pub fn diff_stat_for_chat(&self, chat: &Chat) -> Option<(u32, u32)> {
        let found = self.checkout_diff_stat(chat)?;
        (found.additions > 0 || found.deletions > 0).then_some((found.additions, found.deletions))
    }

    /// How many files a chat's checkout has changed (the top bar's "· N"),
    /// from the same watched diff as [`Self::diff_stat_for_chat`].
    pub fn dirty_files_for_chat(&self, chat: &Chat) -> u32 {
        self.checkout_diff_stat(chat).map_or(0, |stat| stat.files)
    }

    fn checkout_diff_stat(&self, chat: &Chat) -> Option<&CheckoutDiffStat> {
        let stats = &self.checkout_diff_stats;
        chat.checkout_id
            .as_deref()
            .and_then(|id| stats.iter().find(|stat| stat.checkout_id == id))
            .or_else(|| {
                let cwd = chat.cwd.as_deref()?;
                stats
                    .iter()
                    .find(|stat| stat.device_id == chat.device_id && stat.cwd == cwd)
                    .or_else(|| stats.iter().find(|stat| stat.cwd == cwd))
            })
    }

    /// Fold watched checkout diffs into [`Self::checkout_diff_stats`]. Entries
    /// for checkouts outside this frame are kept as their last known size.
    /// Returns whether anything changed.
    pub fn publish_checkout_diff_stats(&mut self, diffs: &[zuse_protocol::CheckoutDiff]) -> bool {
        let mut changed = false;
        for diff in diffs {
            let stat = CheckoutDiffStat {
                checkout_id: diff.checkout_id.clone(),
                device_id: diff.device_id.clone(),
                cwd: diff.cwd.clone(),
                additions: diff.additions,
                deletions: diff.deletions,
                files: diff.files.len() as u32,
            };
            match self
                .checkout_diff_stats
                .iter_mut()
                .find(|existing| existing.checkout_id == stat.checkout_id)
            {
                Some(existing) if *existing == stat => {}
                Some(existing) => {
                    *existing = stat;
                    changed = true;
                }
                None => {
                    self.checkout_diff_stats.push(stat);
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn gate(&self) -> GatePhase {
        // A switch shows the workspace from its snapshot, never the splash
        // or a sign-in card, while its engine connection is on its way.
        if self.replacing_foreground() {
            return GatePhase::Ready;
        }
        // A remote computer that isn't connected keeps its cached workspace
        // on screen; the composer's tray says it is offline. One that never
        // answered this session shows only this machine's saved snapshot;
        // otherwise cached content still passes the account's sign-in gate.
        if self.computer_offline() && self.workspace_scope.is_none() {
            return GatePhase::Ready;
        }
        let connection = if self.computer_offline() {
            &ConnectionStatus::Ready
        } else {
            &self.connection
        };
        gate_phase(connection, self.workspace_scope, self.auth.as_ref())
    }

    /// No local collector: the active engine owns identity, consent and delivery.
    pub(crate) fn record_desktop_events(
        &mut self,
        events: Vec<zuse_analytics::desktop::Event>,
        _cx: &mut Context<Self>,
    ) {
        if events.is_empty() {
            return;
        }
        let Some(epoch) = self.desktop_epoch.lock().unwrap().clone() else {
            return;
        };
        if let Some(sender) = &self.desktop_events {
            let _ = sender.try_send(DesktopAnalyticsMessage::Events(epoch, events));
        }
    }

    pub(crate) fn start_desktop_delivery(&mut self, engine: EngineHandle, cx: &mut Context<Self>) {
        *self.desktop_epoch.lock().unwrap() = None;
        self.desktop_delivery = None;
        self.desktop_events = None;
        if self.sidebar_only
            || self.single_chat_only
            || self.computer_label.is_some()
            || !crate::computers::is_this_computer(cx.entity_id(), cx)
        {
            return;
        }
        let (sender, mut receiver) = tokio::sync::mpsc::channel::<DesktopAnalyticsMessage>(64);
        self.desktop_events = Some(sender);
        self.desktop_delivery = Some(cx.spawn(async move |this, cx| {
            // No interaction observed before this response may acquire its epoch.
            let read = engine.client().call_scoped(
                zuse_rpc::methods::GET_ANALYTICS_SETTINGS,
                serde_json::json!({}),
            );
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(750));
            let status = match futures::future::select(Box::pin(read), Box::pin(timer)).await {
                futures::future::Either::Left((Ok(value), _)) => {
                    serde_json::from_value::<zuse_analytics::Status>(value).ok()
                }
                _ => None,
            };
            if let Some(status) = status.filter(|status| !status.collection_epoch.is_empty()) {
                let _ = this.update(cx, |state, cx| {
                    *state.desktop_epoch.lock().unwrap() = Some(status.collection_epoch);
                    state.desktop_analytics.rebind(std::time::Instant::now());
                    let events = state.desktop_analytics.ready();
                    state.record_desktop_events(events, cx);
                });
            }
            let mut interval_deadline =
                std::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                // Prioritize an elapsed deadline even while the event queue stays full.
                let message = if std::time::Instant::now() >= interval_deadline {
                    Some(DesktopAnalyticsMessage::Interval)
                } else {
                    let timer = cx.background_executor().timer(
                        interval_deadline.saturating_duration_since(std::time::Instant::now()),
                    );
                    match futures::future::select(Box::pin(receiver.recv()), Box::pin(timer)).await
                    {
                        futures::future::Either::Left((message, _)) => message,
                        futures::future::Either::Right(_) => {
                            Some(DesktopAnalyticsMessage::Interval)
                        }
                    }
                };
                match message {
                    Some(DesktopAnalyticsMessage::Interval) => {
                        interval_deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(60);
                        let read = engine.client().call_scoped(
                            zuse_rpc::methods::GET_ANALYTICS_SETTINGS,
                            serde_json::json!({}),
                        );
                        let timeout = cx
                            .background_executor()
                            .timer(std::time::Duration::from_millis(250));
                        if let futures::future::Either::Left((Ok(value), _)) =
                            futures::future::select(Box::pin(read), Box::pin(timeout)).await
                        {
                            if let Ok(status) = serde_json::from_value::<zuse_analytics::Status>(
                                value,
                            )
                            .and_then(|status| {
                                if status.collection_epoch.is_empty() {
                                    Err(serde::de::Error::custom("missing epoch"))
                                } else {
                                    Ok(status)
                                }
                            }) {
                                let _ = this.update(cx, |state, cx| {
                                    if state.desktop_epoch.lock().unwrap().as_ref()
                                        != Some(&status.collection_epoch)
                                    {
                                        state.desktop_analytics.rebind(std::time::Instant::now());
                                    }
                                    let first = state.desktop_epoch.lock().unwrap().is_none();
                                    *state.desktop_epoch.lock().unwrap() =
                                        Some(status.collection_epoch);
                                    if first {
                                        let events = state.desktop_analytics.ready();
                                        state.record_desktop_events(events, cx);
                                    }
                                });
                            }
                        }
                        if this
                            .update(cx, |state, cx| {
                                let events =
                                    state.desktop_analytics.interval(std::time::Instant::now());
                                state.record_desktop_events(events, cx);
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(DesktopAnalyticsMessage::Events(epoch, events)) => {
                        for event in events {
                            let request = engine.client().call_scoped(
                                zuse_rpc::methods::RECORD_DESKTOP_EVENT,
                                serde_json::to_value(zuse_analytics::desktop::Observation {
                                    collection_epoch: epoch.clone(),
                                    event,
                                    client: Some(zuse_analytics::desktop::Client::current()),
                                })
                                .unwrap(),
                            );
                            let timer = cx
                                .background_executor()
                                .timer(std::time::Duration::from_millis(250));
                            if let futures::future::Either::Left((Ok(value), _)) =
                                futures::future::select(Box::pin(request), Box::pin(timer)).await
                            {
                                if let Ok(status) =
                                    serde_json::from_value::<zuse_analytics::Status>(value)
                                        .and_then(|status| {
                                            if status.collection_epoch.is_empty() {
                                                Err(serde::de::Error::custom("missing epoch"))
                                            } else {
                                                Ok(status)
                                            }
                                        })
                                {
                                    let _ = this.update(cx, |state, _| {
                                        if state.desktop_epoch.lock().unwrap().as_ref()
                                            != Some(&status.collection_epoch)
                                        {
                                            state
                                                .desktop_analytics
                                                .rebind(std::time::Instant::now());
                                        }
                                        *state.desktop_epoch.lock().unwrap() =
                                            Some(status.collection_epoch)
                                    });
                                }
                            }
                        }
                    }
                    Some(DesktopAnalyticsMessage::Drain(done)) => {
                        let _ = done.send(());
                    }
                    None => break,
                }
            }
        }));
    }

    pub(crate) fn finish_desktop_analytics(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<tokio::sync::oneshot::Receiver<()>> {
        let events = self.desktop_analytics.close(std::time::Instant::now());
        self.record_desktop_events(events, cx);
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.desktop_events
            .as_ref()?
            .try_send(DesktopAnalyticsMessage::Drain(sender))
            .ok()?;
        Some(receiver)
    }

    pub(crate) fn desktop_foreground(&mut self, active: bool, cx: &mut Context<Self>) {
        let events = self
            .desktop_analytics
            .foreground(active, std::time::Instant::now());
        self.record_desktop_events(events, cx);
    }

    pub(crate) fn desktop_onboarding(
        &mut self,
        step: Option<zuse_analytics::desktop::OnboardingStep>,
        cx: &mut Context<Self>,
    ) {
        let events = self.desktop_analytics.onboarding(step);
        self.record_desktop_events(events, cx);
    }

    pub(crate) fn desktop_screen(
        &mut self,
        screen: zuse_analytics::desktop::Screen,
        section: Option<zuse_analytics::desktop::SettingsPage>,
        cx: &mut Context<Self>,
    ) {
        let events = self.desktop_analytics.screen(screen, section);
        self.record_desktop_events(events, cx);
    }

    pub fn has_workspace_runtime_host(&self) -> bool {
        self.engine().is_some_and(|engine| {
            engine
                .engine_info()
                .supports(zuse_engine::runtime_host::CAPABILITY)
        })
    }
    pub fn engine(&self) -> Option<&EngineHandle> {
        self.engine.as_ref()
    }

    #[cfg(any(test, feature = "image-links-fixture"))]
    pub(crate) fn set_test_engine(&mut self, handle: EngineHandle) {
        self.set_engine(handle);
    }

    /// Open cloud computer `target` here as a bootstrap does, without
    /// connecting: it is starting from now, not connected yet.
    #[cfg(test)]
    pub(crate) fn open_test_cloud_computer(&mut self, target: CloudTarget) {
        let config = EngineBootConfig {
            target: Some(RemoteTarget::Cloud(target)),
            data_dir: std::env::temp_dir(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        };
        self.boot_attempt.remote = Some(config.clone());
        self.boot_attempt.cloud = Some(config);
        self.boot_attempt
            .startup
            .begin(std::time::Instant::now(), false);
        self.connection = ConnectionStatus::Connecting;
    }

    /// This computer's last connection attempt failed on the network.
    #[cfg(test)]
    pub(crate) fn test_connection_failed_on_network(&mut self, error: &str) {
        self.boot_attempt.unreachable = true;
        self.connection = ConnectionStatus::Failed(error.into());
    }

    /// This cloud computer's wake failed with `error`.
    #[cfg(test)]
    pub(crate) fn test_cloud_wake_failed(&mut self, error: Option<&str>) {
        self.boot_attempt.wake_error = error.map(str::to_owned);
    }

    /// A connection to this cloud computer lasted: it has been up.
    #[cfg(test)]
    pub(crate) fn test_cloud_computer_was_up(&mut self) {
        self.boot_attempt.startup.up = true;
    }

    pub fn apply_workspace_content_access(&mut self, value: serde_json::Value) -> bool {
        match value["state"].as_str() {
            Some("available") => {
                let changed = self.workspace_content_revoked;
                self.workspace_content_revoked = false;
                changed
            }
            Some("revoked") if !self.workspace_content_revoked => {
                self.workspace_content_revoked = true;
                self.chats.clear();
                self.spaces.clear();
                self.devices.clear();
                self.sessions.clear();
                self.selected_chat = None;
                self.selected_space = None;
                self.selected_device = None;
                self.missing_repository = None;
                self.canvas_target = None;
                self.transcript_task = None;
                self.queue_task = None;
                self.transcript.clear();
                self.transcript_baselines.clear();
                self.transcript_cache.clear();
                self.prepared_transcripts.clear();
                self.transcript_history = NativeHistory::default();
                self.transcript_revision = self.transcript_revision.wrapping_add(1);
                self.transcript_replayed = false;
                self.sub_watch_tasks.clear();
                self.sub_transcripts.clear();
                self.sub_history.clear();
                self.unrun.clear();
                self.echoes.clear();
                self.pending_sends.clear();
                self.context_usage = None;
                self.thread_goal = None;
                self.rewind = None;
                self.upload_progress = None;
                self.transfers.clear();
                self.chat_changes.clear();
                self.unsaved_side_chat = false;
                self.change_request_tasks.clear();
                self.diff_stat_tasks.clear();
                self.checkout_diff_stats.clear();
                self.change_requests = Default::default();
                self.sidebar_preferences = Default::default();
                self.session_presentation = None;
                self.device_presentation = None;
                self.session_presence_presentation.clear();
                self.project_creation_watches.clear();
                self.project_creations.clear();
                self.clear_cloud_interns();
                self.interns.clear();
                self.intern_watches.clear();
                self.cloud_intern_watch = None;
                self.forget_open_workspace();
                self.auto_selected = false;
                true
            }
            _ => false, // A transport/5xx failure does not revoke previously authorized offline data.
        }
    }

    /// Drop every account-scoped view and subscription after its runtime has
    /// stopped. The next bootstrap must never render rows from the previous
    /// account while the local profile is opening.
    pub fn prepare_runtime_replacement(&mut self, cx: &mut Context<Self>) {
        self.runtime_generation = self.runtime_generation.wrapping_add(1);
        self.boot_attempt.in_flight = None;
        self.boot_attempt.waking = None;
        self.boot_attempt.wake_error = None;
        if let Some(engine) = &self.engine {
            Self::retire_this_computer_engine(engine, cx);
        }
        self.cloud_watches = None;
        self.workspace_switch_requested = false;
        self.workspace_content_revoked = false;
        self.clear_cloud_interns();
        self.interns.clear();
        self.intern_watches.clear();
        self.cloud_intern_watch = None;
        self.interns_loaded.clear();
        self.interns_watching_since = None;
        self.engine = None;
        *self.desktop_epoch.lock().unwrap() = None;
        self.desktop_events = None;
        self.desktop_delivery = None;
        self.chat_configuration = Default::default();
        self.connection_tasks.clear();
        self.watch_tasks.clear();
        self.detail_tasks.clear();
        self.deferred_git = None;
        self.project_creation_watches.clear();
        self.project_creations.clear();
        self.transcript_task = None;
        self.change_request_tasks.clear();
        self.diff_stat_tasks.clear();
        self.change_requests = ChangeRequestClientState::default();
        self.connection = ConnectionStatus::Connecting;
        self.remote_reconnecting = false;
        self.workspace_scope = None;
        self.auth = None;
        self.devices.clear();
        self.device_presentation = None;
        self.session_presence_presentation.clear();
        self.spaces.clear();
        self.chats.clear();
        self.cached_as_of = None;
        self.chat_changes.clear();
        self.unsaved_side_chat = false;
        self.sessions.clear();
        self.keep_awake = None;
        self.compact_idle = Default::default();
        self.background_settled.clear();
        self.clear_sidebar_preferences();
        self.session_presentation = None;
        self.selected_space = None;
        self.no_project = false;
        self.selected_device = None;
        self.missing_repository = None;
        self.canvas_target = None;
        self.selected_chat = None;
        self.auto_selected = false;
        self.chats_synced = false;
        self.spaces_synced = false;
        self.transcript.clear();
        self.transcript_baselines.clear();
        self.transcript_cache.clear();
        self.prepared_transcripts.clear();
        self.context_usage = None;
        self.thread_goal = None;
        self.rewind = None;
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.transcript_replayed = false;
        self.transcript_history = NativeHistory::default();
        self.sub_watch_tasks.clear();
        self.sub_transcripts.clear();
        self.sub_history.clear();
        self.unrun.clear();
        self.echoes.clear();
        self.confirmed_echoes.clear();
        self.optimistic_queue.clear();
        self.removed_queued.clear();
        self.queued_message_ids.clear();
        self.queue_paused = None;
        self.pending_sends.clear();
        self.pending_send_tasks.clear();
        self.upload_progress = None;
        self.transfers.clear();
        self.local_device_id = None;
        self.link_roots_revision = self.link_roots_revision.wrapping_add(1);
        cx.notify();
    }

    /// Independent selection and transcript subscriptions over the same engine.
    /// An `unsaved` chat is a hand-started side chat nothing has written yet:
    /// it opens no doc until its first send mints it (see
    /// [`Self::unsaved_side_chat_create`]).
    pub(crate) fn side_chat_state(
        parent: &Entity<Self>,
        chat: Chat,
        unsaved: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft_home = crate::composer::draft_disk::home_of(parent, cx);
        let source = parent.read(cx);
        let engine = source.engine.clone();
        let mut state = Self::new();
        state.draft_home = draft_home;
        state.workspace_content_revoked = source.workspace_content_revoked;
        state.chats = source.chats.clone();
        state.spaces = source.spaces.clone();
        state.devices = source.devices.clone();
        state.data_dir = source.data_dir.clone();
        state.auto_selected = true;
        state.single_chat_only = true;
        state.note_created_chat(chat.clone());
        state.unsaved_side_chat = unsaved;
        if let Some(engine) = engine {
            state.attach_engine(engine, cx);
        }
        state.select_chat(Some(chat.id), cx);
        state.watch_clock_transitions(cx);
        state
    }

    /// This is a side chat's state whose chat its first send has yet to mint.
    pub(crate) fn side_chat_unsaved(&self) -> bool {
        self.unsaved_side_chat
    }

    /// The harness can change until the first send snapshots it.
    /// Keep the harness fixed while createChat is in flight, including uploads.
    pub(crate) fn side_chat_harness_editable(&self) -> bool {
        self.unsaved_side_chat
            && self
                .selected_chat
                .as_ref()
                .is_some_and(|id| !self.pending_sends.contains_key(id))
    }

    /// Provider changes use the engine’s existing context handoff between runs.
    pub(crate) fn conversation_provider_editable(&self) -> bool {
        self.selected_chat_row()
            .is_some_and(|chat| !chat.archived && !self.pending_sends.contains_key(&chat.id))
    }

    fn is_unsaved_side_chat(&self, chat_id: &str) -> bool {
        self.unsaved_side_chat && self.chat_changes.created(chat_id).is_some()
    }

    /// The `Mutate createChat` params that mint the unsaved side chat
    /// `chat_id` on its first send; `None` once it exists.
    pub(crate) fn unsaved_side_chat_create(&self, chat_id: &str) -> Option<serde_json::Value> {
        if !self.is_unsaved_side_chat(chat_id) {
            return None;
        }
        let chat = self.chat_changes.created(chat_id)?;
        Some(serde_json::json!({
            "op": "createChat",
            "chatId": chat.id,
            "deviceId": chat.device_id,
            "spaceId": chat.space_id,
            "config": chat.config,
            "branch": chat.branch,
            "cwd": chat.cwd,
            "parentChatId": chat.parent_chat_id,
        }))
    }

    /// The unsaved side chat now exists: attach the doc watches it deferred.
    pub(crate) fn side_chat_saved(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if !self.is_unsaved_side_chat(chat_id) {
            return;
        }
        self.unsaved_side_chat = false;
        if self.selected_chat.as_deref() == Some(chat_id) {
            self.focus_chat_sync(chat_id, cx);
            self.start_chat_watches(chat_id.to_owned(), cx);
        }
    }

    fn start_chat_watches(&mut self, chat_id: String, cx: &mut Context<Self>) {
        if self.sidebar_only {
            return;
        }
        // An offline computer shows a chat as cached rather than waiting on
        // it; a frame that arrives after it reconnects replaces it.
        if self.computer_offline() {
            self.transcript_replayed = true;
        }
        let Some(handle) = self.engine.clone() else {
            return;
        };
        self.queue_task = None;
        self.transcript_history.generation = uuid::Uuid::new_v4();
        self.transcript_task = Some(spawn_transcript_watch(
            cx,
            handle.clone(),
            chat_id.clone(),
            self.transcript_history.generation,
        ));
        if watches_queue(&handle) {
            self.queue_task = Some(spawn_queue_watch(cx, handle, chat_id));
        }
    }

    // ---- gpui glue ----

    /// Kick off (or retry) the engine bootstrap: probe → connect-or-embed on
    /// tokio, then attach subscriptions. Safe to call again after `Failed`.
    pub fn bootstrap(state: Entity<AppState>, config: EngineBootConfig, cx: &mut App) {
        let data_dir = config.view_dir();
        let wsl_only = config
            .wsl_only()
            .filter(|_| config.wsl_only_distro().is_some())
            .map(|engine| (engine.clone(), config.clone()));
        let target = BootTarget::of(&config);
        let remote = target.another_computer();
        let preserve_sleep = state.read(cx).computer_asleep();
        let attempt = uuid::Uuid::new_v4();
        let started = state.update(cx, |s, cx| {
            if s.boot_attempt.in_flight.is_some() {
                return false;
            }
            s.boot_attempt.waking = None;
            s.boot_attempt.wake_error = None;
            s.boot_attempt.quiet = false;
            s.boot_attempt.in_flight = Some(attempt);
            s.boot_attempt.retry_scheduled = None;
            if remote {
                s.boot_attempt.remote = Some(config.clone());
            }
            if matches!(config.target, Some(RemoteTarget::Cloud(_))) {
                s.boot_attempt.cloud = Some(config.clone());
                s.begin_startup(false, cx);
            }
            // A computer already shown offline stays that way while the next
            // attempt runs, rather than blanking to a loading state.
            if !preserve_sleep && !(remote && matches!(s.connection, ConnectionStatus::Failed(_))) {
                s.connection = ConnectionStatus::Connecting;
            }
            s.remote_reconnecting = false;
            if !s.replacing_foreground() {
                s.workspace_scope = None;
            }
            s.auth = None;
            s.data_dir = Some(data_dir);
            cx.notify();
            true
        });
        if !started {
            return;
        }
        let started_at = std::time::Instant::now();
        // A cloud computer is reached through this computer's engine.
        let switched = matches!(config.target, Some(RemoteTarget::Cloud(_)))
            .then(|| crate::computers::switch_settled(cx));
        let boot = Tokio::spawn(cx, async move {
            if let Some(switched) = switched {
                switched.await;
            }
            let Some(deadline) = target.deadline() else {
                return EngineHandle::bootstrap(config).await;
            };
            // Another computer that never answers (asleep, or a relay that
            // accepted and went quiet) must end as offline with Retry, never
            // as "Connecting…" forever.
            tokio::time::timeout(deadline, EngineHandle::bootstrap(config))
                .await
                .unwrap_or_else(|_| {
                    Err(anyhow::Error::new(RpcError::Transport(
                        "The computer didn't answer".into(),
                    )))
                })
        });
        cx.spawn(async move |cx| {
            let outcome = match boot.await {
                Ok(Ok(handle)) => Ok(handle),
                Ok(Err(err)) => Err((format!("{err:#}"), boot_unreachable(target, &err))),
                Err(join_err) => Err((join_err.to_string(), false)),
            };
            // NB: at the pinned rev `Entity::update(&mut AsyncApp)` returns the
            // closure's value directly (no Result) — AsyncApp implements
            // AppContext like App does.
            // The window waits on this computer's attach; other computers
            // load in their own states and never hold it up.
            let ms = started_at.elapsed().as_millis() as u64;
            state.update(cx, |s, cx| {
                if s.boot_attempt.in_flight != Some(attempt) {
                    return;
                }
                s.boot_attempt.in_flight = None;
                // The attach holds the computer's connection now (or failed):
                // the wake's watch has done its part.
                s.hold_wake(None, cx);
                let quiet = std::mem::take(&mut s.boot_attempt.quiet);
                match outcome {
                    Ok(handle) => {
                        tracing::info!(ms, remote, ?target, "engine attached");
                        if let Some((engine, config)) = &wsl_only
                            && let Some((reason, refused)) = engine.fell_back()
                        {
                            s.data_dir = Some(config.view_dir());
                            wsl_only_fell_back(&reason, refused, cx);
                        }
                        s.attach_engine(handle, cx)
                    }
                    Err((message, unreachable)) => {
                        tracing::error!(%message, ms, remote, ?target, "engine bootstrap failed");
                        s.foreground_replaced(None);
                        if preserve_sleep && s.computer_asleep() {
                            if !quiet {
                                s.boot_attempt.wake_error = Some(message);
                            }
                        } else {
                            s.connection = ConnectionStatus::Failed(message);
                        }
                        s.boot_attempt.unreachable = unreachable && remote;
                        // Nothing will arrive for an open chat: show what is
                        // cached instead of waiting on it.
                        if s.computer_offline() {
                            s.transcript_replayed = true;
                        }
                        if s.boot_retries_on_its_own() {
                            s.retry_boot_later(cx);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// A remote computer this workspace can't reach right now: its first
    /// connection failed on the network, or a live connection is still
    /// reconnecting.
    pub(crate) fn computer_unreachable(&self) -> bool {
        matches!(self.connection, ConnectionStatus::Failed(_))
            && (self.boot_attempt.unreachable
                || self
                    .engine
                    .as_ref()
                    .is_some_and(|engine| !engine.connection_stopped()))
    }

    /// A failed start of another computer that only the network stopped:
    /// it is shown offline with Retry, and tried again on its own. A refusal
    /// or a sleeping computer waits for the user (Wake, or a changed
    /// account).
    pub(crate) fn boot_retries_on_its_own(&self) -> bool {
        self.engine.is_none()
            && self.boot_attempt.remote.is_some()
            && self.computer_offline()
            && self.computer_unreachable()
            && !self.computer_asleep()
    }

    /// Try a computer that failed to open again after a backoff, unless
    /// something else (Retry, Wake, an attach) got there first.
    fn retry_boot_later(&mut self, cx: &mut Context<Self>) {
        self.boot_attempt.failures = self.boot_attempt.failures.saturating_add(1);
        let delay = boot_retry_delay(self.boot_attempt.failures);
        let scheduled = uuid::Uuid::new_v4();
        self.boot_attempt.retry_scheduled = Some(scheduled);
        tracing::info!(
            failures = self.boot_attempt.failures,
            delay_ms = delay.as_millis() as u64,
            "computer failed to open; retrying on its own"
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Some(state) = this.upgrade() else {
                return;
            };
            cx.update(|cx| {
                let s = state.read(cx);
                if s.boot_attempt.retry_scheduled != Some(scheduled)
                    || s.connecting_now()
                    || !s.boot_retries_on_its_own()
                {
                    return;
                }
                Self::retry_computer(state, cx);
            });
        })
        .detach();
    }

    /// Whether this state opens another computer (paired, account, or
    /// cloud) rather than the one the app runs on.
    pub(crate) fn opens_another_computer(&self) -> bool {
        self.boot_attempt.remote.is_some() || self.boot_attempt.cloud.is_some()
    }

    /// A paired, account or routed computer's first connection is opening.
    /// A cloud computer's start reads in its chat (the Intern's "Starting"
    /// line, the connection strip), not as a tray pill.
    pub(crate) fn remote_computer_connecting(&self) -> bool {
        self.boot_attempt.remote.is_some()
            && self.boot_attempt.cloud.is_none()
            && self.connection == ConnectionStatus::Connecting
    }

    /// A connection attempt (or a sleeping computer's wake) is running
    /// right now.
    pub(crate) fn connecting_now(&self) -> bool {
        self.boot_attempt.in_flight.is_some() || self.boot_attempt.waking.is_some()
    }

    /// The cloud computer behind this workspace is asleep: its connection
    /// stopped (or could not open) because the computer was paused. Shown as
    /// sleeping with Wake, never as a refusal or a lost account.
    pub(crate) fn computer_asleep(&self) -> bool {
        let ConnectionStatus::Failed(error) = &self.connection else {
            return false;
        };
        if !asleep_error(error) {
            return false;
        }
        match &self.engine {
            Some(engine) => engine.cloud_workspace().is_some() && engine.connection_stopped(),
            None => self.boot_attempt.cloud.is_some(),
        }
    }

    /// Wake a sleeping cloud computer through this computer's engine (the
    /// same interactive resume a cloud chat's Wake uses), then connect to it
    /// again. Only a workspace opened on a cloud computer can; anything else
    /// is retried as usual.
    pub(crate) fn wake_computer(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        if !s.computer_asleep() || s.connecting_now() {
            return;
        }
        let Some(config) = s.boot_attempt.cloud.clone() else {
            return Self::retry_computer(state, cx);
        };
        let Some(RemoteTarget::Cloud(target)) = config.target.clone() else {
            return Self::retry_computer(state, cx);
        };
        let attempt = uuid::Uuid::new_v4();
        state.update(cx, |s, cx| {
            s.boot_attempt.waking = Some(attempt);
            s.boot_attempt.wake_error = None;
            // Woken, it starts again: starting, not offline, until it is up.
            s.begin_startup(true, cx);
            cx.notify();
        });
        let state = state.downgrade();
        let wake = Tokio::spawn(cx, wake_cloud_computer(target));
        cx.spawn(async move |cx| {
            let (hold, failure) = match wake.await {
                Ok(Ok(hold)) => (Some(hold), None),
                Ok(Err(message)) => (None, Some(message)),
                Err(error) => (None, Some(error.to_string())),
            };
            let Some(state) = state.upgrade() else {
                return;
            };
            let attach = state.update(cx, |s, cx| {
                if s.boot_attempt.waking != Some(attempt) {
                    return false;
                }
                s.boot_attempt.waking = None;
                if let Some(message) = failure {
                    tracing::warn!(error = %message, "cloud computer wake failed");
                    s.boot_attempt.wake_error = Some(message);
                    cx.notify();
                    return false;
                }
                s.hold_wake(hold, cx);
                s.computer_asleep()
            });
            if attach {
                cx.update(|cx| Self::bootstrap(state, config, cx));
            }
        })
        .detach();
    }

    /// Keep (or, with `None`, let go of) a woken computer's status watch.
    /// The previous one is dropped on the Tokio runtime, where its cancel
    /// frame is always delivered.
    fn hold_wake(&mut self, hold: Option<zuse_rpc::RpcSubscription>, cx: &mut Context<Self>) {
        if let Some(previous) = std::mem::replace(&mut self.boot_attempt.wake_hold, hold) {
            Tokio::spawn(cx, async move { drop(previous) }).detach();
        }
    }

    /// The cloud computer this state reads, connected or not. `None` for any
    /// other computer.
    pub(crate) fn cloud_target(&self, cx: &App) -> Option<CloudTarget> {
        if let Some(target) = self.engine.as_ref().and_then(EngineHandle::cloud_target) {
            return Some(target);
        }
        let Some(RemoteTarget::Cloud(mut target)) =
            self.boot_attempt.cloud.as_ref()?.target.clone()
        else {
            return None;
        };
        if let Some(local) = crate::computers::local_controller(cx) {
            target.controller = local;
        }
        Some(target)
    }

    pub(crate) fn computer_wake_error(&self) -> Option<&str> {
        self.boot_attempt.wake_error.as_deref()
    }

    /// This workspace shows a remote computer that isn't connected, from
    /// what it last cached: a live connection reconnecting, or one that
    /// failed to open or was refused.
    pub(crate) fn computer_offline(&self) -> bool {
        self.computer_asleep()
            || self.remote_reconnecting
            || (self.boot_attempt.remote.is_some()
                && matches!(self.connection, ConnectionStatus::Failed(_)))
    }

    /// A cloud computer still coming up ([`Startup`]): opened (a new
    /// Intern's computer allocating, booting, its runtime joining) or woken,
    /// and not up yet. It is not connected, asleep or refused, and it reads
    /// as starting, as a local Intern does while it starts: the Intern's
    /// plain thinking line, never an offline row or a starting banner. Sends wait for
    /// it. It reads offline only once it has been up (a connection lasted
    /// [`UP_AFTER`]), or after [`STARTING_LIMIT`]. Presentation only: it is
    /// still [`Self::computer_offline`] for what is shown from cache, what
    /// is held and what is retried.
    pub(crate) fn computer_starting(&self) -> bool {
        self.boot_attempt.cloud.is_some()
            && (self.connection != ConnectionStatus::Ready || self.remote_reconnecting)
            && !self.computer_asleep()
            && self.computer_refusal().is_none()
            && self.boot_attempt.wake_error.is_none()
            && self
                .boot_attempt
                .startup
                .starting(std::time::Instant::now())
    }

    /// This cloud computer starts (opened, or woken when `restart`), unless
    /// it already is. Repaints when its starting time is up, so a computer
    /// that never came up then reads offline.
    fn begin_startup(&mut self, restart: bool, cx: &mut Context<Self>) {
        let before = self.boot_attempt.startup.since;
        self.boot_attempt
            .startup
            .begin(std::time::Instant::now(), restart);
        if self.boot_attempt.startup.since == before {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTING_LIMIT).await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    /// A cloud computer (a cloud Intern's) that is not connected for a
    /// reason it gets over by itself or on the user's message: asleep,
    /// waking, starting, or reconnecting. It shows no row of its own: the
    /// chat reads from what it has, and a message sent meanwhile shows in
    /// the chat with the working line while the computer wakes, as a local
    /// chat's does ([`crate::composer::Composer`]'s waiting sends). Not a
    /// computer that refused this window for good (archived, deleted,
    /// another account), and not one whose wake failed: that failure is
    /// the waiting message's ("Not delivered").
    pub(crate) fn cloud_computer_coming_up(&self) -> bool {
        if self.boot_attempt.cloud.is_none() || self.boot_attempt.wake_error.is_some() {
            return false;
        }
        let connected = self.connection == ConnectionStatus::Ready
            && !self.remote_reconnecting
            && self
                .engine
                .as_ref()
                .is_some_and(|engine| !engine.connection_stopped());
        if connected {
            return false;
        }
        self.computer_asleep()
            || self.connecting_now()
            || self.computer_starting()
            || self.computer_refusal().is_none()
    }

    /// A cloud computer's wake failed: its waiting messages read as not
    /// delivered (with Retry, which wakes it again).
    pub(crate) fn cloud_wake_failed(&self) -> bool {
        self.boot_attempt.cloud.is_some() && self.boot_attempt.wake_error.is_some()
    }

    /// Why an offline computer refused this window, when retrying alone
    /// won't help (access ended, the computer changed).
    pub(crate) fn computer_refusal(&self) -> Option<&str> {
        let ConnectionStatus::Failed(error) = &self.connection else {
            return None;
        };
        (self.computer_offline() && !self.computer_unreachable())
            .then(|| error.strip_prefix("transport: ").unwrap_or(error))
    }

    /// Show a chat as a remote computer last cached it, until its live
    /// transcript arrives. Never over one already showing.
    pub(crate) fn show_cached_transcript(&mut self, entries: Vec<SessionMessageEntry>) {
        if !self.transcript.is_empty() || entries.is_empty() {
            return;
        }
        self.transcript = entries;
        self.transcript_replayed = true;
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
    }

    /// Try an offline computer again: nudge a live connection's reconnect,
    /// or open it afresh.
    ///
    /// A connection that ended for good is never a dead end: a cloud
    /// conversation's computer is opened again by its conversation, and
    /// any other computer is bootstrapped afresh through the current
    /// controller.
    pub(crate) fn retry_computer(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        if s.engine
            .as_ref()
            .is_some_and(|engine| engine.retry_connection())
        {
            return;
        }
        if s.single_chat_only {
            state.update(cx, |s, cx| {
                s.cloud_retry_requests = s.cloud_retry_requests.wrapping_add(1);
                cx.notify();
            });
            return;
        }
        let Some(config) = s.boot_attempt.remote.clone() else {
            return;
        };
        Self::bootstrap(state, config, cx);
    }

    /// Refresh access to a chat's saved choices: read them again, and when
    /// the computer's connection ended for good, open it again first (the
    /// same as Retry). Reading again on a stopped connection fails forever.
    pub(crate) fn refresh_access(state: Entity<Self>, cx: &mut App) {
        state.update(cx, |s, cx| s.refresh_selected_configuration(cx));
        if state
            .read(cx)
            .engine()
            .is_some_and(|engine| engine.connection_stopped())
        {
            Self::retry_computer(state, cx);
        }
    }

    fn apply_remote_status(
        &mut self,
        active: &EngineHandle,
        status: &remote_connection::Status,
    ) -> bool {
        if self
            .engine
            .as_ref()
            .is_none_or(|engine| !engine.same_engine(active))
        {
            return false;
        }
        let current = active.current_connection();
        let ready = matches!(status, remote_connection::Status::Ready);
        let replaced = self
            .engine
            .as_ref()
            .is_some_and(|old| !old.same_connection(&current));
        // A UI thread may observe only Ready after both loss and recovery.
        // The lease revision still retires old operations and alert baselines.
        if (!ready || replaced) && matches!(self.connection, ConnectionStatus::Ready) {
            self.connectivity_observed = false;
            self.reset_configuration_transport();
        }
        if !ready && matches!(self.connection, ConnectionStatus::Ready) {
            // What it shows stops being live now; it stays, as of now.
            self.cached_as_of = Some(Utc::now());
        }
        self.remote_reconnecting = matches!(status, remote_connection::Status::Reconnecting)
            && matches!(self.gate(), GatePhase::Ready);
        self.connection=match status {
            remote_connection::Status::Ready=>ConnectionStatus::Ready,
            remote_connection::Status::Reconnecting=>ConnectionStatus::Failed("Reconnecting to the selected computer… Local edits are preserved; actions are not resent.".into()),
            remote_connection::Status::Blocked(message)=>ConnectionStatus::Failed(message.clone()),
        };
        if !ready && self.computer_offline() {
            self.transcript_replayed = true;
        }
        if ready {
            self.set_engine(current);
            self.boot_attempt
                .startup
                .connected(std::time::Instant::now());
        } else {
            self.boot_attempt.startup.lost(std::time::Instant::now());
        }
        true
    }

    /// Retire a cloud computer's execution subscriptions without clearing its
    /// account-owned conversation, transcript, queue or current selection.
    pub(crate) fn detach_cloud_conversation_execution(&mut self, cx: &mut Context<Self>) {
        self.engine = None;
        self.boot_attempt.in_flight = None;
        self.boot_attempt.waking = None;
        self.boot_attempt.wake_error = None;
        self.remote_reconnecting = false;
        self.connection_tasks.clear();
        self.watch_tasks.clear();
        self.detail_tasks.clear();
        self.deferred_git = None;
        self.cloud_watches = None;
        self.intern_watches.clear();
        self.interns_watching_since = None;
        self.transcript_task = None;
        self.queue_task = None;
        self.change_request_tasks.clear();
        self.diff_stat_tasks.clear();
        // Keep the live document keys so attachment can reopen those tabs.
        for task in self.project_creation_watches.values_mut() {
            *task = None;
        }
        for task in self.sub_watch_tasks.values_mut() {
            *task = None;
        }
        self.change_requests = ChangeRequestClientState::default();
        self.reset_configuration_transport();
        self.workspace_scope = None;
        self.connection = ConnectionStatus::Connecting;
        cx.notify();
    }

    /// Install execution only in an already-selected native cloud conversation.
    /// The controller/navigation state must never call this method.
    pub(crate) fn attach_cloud_conversation(
        &mut self,
        handle: EngineHandle,
        session: String,
        cx: &mut Context<Self>,
    ) {
        self.single_chat_only = true;
        self.attach_engine(handle, cx);
        self.select_chat(Some(session), cx);
        cx.notify();
    }

    /// Run the account watches (the app's account, this window's cloud
    /// sidebar and plan) on this computer's engine. Only this computer's
    /// state runs them; every other state (another desktop, a cloud
    /// computer, a cloud conversation) reads the same app-wide account, so
    /// cloud work never rides on a connection to another desktop.
    pub(crate) fn start_cloud_watches(&mut self, cx: &mut Context<Self>) {
        if self.single_chat_only || !crate::computers::is_this_computer(cx.entity_id(), cx) {
            self.cloud_watches = None;
            return;
        }
        // Read our own engine directly: this state is being updated.
        let engine = self.engine.clone();
        let unchanged = match (&self.cloud_watches, &engine) {
            (Some((current, _)), Some(engine)) => current.same_engine(engine),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        if self.cloud_watches.take().is_some() {
            // Another engine (or none) serves the sidebar now. The account
            // stays: the next engine reports it again, and only a different
            // status changes it.
            self.clear_cloud_sidebar();
            cx.notify();
        }
        let Some(engine) = engine else {
            return;
        };
        // The app's account, even for a sidebar-only state: every state reads
        // it. The cloud catalog and plan follow the window in front.
        let mut tasks = vec![spawn_watch(
            cx,
            engine.clone(),
            methods::CLOUD_ACCOUNT_STATUS,
            AppState::apply_cloud_account,
        )];
        if !self.sidebar_only {
            tasks.push(cloud_sidebar::spawn(cx, engine.clone()));
            tasks.push(cloud_plan::spawn(cx, engine.clone()));
        }
        self.cloud_watches = Some((engine, tasks));
    }

    /// The engine this state's account watches run on, for tests.
    #[cfg(test)]
    pub(crate) fn cloud_watch_engine(&self) -> Option<&EngineHandle> {
        self.cloud_watches.as_ref().map(|(engine, _)| engine)
    }

    /// Wire the connected engine: mark Ready and start the standing watches.
    /// Methods the engine doesn't serve yet (chats/devices/auth land with the
    /// workspace doc in M4) fail their subscribe and are skipped gracefully.
    pub(crate) fn attach_engine(&mut self, handle: EngineHandle, cx: &mut Context<Self>) {
        self.remote_reconnecting = false;
        let now = std::time::Instant::now();
        self.boot_attempt.startup.lost(now);
        self.boot_attempt.startup.connected(now);
        self.boot_attempt.unreachable = false;
        self.boot_attempt.failures = 0;
        self.boot_attempt.retry_scheduled = None;
        self.boot_attempt.in_flight = None;
        self.boot_attempt.waking = None;
        self.boot_attempt.wake_error = None;
        self.project_creations.clear();
        self.reset_configuration_transport();
        // The account is app-wide and survives a reattach (see
        // `cloud_account`); only the sidebar's read state restarts.
        self.restart_cloud_sidebar();
        // The attachment notification precedes the first connectivity frame.
        // Make that bootstrap gap explicit so the shell resets its alert
        // baseline instead of comparing the new runtime with the old one.
        self.connectivity_observed = false;
        let engine_info = handle.engine_info();
        let supports_harness_updates =
            engine_info.supports(zuse_protocol::capabilities::HARNESS_UPDATES_V1);
        self.workspace_scope = Some(engine_info.workspace_scope);
        self.local_device_id = Some(engine_info.device_id.clone());
        self.link_roots_revision = self.link_roots_revision.wrapping_add(1);
        if !supports_harness_updates {
            self.harness_updates.clear();
        }
        self.initial_cloud_chat = handle.inner.initial_chat();
        Self::offer_this_computer_engine(&handle, cx);
        // Its paths are Linux ones, so none of them is on this disk.
        self.hosted_on_remote_computer |= handle.wsl_only().is_some();
        self.set_engine(handle.clone());
        self.start_desktop_delivery(handle.clone(), cx);
        self.connection_tasks.clear();
        if let Some(task) = spawn_deferred_engine_watch(cx, handle.clone()) {
            self.connection_tasks.push(task);
        }
        if let Some(mut status) = handle.inner.remote_status() {
            let active = handle.clone();
            self.connection_tasks.push(cx.spawn(async move |this, cx| {
                loop {
                    let snapshot = status.borrow_and_update().clone();
                    if this
                        .update(cx, |state, cx| {
                            let previous = state.engine.clone();
                            let was_down = matches!(state.connection, ConnectionStatus::Failed(_));
                            if !state.apply_remote_status(&active, &snapshot) {
                                return;
                            }
                            // Signing out or in on this computer ends the
                            // connection of the account before. Follow the
                            // engine as one on Windows is followed, instead
                            // of asking to open this computer again.
                            if matches!(snapshot, remote_connection::Status::Blocked(_))
                                && active.wsl_only().is_some()
                            {
                                state.workspace_switch_requested = true;
                            }
                            if matches!(snapshot, remote_connection::Status::Ready)
                                && let Some(current) = state.engine.clone()
                            {
                                if previous.is_some_and(|old| !old.same_connection(&current)) {
                                    state.rebuild_connection_watches(current, cx);
                                }
                                state.reconcile_configuration_watch(cx);
                                if was_down && state.cloud_sidebar_error(cx).is_some() {
                                    state.retry_cloud_sidebar(cx);
                                }
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    if status.changed().await.is_err() {
                        return;
                    }
                }
            }));
        }
        self.cloud_watches = None;
        self.start_cloud_watches(cx);
        // EngineInfo is part of the attachment boundary: views must know which
        // data profile they reached before they are allowed to render Ready.
        self.connection = ConnectionStatus::Ready;
        self.foreground_replaced(Some(&handle));
        self.rebuild_connection_watches(handle, cx);
        self.reconcile_configuration_watch(cx);
        cx.notify();
    }

    /// Replace lease-bound subscriptions together so their opening frames
    /// use the new connection and retired subscriptions can't apply updates.
    fn rebuild_connection_watches(&mut self, handle: EngineHandle, cx: &mut Context<Self>) {
        self.intern_watches.clear();
        self.reconcile_intern_watches(cx);
        self.keep_awake = None;
        self.watch_tasks = vec![
            spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_WORKSPACE_CONTENT_ACCESS,
                AppState::apply_workspace_content_access,
            ),
            spawn_list_watch(
                cx,
                handle.clone(),
                methods::WATCH_SESSIONS,
                |row: &Session| &row.chat_id,
                AppState::apply_sessions,
            ),
            spawn_list_watch(
                cx,
                handle.clone(),
                methods::WATCH_CHATS,
                |row: &Chat| &row.id,
                AppState::apply_chats,
            ),
            spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_DEVICES,
                AppState::apply_devices,
            ),
            spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_SPACES,
                AppState::apply_spaces,
            ),
            spawn_local_device_probe(cx, handle.clone()),
        ];
        if !self.single_chat_only {
            self.watch_tasks.extend([
                spawn_watch(
                    cx,
                    handle.clone(),
                    methods::WATCH_SIDEBAR_PREFERENCES,
                    AppState::apply_sidebar_preferences,
                ),
                // Auth frames parse tolerantly — engine and proto tags differ today.
                spawn_watch(
                    cx,
                    handle.clone(),
                    methods::AUTH_STATUS,
                    AppState::apply_auth_value,
                ),
                spawn_watch(
                    cx,
                    handle.clone(),
                    methods::WATCH_KEEP_AWAKE,
                    AppState::apply_keep_awake,
                ),
                spawn_watch(
                    cx,
                    handle.clone(),
                    methods::WATCH_COMPACT_IDLE,
                    AppState::apply_compact_idle,
                ),
            ]);
        }
        self.rebuild_detail_watches(handle, cx);
    }

    /// Follow the front conversation, not selected_chat: the new-chat canvas
    /// also needs a working composer. Keep list delta cursors across switches.
    pub(crate) fn set_sidebar_only(&mut self, sidebar_only: bool, cx: &mut Context<Self>) {
        if self.sidebar_only == sidebar_only {
            return;
        }
        self.sidebar_only = sidebar_only;
        if let Some(handle) = self.engine.clone() {
            self.cloud_watches = None;
            self.clear_cloud_sidebar();
            self.start_cloud_watches(cx);
            self.reconcile_intern_watches(cx);
            self.rebuild_detail_watches(handle, cx);
            self.reconcile_configuration_watch(cx);
        }
        cx.notify();
    }

    fn rebuild_detail_watches(&mut self, handle: EngineHandle, cx: &mut Context<Self>) {
        self.detail_tasks.clear();
        self.deferred_git = None;
        self.change_request_tasks.clear();
        self.diff_stat_tasks.clear();
        if self.sidebar_only {
            self.transcript_task = None;
            self.queue_task = None;
            // Preserve targets for tabs and projects when the user returns.
            for task in self.project_creation_watches.values_mut() {
                *task = None;
            }
            for task in self.sub_watch_tasks.values_mut() {
                *task = None;
            }
            return;
        }
        self.detail_tasks.push(spawn_watch(
            cx,
            handle.clone(),
            methods::WATCH_CONNECTIVITY,
            AppState::apply_connectivity,
        ));
        self.detail_tasks.push(spawn_watch(
            cx,
            handle.clone(),
            methods::WATCH_TRANSFERS,
            AppState::apply_transfers,
        ));
        if !self.single_chat_only
            && handle
                .engine_info()
                .supports(zuse_protocol::capabilities::HARNESS_UPDATES_V1)
        {
            self.detail_tasks.push(spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_HARNESS_UPDATES,
                AppState::apply_harness_updates,
            ));
        }
        let previous = std::mem::take(&mut self.project_creation_watches);
        self.watch_project_creations(handle.engine_info().device_id.clone(), cx);
        for device in previous.into_keys() {
            self.watch_project_creations(device, cx);
        }
        // Give the remote transcript a head start over per-checkout probes.
        // Leaving or reconnecting cancels this timer along with detail tasks.
        if self.computer_label.is_some() {
            self.deferred_git = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(350))
                    .await;
                let _ = this.update(cx, |state, cx| {
                    state.deferred_git = None;
                    state.reconcile_change_request_watches(cx);
                });
            }));
        } else {
            self.reconcile_change_request_watches(cx);
        }
        if let Some(chat_id) = self.selected_chat.clone()
            && !self.is_unsaved_side_chat(&chat_id)
        {
            self.start_chat_watches(chat_id, cx);
        }
        let previous = std::mem::take(&mut self.sub_watch_tasks);
        for doc_id in previous.into_keys() {
            self.watch_subagent_doc(doc_id, cx);
        }
    }

    /// Keep sidebar diff sizes live on every device with chats, whichever
    /// panes happen to be open.
    fn reconcile_diff_stat_watches(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.engine.clone() else {
            self.diff_stat_tasks.clear();
            return;
        };
        let local = self.local_device_id.clone();
        let mut targets: HashSet<Option<String>> = HashSet::new();
        if self.single_chat_only {
            if let Some(chat) = self.selected_chat_row().filter(|chat| !chat.archived) {
                let target = (local.as_deref() != Some(chat.device_id.as_str()))
                    .then(|| chat.device_id.clone());
                targets.insert(target);
            }
        } else {
            targets.extend(
                self.chats
                    .iter()
                    .filter(|chat| {
                        !chat.archived && local.as_deref() != Some(chat.device_id.as_str())
                    })
                    .map(|chat| Some(chat.device_id.clone())),
            );
            targets.insert(None);
        }
        self.diff_stat_tasks
            .retain(|target, _| targets.contains(target));
        for target in targets {
            if !self.diff_stat_tasks.contains_key(&target) {
                let task = spawn_diff_stat_watch(cx, handle.clone(), target.clone());
                self.diff_stat_tasks.insert(target, task);
            }
        }
    }

    fn reconcile_change_request_watches(&mut self, cx: &mut Context<Self>) {
        // Chat, device and space deltas must not re-arm background Git probes.
        if self.sidebar_only || self.deferred_git.is_some() {
            return;
        }
        self.reconcile_diff_stat_watches(cx);
        let Some(handle) = self.engine.clone() else {
            self.change_request_tasks.clear();
            return;
        };
        // Watch even while the sidebar hides pull request badges: a merge
        // is what settles a thread. The badge is hidden where rows render.
        let targets = if self.single_chat_only {
            self.selected_chat_row()
                .map(|chat| {
                    desired_watch_targets(std::slice::from_ref(chat), &self.spaces, |device| {
                        !self.change_requests.is_supported(device)
                    })
                })
                .unwrap_or_default()
        } else {
            desired_watch_targets(&self.chats, &self.spaces, |device| {
                !self.change_requests.is_supported(device)
            })
        };

        self.change_request_tasks
            .retain(|target, _| targets.contains(target));
        self.change_requests.retain_targets(&targets);

        let local_device_id = self.local_device_id.clone();
        for target in targets {
            if self.change_request_tasks.contains_key(&target) {
                continue;
            }
            let task = spawn_change_request_watch(
                cx,
                handle.clone(),
                target.clone(),
                local_device_id.clone(),
            );
            self.change_request_tasks.insert(target, task);
        }
    }

    pub fn open_deep_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if url::Url::parse(url).is_ok_and(|u| u.scheme() == "zuse" && u.host_str() == Some("pair"))
        {
            match crate::links::parse_pair_link(url) {
                Some(link) => cx.emit(link),
                None => self.deep_link_notice = Some("This connection link is not valid".into()),
            }
            cx.notify();
            return;
        }
        if let Some(link) = zuse_protocol::prompt_link::PromptLink::parse(url) {
            self.pending_prompt_link = Some(link);
            cx.notify();
            return;
        }
        // GitHub confirmations go to whichever Settings page started that
        // operation; nobody listening, or a foreign operation, drops it.
        if crate::links::is_github_link(url) {
            if let Some(link) = crate::links::parse_github_confirm_link(url) {
                cx.emit(link);
            }
            return;
        }
        match crate::links::parse_zuse_conversation_link(url) {
            Ok(link) => {
                self.pending_deep_link = Some(link);
                self.apply_pending_deep_link(cx);
            }
            Err(error) => self.deep_link_notice = Some(error.to_string()),
        }
        cx.notify();
    }

    /// Returns whether a pending link was resolved (selected or rejected).
    fn apply_pending_deep_link(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(link) = self.pending_deep_link.clone() else {
            return false;
        };
        let cloud = link.chat_id.strip_prefix("cloud:");
        let locator = if cloud.is_some() {
            self.cloud_user_id().map(|account| {
                crate::links::cloud_workspace_locator(account, self.cloud_organization_id())
            })
        } else {
            crate::links::workspace_locator(
                self.workspace_scope,
                self.auth.as_ref(),
                self.local_device_id.as_deref(),
            )
        };
        let Some(locator) = locator else {
            return false;
        };
        if locator != link.workspace {
            self.pending_deep_link = None;
            self.deep_link_notice =
                Some("This conversation link belongs to another workspace".into());
            return true;
        }
        if let Some(workspace) = cloud {
            if self.cloud_sidebar_workspace(workspace, cx).is_some() {
                self.pending_deep_link = None;
                self.cloud_deep_link = Some(workspace.to_owned());
                return true;
            }
            if self.cloud_sidebar_stale(cx) || self.cloud_sidebar_loading() {
                return false;
            }
        }
        if self.chats.iter().any(|chat| chat.id == link.chat_id) {
            self.pending_deep_link = None;
            if !self.interns_enabled(cx) && self.is_intern_chat(&link.chat_id) {
                self.deep_link_notice = Some(
                    "Enable Interns in Settings → Experimental to open this conversation.".into(),
                );
                return true;
            }
            self.select_chat(Some(link.chat_id), cx);
            true
        } else if self.chats_synced {
            self.pending_deep_link = None;
            self.deep_link_notice = Some("The linked conversation was not found".into());
            true
        } else {
            false
        }
    }

    pub(crate) fn take_cloud_deep_link(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if self
            .pending_deep_link
            .as_ref()
            .is_some_and(|link| link.chat_id.starts_with("cloud:"))
        {
            self.apply_pending_deep_link(cx);
        }
        self.cloud_deep_link.take()
    }

    pub(crate) fn take_prompt_link(&mut self) -> Option<OpenedPromptLink> {
        self.pending_prompt_link.take()
    }

    pub fn take_deep_link_notice(&mut self) -> Option<String> {
        self.deep_link_notice.take()
    }

    /// Select a chat (or clear). Swaps the per-chat doc-transcript subscription:
    /// dropping the old task drops its stream receiver, which cancels the doc
    /// watch server-side. Selecting a chat also lands in its space and marks it
    /// seen (a global-list click must switch the tab strip too).
    pub fn select_chat(&mut self, chat_id: Option<String>, cx: &mut Context<Self>) {
        if let Some(device) = chat_id
            .as_ref()
            .and_then(|id| self.chats.iter().find(|c| &c.id == id))
            .map(|c| c.device_id.clone())
        {
            self.watch_project_creations(device, cx);
        }
        if let Some(id) = &chat_id
            && !self.is_unsaved_side_chat(id)
        {
            self.focus_chat_sync(id, cx);
        }
        if self.selected_chat == chat_id {
            self.reconcile_configuration_watch(cx);
            // Re-selecting still clears a fresh "completed" badge.
            if let Some(id) = chat_id {
                self.mark_chat_seen(&id, cx);
            }
            return;
        }
        match (&self.selected_chat, &chat_id) {
            (None, Some(_)) => self.canvas_target = Some(self.current_canvas_target()),
            (Some(_), None) => self.restore_canvas_target(),
            _ => {}
        }
        // Take the destination before trimming: switching to the oldest warm
        // transcript must not evict the very entry we are about to display.
        let cached = self
            .transcript_cache
            .iter()
            .position(|cached| Some(&cached.chat_id) == chat_id.as_ref())
            .and_then(|index| self.transcript_cache.remove(index));
        if let Some(previous) = &self.selected_chat {
            let old_baseline = self.transcript_baselines.remove(previous);
            cx.background_executor()
                .spawn(async move {
                    drop(old_baseline);
                })
                .detach();
            let prepared = self.prepared_transcripts.remove(previous);
            if self.transcript_replayed {
                let entries = std::mem::take(&mut self.transcript);
                let bytes = prepared.as_ref().map_or_else(
                    || {
                        entries
                            .iter()
                            .map(|entry| {
                                std::mem::size_of::<SessionMessageEntry>()
                                    + entry.id.len()
                                    + entry
                                        .parts
                                        .iter()
                                        .map(|part| {
                                            std::mem::size_of::<zuse_doc::MessagePart>()
                                                + part.byte_len()
                                        })
                                        .sum::<usize>()
                            })
                            .sum()
                    },
                    |p| p.bytes,
                );
                self.transcript_cache.push_back(CachedTranscript {
                    prepared,
                    chat_id: previous.clone(),
                    entries,
                    context_usage: self.context_usage,
                    thread_goal: self.thread_goal.take(),
                    rewind: self.rewind.take(),
                    history: self.transcript_history.clone(),
                    bytes,
                });
                while self.transcript_cache.len() > TRANSCRIPT_CACHE_CAP
                    || self
                        .transcript_cache
                        .iter()
                        .map(|cached| cached.bytes)
                        .sum::<usize>()
                        > TRANSCRIPT_CACHE_BYTES
                {
                    let evicted = self.transcript_cache.pop_front();
                    cx.background_executor()
                        .spawn(async move {
                            drop(evicted);
                        })
                        .detach();
                }
            }
        }
        if let (Some(chat), Some(engine)) = (chat_id.clone(), self.engine.clone()) {
            cx.spawn(async move |_, _| {
                let _ = engine
                    .client()
                    .call(
                        zuse_rpc::methods::RECORD_CHAT_OPENED,
                        serde_json::json!({"chatId": chat, "surface": "desktop"}),
                    )
                    .await;
            })
            .detach();
        }
        self.selected_chat = chat_id.clone();
        self.auto_selected = true;
        self.transcript.clear();
        self.context_usage = None;
        self.thread_goal = None;
        self.rewind = None;
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.transcript_replayed = false;
        self.transcript_history = NativeHistory::default();
        if let Some(cached) = cached {
            self.transcript_baselines.insert(
                cached.chat_id.clone(),
                cached
                    .prepared
                    .as_ref()
                    .map(|p| p.navigation_baseline.clone())
                    .unwrap_or_else(|| {
                        Arc::new(zuse_doc::TranscriptBaseline::capture(&cached.entries))
                    }),
            );
            if let Some(prepared) = cached.prepared {
                self.prepared_transcripts.insert(cached.chat_id, prepared);
            }
            self.transcript_history = cached.history;
            self.transcript_history.loading = false;
            self.transcript = cached.entries;
            self.context_usage = cached.context_usage;
            self.thread_goal = cached.thread_goal;
            self.rewind = cached.rewind;
            self.transcript_replayed = true;
        }
        self.transcript_task = None;
        self.queue.clear();
        self.host_queue.clear();
        self.queue_task = None;
        if let Some(id) = chat_id.as_deref() {
            self.missing_repository = None;
            // A chat implies its project (or the lack of one); `select_chat(None)`
            // (the new-session canvas) restores the pick set aside above.
            if let Some(chat) = self.chats.iter().find(|c| c.id == id) {
                match chat.space_id.clone() {
                    Some(space_id) => {
                        self.selected_space = Some(space_id);
                        self.no_project = false;
                    }
                    None => {
                        self.selected_space = None;
                        self.no_project = true;
                        self.selected_device = Some(chat.device_id.clone());
                    }
                }
            }
            self.mark_chat_seen(id, cx);
        }
        if let Some(chat_id) = chat_id {
            if self.is_unsaved_side_chat(&chat_id) {
                // Nothing to watch yet, and opening its doc would start one.
                self.transcript_replayed = true;
            } else {
                self.start_chat_watches(chat_id, cx);
            }
        }
        if self.single_chat_only {
            self.reconcile_change_request_watches(cx);
        }
        self.reconcile_configuration_watch(cx);
        cx.notify();
    }

    /// Replace the selected chat's queue subscription without clearing its
    /// current projection. This is used after an optimistic mutation fails:
    /// the authoritative opening frame repairs the local list even though the
    /// document itself did not change and therefore emitted no new frame.
    pub(crate) fn refresh_selected_queue(&mut self, cx: &mut Context<Self>) {
        self.queue_task = None;
        if self.sidebar_only {
            return;
        }
        let (Some(chat_id), Some(handle)) = (self.selected_chat.clone(), self.engine.clone())
        else {
            return;
        };
        if watches_queue(&handle) {
            self.queue_task = Some(spawn_queue_watch(cx, handle, chat_id));
        }
    }

    /// Select a project; the caller (shell) decides which chat to land on.
    /// `Some` clears a "Don't work in a project" opt-out and re-aims the
    /// device pick at the project's host; `None` IS that opt-out.
    pub fn select_space(&mut self, space_id: Option<String>, cx: &mut Context<Self>) {
        self.missing_repository = None;
        if let Some(device) = space_id
            .as_ref()
            .and_then(|id| self.space_row(id))
            .map(|s| s.device_id.clone())
        {
            self.watch_project_creations(device, cx);
        }
        match &space_id {
            Some(id) => {
                self.no_project = false;
                if let Some(device) = self.space_row(id).map(|s| s.device_id.clone()) {
                    self.selected_device = Some(device);
                }
            }
            None => {
                self.selected_device = self.effective_device_id();
                self.no_project = true;
            }
        }
        if self.selected_space == space_id && space_id.is_some() {
            cx.notify();
            return;
        }
        self.selected_space = space_id;
        cx.notify();
    }

    /// Synced seen marker: only fires when the chat is currently unseen
    /// (idempotence — no mutate spam), stamps the local row optimistically so
    /// the LWW round-trip is invisible, and fire-and-forgets the mutate.
    /// Window-focus liveness sweep: ask the engine to probe every open room
    /// (workspace + chat docs). Fire-and-forget; each room ignores the hint
    /// unless it has been broadcast-quiet ≥30s, so spamming is harmless.
    pub fn probe_sync(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.engine.clone() else {
            return;
        };
        cx.spawn(async move |_, _| {
            let params = serde_json::json!({});
            if let Err(err) = handle.client().call(methods::PROBE_SYNC, params).await {
                tracing::debug!(error = %err, "probe sync failed");
            }
        })
        .detach();
    }

    pub fn mark_chat_seen(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.background_settled.remove(chat_id) {
            cx.notify();
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) else {
            return;
        };
        if !chat.unseen() {
            return;
        }
        // Cover the latest message even when it is dated ahead of this clock
        // (another device's skew, imported history). Stamping only `now` left
        // such a chat unseen, and the shell re-marked the selected chat on
        // every frame: a continuous full-window re-render while idle.
        let at = chat
            .last_message_at
            .map_or_else(Utc::now, |last| last.max(Utc::now()));
        chat.last_seen_at = Some(at);
        cx.notify();
        let Some(handle) = self.engine.clone() else {
            return;
        };
        let chat_id = chat_id.to_string();
        cx.spawn(async move |_, _| {
            let params = serde_json::json!({
                "op": "markChatSeen",
                "chatId": chat_id,
                "at": at.timestamp_millis(),
            });
            if let Err(err) = handle.client().call(methods::MUTATE, params).await {
                tracing::warn!(chat = %chat_id, error = %err, "markChatSeen failed");
            }
        })
        .detach();
    }

    /// Navigation signal is separate from watch lifetime: resubscribing,
    /// receiving agent output and MCP reads cannot refresh focus priority.
    pub(crate) fn focus_chat_sync(&self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(handle) = self.engine.clone() else {
            return;
        };
        let chat_id = chat_id.to_owned();
        cx.spawn(async move |_, _| {
            if let Err(error) = handle
                .client()
                .call(
                    methods::FOCUS_CHAT,
                    serde_json::json!({ "chatId": chat_id }),
                )
                .await
            {
                tracing::debug!(%chat_id, %error, "chat focus sync hint unavailable");
            }
        })
        .detach();
    }

    pub(crate) fn focus_subagent_sync(&self, doc_id: &str, cx: &mut Context<Self>) {
        // Frozen transcripts are static blobs: navigation must not open their
        // old room just to report focus.
        if self.sub_watch_tasks.contains_key(doc_id) {
            self.focus_chat_sync(doc_id, cx);
        }
    }
}

/// Observe assembly after an early attach (cloud onboarding or another viewport
/// reaching the embedded engine over IPC). Data subscriptions wait on the same
/// result, but their individual errors are not authoritative: older engines may
/// legitimately omit a watch method. Only the assembly result may fail the
/// whole connection.
fn spawn_deferred_engine_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
) -> Option<Task<()>> {
    let mut deferred = handle.deferred_state()?;
    Some(cx.spawn(async move |this, cx| {
        let Err(failure) = wait_for_deferred_engine(&mut deferred).await else {
            return;
        };
        tracing::error!(error = %failure, "engine assembly failed after attachment");
        // Embedded handles release their IPC listener before exposing Retry;
        // remote handles stop their completed readiness probe.
        handle.shutdown().await;
        this.update(cx, |state, cx| {
            state.connection = ConnectionStatus::Failed(failure);
            cx.notify();
        })
        .ok();
    }))
}

/// Keep wire order separate from the sorted/optimistic UI projection. Decode
/// only changed rows and clone the typed snapshot off the UI thread. Await
/// each frame to preserve ordering and bound work per stream.
fn spawn_list_watch<T: DeserializeOwned + Clone + Send + 'static>(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    method: &'static str,
    key: fn(&T) -> &str,
    apply: fn(&mut AppState, Vec<T>) -> bool,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        // Resubscribe loop (same contract as the transcript watch): a daemon
        // restart or RPC drop ends the stream, and a bare return here froze
        // the sidebar until app restart — new chats, renames and archives
        // from every device silently stopped arriving.
        let mut backoff = WatchBackoff::default();
        loop {
            if !handle.same_connection(&handle.current_connection()) {
                return;
            }
            let rx = match handle
                .client()
                .subscribe_scoped(method, serde_json::json!({"delta":true}))
                .await
            {
                Ok(rx) => rx,
                Err(err) => {
                    tracing::debug!(method, error = %err, "list watch unavailable; retrying");
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    if !backoff.retry(&handle, cx.background_executor()).await {
                        return;
                    }
                    continue;
                }
            };
            let mut rx = Some(rx);
            let mut retained = Vec::new();
            while let Some(mut stream) = rx.take() {
                let (stream, outcome) = cx
                    .background_executor()
                    .spawn(async move {
                        let Some(first) = stream.recv().await else {
                            return (stream, Ok(None));
                        };
                        let mut batch = Vec::with_capacity(1);
                        batch.push(first);
                        while batch.len() < 64 {
                            match stream.try_recv() {
                                Ok(next) => batch.push(next),
                                Err(_) => break,
                            }
                        }
                        for value in &batch {
                            if let Err(error) =
                                zuse_protocol::list_delta::apply_typed(&mut retained, value, key)
                            {
                                return (stream, Err(error));
                            }
                        }
                        (stream, Ok(Some((retained.clone(), retained))))
                    })
                    .await;
                let (parsed, next) = match outcome {
                    Ok(Some(rows)) => rows,
                    Ok(None) => break,
                    Err(error) => {
                        tracing::warn!(method, error, "list delta desync; resubscribing");
                        break;
                    }
                };
                rx = Some(stream);
                retained = next;
                backoff.received_frame();
                let alive = this.update(cx, |state, cx| {
                    if state.workspace_content_revoked
                        || !state
                            .engine()
                            .is_some_and(|current| current.same_connection(&handle))
                    {
                        return;
                    }
                    // Identical re-published lists skip the re-sort fan-out:
                    // watch reconciliation and a whole-shell re-render.
                    let changed = apply(state, parsed);
                    if method == methods::WATCH_CHATS {
                        if let Some(id) = state.initial_cloud_chat.clone()
                            && state.chats.iter().any(|chat| chat.id == id)
                        {
                            state.initial_cloud_chat = None;
                            state.select_chat(Some(id), cx);
                        }
                        state.reconcile_configuration_watch(cx);
                    }
                    let linked = state.apply_pending_deep_link(cx);
                    if changed && method == methods::WATCH_CHATS {
                        state.reconcile_change_request_watches(cx);
                    }
                    if changed || linked {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            tracing::debug!(method, "list stream ended; resubscribing");
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            if !backoff.retry(&handle, cx.background_executor()).await {
                return;
            }
        }
    })
}

pub use zuse_protocol::version_triple;

fn spawn_diff_stat_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    target: Option<String>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let params = match &target {
            Some(device) => serde_json::json!({ "summaryOnly": true, "targetDeviceId": device }),
            None => serde_json::json!({ "summaryOnly": true }),
        };
        let mut backoff = WatchBackoff::default();
        loop {
            if !handle.same_connection(&handle.current_connection()) {
                return;
            }
            let mut stream = match handle
                .client()
                .subscribe_checked(methods::WATCH_CHECKOUT_DIFFS, params.clone())
                .await
            {
                Ok(stream) => Some(stream),
                Err(RpcError::UnknownMethod(_)) => return,
                Err(_) => None,
            };
            let mut diffs = Vec::new();
            while let Some(value) = match stream.as_mut() {
                Some(stream) => stream.recv().await,
                None => None,
            } {
                if !crate::changes::apply_diff_frame(&mut diffs, value) {
                    continue;
                }
                backoff.received_frame();
                let published = this.update(cx, |state, cx| {
                    if state
                        .engine()
                        .is_some_and(|engine| engine.same_connection(&handle))
                        && state.publish_checkout_diff_stats(&diffs)
                    {
                        cx.notify();
                    }
                });
                if published.is_err() {
                    return;
                }
            }
            if !backoff.retry(&handle, cx.background_executor()).await {
                return;
            }
        }
    })
}

fn spawn_change_request_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    target: ChangeRequestWatchKey,
    local_device_id: Option<String>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut backoff = WatchBackoff::default();
        loop {
            if !handle.same_connection(&handle.current_connection()) {
                return;
            }
            let params = watch_params(&target, local_device_id.as_deref());

            let mut subscription = match handle
                .client()
                .subscribe_checked(methods::WATCH_CHECKOUT_CHANGE_REQUEST, params)
                .await
            {
                Ok(subscription) => subscription,
                Err(RpcError::UnknownMethod(_)) => {
                    tracing::debug!(
                        device = %target.device_id,
                        "checkout change requests unsupported on device"
                    );
                    this.update(cx, |state, cx| {
                        if !state
                            .engine()
                            .is_some_and(|engine| engine.same_connection(&handle))
                        {
                            return;
                        }
                        let engine_version = state
                            .devices
                            .iter()
                            .find(|device| device.id == target.device_id)
                            .and_then(|device| device.version.clone());
                        state
                            .change_requests
                            .mark_unsupported(target.device_id.clone(), engine_version);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(err) => {
                    tracing::debug!(
                        device = %target.device_id,
                        cwd = %target.cwd,
                        error = %err,
                        "checkout change request watch unavailable; retrying"
                    );
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    if !backoff.retry(&handle, cx.background_executor()).await {
                        return;
                    }
                    continue;
                }
            };

            while let Some(value) = subscription.recv().await {
                let snapshot: CheckoutChangeRequestStatus = match serde_json::from_value(value) {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        tracing::warn!(
                            device = %target.device_id,
                            cwd = %target.cwd,
                            error = %err,
                            "dropping malformed checkout change request frame"
                        );
                        continue;
                    }
                };
                backoff.received_frame();
                if this
                    .update(cx, |state, cx| {
                        if state
                            .engine()
                            .is_some_and(|engine| engine.same_connection(&handle))
                            && state.change_requests.store(target.clone(), snapshot)
                        {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }

            // Preserve the latest successful snapshot during a transport gap.
            tracing::debug!(
                device = %target.device_id,
                cwd = %target.cwd,
                "checkout change request stream ended; resubscribing"
            );
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            if !backoff.retry(&handle, cx.background_executor()).await {
                return;
            }
        }
    })
}

fn chat_link_roots_changed(prev: &[Chat], next: &[Chat]) -> bool {
    if prev.len() != next.len() {
        return true;
    }
    if prev.iter().zip(next).all(|(a, b)| {
        a.id == b.id
            && a.device_id == b.device_id
            && a.cwd == b.cwd
            && a.parent_chat_id == b.parent_chat_id
    }) {
        return false;
    }
    let prev_by_id: HashMap<&str, (&str, Option<&str>, Option<&str>)> = prev
        .iter()
        .map(|chat| {
            (
                chat.id.as_str(),
                (
                    chat.device_id.as_str(),
                    chat.cwd.as_deref(),
                    chat.parent_chat_id.as_deref(),
                ),
            )
        })
        .collect();
    if prev_by_id.len() != next.len() {
        return true;
    }
    next.iter().any(|chat| {
        prev_by_id.get(chat.id.as_str())
            != Some(&(
                chat.device_id.as_str(),
                chat.cwd.as_deref(),
                chat.parent_chat_id.as_deref(),
            ))
    })
}

fn spawn_watch<T: DeserializeOwned + Send + 'static>(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    method: &'static str,
    apply: fn(&mut AppState, T) -> bool,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        // Keep standing snapshot watches alive across daemon restarts.
        // Sessions and chats use spawn_list_watch for keyed updates.
        let mut backoff = WatchBackoff::default();
        loop {
            if method != methods::CLOUD_ACCOUNT_STATUS
                && !handle.same_connection(&handle.current_connection())
            {
                return;
            }
            let rx = match handle
                .client()
                .subscribe_scoped(method, serde_json::json!({}))
                .await
            {
                Ok(rx) => rx,
                Err(err) => {
                    tracing::debug!(method, error = %err, "watch unavailable; retrying");
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    if !backoff.retry(&handle, cx.background_executor()).await {
                        return;
                    }
                    continue;
                }
            };
            let mut rx = Some(rx);
            while let Some(mut stream) = rx.take() {
                let (stream, outcome) = cx
                    .background_executor()
                    .spawn(async move {
                        let Some(mut value) = stream.recv().await else {
                            return (stream, None);
                        };
                        while let Ok(newer) = stream.try_recv() {
                            value = newer;
                        }
                        let parsed =
                            serde_json::from_value::<T>(value).map_err(|err| err.to_string());
                        (stream, Some(parsed))
                    })
                    .await;
                let Some(outcome) = outcome else {
                    break;
                };
                rx = Some(stream);
                let parsed = match outcome {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        tracing::warn!(method, %error, "dropping malformed watch frame");
                        continue;
                    }
                };
                backoff.received_frame();
                let alive = this.update(cx, |state, cx| {
                    // The account watch resubscribes across reconnects of the
                    // same engine, so its frames stay current after one.
                    let current = if method == methods::CLOUD_ACCOUNT_STATUS {
                        state
                            .engine()
                            .is_some_and(|current| current.same_engine(&handle))
                    } else {
                        state
                            .engine()
                            .is_some_and(|current| current.same_connection(&handle))
                    };
                    if !current {
                        return;
                    }
                    if state.workspace_content_revoked
                        && matches!(
                            method,
                            methods::WATCH_SPACES
                                | methods::WATCH_DEVICES
                                | methods::WATCH_SIDEBAR_PREFERENCES
                        )
                    {
                        return;
                    }
                    let changed = apply(state, parsed);
                    if changed && method == methods::CLOUD_ACCOUNT_STATUS {
                        cloud_account::announce(cx);
                        state.account_reported(cx);
                    }
                    let linked = state.apply_pending_deep_link(cx);
                    if changed && matches!(method, methods::WATCH_SPACES | methods::WATCH_DEVICES) {
                        state.reconcile_change_request_watches(cx);
                        state.reconcile_intern_watches(cx);
                    }
                    if changed || linked {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            tracing::debug!(method, "watch stream ended; resubscribing");
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            if !backoff.retry(&handle, cx.background_executor()).await {
                return;
            }
        }
    })
}

/// Best-effort `LocalDevice` probe: fills `local_device_id` for the "This
/// device" badge. Engines that don't serve the method leave it `None`.
fn spawn_local_device_probe(cx: &mut Context<AppState>, handle: EngineHandle) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let Ok(value) = handle
            .client()
            .call("LocalDevice", serde_json::json!({}))
            .await
        else {
            tracing::debug!("LocalDevice unavailable; skipping this-device badge");
            return;
        };
        let id = value
            .get("id")
            .or_else(|| value.get("deviceId"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if let Some(id) = id {
            this.update(cx, |state, cx| {
                if !state
                    .engine()
                    .is_some_and(|engine| engine.same_connection(&handle))
                    || state.local_device_id.as_ref() == Some(&id)
                {
                    return;
                }
                state.local_device_id = Some(id);
                state.link_roots_revision = state.link_roots_revision.wrapping_add(1);
                state.apply_pending_deep_link(cx);
                // Watches opened before this probe conservatively route through
                // targetDeviceId. Recreate them now that local routing is known.
                state.change_request_tasks.clear();
                state.diff_stat_tasks.clear();
                state.reconcile_change_request_watches(cx);
                cx.notify();
            })
            .ok();
        }
    })
}

/// Ask a sleeping cloud computer to resume and wait until it is ready.
/// Returns the status watch, which keeps the woken computer's connection
/// open until the caller lets go of it. The error says why it did not come
/// up.
async fn wake_cloud_computer(target: CloudTarget) -> Result<zuse_rpc::RpcSubscription, String> {
    let ready = async {
        let mut stream = target
            .controller
            .client()
            .subscribe_scoped(
                methods::CLOUD_ENVIRONMENT,
                serde_json::json!({
                    "workspaceId": target.workspace,
                    "expectedAccountId": target.subject,
                    "expectedOrganizationId": target.organization,
                    "interactiveResume": true,
                }),
            )
            .await
            .map_err(|error| error.to_string())?;
        loop {
            let Some(status) = stream.recv().await else {
                break;
            };
            match status["state"].as_str() {
                Some("ready") => return Ok(stream),
                Some("failed" | "blocked" | "error") => {
                    return Err(status["message"]
                        .as_str()
                        .filter(|message| !message.is_empty())
                        .unwrap_or("The computer couldn't start.")
                        .to_owned());
                }
                _ => {}
            }
        }
        Err("Couldn't reach the computer.".to_owned())
    };
    tokio::time::timeout(std::time::Duration::from_secs(150), ready)
        .await
        .unwrap_or_else(|_| Err("The computer didn't wake. Try again.".to_owned()))
}

/// What a watch whose subscribe failed does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchRetry {
    /// The connection ended for good (the computer went to sleep, access
    /// ended): nothing will answer. A new attachment starts new watches.
    Stop,
    /// The connection is reconnecting: wait for it rather than poll it.
    AwaitConnection,
    /// Connected, or not a remote connection: try again after this long.
    After(std::time::Duration),
}

/// First wait after a failed subscribe; doubles per failure up to
/// [`WATCH_MAX_RETRY_DELAY`].
const WATCH_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
const WATCH_MAX_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(15);

fn watch_retry(
    stopped: bool,
    status: Option<&remote_connection::Status>,
    failures: u32,
) -> WatchRetry {
    match status {
        _ if stopped => WatchRetry::Stop,
        Some(remote_connection::Status::Blocked(_)) => WatchRetry::Stop,
        Some(remote_connection::Status::Reconnecting) => WatchRetry::AwaitConnection,
        _ => WatchRetry::After(
            WATCH_RETRY_DELAY
                .saturating_mul(1 << failures.saturating_sub(1).min(3))
                .min(WATCH_MAX_RETRY_DELAY),
        ),
    }
}

#[derive(Default)]
struct WatchBackoff {
    failures: u32,
}

impl WatchBackoff {
    fn received_frame(&mut self) {
        self.failures = 0;
    }

    /// A watch waits for a restored transport without sending requests into
    /// it. The connection owner replaces lease-bound tasks on restoration.
    async fn retry(&mut self, handle: &EngineHandle, executor: &gpui::BackgroundExecutor) -> bool {
        self.failures = self.failures.saturating_add(1);
        let mut status = handle.inner.remote_status();
        let mut waited = false;
        loop {
            let snapshot = status
                .as_mut()
                .map(|status| status.borrow_and_update().clone());
            match watch_retry(
                handle.connection_stopped(),
                snapshot.as_ref(),
                self.failures,
            ) {
                WatchRetry::Stop => return false,
                WatchRetry::After(_) if waited => return true,
                WatchRetry::After(delay) => {
                    if let Some(status) = status.as_mut() {
                        tokio::select! { biased;
                            changed = status.changed() => {
                                if changed.is_err() {
                                    return false;
                                }
                            }
                            _ = executor.timer(delay) => waited = true,
                        }
                    } else {
                        executor.timer(delay).await;
                        waited = true;
                    }
                }
                WatchRetry::AwaitConnection => {
                    let Some(status) = status.as_mut() else {
                        return false;
                    };
                    if status.changed().await.is_err() {
                        return false;
                    }
                    waited = true;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod watch_retry_tests;

fn spawn_transcript_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    chat_id: String,
    generation: uuid::Uuid,
) -> Task<()> {
    // The scoped subscription cancels even a silent server stream on drop;
    // otherwise a deselected chat would retain its protected sync slot.
    cx.spawn(async move |this, cx| {
        // A fresh opening frame also heals a missed delta. Keep the task
        // scoped to this chat selection and connection revision.
        let mut backoff = WatchBackoff::default();
        'resubscribe: loop {
            if !handle.same_connection(&handle.current_connection()) {
                return;
            }
            let Ok(Some(seed)) = this.update(cx, |state, _| {
                (state.selected_chat.as_deref() == Some(chat_id.as_str())
                    && state.transcript_history.generation == generation)
                    .then(|| {
                        WatchSeed::capture(
                            &state.transcript_history,
                            &state.transcript,
                            state.prepared_transcripts.get(&chat_id).cloned(),
                        )
                    })
            }) else {
                return;
            };
            let request_chat = chat_id.clone();
            let (params, worker, resume_requested) = cx
                .background_executor()
                .spawn(async move { seed.prepare(&request_chat) })
                .await;
            let mut preparation = WatchPreparation {
                worker: Some(worker),
                executor: cx.background_executor().clone(),
            };
            let mut opening = true;
            let mut rx = match handle
                .client()
                .subscribe_checked(methods::WATCH_DOC_MESSAGES, params)
                .await
            {
                Ok(rx) => rx,
                Err(err) => {
                    if backoff.failures % 20 == 0 {
                        tracing::warn!(%chat_id, failures = backoff.failures, error = %err, "transcript watch failed; retrying");
                    }
                    if this.update(cx, |_, _| {}).is_err()
                        || !backoff.retry(&handle, cx.background_executor()).await
                    {
                        return;
                    }
                    continue 'resubscribe;
                }
            };
            while let Some(value) = rx.recv().await {
                let history = HistoryFrame::parse(&value, resume_requested);
                let history_pending = value
                    .get("historyPending")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let validation = history.clone();
                let decoded = cx
                    .background_executor()
                    .spawn(async move {
                        let update: zuse_doc::TranscriptUpdate =
                            serde_json::from_value(value).map_err(|e| e.to_string())?;
                        validation.validate_opening(opening, &update.frame)?;
                        let prepared = preparation.prepare(&update).map_err(|e| e.to_string())?;
                        Ok::<_, String>((update, prepared, preparation))
                    })
                    .await;
                let (update, prepared, next_preparation) = match decoded {
                    Ok(frame) => frame,
                    Err(err) => {
                        // Schema skew (a newer peer's entry shape arriving
                        // through sync): a skipped frame is a silently stale
                        // copy, so resubscribe for a fresh reset — delayed,
                        // in case the reset itself is what can't parse.
                        tracing::warn!(error = %err, "malformed transcript frame; resubscribing");
                        if !backoff.retry(&handle, cx.background_executor()).await {
                            return;
                        }
                        continue 'resubscribe;
                    }
                };
                preparation = next_preparation;
                let was_opening = opening;
                opening = false;
                let mut desync = false;
                let alive = this.update(cx, |state, cx| {
                    // Guard against a stale pump racing a newer selection.
                    if state.selected_chat.as_deref() == Some(chat_id.as_str())
                        && state.transcript_history.generation == generation
                    {
                        if history_pending && state.transcript_replayed {
                            return;
                        }
                        if let Err(err) =
                            state.receive_opening_transcript_update(update, history_pending, cx)
                        {
                            tracing::warn!(%chat_id, error = %err, "resubscribing transcript");
                            desync = true;
                        } else {
                            let history_changed =
                                state.transcript_history.receive(&history, was_opening);
                            if history.resumed {
                                state.transcript_replayed = true;
                            }
                            state.prepared_transcripts.insert(chat_id.clone(), prepared);
                            if history_changed || history.resumed {
                                cx.notify();
                            }
                        }
                    }
                });
                if alive.is_err() {
                    return;
                }
                if desync {
                    if !backoff.retry(&handle, cx.background_executor()).await {
                        return;
                    }
                    continue 'resubscribe;
                }
                backoff.received_frame();
            }
            // Stream ended: engine restart, RPC drop, or chat purge. Retry;
            // the purge case is cleaned up by apply_chats dropping this task.
            tracing::debug!(%chat_id, "transcript stream ended; resubscribing");
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            if !backoff.retry(&handle, cx.background_executor()).await {
                return;
            }
        }
    })
}

/// Whether a chat's queue is read from the engine behind `handle`: it has
/// one, and is no cloud computer's (the server's records list what waits in
/// its chats).
fn watches_queue(handle: &EngineHandle) -> bool {
    handle.cloud_target().is_none()
        && handle
            .engine_info()
            .supports(zuse_protocol::capabilities::MESSAGE_QUEUE_V1)
}

/// A row of a device's own queue an Intern delivers by itself, such as a
/// worker thread's report or a coordinator wake, rather than one a person
/// typed. A cloud chat's records say it themselves (`MessageRecord::internal`).
fn is_internal_queued(row: &zuse_doc::QueuedMessage) -> bool {
    zuse_protocol::presentation::intern_message::is_internal_delivery(&row.id, &row.text)
}

/// Whether the transcript shows a reply to its newest user message: an
/// assistant entry after it with text to read. A transcript with no user
/// message has nothing waiting.
pub(crate) fn reply_drawn(transcript: &[zuse_model::SessionMessageEntry]) -> bool {
    let Some(asked) = transcript
        .iter()
        .rposition(|entry| entry.role == zuse_model::MessageRole::User)
    else {
        return true;
    };
    transcript[asked + 1..].iter().any(|entry| {
        entry.role == zuse_model::MessageRole::Assistant
            && entry.parts.iter().any(|part| {
                matches!(part, zuse_model::MessagePart::Text { text, .. } if !text.trim().is_empty())
            })
    })
}

/// The selected chat's pending-message queue, straight off its doc. Whole-list
/// frames (the queue is a handful of rows at most), retried like the transcript
/// watch — a queue that silently stopped updating would show messages the host
/// has already sent. Never for a cloud computer's chat: its waiting messages
/// are the server's records ([`AppState::apply_cloud_queue`]).
fn spawn_queue_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    chat_id: String,
) -> Task<()> {
    #[derive(serde::Deserialize)]
    struct QueueFrame {
        #[serde(default)]
        items: Vec<zuse_doc::QueuedMessage>,
        /// Whether Stop holds the queue; absent from older hosts.
        #[serde(default)]
        paused: Option<bool>,
    }
    cx.spawn(async move |this, cx| {
        let mut backoff = WatchBackoff::default();
        'resubscribe: loop {
            if !handle.same_connection(&handle.current_connection()) {
                return;
            }
            let params = serde_json::json!({ "chatId": chat_id });
            let mut rx = match handle
                .client()
                .subscribe_checked(methods::WATCH_QUEUE, params)
                .await
            {
                Ok(rx) => rx,
                Err(err) => {
                    tracing::debug!(%chat_id, error = %err, "queue watch failed; retrying");
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    if !backoff.retry(&handle, cx.background_executor()).await {
                        return;
                    }
                    continue 'resubscribe;
                }
            };
            while let Some(value) = rx.recv().await {
                let frame: QueueFrame = match serde_json::from_value(value) {
                    Ok(frame) => frame,
                    Err(err) => {
                        tracing::warn!(error = %err, "dropping malformed queue frame");
                        continue;
                    }
                };
                backoff.received_frame();
                let alive = this.update(cx, |state, cx| {
                    // Guard against a stale pump racing a newer selection.
                    if state.selected_chat.as_deref() == Some(chat_id.as_str())
                        && state
                            .engine()
                            .is_some_and(|engine| engine.same_connection(&handle))
                    {
                        let prev_paused = state.queue_paused.clone();
                        let prev_rev = state.transcript_revision;
                        let had_pending = state.pending_sends.contains_key(&chat_id);
                        let prev_queue = state.queue.clone();

                        if let Some(paused) = frame.paused {
                            state.set_queue_paused(&chat_id, paused);
                        }
                        state.apply_queue(frame.items);

                        if state.queue_paused != prev_paused
                            || state.transcript_revision != prev_rev
                            || state.pending_sends.contains_key(&chat_id) != had_pending
                            || state.queue != prev_queue
                        {
                            cx.notify();
                        }
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            if !backoff.retry(&handle, cx.background_executor()).await {
                return;
            }
        }
    })
}

/// [`spawn_transcript_watch`]'s shape, writing into `sub_transcripts[doc_id]`
/// instead of the selected chat's transcript. The apply guard is per key so a
/// subagent tab can outlive chat switches.
fn spawn_subagent_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    doc_id: String,
    generation: uuid::Uuid,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut backoff = WatchBackoff::default();
        'resubscribe: loop {
            if !handle.same_connection(&handle.current_connection()) {
                return;
            }
            let Ok(Some(seed)) = this.update(cx, |state, _| {
                state
                    .sub_history
                    .get(&doc_id)
                    .filter(|history| history.generation == generation)
                    .map(|history| {
                        WatchSeed::capture(
                            history,
                            state.sub_transcript(&doc_id),
                            state.prepared_transcripts.get(&doc_id).cloned(),
                        )
                    })
            }) else {
                return;
            };
            let request_doc = doc_id.clone();
            let (params, worker, resume_requested) = cx
                .background_executor()
                .spawn(async move { seed.prepare(&request_doc) })
                .await;
            let mut preparation = WatchPreparation {
                worker: Some(worker),
                executor: cx.background_executor().clone(),
            };
            let mut opening = true;
            let mut rx = match handle
                .client()
                .subscribe_checked(methods::WATCH_DOC_MESSAGES, params)
                .await
            {
                Ok(rx) => rx,
                Err(err) => {
                    tracing::warn!(%doc_id, error = %err, "subagent watch failed; retrying");
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    if !backoff.retry(&handle, cx.background_executor()).await {
                        return;
                    }
                    continue 'resubscribe;
                }
            };
            while let Some(value) = rx.recv().await {
                let history = HistoryFrame::parse(&value, resume_requested);
                let validation = history.clone();
                let decoded = cx
                    .background_executor()
                    .spawn(async move {
                        let update: zuse_doc::TranscriptUpdate =
                            serde_json::from_value(value).map_err(|e| e.to_string())?;
                        validation.validate_opening(opening, &update.frame)?;
                        let prepared = preparation.prepare(&update).map_err(|e| e.to_string())?;
                        Ok::<_, String>((update, prepared, preparation))
                    })
                    .await;
                let (update, prepared, next_preparation) = match decoded {
                    Ok(frame) => frame,
                    Err(err) => {
                        tracing::warn!(error = %err, "malformed subagent frame; resubscribing");
                        if !backoff.retry(&handle, cx.background_executor()).await {
                            return;
                        }
                        continue 'resubscribe;
                    }
                };
                preparation = next_preparation;
                let was_opening = opening;
                opening = false;
                let mut desync = false;
                let alive = this.update(cx, |state, cx| {
                    // Same-doc pagination and frozen snapshots invalidate old pumps too.
                    if !state
                        .sub_history
                        .get(&doc_id)
                        .is_some_and(|h| h.generation == generation)
                    {
                        return;
                    }
                    if let Some(rows) = state.sub_transcripts.get_mut(&doc_id) {
                        let frame = update.frame;
                        let is_delta = matches!(&frame, TranscriptFrame::Delta { .. });
                        state.transcript_revision = state.transcript_revision.wrapping_add(1);
                        if let Err(err) = zuse_doc::apply_transcript_frame(rows, frame) {
                            tracing::warn!(%doc_id, error = %err, "resubscribing subagent watch");
                            desync = true;
                        }
                        if !desync {
                            state
                                .sub_history
                                .get_mut(&doc_id)
                                .unwrap()
                                .receive(&history, was_opening);
                            state.prepared_transcripts.insert(doc_id.clone(), prepared);
                        }
                        if !desync && let Some(baseline) = update.replay_baseline {
                            state
                                .transcript_baselines
                                .insert(doc_id.clone(), Arc::new(baseline));
                        }
                        if is_delta && !desync {
                            cx.emit(TranscriptTextChanged {
                                doc_id: doc_id.clone(),
                            });
                        } else {
                            cx.notify();
                        }
                    }
                });
                if alive.is_err() {
                    return;
                }
                if desync {
                    if !backoff.retry(&handle, cx.background_executor()).await {
                        return;
                    }
                    continue 'resubscribe;
                }
                backoff.received_frame();
            }
            tracing::debug!(%doc_id, "subagent stream ended; resubscribing");
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            if !backoff.retry(&handle, cx.background_executor()).await {
                return;
            }
        }
    })
}

/// An optimistic attention write awaiting the engine's confirmation.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingAttention {
    /// The change id this write carries.
    pub change_id: String,
    /// The stored change id it was written against (`None` for a first write),
    /// used to tell a still-pending write from one the engine has settled.
    pub expected: Option<String>,
    /// The policy shown while the write is in flight.
    pub policy: zuse_protocol::AttentionPolicy,
}

/// "Settled", or "Snoozed until …" in the user's local time.
pub fn attention_label(state: zuse_protocol::AttentionState, now: DateTime<Utc>) -> String {
    match state {
        zuse_protocol::AttentionState::Active => String::new(),
        zuse_protocol::AttentionState::Settled => "Settled".into(),
        zuse_protocol::AttentionState::Snoozed { until } => {
            let local = until.with_timezone(&chrono::Local);
            let today = now.with_timezone(&chrono::Local).date_naive();
            let when = if local.date_naive() == today {
                local.format("%-I:%M %p").to_string()
            } else if local.date_naive() == today.succ_opt().unwrap_or(today) {
                format!("tomorrow {}", local.format("%-I:%M %p"))
            } else {
                local.format("%a %b %-d, %-I:%M %p").to_string()
            };
            format!("Snoozed until {when}")
        }
    }
}

/// A conversation whose owner may be gone (see [`AppState::conversation_gone`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Conversation<'a> {
    /// A chat on a computer this app talks to, by id.
    Chat(&'a str),
    /// Every conversation on a cloud computer, by workspace.
    Cloud(&'a str),
}

/// A conversation that may run an Intern's thread (see
/// [`AppState::intern_thread_owner`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum ThreadConversation<'a> {
    /// A chat on a computer this app talks to.
    Chat(&'a str),
    /// A conversation on a cloud computer; `None` asks about the computer.
    Cloud {
        workspace: &'a str,
        session: Option<&'a str>,
    },
}

/// The Intern a thread works for, and the thread's id among its `workers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InternThreadOwner {
    pub intern_id: String,
    pub thread_id: String,
    /// What the thread is for, when the link names it.
    pub name: String,
}

/// [`AppState::intern_thread_owner`] over its sources.
pub(crate) fn intern_thread_owner_in(
    interns: &[zuse_protocol::interns::Intern],
    snapshots: &HashMap<String, zuse_protocol::interns::InternSnapshot>,
    conversation: ThreadConversation<'_>,
    row: Option<&serde_json::Value>,
) -> Option<InternThreadOwner> {
    match conversation {
        ThreadConversation::Chat(chat) => interns
            .iter()
            .find(|z| z.workers.iter().any(|w| w.chat_id == chat))
            .map(|z| InternThreadOwner {
                intern_id: z.id.clone(),
                thread_id: chat.to_owned(),
                name: String::new(),
            }),
        ThreadConversation::Cloud { workspace, session } => {
            if workspace.is_empty() {
                return None;
            }
            if let Some(link) = row
                .filter(|row| row["workspaceId"].as_str() == Some(workspace))
                .and_then(zuse_protocol::interns::thread_link)
            {
                return Some(InternThreadOwner {
                    intern_id: link.intern_id,
                    thread_id: link.worker_chat_id,
                    name: link.name,
                });
            }
            let mut found: Vec<_> = snapshots
                .values()
                .flat_map(|snapshot| {
                    snapshot
                        .threads
                        .iter()
                        .filter_map(move |(logical, thread)| {
                            (thread.workspace_id == workspace
                                && session.is_none_or(|s| s == thread.session_id))
                            .then(|| (snapshot.intern.id.clone(), logical.clone()))
                        })
                })
                .collect();
            // Snapshots live in a map: pick the same one every time.
            found.sort();
            found
                .into_iter()
                .next()
                .map(|(intern_id, thread_id)| InternThreadOwner {
                    intern_id,
                    thread_id,
                    name: String::new(),
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl EngineHandle {
        /// This test engine as the relayed one of cloud computer `target`.
        pub(crate) fn on_test_computer(self, target: CloudTarget) -> Self {
            struct Relayed(EngineHandle, CloudTarget);
            #[async_trait]
            impl EngineBackend for Relayed {
                fn client(&self) -> &RpcClient {
                    self.0.client()
                }
                fn cloud_target(&self) -> Option<CloudTarget> {
                    Some(self.1.clone())
                }
                fn mode(&self) -> EngineMode {
                    EngineMode::Remote {
                        url: "memory://test".into(),
                    }
                }
                async fn shutdown(&self) {}
            }
            Self {
                inner: Arc::new(Relayed(self.clone(), target)),
                ..self
            }
        }
    }

    /// An Intern's chat opens while its computer starts, on the Intern its
    /// launch describes, which has no home yet. What the computer lists once
    /// it is up replaces that one, so the threads it starts show.
    #[test]
    fn what_a_computer_lists_replaces_the_intern_its_launch_described() {
        let launched = zuse_protocol::interns::launch_placeholder(&serde_json::json!({
            "commandId": "intern-launch-captain", "internId": "captain",
            "action": {"type": "create", "config": {"name": "Captain", "purpose": "Ship it",
                "homeDeviceId": "", "workerDeviceId": "", "repositories": [],
                "coordinatorModel": {"harness": "codex", "model": "gpt-6.1-sol"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}}))
        .unwrap();
        let mut state = AppState::new();
        state.interns = vec![launched.clone()];
        let mut listed = launched.clone();
        listed.config.home_device_id = "cloud".into();
        listed.workers = serde_json::from_value(serde_json::json!([{"chatId": "thread",
            "deviceId": "cloud", "spaceId": "", "objective": "Look", "followups": 0}]))
        .unwrap();
        assert!(state.apply_device_interns("cloud", vec![listed.clone()]));
        let shown = state.coordinator_for_chat(&launched.coordinator_chat_id);
        assert_eq!(shown, Some(&listed));
        assert_eq!(state.interns.len(), 1);
    }

    /// An Intern's chat opens before its computer has made it: the computer's
    /// first lists, without it, don't close it. Once listed, a list without
    /// it means it is gone, as for any chat.
    #[test]
    fn a_chat_its_computer_has_not_made_yet_stays_open() {
        let chat = |id: &str| -> Chat {
            serde_json::from_value(serde_json::json!({"id": id, "deviceId": "cloud",
                "archived": false, "createdAt": "2026-12-01T00:00:00Z"}))
            .unwrap()
        };
        let mut state = AppState::new();
        state.initial_cloud_chat = Some("intern".into());
        state.selected_chat = Some("intern".into());
        state.apply_chats(vec![]);
        state.apply_chats(vec![chat("first")]);
        assert_eq!(state.selected_chat.as_deref(), Some("intern"));
        state.apply_chats(vec![chat("first"), chat("intern")]);
        state.initial_cloud_chat = None;
        state.apply_chats(vec![chat("first")]);
        assert_eq!(state.selected_chat, None);
    }

    /// Cloud Interns come from their own computers: one still starting shows
    /// from its launch, the published Intern replaces it, the computer's
    /// state is the Intern's computer status, and when the computer is gone
    /// the Intern is too.
    #[test]
    fn cloud_interns_follow_their_own_computers() {
        use zuse_protocol::interns::{ComputerStatus, InternSnapshot};
        let launch = serde_json::json!({"commandId": "intern-launch-captain", "internId": "captain",
            "action": {"type": "create", "config": {"name": "Captain", "purpose": "Ship it",
                "homeDeviceId": "", "workerDeviceId": "", "repositories": [],
                "coordinatorModel": {"harness": "codex", "model": "gpt-6.1-sol"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
        let listed = |state: &str| {
            serde_json::json!({"internComputers": [{"internId": "captain", "launch": launch,
                "workspace": {"workspaceId": "w1", "state": state, "desiredState": "ready",
                    "computerPurpose": "intern", "internId": "captain"}}]})
        };
        let mut state = AppState::new();
        state.apply_cloud_intern_computers(&listed("provisioning"), HashMap::new());
        assert_eq!(state.interns.len(), 1);
        assert_eq!(state.interns[0].config.name, "Captain");
        assert_eq!(
            state.cloud_intern_computer_status("captain"),
            Some(ComputerStatus::Starting)
        );
        let mut published = state.interns[0].clone();
        published.revision = 3;
        published.coordinator_chat_id = "intern-coordinator".into();
        let snapshot: InternSnapshot = serde_json::from_value(
            serde_json::json!({"intern": published, "files": [], "events": []}),
        )
        .unwrap();
        state.apply_cloud_intern_computers(
            &listed("paused"),
            HashMap::from([("w1".to_owned(), vec![snapshot])]),
        );
        assert_eq!(state.interns.len(), 1);
        assert_eq!(state.interns[0].coordinator_chat_id, "intern-coordinator");
        assert_eq!(
            state.cloud_intern_computer_status("captain"),
            Some(ComputerStatus::Asleep)
        );
        assert_eq!(state.cloud_intern_workspaces["captain"], "w1");
        // A server from before shared team Interns sends no `owned`.
        assert!(state.owns_intern("captain") && state.owns_intern("local-intern"));
        let mut teammate = listed("paused");
        teammate["internComputers"][0]["owned"] = serde_json::json!(false);
        state.apply_cloud_intern_computers(&teammate, HashMap::new());
        assert!(!state.owns_intern("captain"));
        assert_eq!(
            state.cloud_intern_computers["captain"]["sharing"]["canManage"],
            false
        );
        state.apply_cloud_intern_computers(
            &serde_json::json!({"internComputers": []}),
            HashMap::new(),
        );
        assert!(state.interns.is_empty() && state.cloud_intern_workspaces.is_empty());
    }

    /// The list keeps its order whoever reports: a change to a local Intern
    /// sorted all of them by name until the cloud ones were read again
    /// (2026-12-24), so a click could open another Intern.
    #[test]
    fn no_intern_moves_when_one_of_them_changes() {
        use zuse_protocol::interns::{Intern, InternSnapshot};
        let intern = |id: &str, name: &str, home: &str| -> Intern {
            serde_json::from_value(serde_json::json!({"id": id, "revision": 1,
                "config": {"name": name, "purpose": "", "homeDeviceId": home,
                    "workerDeviceId": home, "repositories": [],
                    "coordinatorModel": {"harness": "codex", "model": null},
                    "maxConcurrentWorkers": 4, "maxFollowups": 3},
                "status": "active", "coordinatorChatId": format!("zapper-{id}-0"),
                "previousCoordinatorChats": [], "workers": [], "decisions": []}))
            .unwrap()
        };
        // As the server lists them: the oldest computer first.
        let cloud = [("seo", "seo agent"), ("open", "zz open"), ("ask", "zz ask")];
        let computers: Vec<_> = (1..)
            .zip(cloud)
            .map(|(at, (id, _))| {
                serde_json::json!({"internId": id, "launch": null,
                    "workspace": {"workspaceId": format!("w-{id}"), "createdAt": at,
                        "state": "ready", "desiredState": "ready",
                        "computerPurpose": "intern", "internId": id}})
            })
            .collect();
        let listed = serde_json::json!({ "internComputers": computers });
        let published = || {
            let snapshot = |id: &str, name: &str| -> InternSnapshot {
                serde_json::from_value(serde_json::json!({
                    "intern": intern(id, name, ""), "files": [], "events": []}))
                .unwrap()
            };
            HashMap::from(cloud.map(|(id, name)| (format!("w-{id}"), vec![snapshot(id, name)])))
        };
        let mut local = vec![intern("b", "zz loc", "mac"), intern("a", "zz two", "mac")];
        let order = |state: &AppState| -> Vec<String> {
            let name = |z: &Intern| z.config.name.clone();
            state.interns.iter().map(name).collect()
        };
        let expected = ["zz loc", "zz two", "seo agent", "zz open", "zz ask"];

        // Whichever is read first.
        for cloud_first in [false, true] {
            let mut state = AppState::new();
            if cloud_first {
                state.apply_cloud_intern_computers(&listed, published());
            }
            state.apply_device_interns("mac", local.clone());
            state.apply_cloud_intern_computers(&listed, published());
            assert_eq!(order(&state), expected, "{cloud_first}");
            // A turn ends on the local one, then the cloud is read again.
            local[0].activity_revision += 1;
            assert!(state.apply_device_interns("mac", local.clone()));
            assert_eq!(order(&state), expected, "{cloud_first}");
            state.apply_cloud_intern_computers(&listed, published());
            assert_eq!(order(&state), expected, "{cloud_first}");
        }
    }

    /// A cloud conversation carries the Intern it belongs to, so the Intern
    /// surface reads it like a local Intern chat: the coordinator on the
    /// Intern's computer, a thread on the computer executing it (by that
    /// computer's session), and nothing for any other conversation.
    #[test]
    fn cloud_conversations_carry_their_intern() {
        use zuse_protocol::interns::InternSnapshot;
        let launch = serde_json::json!({"commandId": "intern-launch-captain", "internId": "captain",
            "action": {"type": "create", "config": {"name": "Captain", "purpose": "",
                "homeDeviceId": "", "workerDeviceId": "", "repositories": [],
                "coordinatorModel": {"harness": "codex", "model": "gpt-6.1-sol"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
        let listed = serde_json::json!({"internComputers": [{"internId": "captain", "launch": launch,
            "workspace": {"workspaceId": "w1", "state": "ready", "desiredState": "ready",
                "computerPurpose": "intern", "internId": "captain"}}]});
        let mut state = AppState::new();
        state.apply_cloud_intern_computers(&listed, HashMap::new());
        let coordinator = state.interns[0].coordinator_chat_id.clone();
        assert_eq!(
            state
                .cloud_intern_for_session("w1", &coordinator, None)
                .map(|z| z.id),
            Some("captain".into())
        );
        // The same session id on another computer is someone else's chat.
        assert!(
            state
                .cloud_intern_for_session("w2", &coordinator, None)
                .is_none()
        );
        assert!(
            state
                .cloud_intern_for_session("w1", "plain-chat", None)
                .is_none()
        );

        let mut published = state.interns[0].clone();
        published.revision = 2;
        published.workers = vec![
            serde_json::from_value(serde_json::json!({"chatId": "intern-worker-1",
                "deviceId": "", "spaceId": "", "objective": "Fix it", "followups": 0}))
            .unwrap(),
        ];
        let snapshot: InternSnapshot = serde_json::from_value(serde_json::json!({
            "intern": published, "files": [], "events": [],
            "threads": {"intern-worker-1": {"workspaceId": "w9", "sessionId": "s-actual"}}}))
        .unwrap();
        state.apply_cloud_intern_computers(
            &listed,
            HashMap::from([("w1".to_owned(), vec![snapshot])]),
        );
        let thread = state
            .cloud_intern_for_session("w9", "s-actual", None)
            .unwrap();
        assert_eq!(thread.id, "captain");
        assert_eq!(thread.workers[0].chat_id, "s-actual");
        // The server's stamp names a thread before any snapshot maps it,
        // and only for the computer whose row carries it.
        let row = serde_json::json!({"workspaceId": "w7", "computerPurpose": "intern-thread",
            "internThread": {"internId": "captain", "coordinatorChatId": coordinator,
                "workerChatId": "intern-worker-2", "name": "Audit"}});
        let stamped = state
            .cloud_intern_for_session("w7", "s-7", Some(&row))
            .unwrap();
        assert!(
            stamped
                .workers
                .iter()
                .any(|w| w.chat_id == "s-7" && w.objective == "Audit")
        );
        assert!(
            state
                .cloud_intern_for_session("w8", "s-7", Some(&row))
                .is_none()
        );
        let computer = |workspace| ThreadConversation::Cloud {
            workspace,
            session: None,
        };
        assert_eq!(
            state
                .intern_thread_owner(computer("w9"), None)
                .map(|o| (o.intern_id, o.thread_id)),
            Some(("captain".into(), "intern-worker-1".into()))
        );
        assert!(
            state
                .intern_thread_owner(
                    computer("w3"),
                    Some(&serde_json::json!({"workspaceId": "w3"}))
                )
                .is_none()
        );
        assert_eq!(
            state
                .intern_thread_owner(ThreadConversation::Chat("intern-worker-1"), None)
                .map(|o| o.intern_id),
            Some("captain".into())
        );

        let mut carried = AppState::new();
        carried.selected_chat = Some(coordinator.clone());
        let carry = |found: Option<zuse_protocol::interns::Intern>| found.into_iter().collect();
        assert!(carried.apply_interns(carry(state.cloud_intern_for_session(
            "w1",
            &coordinator,
            None
        ))));
        assert!(carried.selected_chat_is_intern_coordinator());
        assert!(!carried.apply_interns(carry(state.cloud_intern_for_session(
            "w1",
            &coordinator,
            None
        ))));
        assert!(carried.apply_interns(Vec::new()));
        assert!(!carried.selected_chat_is_intern_coordinator());
    }

    #[test]
    fn experiments_follow_the_signed_in_user_not_the_workspace() {
        let mut state = AppState::new();
        assert_eq!(state.experiment_scope(), None);
        state.local_device_id = Some("local".into());
        state.apply_auth(AuthState::SignedOut);
        assert_eq!(state.experiment_scope().as_deref(), Some("device:local"));
        for id in ["alice", "bob"] {
            state.apply_auth(AuthState::NeedsOrganization {
                user: zuse_protocol::UserProfile {
                    id: id.into(),
                    email: String::new(),
                    name: None,
                },
            });
            assert_eq!(state.experiment_scope(), Some(format!("user:{id}")));
        }
        assert!(state.is_intern_chat("intern-worker-test"));
        assert!(!state.is_intern_chat("ordinary-chat"));
    }

    /// A computer that never answers ends as unreachable (offline, with
    /// Retry), the same as one the network refused.
    #[test]
    fn a_remote_connect_that_times_out_counts_as_unreachable() {
        let timed_out =
            anyhow::Error::new(RpcError::Transport("The computer didn't answer".into()));
        assert!(unreachable_error(&timed_out));
        assert!(REMOTE_CONNECT_DEADLINE <= std::time::Duration::from_secs(30));
    }

    pub(super) fn boot_config(target: Option<RemoteTarget>) -> EngineBootConfig {
        EngineBootConfig {
            target,
            data_dir: std::env::temp_dir(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        }
    }

    fn cloud_boot_config() -> EngineBootConfig {
        struct Silent;
        #[async_trait]
        impl RpcService for Silent {
            async fn handle(
                &self,
                method: &str,
                _: serde_json::Value,
            ) -> Result<RpcReply, RpcError> {
                Err(RpcError::UnknownMethod(method.into()))
            }
        }
        boot_config(Some(RemoteTarget::Cloud(CloudTarget {
            controller: crate::state::Controller::from_test_client(memory_client(Arc::new(Silent))),
            subject: "owner".into(),
            organization: None,
            workspace: "workspace".into(),
            initial_session: "intern-seo-0".into(),
        })))
    }

    /// 0.28.0: a new cloud Intern's computer failed its first connection
    /// ("engine bootstrap failed connection closed remote=false") and its
    /// chat showed nothing at all, with the model picker loading forever:
    /// a cloud computer was not "another computer", so its failure was
    /// neither offline nor retried. Every other computer, cloud included,
    /// is one now; only a cloud computer has no connect deadline of its own
    /// (its controller says ready or why not, and a new one takes a while).
    #[tokio::test]
    async fn a_cloud_computer_is_another_computer_with_no_deadline_of_its_own() {
        assert_eq!(BootTarget::of(&boot_config(None)), BootTarget::ThisComputer);
        assert!(!BootTarget::ThisComputer.another_computer());
        assert_eq!(BootTarget::ThisComputer.deadline(), None);
        let cloud = BootTarget::of(&cloud_boot_config());
        assert_eq!(cloud, BootTarget::Cloud);
        assert!(cloud.another_computer());
        assert_eq!(cloud.deadline(), None);
        assert!(BootTarget::Other.another_computer());
        assert_eq!(BootTarget::Other.deadline(), Some(REMOTE_CONNECT_DEADLINE));
    }

    /// 0.28.6: a cloud computer's first connection failed with "Computer
    /// identity unavailable" while the computer was up, read as a refusal,
    /// and the user's message was held as "Sends when this computer is
    /// back". For a cloud computer only a refusal waits for the user.
    #[test]
    fn only_a_refusal_keeps_a_cloud_computer_from_retrying_on_its_own() {
        let identity = anyhow::Error::new(RpcError::Failed("Computer identity unavailable".into()));
        assert!(boot_unreachable(BootTarget::Cloud, &identity));
        let refused = anyhow::Error::new(cloud_connection::CloudRefusal(
            zuse_engine::cloud::environment::DELETED_MESSAGE.into(),
        ));
        assert!(!boot_unreachable(BootTarget::Cloud, &refused));
        assert_eq!(
            format!("{refused:#}"),
            zuse_engine::cloud::environment::DELETED_MESSAGE
        );
        // Paired and account computers keep their rule.
        assert!(!boot_unreachable(BootTarget::Other, &identity));
        assert!(boot_unreachable(
            BootTarget::Other,
            &anyhow::Error::new(RpcError::Closed)
        ));
    }

    /// The invariant behind the empty Intern: a computer that failed to
    /// open on the network ends offline, with Retry, and retries on its
    /// own. A refusal or a sleeping computer waits for the user instead.
    #[tokio::test]
    async fn a_failed_start_of_another_computer_is_offline_and_retries_on_its_own() {
        let failed = |message: &str, unreachable: bool| {
            let mut state = AppState::new();
            let config = cloud_boot_config();
            state.boot_attempt.remote = Some(config.clone());
            state.boot_attempt.cloud = Some(config);
            state.boot_attempt.unreachable = unreachable;
            state.connection = ConnectionStatus::Failed(message.into());
            state
        };

        let lost = failed("connection closed", true);
        assert!(lost.computer_offline(), "never an empty chat with no state");
        assert_eq!(
            crate::computers::Health::of(&lost),
            crate::computers::Health::Offline
        );
        assert_eq!(lost.computer_refusal(), None, "offline, not refused");
        assert!(lost.boot_retries_on_its_own());
        assert!(!lost.remote_computer_connecting());

        let refused = failed(
            "Select this cloud workspace from its original account.",
            false,
        );
        assert!(refused.computer_offline());
        assert!(refused.computer_refusal().is_some(), "says why, with Retry");
        assert!(!refused.boot_retries_on_its_own());

        let asleep = failed(zuse_engine::cloud::environment::PAUSED_MESSAGE, true);
        assert!(asleep.computer_asleep());
        assert!(
            !asleep.boot_retries_on_its_own(),
            "a sleeping computer waits for Wake"
        );

        // This computer's own engine is not retried here.
        let mut local = AppState::new();
        local.boot_attempt.unreachable = true;
        local.connection = ConnectionStatus::Failed("connection closed".into());
        assert!(!local.boot_retries_on_its_own());
    }

    /// Prod 0.28.2/0.28.3 (2026-12-18): right after "GTM" was created on
    /// Cloud, its chat read "GTM is offline" with Retry for ~30 s, then its
    /// hello arrived. A cloud computer coming up (new, or woken) is
    /// starting, never offline, as a local Intern starts: through its first
    /// connection opening, a first connection that failed on the network
    /// (still retried on its own), and one the gateway ended as its runtime
    /// joined. It reads offline once a connection to it lasted, past the
    /// starting limit, and never while asleep or refused. (ZAP-26)
    #[tokio::test]
    async fn a_cloud_computer_coming_up_is_starting_and_offline_only_once_it_was_up() {
        use crate::computers::Health;
        let Some(RemoteTarget::Cloud(target)) = cloud_boot_config().target else {
            unreachable!()
        };
        let opened = || {
            let mut state = AppState::new();
            state.open_test_cloud_computer(target.clone());
            state
        };

        // Its first connection is opening.
        let state = opened();
        assert!(state.computer_starting());
        assert_eq!(Health::of(&state), Health::Starting);

        // Its first connection failed on the network: still starting, and
        // still retried on its own.
        let mut state = opened();
        state.boot_attempt.unreachable = true;
        state.connection = ConnectionStatus::Failed("Computer identity timed out".into());
        assert!(state.computer_starting(), "starting, not offline");
        assert_eq!(Health::of(&state), Health::Starting);
        assert_eq!(state.computer_refusal(), None);
        assert!(state.boot_retries_on_its_own(), "it keeps trying");

        // Connected, then the gateway ended that first connection as the
        // runtime joined: still starting.
        let now = std::time::Instant::now();
        let mut state = opened();
        state.boot_attempt.startup.connected(now);
        state.connection = ConnectionStatus::Ready;
        assert!(!state.computer_starting(), "connected");
        state
            .boot_attempt
            .startup
            .lost(now + std::time::Duration::from_secs(3));
        state.remote_reconnecting = true;
        // (Its engine stays attached and reconnecting: unreachable.)
        state.boot_attempt.unreachable = true;
        state.connection = ConnectionStatus::Failed("Reconnecting…".into());
        assert!(state.computer_starting());
        assert_eq!(Health::of(&state), Health::Starting);

        // A connection that lasted means it was up: a drop now is offline.
        state.boot_attempt.startup.connected(now);
        state.boot_attempt.startup.lost(now + UP_AFTER);
        assert!(!state.computer_starting());
        assert_eq!(Health::of(&state), Health::Offline);

        // One that never came up reads offline after the starting limit.
        let mut startup = Startup::default();
        startup.begin(now, false);
        assert!(startup.starting(now + STARTING_LIMIT - std::time::Duration::from_secs(1)));
        assert!(!startup.starting(now + STARTING_LIMIT));
        // Opening it again never restarts the clock; a wake does.
        startup.begin(now + STARTING_LIMIT, false);
        assert!(!startup.starting(now + STARTING_LIMIT));
        startup.begin(now + STARTING_LIMIT, true);
        assert!(startup.starting(now + STARTING_LIMIT));

        // Asleep, or refused: never starting.
        let mut asleep = opened();
        asleep.connection =
            ConnectionStatus::Failed(zuse_engine::cloud::environment::PAUSED_MESSAGE.into());
        assert!(!asleep.computer_starting());
        assert_eq!(Health::of(&asleep), Health::Asleep);
        let mut refused = opened();
        refused.connection = ConnectionStatus::Failed(
            "Select this cloud workspace from its original account.".into(),
        );
        assert!(!refused.computer_starting());
        assert!(matches!(Health::of(&refused), Health::Blocked(_)));

        // Another computer (paired, account) is never "starting".
        let mut paired = AppState::new();
        paired.boot_attempt.remote = Some(boot_config(None));
        paired.boot_attempt.unreachable = true;
        paired.connection = ConnectionStatus::Failed("connection closed".into());
        assert!(!paired.computer_starting());
        assert_eq!(Health::of(&paired), Health::Offline);
    }

    /// A new Intern's coordinator is an open conversation before any chat
    /// row exists for it, wherever it runs; any other chat needs its row,
    /// and nothing selected is the canvas. (ZAP-30)
    #[test]
    fn a_new_interns_coordinator_is_an_open_conversation() {
        let launch = serde_json::json!({"internId": "seo", "commandId": "intern-launch-seo",
            "action": {"type": "create", "config": {"name": "seo agent", "purpose": "",
                "homeDeviceId": "", "workerDeviceId": "", "repositories": [],
                "coordinatorModel": {"harness": "claude-code", "model": "claude-sonnet-5"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
        let intern = zuse_protocol::interns::launch_placeholder(&launch).unwrap();
        let mut state = AppState::new();
        assert!(!state.selected_conversation_exists(), "the canvas");
        state.selected_chat = Some(intern.coordinator_chat_id.clone());
        assert!(!state.selected_conversation_exists(), "no Intern, no row");
        state.interns = vec![intern];
        assert!(state.selected_chat_row().is_none());
        assert!(state.selected_conversation_exists(), "its Intern exists");
        state.selected_chat = Some("chat".into());
        assert!(!state.selected_conversation_exists(), "an unlisted chat");
    }

    /// A new cloud Intern on a computer still starting (or enrolling: its
    /// first connection the gateway ended as its runtime joined) shows what
    /// a local Intern shows: the plain thinking line, never a starting word
    /// or banner, never offline or refused.
    #[tokio::test]
    async fn a_new_intern_on_a_starting_computer_reads_as_thinking() {
        use crate::turn_activity::{Line, TurnActivity};
        let Some(RemoteTarget::Cloud(target)) = cloud_boot_config().target else {
            unreachable!()
        };
        let launch = serde_json::json!({"internId": "gtm", "commandId": "intern-launch-gtm",
            "action": {"type": "create", "config": {"name": "gtm engineer", "purpose": "",
                "homeDeviceId": "cloud-device", "workerDeviceId": "cloud-device",
                "repositories": [],
                "coordinatorModel": {"harness": "claude-code", "model": "claude-sonnet-5"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}});
        let intern = zuse_protocol::interns::launch_placeholder(&launch).unwrap();
        let chat = intern.coordinator_chat_id.clone();
        let opened = || {
            let mut state = AppState::new();
            state.open_test_cloud_computer(target.clone());
            state.interns = vec![intern.clone()];
            state.selected_chat = Some(chat.clone());
            state
        };
        let thinking = Line::Working {
            since: None,
            notice: None,
        };
        let mut local = AppState::new();
        local.interns = vec![intern.clone()];
        local.selected_chat = Some(chat.clone());
        let local_line = TurnActivity::local(&local, &chat, Utc::now()).line;
        assert_eq!(local_line, thinking);

        // Starting: its first connection is opening.
        let starting = opened();
        assert!(starting.computer_starting());
        assert_eq!(starting.computer_refusal(), None);
        assert_eq!(
            TurnActivity::local(&starting, &chat, Utc::now()).line,
            local_line
        );

        // Enrolling: the gateway ended its first connection as the runtime
        // joined.
        let mut enrolling = opened();
        enrolling.remote_reconnecting = true;
        enrolling.boot_attempt.unreachable = true;
        enrolling.connection = ConnectionStatus::Failed("Reconnecting…".into());
        assert!(enrolling.computer_starting());
        assert_eq!(enrolling.computer_refusal(), None);
        assert_eq!(
            TurnActivity::local(&enrolling, &chat, Utc::now()).line,
            local_line
        );
    }

    /// Retries after a failed start back off and never stop.
    #[test]
    fn retries_after_a_failed_start_back_off_to_a_minute() {
        let delays: Vec<_> = (1..=12).map(boot_retry_delay).collect();
        assert_eq!(delays[0], std::time::Duration::from_secs(2));
        assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(*delays.last().unwrap(), std::time::Duration::from_secs(60));
        assert_eq!(
            boot_retry_delay(u32::MAX),
            std::time::Duration::from_secs(60)
        );
    }
    use chrono::TimeDelta;
    use gpui::AppContext;

    // `SessionStatus` is only needed to build the fixtures below — the module
    // itself derives everything through `zuse_protocol::view`.
    use zuse_protocol::UserProfile;

    /// A localhost port that was just free (bind :0, read, drop).
    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn ready_engine_answers_cloud_calls_with_the_signed_in_account() {
        struct Assembled;
        #[async_trait]
        impl RpcService for Assembled {
            async fn handle(
                &self,
                method: &str,
                _params: serde_json::Value,
            ) -> Result<RpcReply, RpcError> {
                RpcReply::value(&serde_json::json!({ "assembled": method }))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let auth = zuse_engine::auth::Auth::new(zuse_engine::auth::AuthConfig::new(
            "http://127.0.0.1:1",
            dir.path().to_path_buf(),
        ));
        let (state_tx, state_rx) = tokio::sync::watch::channel(DeferredEngineState::Waiting);
        let service = Arc::new(tokio::sync::OnceCell::new());
        let deferred = DeferredEngineRpc {
            auth: AuthRpc::new(auth),
            engine_info: EngineInfo {
                profile_id: None,
                device_id: "owner-device".into(),
                device_name: None,
                workspace_scope: WorkspaceScope::Local,
                cursor_sdk_version: None,
                capabilities: zuse_protocol::capabilities::current(),
            },
            state: state_rx,
            service: service.clone(),
        };
        let early = deferred
            .handle(methods::CLOUD_PROJECTS, serde_json::json!({}))
            .await;
        assert!(
            early.is_err(),
            "before assembly only the workspace session answers"
        );

        let _ = service.set(Arc::new(Assembled) as Arc<dyn RpcService>);
        state_tx.send_replace(DeferredEngineState::Ready);
        let RpcReply::Value(value) = deferred
            .handle(methods::CLOUD_PROJECTS, serde_json::json!({}))
            .await
            .unwrap()
        else {
            panic!("expected a value");
        };
        assert_eq!(value["assembled"], methods::CLOUD_PROJECTS);
    }

    #[tokio::test]
    async fn concurrent_bootstraps_elect_one_embedded_engine() {
        // Two viewports of one app booting at once (the Local-switch restart
        // path): both used to probe a closed port, both embedded, and one lost
        // the data-dir lock. The bootstrap gate must elect exactly one owner
        // and turn the other into a plain remote attach.
        let dir = tempfile::tempdir().unwrap();
        let port = free_port().await;
        let config = EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None, // offline
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        };
        let (a, b) = tokio::join!(
            EngineHandle::bootstrap(config.clone()),
            EngineHandle::bootstrap(config.clone()),
        );
        let a = a.expect("first viewport boots");
        let b = b.expect("second viewport boots");

        let owner = embedded_owners()
            .lock()
            .unwrap()
            .get(&port)
            .cloned()
            .expect("one viewport owns the embedded engine");
        let embeds = |handle: &EngineHandle| {
            std::ptr::addr_eq(Arc::as_ptr(&handle.inner), Arc::as_ptr(&owner))
        };
        assert_eq!(
            [&a, &b].into_iter().filter(|handle| embeds(handle)).count(),
            1,
            "exactly one viewport embeds"
        );
        drop(owner);
        // The other attaches over IPC. Its engine still lives in this
        // process, so it reports in-process and an app quit (not a remote
        // stop) is what restarts it.
        assert_eq!(
            [a.mode(), b.mode()],
            [EngineMode::InProcess, EngineMode::InProcess]
        );

        for handle in [&a, &b] {
            let mut deferred = handle.deferred_state().expect("lifecycle tracked");
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                wait_for_deferred_engine(&mut deferred),
            )
            .await
            .expect("readiness resolves")
            .expect("both viewports reach Ready");
        }

        b.shutdown().await;
        a.shutdown().await;
    }

    #[tokio::test]
    async fn production_bootstrap_opens_local_data_without_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let handle = EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: free_port().await,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: Some("client_test".into()),
            default_harness: HarnessId::Mock,
        })
        .await
        .unwrap();

        assert_eq!(handle.engine_info().workspace_scope, WorkspaceScope::Local);
        let info: EngineInfo = handle
            .client()
            .call_as(methods::ENGINE_INFO, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(info, *handle.engine_info());

        let mut auth = handle
            .client()
            .subscribe(methods::AUTH_STATUS, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(
            parse_auth_state(&auth.recv().await.unwrap()),
            Some(AuthState::SignedOut)
        );
        let harnesses = handle
            .client()
            .call(methods::LIST_HARNESSES, serde_json::json!({}))
            .await
            .expect("local data RPC is immediately available");
        assert!(harnesses.as_array().is_some_and(|items| !items.is_empty()));
        assert!(
            !dir.path().join("orgs/dev-org/dev-user").exists(),
            "production boot must not create dev-user data"
        );
        assert!(dir.path().join("workspaces/local/local").is_dir());
        handle.shutdown().await;
    }

    fn chat(id: &str, created_min: i64, last_msg_min: Option<i64>) -> Chat {
        let base = DateTime::parse_from_rfc3339("2026-07-19T12:00:00Z")
            .unwrap()
            .to_utc();
        Chat {
            id: id.into(),
            device_id: "dev".into(),
            title: None,
            archived: false,
            cwd: None,
            branch: None,
            checkout_id: None,
            source_context: None,
            config: None,
            last_message_preview: None,
            last_message_at: last_msg_min.map(|m| base + TimeDelta::minutes(m)),
            created_at: base + TimeDelta::minutes(created_min),
            harness_session_id: None,
            harness_session_cwd: None,
            parent_chat_id: None,
            thread_id: None,
            space_id: None,
            last_seen_at: None,
            room_gen: None,
        }
    }

    fn space(id: &str, device_id: &str, path: &str, created_min: i64) -> Space {
        let base = DateTime::parse_from_rfc3339("2026-07-19T12:00:00Z")
            .unwrap()
            .to_utc();
        Space {
            id: id.into(),
            device_id: device_id.into(),
            path: path.into(),
            name: None,
            git_detected: false,
            git_checked_at: None,
            checkout_id: None,
            repository_id: None,
            remote_repository: None,
            created_at: base + TimeDelta::minutes(created_min),
        }
    }

    /// ZAP-48. The bridge between a completed turn and its reply has a
    /// deadline, and only a completed turn opens it: Stop or a failure
    /// (which never stamp `last_completed_turn_at`) shows no line.
    #[test]
    fn a_completed_turn_bridges_its_reply_only_until_the_deadline() {
        let now = Utc::now();
        let mut state = AppState::new();
        state.selected_chat = Some("c".into());
        state.transcript = vec![user_entry("asked")];
        let session = |completed: Option<DateTime<Utc>>| zuse_protocol::Session {
            last_completed_turn_automatic: false,
            last_completed_turn_at: completed,
            last_urgent_at: None,
            last_completed_turn: completed.map(|_| "turn".into()),
            running_subagents: 0,
            awaiting_input: None,
            background_tasks: Vec::new(),
            notice: None,
            prompt_suggestion: None,
            chat_id: "c".into(),
            device_id: "dev".into(),
            status: zuse_protocol::SessionStatus::Idle,
            started_at: None,
            updated_at: now,
        };
        state.sessions = vec![session(Some(now))];
        assert!(state.reply_landing("c", now));
        assert!(!state.reply_landing("other", now));
        assert!(
            !state.reply_landing("c", now + TimeDelta::milliseconds(REPLY_LANDING_MS)),
            "never past its deadline"
        );
        assert_eq!(
            state.next_clock_transition(now),
            Some(now + TimeDelta::milliseconds(REPLY_LANDING_MS)),
            "the line goes at its deadline without a frame"
        );
        state.sessions = vec![session(None)];
        assert!(!state.reply_landing("c", now), "Stop or a failure");
        state.sessions = vec![session(Some(now))];
        let mut answer = user_entry("answer");
        answer.role = zuse_doc::MessageRole::Assistant;
        answer.parts = vec![zuse_model::MessagePart::Text {
            id: "t".into(),
            text: "Here it is.".into(),
        }];
        state.transcript.push(answer);
        assert!(!state.reply_landing("c", now), "drawn");
    }

    /// Release gate flow 25: an answered turn, then a message stopped before
    /// the agent said anything. The line goes when the stop arrives; the
    /// answer before it says nothing about the newer message.
    #[test]
    fn a_stopped_message_is_not_the_turn_completed_before_it() {
        let now = Utc::now();
        let mut state = AppState::new();
        state.selected_chat = Some("c".into());
        let mut answer = user_entry("answer");
        answer.role = zuse_doc::MessageRole::Assistant;
        answer.status = Some(zuse_doc::MessageStatus::Complete);
        answer.parts = vec![zuse_model::MessagePart::Text {
            id: "t0".into(),
            text: "Here it is.".into(),
        }];
        state.transcript = vec![user_entry("asked"), answer, user_entry("stopped")];
        let session = |completed: &str| zuse_protocol::Session {
            last_completed_turn_automatic: false,
            last_completed_turn_at: Some(now),
            last_urgent_at: None,
            last_completed_turn: Some(completed.into()),
            running_subagents: 0,
            awaiting_input: None,
            background_tasks: Vec::new(),
            notice: None,
            prompt_suggestion: None,
            chat_id: "c".into(),
            device_id: "dev".into(),
            status: zuse_protocol::SessionStatus::Idle,
            started_at: None,
            updated_at: now,
        };
        state.sessions = vec![session("answer")];
        assert!(!state.reply_landing("c", now), "stopped");
        // The newer message's own turn completed and its reply is still on
        // its way: no gap (ZAP-48), also once an empty start of it is here.
        state.sessions = vec![session("reply")];
        assert!(state.reply_landing("c", now), "on its way");
        let mut reply = user_entry("reply");
        reply.role = zuse_doc::MessageRole::Assistant;
        reply.status = Some(zuse_doc::MessageStatus::Streaming);
        state.transcript.push(reply);
        assert!(state.reply_landing("c", now), "only its start is here");
        state.transcript[3].status = Some(zuse_doc::MessageStatus::Complete);
        assert!(!state.reply_landing("c", now), "all of it is here");
    }

    /// A GitHub note kept for the next turn runs nothing, so the chat shows no
    /// working line or Stop under it; a person's message still does.
    #[test]
    fn a_github_note_is_not_a_message_waiting_for_its_reply() {
        let now = Utc::now();
        let mut state = AppState::new();
        state.selected_chat = Some("c".into());
        let mut entry = user_entry("asked");
        entry.created_at = now.timestamp_millis();
        state.transcript = vec![entry];
        assert!(state.reply_awaited("c", now));
        state.transcript[0]
            .parts
            .push(zuse_model::MessagePart::MessageSource {
                id: "source".into(),
                source: zuse_protocol::slack::MessageSource::GitHub {
                    text: "ada merged it.".into(),
                    repository: "o/r".into(),
                    number: 7,
                    url: "https://github.com/o/r/pull/7".into(),
                    event: zuse_protocol::pull_request_links::PullRequestEventKind::Merged,
                    author: Some("ada".into()),
                },
            });
        assert!(!state.reply_awaited("c", now));
    }

    fn user_entry(id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            id: id.into(),
            role: zuse_doc::MessageRole::User,
            parts: Vec::new(),
            created_at: 0,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }
    }

    #[gpui::test]
    fn sidebar_computer_only_runs_detail_watches_in_front(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, _requests) = tokio::sync::mpsc::channel::<String>(64);
        let (_replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
        let engine = EngineHandle::from_test_client(RpcClient::new(out, inbound));
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.sidebar_only = true;
            state.engine = Some(engine.clone());
            state.rebuild_connection_watches(engine.clone(), cx);
            assert!(!state.watch_tasks.is_empty());
            assert!(state.detail_tasks.is_empty());
            assert!(state.diff_stat_tasks.is_empty());
            state.set_sidebar_only(false, cx);
            assert!(!state.detail_tasks.is_empty());
            assert!(!state.diff_stat_tasks.is_empty());
            state.computer_label = Some("Server".into());
            state.watch_subagent_doc("sub".into(), cx);
            assert!(state.sub_watch_tasks["sub"].is_some());
            state.set_sidebar_only(true, cx);
            assert!(state.detail_tasks.is_empty());
            assert!(state.sub_watch_tasks["sub"].is_none());
            assert!(state.project_creation_watches.values().all(Option::is_none));
            // Neither a late list delta nor a new lease should promote it.
            state.reconcile_change_request_watches(cx);
            assert!(state.diff_stat_tasks.is_empty());
            state.rebuild_connection_watches(engine, cx);
            assert!(state.detail_tasks.is_empty());
            assert!(state.diff_stat_tasks.is_empty());
            state.set_sidebar_only(false, cx);
            assert!(state.sub_watch_tasks["sub"].is_some());
            assert!(state.deferred_git.is_some());
            state.reconcile_change_request_watches(cx);
            assert!(state.diff_stat_tasks.is_empty());
            state.set_sidebar_only(true, cx);
            assert!(state.deferred_git.is_none());
        });
    }

    #[gpui::test]
    fn pending_send_watch_receives_delivery_after_navigation(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel::<String>(16);
        let (replies, inbound) = tokio::sync::mpsc::channel::<String>(16);
        let state = cx.new(|_| AppState::new());
        let started = Utc::now();
        state.update(cx, |state, cx| {
            state.engine = Some(EngineHandle::from_test_client(RpcClient::new(out, inbound)));
            state.selected_chat = Some("sent-chat".into());
            state.begin_pending_send("sent-chat", "sent-message", started);
            state.watch_pending_send("sent-chat", cx);
            // Navigate before the host adopts the command.
            state.select_chat(None, cx);
        });
        cx.run_until_parked();
        let mut receipt = None;
        while let Ok(request) = requests.try_recv() {
            let request: zuse_rpc::ClientFrame = serde_json::from_str(&request).unwrap();
            if request.method.as_deref() == Some(methods::WATCH_DOC_MESSAGES) {
                assert_eq!(request.params["chatId"], "sent-chat");
                receipt = Some(request.id);
            }
        }
        let id = receipt.expect("navigation must preserve the delivery watch");
        let frame = TranscriptFrame::reset(&[user_entry("sent-message")]);
        replies
            .try_send(serde_json::json!({"id": id, "item": frame}).to_string())
            .unwrap();
        runtime.block_on(async {
            tokio::task::yield_now().await;
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            let later = started + TimeDelta::milliseconds(UNDELIVERED_GRACE_MS + 1);
            assert!(!state.send_undelivered("sent-chat", later));
            assert!(!state.pending_sends.contains_key("sent-chat"));
            assert!(state.pending_send_tasks.is_empty());
            assert!(state.transcript.is_empty());
        });
    }

    #[test]
    fn pending_send_receipt_requires_exact_user_message_and_preserves_newer_send() {
        let mut state = AppState::new();
        state.begin_pending_send("chat", "old", Utc::now());
        state.begin_pending_send("chat", "new", Utc::now());
        assert!(
            !state.ack_pending_send_frame("chat", &TranscriptFrame::reset(&[user_entry("old")]),)
        );
        let mut assistant = user_entry("new");
        assistant.role = zuse_doc::MessageRole::Assistant;
        assert!(!state.ack_pending_send_frame("chat", &TranscriptFrame::reset(&[assistant]),));
        assert!(state.pending_sends.contains_key("chat"));
        assert!(state.ack_pending_send_frame(
            "chat",
            &TranscriptFrame::Delta {
                upsert: vec![zuse_doc::TranscriptUpsert {
                    after: None,
                    entry: user_entry("new")
                }],
                append: vec![],
                remove: vec![],
                count: 1,
            }
        ));
        assert!(!state.pending_sends.contains_key("chat"));
    }

    #[gpui::test]
    fn pending_send_watch_surfaces_host_rejection_immediately_and_ignores_stale_rejection_on_retry(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, mut requests) = tokio::sync::mpsc::channel::<String>(16);
        let (replies, inbound) = tokio::sync::mpsc::channel::<String>(16);
        let state = cx.new(|_| AppState::new());
        let started = Utc::now();
        state.update(cx, |state, cx| {
            state.engine = Some(EngineHandle::from_test_client(RpcClient::new(out, inbound)));
            state.selected_chat = Some("sent-chat".into());
            state.begin_pending_send("sent-chat", "sent-message", started);
            state.watch_pending_send("sent-chat", cx);
        });
        cx.run_until_parked();
        let mut receipt = None;
        while let Ok(request) = requests.try_recv() {
            let request: zuse_rpc::ClientFrame = serde_json::from_str(&request).unwrap();
            if request.method.as_deref() == Some(methods::WATCH_DOC_MESSAGES) {
                receipt = Some(request.id);
            }
        }
        let id = receipt.expect("pending send watch subscribed");
        let rejected = zuse_doc::TranscriptUpdate {
            frame: TranscriptFrame::reset(&[]),
            context_usage: None,
            thread_goal: None,
            rewind: None,
            replay_baseline: None,
            rejected_sends: vec![zuse_doc::RejectedSend {
                message_id: "sent-message".into(),
                command_id: "cmd-1".into(),
                reason: Some("Could not refresh origin/main: fetch timed out.".into()),
            }],
        };
        replies
            .try_send(serde_json::json!({"id": id, "item": rejected}).to_string())
            .unwrap();
        runtime.block_on(async {
            tokio::task::yield_now().await;
        });
        cx.run_until_parked();

        // Rejection clears Sending… immediately (within the grace window).
        state.read_with(cx, |state, _| {
            assert!(!state.send_pending("sent-chat", started));
            assert!(state.send_undelivered("sent-chat", started));
            assert_eq!(
                state.send_failure_reason("sent-chat", started).as_deref(),
                Some("Could not refresh origin/main: fetch timed out.")
            );
            assert_eq!(state.indicator_for("sent-chat", started), Indicator::None);
            assert_eq!(
                crate::turn_activity::TurnActivity::local(state, "sent-chat", started),
                crate::turn_activity::TurnActivity {
                    line: crate::turn_activity::Line::NotDelivered {
                        reason: Some("Could not refresh origin/main: fetch timed out.".into()),
                    },
                    turn: crate::turn_activity::Turn::Idle,
                }
            );
        });

        // Retrying clears the rejection and ignores stale frames for cmd-1,
        // while a new rejection (cmd-2) still surfaces immediately.
        let retry_at = started + TimeDelta::seconds(5);
        state.update(cx, |state, _| {
            state.retry_pending_send("sent-chat", retry_at);
            assert!(state.send_pending("sent-chat", retry_at));
            assert!(!state.send_undelivered("sent-chat", retry_at));
            assert!(!state.apply_rejected_sends(
                "sent-chat",
                &[zuse_doc::RejectedSend {
                    message_id: "sent-message".into(),
                    command_id: "cmd-1".into(),
                    reason: Some("stale".into()),
                }]
            ));
            assert!(state.send_pending("sent-chat", retry_at));
            assert!(state.apply_rejected_sends(
                "sent-chat",
                &[zuse_doc::RejectedSend {
                    message_id: "sent-message".into(),
                    command_id: "cmd-2".into(),
                    reason: Some("still timed out".into()),
                }]
            ));
            assert!(!state.send_pending("sent-chat", retry_at));
            assert_eq!(
                state.send_failure_reason("sent-chat", retry_at).as_deref(),
                Some("still timed out")
            );
        });
    }

    #[gpui::test]
    fn opening_tail_is_visible_but_never_replaces_or_caches_complete_history(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            let update = |id: &str| zuse_doc::TranscriptUpdate {
                frame: TranscriptFrame::reset(&[user_entry(id)]),
                context_usage: None,
                thread_goal: None,
                rewind: None,
                replay_baseline: None,
                rejected_sends: Vec::new(),
            };
            state.select_chat(Some("whale".into()), cx);
            state
                .receive_opening_transcript_update(update("tail"), true, cx)
                .unwrap();
            assert_eq!(state.transcript[0].id, "tail");
            assert!(
                !state.transcript_replayed,
                "scroll-anchor fallback must await full history"
            );
            state.select_chat(None, cx);
            assert!(
                state.transcript_cache.is_empty(),
                "a preview is not a complete cached copy"
            );
            state.select_chat(Some("whale".into()), cx);
            state
                .receive_opening_transcript_update(update("full"), false, cx)
                .unwrap();
            state
                .receive_opening_transcript_update(update("tail"), true, cx)
                .unwrap();
            assert_eq!(
                state.transcript[0].id, "full",
                "reconnect must preserve the full view"
            );
            state.select_chat(None, cx);
            state.select_chat(Some("whale".into()), cx);
            state
                .receive_opening_transcript_update(update("tail"), true, cx)
                .unwrap();
            assert_eq!(
                state.transcript[0].id, "full",
                "revisit must preserve the cache"
            );
        });
    }

    #[gpui::test]
    fn transcript_revisit_cache_is_bounded_and_account_scoped(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            for i in 0..20 {
                state.select_chat(Some(format!("chat-{i}")), cx);
                state.apply_transcript(vec![user_entry("row")]);
            }
            state.select_chat(None, cx);
            assert_eq!(state.transcript_cache.len(), TRANSCRIPT_CACHE_CAP);
            state.select_chat(Some("chat-0".into()), cx);
            assert!(state.transcript.is_empty(), "oldest entry was evicted");
            state.apply_chats(vec![chat("chat-19", 0, None)]);
            assert_eq!(
                state.transcript_cache.len(),
                1,
                "deleted chats leave no cached rows"
            );
            state.prepare_runtime_replacement(cx);
            state.select_chat(Some("chat-19".into()), cx);
            assert!(
                state.transcript.is_empty(),
                "account replacement must clear cached content"
            );
            assert!(state.transcript_cache.is_empty());
        });
    }

    #[test]
    fn a_cloud_computers_chat_never_names_files_on_this_disk() {
        use crate::workspace_links::FileLinkRoot;
        let mut state = AppState::new();
        // The cloud computer's engine reports its own device id, which the
        // chat row shares — yet nothing it names is on this desktop.
        state.local_device_id = Some("dev".into());
        state.hosted_on_cloud_computer = true;
        let mut cloud = chat("cloud", 0, None);
        cloud.cwd = Some("/home/zuse/workspace".into());
        state.apply_chats(vec![cloud]);
        state.apply_spaces(vec![space("repo", "dev", "/home/zuse/workspace/repo", 0)]);
        assert!(!state.chat_is_local("cloud"));
        assert!(!state.chat_is_local("unknown"));
        // A chat row not synced yet still resolves against the computer's
        // own projects, flagged remote.
        assert_eq!(
            state.file_link_roots("unknown"),
            vec![FileLinkRoot {
                chat: None,
                root: "/home/zuse/workspace/repo".into(),
                local: false,
            }]
        );
        assert_eq!(
            state.file_link_roots("cloud"),
            vec![
                FileLinkRoot {
                    chat: Some("cloud".into()),
                    root: "/home/zuse/workspace".into(),
                    local: false,
                },
                FileLinkRoot {
                    chat: None,
                    root: "/home/zuse/workspace/repo".into(),
                    local: false,
                },
            ]
        );
    }

    #[test]
    fn a_send_held_in_the_queue_drops_its_echo_and_pending_overlay() {
        let mut state = AppState::new();
        state.selected_chat = Some("c1".into());
        let echo = |id: &str| SessionMessageEntry {
            id: id.into(),
            role: zuse_doc::MessageRole::User,
            parts: vec![],
            created_at: 0,
            device_id: "local".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        let row = |id: &str| zuse_doc::QueuedMessage {
            id: id.into(),
            text: "held".into(),
            attachments: vec![],
            hold_for_turn_end: false,
            issued_by: "local".into(),
            issued_at: 0,
            edited_at: None,
            delivery_gate: None,
        };
        state.push_echo("c1", echo("held"));
        state.push_echo("c1", echo("sent"));
        state.begin_pending_send("c1", "held", Utc::now());
        state.apply_queue(vec![row("held")]);
        let ids: Vec<_> = state
            .pending_echoes()
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, vec!["sent"]);
        assert!(!state.pending_sends.contains_key("c1"));
        assert_eq!(state.queue.len(), 1);
    }

    fn queued_row(id: &str, text: &str) -> zuse_doc::QueuedMessage {
        zuse_doc::QueuedMessage {
            id: id.into(),
            text: text.into(),
            attachments: vec![],
            hold_for_turn_end: true,
            issued_by: "cloud-authority".into(),
            issued_at: 0,
            edited_at: None,
            delivery_gate: None,
        }
    }

    fn optimistic(id: &str, text: &str) -> OptimisticQueued {
        OptimisticQueued {
            item: queued_row(id, text),
            message_id: format!("message-{id}"),
        }
    }

    fn queue_ids(state: &AppState) -> Vec<&str> {
        state.queue.iter().map(|row| row.id.as_str()).collect()
    }

    /// A row removed here doesn't come back from a frame read before the
    /// removal.
    #[test]
    fn a_removed_queued_row_stays_gone() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_queue(vec![queued_row("a", "a"), queued_row("b", "b")]);
        state.forget_queued("a");
        assert_eq!(queue_ids(&state), vec!["b"]);
        state.apply_queue(vec![queued_row("a", "a"), queued_row("b", "b")]);
        assert_eq!(queue_ids(&state), vec!["b"]);
    }

    /// The owner's report: two messages queued on the server behind a long
    /// turn, and one just sent from this app. The panel lists all three in
    /// server order, keeps them past any timer, and when the turn claims the
    /// first one only that one leaves. What the records say decides, never
    /// when they were read.
    #[test]
    fn the_queue_lists_every_server_row_and_drops_only_claimed_ones() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        let nothing = |_: &str| false;
        // Queued from this app; the records don't know it yet.
        state.push_optimistic_queued("session", optimistic("first", "first"));
        assert_eq!(queue_ids(&state), vec!["first"]);
        // A read of the records from before it was accepted keeps it.
        state.apply_cloud_queue("session", vec![], HashMap::new(), HashSet::new(), nothing);
        assert_eq!(queue_ids(&state), vec!["first"]);
        let waiting =
            |ids: &[&str]| -> Vec<_> { ids.iter().map(|id| queued_row(id, id)).collect() };
        state.apply_cloud_queue(
            "session",
            waiting(&["first", "yo"]),
            message_ids(&["first", "yo"]),
            HashSet::new(),
            |message| ["message-first", "message-yo"].contains(&message),
        );
        assert_eq!(queue_ids(&state), vec!["first", "yo"]);
        // A third, just sent and not in the records yet: it goes last.
        state.push_optimistic_queued("session", optimistic("third", "and this"));
        assert_eq!(queue_ids(&state), vec!["first", "yo", "third"]);
        // The running turn claims the first: its record no longer waits. It
        // leaves, the rest stay in order.
        state.apply_cloud_queue(
            "session",
            waiting(&["yo"]),
            message_ids(&["yo"]),
            HashSet::new(),
            |message| ["message-first", "message-yo"].contains(&message),
        );
        assert_eq!(queue_ids(&state), vec!["yo", "third"]);
        // The third ran before any read listed it as waiting: its record
        // says so, and its row goes.
        state.apply_cloud_queue(
            "session",
            waiting(&["yo"]),
            message_ids(&["yo"]),
            HashSet::new(),
            |message| ["message-yo", "message-third"].contains(&message),
        );
        assert_eq!(queue_ids(&state), vec!["yo"]);
        // Another chat's records never touch this queue.
        state.apply_cloud_queue("other", vec![], HashMap::new(), HashSet::new(), nothing);
        assert_eq!(queue_ids(&state), vec!["yo"]);
    }

    /// The server's message id for each listed cloud row.
    fn message_ids(ids: &[&str]) -> HashMap<String, String> {
        ids.iter()
            .map(|id| ((*id).to_owned(), format!("message-{id}")))
            .collect()
    }

    /// Worker reports, coordinator wakes and schedule deliveries wait in an
    /// Intern's queue like anything else, but the user never typed them: the
    /// queue above the composer (its rows, count and Send next) leaves them
    /// out, local or cloud, while a person's messages stay.
    #[test]
    fn an_interns_internal_delivery_never_shows_in_the_users_queue() {
        use zuse_protocol::presentation::intern_message::{
            InternSender, SenderPerson, from_sender,
        };
        let sender = |person: Option<SenderPerson>| InternSender {
            intern_id: "ded8f0df".into(),
            chat_id: "zapper-worker-1".into(),
            name: "Audit titles".into(),
            avatar: None,
            activity: person.is_none(),
            person,
        };
        let report = from_sender(&sender(None), "Status: done\nTurn: t1");
        let teammate = from_sender(
            &sender(Some(SenderPerson {
                subject: "user-bruno".into(),
                email: None,
                image_url: None,
            })),
            "Can you also check the footer?",
        );
        let rows = || {
            vec![
                queued_row("mine", "Then open a pull request"),
                queued_row("wake", &report),
                queued_row("zapper-report-4f2a", "Status: done"),
                queued_row("teammate", &teammate),
            ]
        };
        // A local Intern's queue.
        let mut state = AppState::new();
        state.selected_chat = Some("zapper-ded8f0df-0".into());
        state.apply_queue(rows());
        assert_eq!(queue_ids(&state), vec!["mine", "teammate"]);
        // A cloud Intern's queue, read from the server.
        let mut state = AppState::new();
        state.selected_chat = Some("zapper-ded8f0df-0".into());
        state.apply_cloud_queue(
            "zapper-ded8f0df-0",
            rows(),
            message_ids(&["mine", "wake", "zapper-report-4f2a", "teammate"]),
            ["wake", "zapper-report-4f2a"].map(String::from).into(),
            |_| true,
        );
        assert_eq!(queue_ids(&state), vec!["mine", "teammate"]);
        // A move names the host's position, past the hidden rows.
        assert_eq!(state.host_queue_index(1), 3);
    }

    /// The server's queue read can land before or after the message reaches
    /// the chat; either way the row leaves once and the rest keep order.
    #[test]
    fn a_sent_queued_message_leaves_once_whichever_update_arrives_first() {
        let rows = || {
            vec![
                queued_row("a", "a"),
                queued_row("b", "b"),
                queued_row("c", "c"),
            ]
        };
        // The read that no longer lists it first, then the chat.
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_cloud_queue(
            "session",
            rows(),
            message_ids(&["a", "b", "c"]),
            HashSet::new(),
            |_| true,
        );
        state.apply_cloud_queue(
            "session",
            rows()[1..].to_vec(),
            message_ids(&["b", "c"]),
            HashSet::new(),
            |_| true,
        );
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        state.apply_transcript(vec![user_entry("message-a")]);
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        // The chat first, then the read.
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_cloud_queue(
            "session",
            rows(),
            message_ids(&["a", "b", "c"]),
            HashSet::new(),
            |_| true,
        );
        state.apply_transcript(vec![user_entry("message-a")]);
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        // Records read before the message ran still list it: it stays out.
        state.apply_cloud_queue(
            "session",
            rows(),
            message_ids(&["a", "b", "c"]),
            HashSet::new(),
            |_| true,
        );
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        state.apply_cloud_queue(
            "session",
            rows()[1..].to_vec(),
            message_ids(&["b", "c"]),
            HashSet::new(),
            |_| true,
        );
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        // A queued message whose id happens to match nothing in the chat stays.
        state.apply_transcript(vec![user_entry("message-a"), user_entry("b")]);
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
    }

    /// Each conversation on a computer has its own queue: a message sent in
    /// one doesn't take a row out of another.
    #[test]
    fn a_sent_queued_message_leaves_only_its_own_conversations_queue() {
        let mut state = AppState::new();
        state.selected_chat = Some("one".into());
        state.apply_cloud_queue(
            "one",
            vec![queued_row("one-a", "a")],
            message_ids(&["one-a"]),
            HashSet::new(),
            |_| true,
        );
        state.apply_transcript(vec![user_entry("message-one-a")]);
        assert!(state.queue.is_empty());
        // The second conversation: its queue lists its own row, whose
        // message isn't in its chat.
        state.selected_chat = Some("two".into());
        state.apply_transcript(vec![user_entry("message-one-a")]);
        state.apply_cloud_queue(
            "two",
            vec![queued_row("two-a", "a")],
            message_ids(&["two-a"]),
            HashSet::new(),
            |message| message == "message-two-a",
        );
        assert_eq!(queue_ids(&state), vec!["two-a"]);
        state.push_optimistic_queued("two", optimistic("two-b", "b"));
        assert_eq!(queue_ids(&state), vec!["two-a", "two-b"]);
        state.apply_transcript(vec![user_entry("message-two-a")]);
        assert_eq!(queue_ids(&state), vec!["two-b"]);
    }

    #[test]
    fn echoes_show_until_doc_frame_confirms() {
        let mut state = AppState::new();
        state.selected_chat = Some("c1".into());
        let echo = SessionMessageEntry {
            id: "m1".into(),
            role: zuse_doc::MessageRole::User,
            parts: vec![],
            created_at: 0,
            device_id: "local".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };
        state.push_echo("c1", echo.clone());
        // Duplicate pushes dedupe.
        state.push_echo("c1", echo.clone());
        assert_eq!(state.pending_echoes().len(), 1);
        // Frames without the id keep the echo.
        state.apply_transcript(vec![]);
        assert_eq!(state.pending_echoes().len(), 1);
        // The confirming frame prunes it.
        state.apply_transcript(vec![SessionMessageEntry {
            id: "m1".into(),
            ..echo.clone()
        }]);
        assert!(state.pending_echoes().is_empty());
        // A newer copy of the transcript that doesn't have it yet (a cloud
        // chat's live transcript after its saved history) shows the echo
        // again instead of losing the message, until that copy has it.
        state.apply_transcript(vec![]);
        assert_eq!(state.pending_echoes().len(), 1);
        state.apply_transcript(vec![SessionMessageEntry {
            id: "m1".into(),
            ..echo.clone()
        }]);
        assert!(state.pending_echoes().is_empty());
        state.remove_echo("c1", "m1");
        state.apply_transcript(vec![]);
        assert!(state.pending_echoes().is_empty());
        // Failure path: explicit removal.
        state.push_echo(
            "c1",
            SessionMessageEntry {
                id: "m2".into(),
                ..echo.clone()
            },
        );
        state.remove_echo("c1", "m2");
        assert!(state.pending_echoes().is_empty());
        // Echoes are per chat.
        state.push_echo(
            "other",
            SessionMessageEntry {
                id: "m3".into(),
                ..echo
            },
        );
        assert!(state.pending_echoes().is_empty());
    }

    #[test]
    fn transcript_replay_barrier_requires_the_opening_reset() {
        let mut state = AppState::new();
        assert!(!state.transcript_replayed);

        state
            .apply_transcript_frame(TranscriptFrame::Delta {
                upsert: Vec::new(),
                append: Vec::new(),
                remove: Vec::new(),
                count: 0,
            })
            .expect("empty delta");
        assert!(!state.transcript_replayed);

        state
            .apply_transcript_frame(TranscriptFrame::Reset {
                reset: Vec::new().into(),
            })
            .expect("empty reset");
        assert!(state.transcript_replayed);
    }

    #[test]
    fn auth_changes_do_not_change_a_local_runtime_scope_or_watches() {
        let mut state = AppState::new();
        state.workspace_scope = Some(WorkspaceScope::Local);
        state.watch_tasks.push(Task::ready(()));

        state.apply_auth(AuthState::NeedsOrganization {
            user: UserProfile {
                id: "u".into(),
                email: "w@example.com".into(),
                name: None,
            },
        });
        assert_eq!(state.workspace_scope, Some(WorkspaceScope::Local));
        assert_eq!(state.watch_tasks.len(), 1);

        state.apply_auth(AuthState::SignedIn {
            user: UserProfile {
                id: "u".into(),
                email: "w@example.com".into(),
                name: None,
            },
            org_id: Some("org-1".into()),
        });
        assert_eq!(state.workspace_scope, Some(WorkspaceScope::Local));
        assert_eq!(state.watch_tasks.len(), 1);
    }

    #[test]
    fn auth_frames_parse_both_wire_shapes() {
        // Proto shape.
        let proto = serde_json::json!({ "state": "signedOut" });
        assert_eq!(parse_auth_state(&proto), Some(AuthState::SignedOut));
        // Engine shape (`_tag`, PascalCase, orgId).
        let engine = serde_json::json!({
            "_tag": "SignedIn",
            "user": { "id": "u1", "email": "w@example.com" },
            "orgId": "org-1",
        });
        let Some(AuthState::SignedIn { user, org_id }) = parse_auth_state(&engine) else {
            panic!("expected SignedIn");
        };
        assert_eq!(user.email, "w@example.com");
        assert_eq!(org_id.as_deref(), Some("org-1"));
        let needs = serde_json::json!({
            "_tag": "NeedsOrganization",
            "user": { "id": "u1", "email": "w@example.com", "name": "W" },
        });
        assert!(matches!(
            parse_auth_state(&needs),
            Some(AuthState::NeedsOrganization { .. })
        ));
        // Garbage → None (frame dropped, not a crash).
        assert_eq!(
            parse_auth_state(&serde_json::json!({ "_tag": "Wat" })),
            None
        );
        assert_eq!(parse_auth_state(&serde_json::json!(42)), None);
    }

    #[test]
    fn explicit_capabilities_distinguish_same_version_builds() {
        let mut state = AppState::default();
        state.devices = vec![
            Device {
                id: "personal".into(),
                name: "personal".into(),
                platform: "macos".into(),
                last_seen_at: None,
                created_at: None,
                version: Some("0.2.31".into()),
                cursor_sdk_version: None,
                capabilities: vec![zuse_protocol::capabilities::MESSAGE_QUEUE_V1.into()],
            },
            Device {
                id: "upstream".into(),
                name: "upstream".into(),
                platform: "macos".into(),
                last_seen_at: None,
                created_at: None,
                version: Some("0.2.31".into()),
                cursor_sdk_version: None,
                capabilities: Vec::new(),
            },
        ];

        assert!(state.device_supports("personal", zuse_protocol::capabilities::MESSAGE_QUEUE_V1));
        assert!(!state.device_supports("upstream", zuse_protocol::capabilities::MESSAGE_QUEUE_V1));
    }

    /// Losing a computer's connection (reconnecting, refused) is never a
    /// reason to drop what it showed: its projects, chats, selection and
    /// transcript stay, read as cached as of the drop, and its health says
    /// offline. Its return makes them live again without a reload.
    #[test]
    fn losing_a_computer_keeps_what_it_showed_as_cached() {
        use crate::computers::{Freshness, Health};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (send, _requests) = tokio::sync::mpsc::channel(1);
        let (_reply, receive) = tokio::sync::mpsc::channel(1);
        let engine = EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive));
        let mut state = AppState::new();
        state.engine = Some(engine.clone());
        state.connection = ConnectionStatus::Ready;
        state.workspace_scope = Some(WorkspaceScope::Local);
        state.spaces = vec![space("project", "server", "/server/project", 0)];
        state.chats = vec![chat("chat", 0, Some(1))];
        state.selected_chat = Some("chat".into());
        state.transcript = vec![user_entry("message")];
        state.transcript_replayed = false;
        assert_eq!(Health::of(&state), Health::Connected);
        assert_eq!(Freshness::of(&state), Freshness::Live);
        assert!(Freshness::of(&state).note(Utc::now()).is_none());

        let dropped = Utc::now();
        for status in [
            remote_connection::Status::Reconnecting,
            remote_connection::Status::Blocked("Access ended".into()),
        ] {
            assert!(state.apply_remote_status(&engine, &status));
            assert!(
                state.transcript_replayed,
                "dropping offline must not leave an open chat stuck on a loading spinner"
            );
            assert_eq!(state.spaces.len(), 1, "{status:?}");
            assert_eq!(state.chats.len(), 1, "{status:?}");
            assert_eq!(state.selected_chat.as_deref(), Some("chat"));
            assert_eq!(state.transcript.len(), 1, "{status:?}");
            assert_ne!(Health::of(&state), Health::Connected, "{status:?}");
            let Freshness::Cached { as_of: Some(as_of) } = Freshness::of(&state) else {
                panic!("cached data must say it is cached: {status:?}");
            };
            assert!(as_of >= dropped, "as of the drop, not before");
            assert!(Freshness::of(&state).note(Utc::now()).is_some());
        }
        assert_eq!(
            Health::of(&state),
            Health::Offline,
            "a refusal on a live connection reads as offline while it retries"
        );

        assert!(state.apply_remote_status(&engine, &remote_connection::Status::Ready));
        assert_eq!(Health::of(&state), Health::Connected);
        assert_eq!(Freshness::of(&state), Freshness::Live);
        assert_eq!(state.chats.len(), 1);
    }

    #[test]
    fn a_signed_out_computer_is_blocked_not_offline() {
        use crate::computers::Health;
        let mut state = AppState::new();
        state.connection = ConnectionStatus::Ready;
        state.workspace_scope = Some(WorkspaceScope::Synced);
        state.auth = Some(AuthState::SignedOut);
        assert!(matches!(Health::of(&state), Health::Blocked(_)));
        // A local profile needs no account.
        state.workspace_scope = Some(WorkspaceScope::Local);
        assert_eq!(Health::of(&state), Health::Connected);
        state.connection = ConnectionStatus::Connecting;
        assert_eq!(Health::of(&state), Health::Connecting);
    }

    #[gpui::test]
    fn tool_delta_isolates_transcript_updates_while_input_and_error_notify(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::{cell::Cell, rc::Rc};
        struct Observer {
            _obs: gpui::Subscription,
            _text: gpui::Subscription,
            _usage: gpui::Subscription,
        }
        let state = cx.new(|_| AppState::new());
        let notifies = Rc::new(Cell::new(0usize));
        let text_events = Rc::new(Cell::new(0usize));
        let usage_events = Rc::new(Cell::new(0usize));
        let _observer = cx.new(|cx| Observer {
            _obs: cx.observe(&state, {
                let notifies = notifies.clone();
                move |_, _, _| notifies.set(notifies.get() + 1)
            }),
            _text: cx.subscribe(&state, {
                let text_events = text_events.clone();
                move |_, _, _: &TranscriptTextChanged, _| text_events.set(text_events.get() + 1)
            }),
            _usage: cx.subscribe(&state, {
                let usage_events = usage_events.clone();
                move |_, _, _: &ContextUsageChanged, _| usage_events.set(usage_events.get() + 1)
            }),
        });

        let tool_part = |resolved: bool| zuse_doc::MessagePart::Tool {
            id: "t1".into(),
            call: zuse_protocol::ToolCall::Exec {
                command: "echo hi".into(),
            },
            is_error: false,
            resolved,
            output: resolved.then(|| "hi\n".into()),
            computer_label: None,
            diff: None,
            output_ref: None,
            output_bytes: None,
            diff_ref: None,
            diff_stats: None,
            subagent_ref: None,
            subagent_status: None,
            subagent_tail: None,
        };
        let entry = |parts: Vec<zuse_doc::MessagePart>| SessionMessageEntry {
            id: "m1".into(),
            role: zuse_doc::MessageRole::Assistant,
            parts,
            created_at: 1,
            device_id: "dev".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        };

        state.update(cx, |s, cx| {
            s.selected_chat = Some("chat".into());
            s.receive_transcript_frame(
                TranscriptFrame::reset(&[entry(vec![tool_part(false)])]),
                cx,
            )
            .unwrap();
        });
        cx.run_until_parked();
        assert_eq!(notifies.get(), 1);
        assert_eq!(text_events.get(), 0);

        // Tool update + context_usage update stay isolated from AppState::cx.notify().
        state.update(cx, |s, cx| {
            s.receive_transcript_update(
                zuse_doc::TranscriptUpdate {
                    frame: TranscriptFrame::Delta {
                        upsert: vec![zuse_doc::TranscriptUpsert {
                            after: None,
                            entry: entry(vec![tool_part(true)]),
                        }],
                        append: Vec::new(),
                        remove: Vec::new(),
                        count: 1,
                    },
                    thread_goal: None,
                    rewind: None,
                    context_usage: Some(zuse_protocol::ContextUsage {
                        tokens: Some(1200),
                        window: Some(100_000),
                        ..Default::default()
                    }),
                    replay_baseline: None,
                    rejected_sends: Vec::new(),
                },
                cx,
            )
            .unwrap();
        });
        cx.run_until_parked();
        assert_eq!(text_events.get(), 1);
        assert_eq!(usage_events.get(), 1);
        assert_eq!(notifies.get(), 1);

        // Pending input requests and error parts still notify AppState observers.
        let question = zuse_protocol::UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: "q1".into(),
            header: "Confirm".into(),
            question: "Proceed?".into(),
            options: vec!["Yes".into()],
            multi_select: false,
            prefill: None,
            multiline: false,
            takes_files: false,
        };
        state.update(cx, |s, cx| {
            s.receive_transcript_frame(
                TranscriptFrame::Delta {
                    upsert: vec![zuse_doc::TranscriptUpsert {
                        after: None,
                        entry: entry(vec![
                            tool_part(true),
                            zuse_doc::MessagePart::Input {
                                id: "i1".into(),
                                request_id: "req1".into(),
                                questions: vec![question],
                                resolved: false,
                                answers: Vec::new(),
                            },
                        ]),
                    }],
                    append: Vec::new(),
                    remove: Vec::new(),
                    count: 1,
                },
                cx,
            )
            .unwrap();
        });
        cx.run_until_parked();
        assert_eq!(notifies.get(), 2);

        state.update(cx, |s, cx| {
            s.receive_transcript_frame(
                TranscriptFrame::Delta {
                    upsert: vec![zuse_doc::TranscriptUpsert {
                        after: None,
                        entry: entry(vec![
                            tool_part(true),
                            zuse_doc::MessagePart::Error {
                                id: "e1".into(),
                                message: "boom".into(),
                            },
                        ]),
                    }],
                    append: Vec::new(),
                    remove: Vec::new(),
                    count: 1,
                },
                cx,
            )
            .unwrap();
        });
        cx.run_until_parked();
        assert_eq!(notifies.get(), 3);
    }

    #[gpui::test]
    fn single_chat_only_skips_global_and_background_watches(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let (out, _requests) = tokio::sync::mpsc::channel::<String>(64);
        let (_replies, inbound) = tokio::sync::mpsc::channel::<String>(64);
        let engine = EngineHandle::from_test_client(RpcClient::new(out, inbound));
        let parent = cx.new(|_| {
            let mut s = AppState::new();
            s.engine = Some(engine);
            let mut c1 = chat("c1", 0, None);
            c1.device_id = "dev-1".into();
            let mut c2 = chat("c2", 1, None);
            c2.device_id = "dev-2".into();
            s.chats = vec![c1, c2];
            s
        });
        let side_chat = {
            let mut c = chat("c1", 0, None);
            c.device_id = "dev-1".into();
            c
        };
        let side = cx.new(|cx| AppState::side_chat_state(&parent, side_chat, false, cx));
        side.update(cx, |s, cx| {
            assert!(s.single_chat_only);
            assert!(s.cloud_watches.is_none());
            assert!(s.desktop_delivery.is_none());
            assert!(s.intern_watches.is_empty());
            assert_eq!(s.detail_tasks.len(), 2);
            assert_eq!(s.watch_tasks.len(), 6);
            s.reconcile_change_request_watches(cx);
            assert_eq!(s.diff_stat_tasks.len(), 1);
            assert!(s.diff_stat_tasks.contains_key(&Some("dev-1".to_string())));
        });
    }

    #[test]
    fn apply_chats_and_spaces_preserve_link_roots_revision_across_metadata_and_reorder_updates() {
        let mut state = AppState::new();
        let mut c1 = chat("c1", 0, None);
        c1.cwd = Some("/repo/one".into());
        let mut c2 = chat("c2", 1, None);
        c2.cwd = Some("/repo/two".into());
        assert!(state.apply_chats(vec![c1.clone(), c2.clone()]));
        let rev_after_initial_chats = state.link_roots_revision;
        assert_eq!(rev_after_initial_chats, 1);

        // Changing title / last_message_at (which also reorders chats) does NOT bump revision.
        c1.title = Some("Renamed".into());
        c1.last_message_at = Some(c2.created_at + chrono::Duration::seconds(30));
        assert!(state.apply_chats(vec![c1.clone(), c2.clone()]));
        assert_eq!(state.link_roots_revision, rev_after_initial_chats);

        // Changing cwd DOES bump link_roots_revision.
        c2.cwd = Some("/repo/two-moved".into());
        assert!(state.apply_chats(vec![c1.clone(), c2.clone()]));
        let rev_after_cwd = state.link_roots_revision;
        assert_eq!(rev_after_cwd, rev_after_initial_chats + 1);

        // Adding a chat DOES bump link_roots_revision.
        let mut c3 = chat("c3", 2, None);
        c3.cwd = Some("/repo/three".into());
        assert!(state.apply_chats(vec![c1, c2, c3]));
        assert_eq!(state.link_roots_revision, rev_after_cwd + 1);

        // Spaces: toggling git_detected does NOT bump link_roots_revision; changing path DOES.
        let mut s1 = space("s1", "dev", "/repo/one", 0);
        assert!(state.apply_spaces(vec![s1.clone()]));
        let rev_after_initial_space = state.link_roots_revision;
        s1.git_detected = true;
        assert!(state.apply_spaces(vec![s1.clone()]));
        assert_eq!(state.link_roots_revision, rev_after_initial_space);

        s1.path = "/repo/one-relocated".into();
        assert!(state.apply_spaces(vec![s1]));
        assert_eq!(state.link_roots_revision, rev_after_initial_space + 1);
    }
}

#[cfg(any(feature = "appshots-fixture", feature = "pull-request-fixture"))]
impl AppState {
    /// Keep fixture documents deterministic while using the real attachment RPC.
    pub fn fixture_cloud_sidebar_catalog(
        &mut self,
        client: RpcClient,
        context: &serde_json::Value,
        list: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> bool {
        self.set_engine(EngineHandle::from_test_client(client));
        self.apply_cloud_sidebar_catalog(context, list, cx)
    }
    pub fn fixture_attachment_engine(&mut self, engine: EngineHandle) {
        self.set_engine(engine);
    }
}

/// One checkout's diff size, see [`AppState::checkout_diff_stats`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutDiffStat {
    pub checkout_id: String,
    pub device_id: String,
    pub cwd: String,
    pub additions: u32,
    pub deletions: u32,
    /// Changed files in the diff.
    pub files: u32,
}

#[cfg(any(test, feature = "project-palette-fixture"))]
impl AppState {
    /// Seed provider metadata for native sidebar fixtures.
    pub fn fixture_sidebar_change_request(
        &mut self,
        snapshot: zuse_protocol::CheckoutChangeRequestStatus,
    ) {
        let key = crate::change_requests::ChangeRequestWatchKey {
            device_id: snapshot.device_id.clone(),
            cwd: snapshot.cwd.clone(),
            branch: snapshot.branch.clone(),
            checkout_id: Some(snapshot.checkout_id.clone()),
        };
        self.change_requests.store(key, snapshot);
    }
}

#[cfg(feature = "simulator-fixture")]
impl AppState {
    pub fn fixture_simulator_engine(&mut self, engine: EngineHandle) {
        self.set_engine(engine);
    }
}
#[cfg(test)]
mod workspace_content_authority_tests {
    use super::*;
    #[test]
    fn confirmed_billing_demotion_retires_content_but_unknown_preserves_offline_cache_and_identity()
    {
        let mut state = AppState::new();
        state.apply_cloud_account(serde_json::json!({"user":{"id":"actor"},"orgId":"org"}));
        state.workspace_scope = Some(WorkspaceScope::Local);
        let chat:Chat=serde_json::from_value(serde_json::json!({"id":"private","deviceId":"device","archived":false,"cwd":"/workspace","createdAt":"2026-01-01T00:00:00Z"})).unwrap();
        state.chats = vec![chat.clone()];
        state.selected_chat = Some(chat.id.clone());
        assert!(!state.apply_workspace_content_access(serde_json::json!({"state":"unknown"})));
        assert_eq!(state.chats.len(), 1);
        assert!(!state.workspace_content_revoked);
        assert!(state.apply_workspace_content_access(serde_json::json!({"state":"revoked"})));
        assert!(state.chats.is_empty());
        assert!(state.selected_chat.is_none());
        assert!(state.workspace_content_revoked);
        assert_eq!(state.cloud_user_id(), Some("actor"));
        assert_eq!(state.cloud_organization_id(), Some("org"));
        assert_eq!(state.workspace_scope, Some(WorkspaceScope::Local));
        assert!(!state.apply_chats(vec![chat.clone()]));
        assert!(state.chats.is_empty());
        assert!(!state.apply_workspace_content_access(serde_json::json!({"state":"unknown"})));
        assert!(state.workspace_content_revoked);
        assert!(state.apply_workspace_content_access(serde_json::json!({"state":"available"})));
        assert!(!state.workspace_content_revoked);
        assert!(state.apply_chats(vec![chat]));
    }
}
