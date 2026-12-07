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

/// Startup attempts to reach a remote computer. A failed one waits for the
/// user's Retry rather than trying again on its own.
#[derive(Default)]
struct BootAttempt {
    in_flight: bool,
    /// The last attempt failed on the network, not a refusal.
    unreachable: bool,
    /// The remote computer this workspace opens, kept for Retry.
    remote: Option<EngineBootConfig>,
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

fn targets_remote_computer(config: &EngineBootConfig) -> bool {
    matches!(
        config.target,
        Some(RemoteTarget::Paired(_) | RemoteTarget::Account(_))
    )
}

struct CachedTranscript {
    prepared: Option<Arc<crate::transcript::PreparedTranscript>>,
    chat_id: String,
    entries: Vec<SessionMessageEntry>,
    context_usage: Option<zuse_protocol::ContextUsage>,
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
mod cloud_connection;
mod cloud_plan;
mod cloud_sidebar;
mod pull_request_route;
pub use cloud_connection::CloudTarget;
pub use cloud_plan::CloudAccess;
pub(crate) use cloud_sidebar::{CloudLiveActivity, CloudSidebarScope, ProjectLabels};
pub(crate) use pull_request_route::{PullRequestRoute, observe_pull_request_routes};
#[cfg(test)]
mod attention_tests;
mod remote_connection;
pub use account_connection::{AccountTarget, RemoteTarget};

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
    fn controller(&self) -> Option<EngineHandle> {
        None
    }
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
    /// The connection ended for good and will not reconnect on its own.
    fn connection_stopped(&self) -> bool {
        false
    }
    fn connection_revision(&self) -> u64 {
        0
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

#[cfg(test)]
struct TestComputer(
    Arc<dyn EngineBackend>,
    tokio::sync::watch::Sender<remote_connection::Status>,
);
#[cfg(test)]
#[async_trait]
impl EngineBackend for TestComputer {
    fn client(&self) -> &RpcClient {
        self.0.client()
    }
    fn mode(&self) -> EngineMode {
        self.0.mode()
    }
    fn remote_status(&self) -> Option<tokio::sync::watch::Receiver<remote_connection::Status>> {
        Some(self.1.subscribe())
    }
    async fn shutdown(&self) {
        self.0.shutdown().await
    }
}

/// Embedded engine: owns the [`EngineCore`] and an in-memory RPC loop.
struct InProcessEngine {
    service: Arc<dyn RpcService>,
    runtime: Arc<tokio::sync::Mutex<Option<EngineRuntime>>>,
    boot_task: tokio::task::JoinHandle<()>,
    refresh_task: tokio::task::JoinHandle<()>,
    /// Serves this engine to other viewports over the IPC port. `None` when the
    /// port was already taken — the window still works over its own transport.
    ipc_task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    client: RpcClient,
}

#[async_trait]
impl EngineBackend for InProcessEngine {
    async fn media_client(&self) -> Result<RpcClient, RpcError> {
        Ok(memory_client(self.service.clone()))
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
        match self.runtime.try_lock() {
            Ok(runtime) => runtime
                .as_ref()
                .map_or(0, |runtime| runtime.core().sessions.active_turn_count()),
            // Busy for a moment: count as active so a restart re-checks.
            Err(_) => 1,
        }
    }
    fn cancel_update_restart(&self) {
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
        if let Some(runtime) = self.runtime.lock().await.take() {
            runtime.shutdown().await;
        }
        self.refresh_task.abort();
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
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method == methods::ENGINE_INFO {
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
    client: Arc<RpcClient>,
    url: String,
    lifecycle_task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[async_trait]
impl EngineBackend for RemoteEngine {
    async fn media_client(&self) -> Result<RpcClient, RpcError> {
        connect_ws(&self.url).await
    }
    fn client(&self) -> &RpcClient {
        &self.client
    }
    fn mode(&self) -> EngineMode {
        EngineMode::Remote {
            url: self.url.clone(),
        }
    }
    /// The daemon behind the local IPC port.
    fn signs_in_on_this_machine(&self) -> bool {
        true
    }
    async fn shutdown(&self) {
        // The daemon outlives this viewport; only stop our readiness probe.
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
    fn same_engine(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
    /// A fresh binding key for cached view subscriptions, retaining the client.
    fn current_connection(&self) -> Self {
        let mut current = self.clone();
        current.connection_revision = self.inner.connection_revision();
        current
    }

    /// Probe the IPC port and connect (daemon listening) or embed (nothing there).
    /// Must run on the tokio runtime (`Tokio::spawn`): both transports spawn
    /// tokio tasks.
    pub async fn bootstrap(config: EngineBootConfig) -> anyhow::Result<EngineHandle> {
        if let Some(target) = config.target {
            return match target {
                RemoteTarget::Cloud(target) => cloud_connection::bootstrap(target).await,
                RemoteTarget::Account(target) => account_connection::bootstrap(target).await,
                RemoteTarget::Paired(target) => {
                    remote_connection::paired(target, &config.data_dir).await
                }
            };
        }
        // Invariant: at most one bootstrap in this process runs probe+embed at
        // a time. The winner binds the deferred IPC listener before releasing
        // the gate, so a concurrent viewport's probe finds it and attaches as
        // Remote instead of racing it for the data dir.
        static BOOTSTRAP_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _gate = BOOTSTRAP_GATE.lock().await;

        if let Some(handle) = Self::attach_to_daemon(config.ipc_port).await {
            return Ok(handle);
        }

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

        let auth = Engine::build_auth(&engine_config).await;
        let workspace_scope = Engine::initial_workspace_scope(&auth);
        let initial_profile = Engine::resolve_profile(&engine_config, &auth, workspace_scope)?;
        let profile_is_resolved = initial_profile.is_some();
        let engine_info = Engine::engine_info(&engine_config, workspace_scope)?;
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
        let runtime_for_boot = runtime.clone();
        let service_for_boot = assembled_service.clone();
        // Agents only learn a port THIS window serves: a lost bind race must
        // not point their injected MCP server at some other engine.
        let served_ipc_port = ipc_task.as_ref().map(|_| engine_config.ipc_port);
        // The instance lock rides into the boot task and is consumed by
        // assembly — held through sign-in onboarding too, because this process
        // owns the data dir from the moment it decided to embed.
        let boot_task = tokio::spawn(async move {
            let profile = match initial_profile {
                Some(profile) => profile,
                None => {
                    let mut auth_state = auth.watch_state();
                    while !auth_state.borrow().is_signed_in() {
                        if auth_state.changed().await.is_err() {
                            state_tx.send_replace(DeferredEngineState::Failed(
                                "authentication state closed before workspace onboarding".into(),
                            ));
                            return;
                        }
                    }
                    match Engine::resolve_profile(&engine_config, &auth, workspace_scope) {
                        Ok(Some(profile)) => profile,
                        Ok(None) => {
                            state_tx.send_replace(DeferredEngineState::Failed(
                                "workspace onboarding completed without an organization".into(),
                            ));
                            return;
                        }
                        Err(err) => {
                            state_tx.send_replace(DeferredEngineState::Failed(err.to_string()));
                            return;
                        }
                    }
                }
            };

            match Engine::assemble_runtime_with_lock(&engine_config, auth, profile, lock).await {
                Ok(engine_runtime) => {
                    let service: Arc<dyn RpcService> = engine_runtime.core().rpc_service();
                    if let Some(port) = served_ipc_port {
                        engine_runtime.core().sessions.set_ipc_port(port);
                    }
                    engine_runtime
                        .core()
                        .managed_host
                        .control()
                        .restore_listener(
                            &engine_runtime.core().browser_access.control(),
                            service.clone(),
                        )
                        .await;
                    *runtime_for_boot.lock().await = Some(engine_runtime);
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
        let handle = EngineHandle {
            inner: Arc::new(InProcessEngine {
                service,
                runtime,
                boot_task,
                refresh_task,
                ipc_task: tokio::sync::Mutex::new(ipc_task),
                client,
            }),
            engine_info,
            deferred_state: Some(state_rx.clone()),
            connection_revision: 0,
        };
        // Local, development, and already-resolved synced profiles need no
        // authentication UI while assembling. Keep the viewport Connecting
        // until their stores and journals are actually open, and surface a
        // boot failure through the existing bootstrap error path.
        if profile_is_resolved && let Err(message) = wait_for_deferred_engine(&mut state_rx).await {
            handle.shutdown().await;
            return Err(anyhow::anyhow!(message));
        }
        Ok(handle)
    }

    /// Probe the IPC port and, if a live engine answers, attach as a remote
    /// viewport. `None` means embed: nothing listening, a non-engine listener,
    /// or a listener without an identity.
    async fn attach_to_daemon(ipc_port: u16) -> Option<EngineHandle> {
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
                Ok(engine_info) => {
                    let client = Arc::new(client);
                    let (state_tx, state_rx) =
                        tokio::sync::watch::channel(DeferredEngineState::Waiting);
                    let lifecycle_client = client.clone();
                    let lifecycle_task = tokio::spawn(async move {
                        let state = match lifecycle_client
                            .call(methods::ENGINE_READY, serde_json::json!({}))
                            .await
                        {
                            Ok(_) => DeferredEngineState::Ready,
                            // EngineReady was added after EngineInfo. An older daemon
                            // that does not expose the barrier is already assembled.
                            Err(RpcError::UnknownMethod(method))
                                if method == methods::ENGINE_READY =>
                            {
                                DeferredEngineState::Ready
                            }
                            Err(err) => DeferredEngineState::Failed(err.to_string()),
                        };
                        state_tx.send_replace(state);
                    });
                    Some(EngineHandle {
                        inner: Arc::new(RemoteEngine {
                            client,
                            url,
                            lifecycle_task: tokio::sync::Mutex::new(Some(lifecycle_task)),
                        }),
                        engine_info,
                        deferred_state: Some(state_rx),
                        connection_revision: 0,
                    })
                }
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
                client: Arc::new(client),
                url: "memory://test".into(),
                lifecycle_task: tokio::sync::Mutex::new(None),
            }),
            engine_info: EngineInfo {
                device_id: "local".into(),
                workspace_scope: WorkspaceScope::Local,
                cursor_sdk_version: None,
                capabilities: Vec::new(),
            },
            deferred_state: None,
            connection_revision: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_capabilities(mut self, capabilities: &[&str]) -> Self {
        self.engine_info.capabilities = capabilities.iter().map(|value| (*value).into()).collect();
        self
    }

    #[cfg(test)]
    pub(crate) fn from_test_computer(client: RpcClient) -> Self {
        let mut handle = Self::from_test_client(client);
        let (status, _) = tokio::sync::watch::channel(remote_connection::Status::Ready);
        handle.inner = Arc::new(TestComputer(handle.inner.clone(), status));
        handle
    }

    pub(crate) fn retry_connection(&self) -> bool {
        self.inner.retry_connection()
    }

    pub(crate) fn connection_stopped(&self) -> bool {
        self.inner.connection_stopped()
    }

    pub(crate) fn controller(&self) -> Self {
        self.inner.controller().unwrap_or_else(|| self.clone())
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
    pub fn mode(&self) -> EngineMode {
        self.inner.mode()
    }
    pub(crate) fn on_this_machine(&self) -> bool {
        self.inner.remote_status().is_none()
    }

    pub async fn media_client(&self) -> Result<RpcClient, RpcError> {
        self.inner.media_client().await
    }

    /// The route and latency of a paired connection, when this is one.
    pub fn link_status(&self) -> Option<zuse_rpc::paired_link::LinkStatus> {
        self.inner.link_status()?.borrow().clone()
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
    match client
        .call_as(methods::ENGINE_INFO, serde_json::json!({}))
        .await
    {
        Ok(info) => Ok(info),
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
                device_id: legacy.device_id,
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
// Org gate (pure)
// ---------------------------------------------------------------------------

/// One org membership row (tolerant local mirror of the engine's ListOrgs
/// reply — `{orgs: [{id, organizationId, name}]}`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgRow {
    pub organization_id: String,
    pub name: String,
}

/// Parse a ListOrgs reply tolerantly (accepts a bare array too).
pub fn parse_orgs(value: &serde_json::Value) -> Vec<OrgRow> {
    let list = value.get("orgs").unwrap_or(value);
    serde_json::from_value(list.clone()).unwrap_or_default()
}

/// Workspace names must be non-empty (trimmed) and reasonably short.
pub fn org_name_valid(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed.chars().count() <= 64
}

/// Memberships sorted by name (case-insensitive), deduped by organization id.
pub fn sort_memberships(mut orgs: Vec<OrgRow>) -> Vec<OrgRow> {
    orgs.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    orgs.dedup_by(|a, b| a.organization_id == b.organization_id);
    orgs
}

// ---------------------------------------------------------------------------
// AppState entity
// ---------------------------------------------------------------------------

/// A composer send whose doc command is queued but not yet executed by the
/// chat's host device — cleared when the host writes the user message back
/// into the transcript (same client-minted id as the [`AppState::echoes`]
/// dedup); past [`UNDELIVERED_GRACE_MS`] it surfaces as the explicit
/// failed/retry state instead.
#[derive(Debug, Clone)]
struct PendingSend {
    message_id: String,
    started: DateTime<Utc>,
}

/// How long an unadopted send reads as Working/Sending (or Queued when the
/// path is degraded) before flipping to the EXPLICIT failed state with a
/// retry affordance. The old 30s overlay silently expired back to Idle with
/// no visible trace of the send at all — the exact hole the 2026-08-19
/// incident fell into.
pub const UNDELIVERED_GRACE_MS: i64 = 120_000;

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

/// Pins [`clock_now`] on this test thread until dropped.
#[cfg(test)]
pub(crate) struct TestClock;

#[cfg(test)]
impl TestClock {
    pub(crate) fn start(now: DateTime<Utc>) -> Self {
        let clock = Self;
        clock.set(now);
        clock
    }

    pub(crate) fn set(&self, now: DateTime<Utc>) {
        TEST_CLOCK.with(|clock| clock.set(Some(now)));
    }
}

#[cfg(test)]
impl Drop for TestClock {
    fn drop(&mut self) {
        TEST_CLOCK.with(|clock| clock.set(None));
    }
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

/// The new-session canvas's project/device pick, see [`AppState::canvas_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CanvasTarget {
    space: Option<String>,
    no_project: bool,
    device: Option<String>,
}

/// Local archive intent stays visible until both the RPC and registry agree.
struct PendingChatArchive {
    request_id: u64,
    archived: bool,
    authoritative: bool,
    observed: bool,
    accepted: bool,
}

/// How long a row removed here stays hidden from older queue frames.
const REMOVED_QUEUED_GRACE_MS: i64 = 10_000;
/// How long a sent queued row stays hidden when no newer queue read
/// confirms it is gone (a chat whose queue isn't being read).
const DISPATCHED_QUEUED_GRACE_MS: i64 = 10 * 60_000;
/// How long an echo a transcript frame confirmed comes back if a newer
/// transcript copy lacks its message.
const CONFIRMED_ECHO_GRACE_MS: i64 = 30_000;

/// A message the user queued in a cloud chat, shown in the queue the moment
/// it is sent and replaced by the server's row (same queue id) once listed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OptimisticQueued {
    pub item: zuse_doc::QueuedMessage,
    /// The transcript id the message takes when it is sent.
    pub message_id: String,
    pub state: OptimisticState,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OptimisticState {
    /// On its way to the server.
    Sending,
    /// Saved by the server at this time (epoch ms).
    Saved(i64),
    /// Not sent; the row offers Retry and Remove.
    Failed(String),
}

/// Root application state. Reducer methods (`apply_*`, [`Self::session_for`], …)
/// are plain `&mut self` functions so tests construct the struct directly; gpui
/// glue ([`Self::bootstrap`], [`Self::select_chat`]) layers subscriptions on top.
pub struct AppState {
    pub zappers: Vec<zuse_protocol::zappers::Zapper>,
    zapper_watches: HashMap<String, Task<()>>,
    /// Devices whose Zapper list has arrived since the runtime started.
    zappers_loaded: HashSet<String>,
    /// When the Zapper watches started, bounding how long unloaded lists
    /// may hide `zapper-` conversations.
    zappers_watching_since: Option<std::time::Instant>,
    pub connection: ConnectionStatus,
    /// An attached remote workspace remains readable during transport recovery.
    pub(crate) remote_reconnecting: bool,
    boot_attempt: BootAttempt,
    /// Fixed data boundary of the attached engine. Authentication may change
    /// in place, but changing this scope requires assembling a new runtime.
    pub workspace_scope: Option<WorkspaceScope>,
    /// Auth stream value; `None` until the engine reports one (M4).
    pub auth: Option<AuthState>,
    /// Account identity for cloud features, independent of device/workspace auth.
    pub cloud_account: Option<serde_json::Value>,
    cloud_sidebar: cloud_sidebar::Catalog,
    /// The signed-in account's Cloud subscription; see [`Self::cloud_access`].
    cloud_plan: cloud_plan::Plan,
    pub devices: Vec<Device>,
    pub project_creations: HashMap<String, Vec<zuse_protocol::project_creation::ProjectCreation>>,
    project_creation_watches: HashMap<String, Task<()>>,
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
    /// Created conversations awaiting their first registry watch frame.
    pub(crate) pending_thread_conversations: HashMap<String, Chat>,
    pub(crate) runtime_generation: u64,
    pending_chat_archives: HashMap<String, PendingChatArchive>,
    next_archive_request_id: u64,
    pub(crate) chat_configuration: crate::chat_configuration::ChatConfiguration,
    /// Fork RPC may arrive ahead of its registry row on a remote device.
    pending_side_chat: Option<Chat>,
    /// `pending_side_chat` was started by hand and nothing has minted it:
    /// no registry row, no doc, until its first send.
    unsaved_side_chat: bool,
    /// A cloud conversation the server registered that the computer has not
    /// installed yet (it does on its first run): kept in the list until the
    /// computer's own list has it, so its selection survives attaching.
    pub(crate) pending_cloud_conversation: Option<Chat>,
    pub sessions: Vec<Session>,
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
    /// This state renders a cloud computer's chat: its engine runs on that
    /// computer, so the paths it names are never on this desktop's disk even
    /// though they match the engine's own device id.
    pub(crate) hosted_on_cloud_computer: bool,
    /// Wake requests for this cloud computer from views that need it awake
    /// (a file tab opened while it sleeps). The conversation that owns the
    /// computer answers each new request once.
    pub(crate) cloud_wake_requests: u64,
    /// Why the last wake did not bring the computer up; the next request
    /// clears it.
    pub(crate) cloud_wake_failure: Option<gpui::SharedString>,
    /// The conversation that owns this cloud computer reports it running.
    /// Its tools may still be unconnected (the connection is opening, or
    /// closed meanwhile): a file waiting on it is loading, never waking.
    pub(crate) cloud_computer_online: bool,
    initial_cloud_chat: Option<String>,
    pub(crate) pending_cloud_resume: Option<(String, String, bool)>,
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
    /// Joined transcript of the selected chat (continuations folded engine-side).
    pub transcript: Vec<SessionMessageEntry>,
    /// The selected chat's pending-message queue — what was typed while the
    /// agent was busy, in the order it will be sent. Device-agnostic: the
    /// chat's doc holds them (every device sees the same queue).
    pub queue: Vec<zuse_doc::QueuedMessage>,
    pub(crate) cloud_queue_revisions: HashMap<(String, String), i64>,
    /// Why a cloud chat's queue isn't sending (its first row waits), as the
    /// server reports it: `(chat id, code)`. A runtime update or Update
    /// computer shows as a status above the composer.
    pub(crate) cloud_queue_error: Option<(String, String)>,
    /// The queue the chat's host last reported; [`Self::queue`] adds the
    /// messages this app sent that it doesn't list yet.
    host_queue: Vec<zuse_doc::QueuedMessage>,
    /// When the read behind [`Self::host_queue`] was sent (epoch millis),
    /// for the chat it belongs to; `None` when its read time is unknown.
    host_queue_at: Option<i64>,
    /// Cloud messages queued from this app, per chat, until the server's
    /// queue lists them (see [`OptimisticQueued`]).
    optimistic_queue: HashMap<String, Vec<OptimisticQueued>>,
    /// Rows this app just removed, by id and removal time: a queue frame
    /// read before the removal can't bring them back.
    removed_queued: HashMap<String, i64>,
    /// The transcript message id of each row the cloud queue lists, by queue
    /// id. A cloud row's queue id differs from the message it sends.
    queued_message_ids: HashMap<String, String>,
    /// Queued rows whose message reached the transcript (sent), by id and
    /// when: they leave the queue at once and a queue read sent before that
    /// can't list them again.
    dispatched_queued: HashMap<String, i64>,
    /// Whether Stop holds the chat's queue, as its host reports it:
    /// `(chat id, paused)`. Hosts that don't report it leave this unset.
    queue_paused: Option<(String, bool)>,
    pub context_usage: Option<zuse_protocol::ContextUsage>,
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
    /// Changes whenever an input of [`Self::file_link_roots`] does — chat
    /// rows, projects, this device's id — so views can memoize the roots.
    pub(crate) link_roots_revision: u64,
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
    pub(crate) desktop_analytics: zuse_analytics::desktop::Lifecycle,
    desktop_events: Option<tokio::sync::mpsc::Sender<DesktopAnalyticsMessage>>,
    pub(crate) desktop_epoch: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    desktop_delivery: Option<Task<()>>,
    watch_tasks: Vec<Task<()>>,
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
    sub_watch_tasks: HashMap<String, Task<()>>,
}

/// Text/reasoning growth changes the transcript without changing session
/// status, tools, navigation, or composer state. Keep those frames local to
/// the affected transcript instead of rebuilding every app-state observer.
pub(crate) struct TranscriptTextChanged {
    pub doc_id: String,
}

impl gpui::EventEmitter<TranscriptTextChanged> for AppState {}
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

fn is_text_append(frame: &TranscriptFrame) -> bool {
    matches!(frame, TranscriptFrame::Delta { upsert, append, remove, .. }
        if upsert.is_empty() && remove.is_empty() && !append.is_empty())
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
        Self {
            zappers: Vec::new(),
            zapper_watches: HashMap::new(),
            zappers_loaded: HashSet::new(),
            zappers_watching_since: None,
            connection: ConnectionStatus::Connecting,
            remote_reconnecting: false,
            boot_attempt: BootAttempt::default(),
            workspace_scope: None,
            auth: None,
            cloud_account: None,
            cloud_sidebar: Default::default(),
            cloud_plan: Default::default(),
            devices: Vec::new(),
            project_creations: HashMap::new(),
            project_creation_watches: HashMap::new(),
            device_presentation: None,
            session_presence_presentation: Vec::new(),
            connectivity: zuse_protocol::Connectivity::default(),
            connectivity_observed: false,
            spaces: Vec::new(),
            chats: Vec::new(),
            pending_thread_conversations: HashMap::new(),
            runtime_generation: 0,
            pending_chat_archives: HashMap::new(),
            next_archive_request_id: 0,
            chat_configuration: Default::default(),
            pending_side_chat: None,
            unsaved_side_chat: false,
            pending_cloud_conversation: None,
            sessions: Vec::new(),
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
            hosted_on_cloud_computer: false,
            cloud_wake_requests: 0,
            cloud_wake_failure: None,
            cloud_computer_online: false,
            initial_cloud_chat: None,
            selected_chat: None,
            pending_cloud_resume: None,
            transcript: Vec::new(),
            queue: Vec::new(),
            cloud_queue_revisions: HashMap::new(),
            cloud_queue_error: None,
            host_queue: Vec::new(),
            host_queue_at: None,
            optimistic_queue: HashMap::new(),
            removed_queued: HashMap::new(),
            queued_message_ids: HashMap::new(),
            dispatched_queued: HashMap::new(),
            queue_paused: None,
            context_usage: None,
            transcript_replayed: false,
            transcript_history: NativeHistory::default(),
            transcript_baselines: HashMap::new(),
            transcript_cache: Default::default(),
            prepared_transcripts: HashMap::new(),
            transcript_revision: 0,
            link_roots_revision: 0,
            echoes: HashMap::new(),
            confirmed_echoes: HashMap::new(),
            pending_sends: HashMap::new(),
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
            desktop_analytics: Default::default(),
            desktop_events: None,
            desktop_epoch: Default::default(),
            desktop_delivery: None,
            watch_tasks: Vec::new(),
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
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let local = self.local_device_id.clone();
        let target = device.clone();
        let task = cx.spawn(async move |this, cx| {
            let params = if local.as_deref() == Some(target.as_str()) {
                serde_json::json!({})
            } else {
                serde_json::json!({"targetDeviceId": target})
            };
            loop {
                match engine
                    .client()
                    .subscribe_scoped(zuse_protocol::project_creation::WATCH, params.clone())
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            if let Ok(operations) = serde_json::from_value::<
                                Vec<zuse_protocol::project_creation::ProjectCreation>,
                            >(value)
                            {
                                if this
                                    .update(cx, |state, cx| {
                                        if state.project_creations.get(&target) != Some(&operations)
                                        {
                                            state
                                                .project_creations
                                                .insert(target.clone(), operations);
                                            cx.notify();
                                        }
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                    Err(zuse_rpc::RpcError::UnknownMethod(_)) => return,
                    Err(_) => {}
                }
                if this.update(cx, |_, _| {}).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        });
        self.project_creation_watches.insert(device, task);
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
            zappers: &self.zappers,
            entries: &self.attention_entries,
            bindings: &self.sidebar_preferences.zapper_bindings,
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

    /// Apply intent synchronously. One worker per chat serializes rapid toggles;
    /// archiving different chats never cancels an earlier request.
    pub(crate) fn begin_chat_archive(&mut self, chat_id: &str, archived: bool) -> Option<u64> {
        let chat = self.chats.iter_mut().find(|chat| chat.id == chat_id)?;
        if chat.archived == archived {
            return None;
        }
        let previous = chat.archived;
        chat.archived = archived;
        self.next_archive_request_id = self.next_archive_request_id.wrapping_add(1);
        let request_id = self.next_archive_request_id;
        if let Some(pending) = self.pending_chat_archives.get_mut(chat_id) {
            pending.archived = archived;
            pending.observed = false;
            // An accepted write has no running worker; start another one.
            if !std::mem::replace(&mut pending.accepted, false) {
                return None;
            }
            pending.request_id = request_id;
        } else {
            self.pending_chat_archives.insert(
                chat_id.to_owned(),
                PendingChatArchive {
                    request_id,
                    archived,
                    authoritative: previous,
                    observed: false,
                    accepted: false,
                },
            );
        }
        Some(request_id)
    }

    /// A restore on another surface supersedes this projection. Its own RPC
    /// and watch updates now own the row, including any failure recovery.
    pub(crate) fn clear_chat_archive_intent(&mut self, chat_id: &str) {
        if let Some(pending) = self.pending_chat_archives.remove(chat_id)
            && let Some(chat) = self.chats.iter_mut().find(|chat| chat.id == chat_id)
        {
            chat.archived = pending.authoritative;
        }
    }

    /// Finish a write, returning newer intent for the same worker to send next.
    pub(crate) fn finish_chat_archive(
        &mut self,
        chat_id: &str,
        request_id: u64,
        sent: bool,
        succeeded: bool,
    ) -> Option<bool> {
        let pending = self.pending_chat_archives.get_mut(chat_id)?;
        if pending.request_id != request_id {
            return None;
        }
        if pending.archived != sent {
            if succeeded {
                pending.authoritative = sent;
            }
            pending.observed = false;
            return Some(pending.archived);
        }
        if succeeded {
            pending.accepted = true;
            if !pending.observed {
                return None;
            }
        } else if let Some(chat) = self.chats.iter_mut().find(|chat| chat.id == chat_id) {
            chat.archived = pending.authoritative;
        }
        self.pending_chat_archives.remove(chat_id);
        None
    }

    /// Reconcile a pending row only with a direct read from its owning host.
    /// An omitted watch row alone may predate creation.
    pub(crate) fn reconcile_pending_thread_conversation(
        &mut self,
        id: &str,
        current: Option<Chat>,
    ) -> bool {
        let Some(pending) = self.pending_thread_conversations.get(id) else {
            return false;
        };
        if current
            .as_ref()
            .is_some_and(|chat| chat.thread_id == pending.thread_id && !chat.archived)
        {
            return false;
        }
        self.pending_thread_conversations.remove(id);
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
        let mut changed = false;
        self.pending_thread_conversations.retain(|id, pending| {
            if chats.iter().any(|chat| &chat.id == id) {
                false
            } else {
                chats.push(pending.clone());
                true
            }
        });
        if let Some(pending) = &self.pending_side_chat {
            if chats.iter().any(|chat| chat.id == pending.id) {
                self.pending_side_chat = None;
                changed = true;
            } else {
                chats.push(pending.clone());
            }
        }
        if let Some(pending) = &self.pending_cloud_conversation {
            if chats.iter().any(|chat| chat.id == pending.id) {
                self.pending_cloud_conversation = None;
            } else {
                chats.push(pending.clone());
            }
        }
        self.pending_chat_archives.retain(|id, pending| {
            let Some(chat) = chats.iter_mut().find(|chat| &chat.id == id) else {
                return false;
            };
            pending.authoritative = chat.archived;
            pending.observed = chat.archived == pending.archived;
            if pending.accepted && pending.observed {
                return false;
            }
            chat.archived = pending.archived;
            true
        });
        self.overlay_chat_configuration(&mut chats);
        sort_chats(&mut chats);
        if !self.chats_synced || self.chats != chats {
            changed = true;
            self.vanished_chats
                .extend(self.chats.iter().map(|chat| chat.id.clone()));
            self.vanished_chats
                .retain(|id| !chats.iter().any(|chat| &chat.id == id));
            self.chats = chats;
            self.link_roots_revision = self.link_roots_revision.wrapping_add(1);
            self.chats_synced = true;
            self.transcript_cache
                .retain(|cached| self.chats.iter().any(|c| c.id == cached.chat_id));
        }
        if let Some(selected) = &self.selected_chat
            && !self.chats.iter().any(|c| &c.id == selected)
        {
            changed = true;
            // Selected chat vanished (deleted elsewhere): drop selection + transcript.
            self.transcript_baselines.remove(selected);
            self.prepared_transcripts.remove(selected);
            self.selected_chat = None;
            self.restore_canvas_target();
            self.transcript.clear();
            self.context_usage = None;
            self.transcript_revision = self.transcript_revision.wrapping_add(1);
            self.transcript_replayed = false;
            self.transcript_history = NativeHistory::default();
            self.transcript_task = None;
            self.queue.clear();
            self.host_queue.clear();
            self.host_queue_at = None;
            self.queue_task = None;
        }
        changed
    }

    pub fn apply_sessions(&mut self, sessions: Vec<Session>) -> bool {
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
        for previous in &self.sessions {
            if zuse_protocol::view::background_work(Some(previous), now) == 0
                || self.selected_chat.as_deref() == Some(previous.chat_id.as_str())
            {
                continue;
            }
            let settled = sessions
                .iter()
                .find(|session| session.chat_id == previous.chat_id)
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

    /// Returns whether the list or the healed selection changed.
    pub fn apply_spaces(&mut self, mut spaces: Vec<Space>) -> bool {
        sort_spaces(&mut spaces);
        let previous_selection = self.selected_space.clone();
        let mut changed = false;
        if !self.spaces_synced || self.spaces != spaces {
            changed = true;
            self.spaces = spaces;
            self.link_roots_revision = self.link_roots_revision.wrapping_add(1);
            self.spaces_synced = true;
        }
        self.heal_space_selection();
        changed || self.selected_space != previous_selection
    }

    /// Whether the selected chat is a Zapper's coordinator, current or earlier.
    /// These run in the Zapper's own folder, with no repository or checkout.
    pub fn selected_chat_is_zapper_coordinator(&self) -> bool {
        self.selected_chat.as_ref().is_some_and(|chat| {
            self.zappers.iter().any(|z| {
                &z.coordinator_chat_id == chat || z.previous_coordinator_chats.contains(chat)
            })
        })
    }

    pub fn chat_is_archived(&self, chat_id: &str) -> bool {
        self.chats.iter().any(|c| c.id == chat_id && c.archived)
    }

    /// Whether the selected chat is a Zapper thread still waiting for the
    /// worktree its first run creates. Until then its folder is the main repo.
    pub fn selected_chat_awaits_zapper_worktree(&self) -> bool {
        self.selected_chat.as_ref().is_some_and(|id| {
            self.zappers
                .iter()
                .any(|z| z.workers.iter().any(|w| &w.chat_id == id))
                && self
                    .chats
                    .iter()
                    .find(|c| &c.id == id)
                    .is_none_or(|c| c.branch.is_none())
        })
    }

    /// Whether a chat belongs under the Zappers section rather than its
    /// project: a Zapper's coordinator or thread, a side chat of one, a
    /// thread a Zapper started in any state (running, finished, released,
    /// stopped or archived), or a coordinator id the Zapper list hasn't
    /// reported yet (the list still loading after a reconnect).
    pub fn zapper_hides_chat(&self, chat: &Chat) -> bool {
        use zuse_protocol::presentation::zapper_panel::{zapper_chat_id, zapper_keeps_chat};
        if zapper_keeps_chat(
            &self.zappers,
            &chat.id,
            chat.parent_chat_id.as_deref(),
            chat.thread_id.as_deref(),
        ) {
            return true;
        }
        if !zapper_chat_id(&chat.id) {
            return false;
        }
        // A coordinator conversation of a deleted Zapper rejoins its project
        // once every watched device's Zapper list is in (any of them may own
        // it). Lists that never arrive (no Zapper support, failing watches)
        // stop hiding anything after a short grace.
        let fresh = (Utc::now() - chat.created_at).num_minutes() < 5;
        let loading = !self
            .zapper_watches
            .keys()
            .all(|device| self.zappers_loaded.contains(device))
            && self
                .zappers_watching_since
                .is_some_and(|since| since.elapsed() < std::time::Duration::from_secs(30));
        fresh || loading
    }

    pub fn apply_zappers(&mut self, zappers: Vec<zuse_protocol::zappers::Zapper>) -> bool {
        if self.zappers == zappers {
            return false;
        }
        zuse_viewport::zapper_avatar::remember_zappers(&zappers);
        self.zappers = zappers;
        true
    }

    fn reconcile_zapper_watches(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.engine.clone() else {
            return;
        };
        if !handle
            .engine_info()
            .supports(zuse_protocol::zappers::CAPABILITY)
        {
            return;
        }
        let local = handle.engine_info().device_id.clone();
        let mut devices: Vec<String> = self.devices.iter().map(|d| d.id.clone()).collect();
        if !devices.contains(&local) {
            devices.push(local);
        }
        self.zapper_watches.retain(|id, _| devices.contains(id));
        for device in devices {
            if self.zapper_watches.contains_key(&device) {
                continue;
            }
            let engine = handle.clone();
            let target = device.clone();
            let task = cx.spawn(async move |this, cx| {
                loop {
                    let mut stream = match engine
                        .client()
                        .subscribe_scoped(
                            zuse_protocol::control::WATCH_ZAPPERS,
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
                        let Ok(zappers) =
                            serde_json::from_value::<Vec<zuse_protocol::zappers::Zapper>>(value)
                        else {
                            continue;
                        };
                        if this
                            .update(cx, |state, cx| {
                                state.zappers.retain(|z| z.config.home_device_id != target);
                                state.zappers.extend(zappers);
                                state.zappers_loaded.insert(target.clone());
                                state
                                    .zappers
                                    .sort_by(|a, b| a.config.name.cmp(&b.config.name));
                                cx.notify();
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
            self.zappers_watching_since
                .get_or_insert_with(std::time::Instant::now);
            self.zapper_watches.insert(device, task);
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
        let on_this_device = |device: &str| !self.hosted_on_cloud_computer && same_device(device);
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
    /// A cloud chat's computer is asleep (or still connecting): its files
    /// can only be read once it is woken.
    pub(crate) fn cloud_computer_asleep(&self) -> bool {
        self.hosted_on_cloud_computer && self.engine().is_none()
    }

    /// Ask the conversation that owns this cloud computer to wake it.
    pub(crate) fn request_cloud_wake(&mut self, cx: &mut Context<Self>) {
        self.cloud_wake_requests = self.cloud_wake_requests.wrapping_add(1);
        self.cloud_wake_failure = None;
        cx.notify();
    }

    pub(crate) fn chat_is_local(&self, chat_id: &str) -> bool {
        if self.hosted_on_cloud_computer {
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
        // The pending side chat's copy is what `apply_chats` re-inserts and
        // what an unsaved one is minted from.
        if let Some(chat) = self
            .pending_side_chat
            .as_mut()
            .filter(|chat| chat.id == chat_id)
        {
            chat.config = Some(config.clone());
        }
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.config = Some(config);
        }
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
    /// workspace is reconnecting, or the chat's device stopped checking in.
    /// Its transcript is a cached copy until the device returns.
    pub fn chat_device_offline(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        if self.remote_reconnecting {
            return true;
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

    pub fn apply_cloud_account(&mut self, value: serde_json::Value) -> bool {
        if self.cloud_account.as_ref() == Some(&value) {
            return false;
        }
        let scope_changed = self
            .cloud_account
            .as_ref()
            .map(|old| (&old["user"]["id"], &old["orgId"]))
            != Some((&value["user"]["id"], &value["orgId"]));
        if scope_changed {
            self.clear_cloud_sidebar();
        }
        self.cloud_account = Some(value);
        true
    }

    /// The signed-in cloud account. Local-only builds treat every profile as
    /// signed out, so cloud workspaces, plugins and cloud history stay hidden
    /// even when an earlier build left an account signed in.
    pub fn cloud_user_id(&self) -> Option<&str> {
        if !zuse_viewport::cloud_gate::enabled() {
            return None;
        }
        self.cloud_account.as_ref()?["user"]["id"].as_str()
    }

    pub fn cloud_organization_id(&self) -> Option<&str> {
        self.cloud_account.as_ref()?["orgId"].as_str()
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
    /// the queue, whether this app or the server listed it.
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
        let text_doc = self
            .selected_chat
            .as_ref()
            .filter(|id| {
                is_text_append(&frame)
                    && !self.pending_sends.contains_key(*id)
                    && self.pending_echoes().is_empty()
            })
            .cloned();
        let result = self.apply_transcript_frame(frame);
        if let Some(doc_id) = text_doc.filter(|_| result.is_ok()) {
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
        self.receive_transcript_frame(update.frame, cx)?;
        if let (Some(doc_id), Some(baseline)) = (&self.selected_chat, update.replay_baseline) {
            self.transcript_baselines
                .insert(doc_id.clone(), Arc::new(baseline));
        }
        if self.context_usage != update.context_usage {
            self.context_usage = update.context_usage;
            cx.notify();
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
        let Some(handle) = self.engine.clone() else {
            return;
        };
        self.sub_transcripts.entry(doc_id.clone()).or_default();
        let history = self.sub_history.entry(doc_id.clone()).or_default();
        history.generation = uuid::Uuid::new_v4();
        let task = spawn_subagent_watch(cx, handle, doc_id.clone(), history.generation);
        self.sub_watch_tasks.insert(doc_id, task);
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

    /// Drop a cloud message that only the server's admission record shows
    /// (it never reached the transcript) — it was discarded or retried.
    pub(crate) fn remove_admission_message(&mut self, chat_id: &str, message_id: &str) {
        self.remove_echo(chat_id, message_id);
        let previous_len = self.transcript.len();
        self.transcript.retain(|entry| {
            entry.id != message_id
                || !entry.parts.iter().any(|part| {
                    matches!(part, zuse_model::MessagePart::Text { id, .. } if id.starts_with("admission:"))
                })
        });
        if self.transcript.len() != previous_len {
            self.prepared_transcripts.remove(chat_id);
            self.transcript_revision = self.transcript_revision.wrapping_add(1);
        }
    }

    /// Composer send fired: overlay the chat as Working until the host writes
    /// the user message back into the transcript (or the TTL lapses). A remote
    /// send has no live session row until the host drains the queued command —
    /// that gap read as "no live run" and flashed the Completed dot, and any
    /// phantom Working→Idle edge in it rang the done-chime on send (user
    /// report 2026-08-05).
    pub fn begin_pending_send(&mut self, chat_id: &str, message_id: &str, now: DateTime<Utc>) {
        self.pending_sends.insert(
            chat_id.to_string(),
            PendingSend {
                message_id: message_id.to_string(),
                started: now,
            },
        );
    }

    /// Send failed — drop the overlay so the dot tells the truth again. Only
    /// removes the overlay this message started: a quick resend must not lose
    /// its own overlay to the first send's failure cleanup.
    pub fn end_pending_send(&mut self, chat_id: &str, message_id: &str) {
        if self
            .pending_sends
            .get(chat_id)
            .is_some_and(|p| p.message_id == message_id)
        {
            self.pending_sends.remove(chat_id);
        }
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
            now.signed_duration_since(p.started).num_milliseconds() <= UNDELIVERED_GRACE_MS
                || self.chat_delivery_degraded(chat_id)
        })
    }

    /// The send has sat unadopted past the grace window: surface the
    /// EXPLICIT failed state ("Not delivered — retry") instead of either
    /// faking progress or silently forgetting the send ever happened.
    pub fn send_undelivered(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        self.pending_sends.get(chat_id).is_some_and(|p| {
            now.signed_duration_since(p.started).num_milliseconds() > UNDELIVERED_GRACE_MS
        })
    }

    /// Retry pressed: restart the grace clock so the overlay returns to its
    /// Sending/Queued phase while the re-kicked delivery runs.
    pub fn retry_pending_send(&mut self, chat_id: &str, now: DateTime<Utc>) {
        if let Some(p) = self.pending_sends.get_mut(chat_id) {
            p.started = now;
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
                now.signed_duration_since(p.started).num_milliseconds() <= UNDELIVERED_GRACE_MS
                    || self.chat_delivery_degraded(chat_id)
            })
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
        }
    }

    /// A send the host held for the next turn shows as its queue row, not
    /// as an echo: drop echoes (and the pending-send overlay) for queued ids.
    pub fn apply_queue(&mut self, items: Vec<zuse_doc::QueuedMessage>) {
        self.apply_queue_read(items, None);
    }

    /// [`Self::apply_queue`] for a read sent at `read_at` (epoch millis). A
    /// message saved here leaves the queue by omission only when a read sent
    /// after its save no longer lists it; an older read, or one whose time is
    /// unknown, never drops it.
    pub fn apply_queue_read(&mut self, items: Vec<zuse_doc::QueuedMessage>, read_at: Option<i64>) {
        self.apply_cloud_queue_read(items, HashMap::new(), read_at);
    }

    /// [`Self::apply_queue_read`] for a cloud queue, whose rows name the
    /// transcript message each one sends (`message_ids`, by queue id): a row
    /// whose message is already in the transcript was sent and isn't shown,
    /// however late the read that still lists it.
    pub(crate) fn apply_cloud_queue_read(
        &mut self,
        items: Vec<zuse_doc::QueuedMessage>,
        message_ids: HashMap<String, String>,
        read_at: Option<i64>,
    ) {
        // A read that doesn't name a listed row's message (a saved snapshot)
        // keeps what an earlier read said.
        self.queued_message_ids.extend(message_ids);
        self.queued_message_ids
            .retain(|id, _| items.iter().any(|row| &row.id == id));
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
            }
        }
        self.host_queue = items;
        self.host_queue_at = read_at;
        self.rebuild_queue();
    }

    /// [`Self::queue`]: the host's rows, minus rows just removed here, then
    /// this app's queued cloud messages the host doesn't list yet, in the
    /// order they were sent. A message leaves the optimistic list once the
    /// host lists it, or, after the server saved it, once a queue read sent
    /// after the save no longer has it (claimed or sent). Without such a
    /// read it stays: no timer drops a queued message.
    ///
    /// A queued row whose message is in the transcript was sent: it leaves
    /// the queue at once, listed by the host or not, and stays out until a
    /// queue read sent after that agrees. A cloud queue may only be re-read
    /// on an interval, so its last read can still list a message its
    /// computer is already answering.
    fn rebuild_queue(&mut self) {
        let now = chrono::Utc::now().timestamp_millis();
        self.removed_queued
            .retain(|_, at| now - *at < REMOVED_QUEUED_GRACE_MS);
        let transcript = &self.transcript;
        // Newest first: a message just sent is at the end.
        let sent = |message: &str| transcript.iter().rev().any(|entry| entry.id == message);
        for row in &self.host_queue {
            if self
                .queued_message_ids
                .get(&row.id)
                .is_some_and(|message| sent(message))
            {
                self.dispatched_queued.entry(row.id.clone()).or_insert(now);
            }
        }
        if let Some(chat) = self.selected_chat.as_deref()
            && let Some(rows) = self.optimistic_queue.get(chat)
        {
            for row in rows.iter().filter(|row| sent(&row.message_id)) {
                self.dispatched_queued
                    .entry(row.item.id.clone())
                    .or_insert(now);
            }
        }
        let host = &self.host_queue;
        let host_at = self.host_queue_at;
        // A sent row is forgotten once a read sent after it no longer lists it.
        self.dispatched_queued.retain(|id, at| {
            host.iter().any(|row| &row.id == id)
                || (host_at.is_none_or(|read| read <= *at)
                    && now - *at < DISPATCHED_QUEUED_GRACE_MS)
        });
        let removed = &self.removed_queued;
        let dispatched = &self.dispatched_queued;
        let hidden = |id: &str| removed.contains_key(id) || dispatched.contains_key(id);
        let mut queue: Vec<_> = host
            .iter()
            .filter(|row| !hidden(&row.id))
            .cloned()
            .collect();
        if let Some(chat) = self.selected_chat.as_deref()
            && let Some(rows) = self.optimistic_queue.get_mut(chat)
        {
            rows.retain(|row| {
                if dispatched.contains_key(&row.item.id)
                    || host.iter().any(|item| item.id == row.item.id)
                {
                    return false;
                }
                match row.state {
                    OptimisticState::Saved(at) => host_at.is_none_or(|read| read < at),
                    _ => true,
                }
            });
            queue.extend(
                rows.iter()
                    .filter(|row| !hidden(&row.item.id))
                    .map(|row| row.item.clone()),
            );
        }
        if self.queue != queue {
            self.queue = queue;
        }
    }

    /// Show a message the user just queued in a cloud chat at once.
    pub(crate) fn push_optimistic_queued(&mut self, chat_id: &str, row: OptimisticQueued) {
        let rows = self.optimistic_queue.entry(chat_id.to_owned()).or_default();
        if let Some(existing) = rows.iter_mut().find(|r| r.item.id == row.item.id) {
            existing.state = row.state;
        } else {
            rows.push(row);
        }
        self.rebuild_queue();
    }

    /// The server's answer for an optimistic row: saved, or not sent.
    pub(crate) fn set_optimistic_queued(
        &mut self,
        chat_id: &str,
        id: &str,
        state: OptimisticState,
    ) {
        if let Some(row) = self
            .optimistic_queue
            .get_mut(chat_id)
            .and_then(|rows| rows.iter_mut().find(|row| row.item.id == id))
        {
            row.state = state;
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

    /// Why the selected cloud chat's queue waits, while it has rows.
    pub(crate) fn selected_cloud_queue_error(&self) -> Option<&str> {
        let (chat, code) = self.cloud_queue_error.as_ref()?;
        (self.selected_chat.as_deref() == Some(chat.as_str()) && !self.queue.is_empty())
            .then_some(code.as_str())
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
            .filter(|c| !c.archived && c.is_top_level())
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

    fn current_canvas_target(&self) -> CanvasTarget {
        CanvasTarget {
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

    /// Pick the composer's target device. Keeps the project pick consistent:
    /// it moves to the project's checkout on the new device, else the first
    /// project there, else "no project".
    pub fn select_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        let moving = self
            .selected_space_row()
            .filter(|s| s.device_id != device_id);
        if let Some(space) = moving {
            let first = self
                .project_members(space)
                .into_iter()
                .find(|s| s.device_id == device_id)
                .or_else(|| {
                    self.spaces_sorted()
                        .into_iter()
                        .find(|s| s.device_id == device_id)
                })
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
            .filter(|c| !self.zapper_hides_chat(c))
            .collect();
        sort_tabs(&mut chats);
        chats
    }

    pub fn device_name(&self, device_id: &str) -> Option<&str> {
        self.devices
            .iter()
            .find(|d| d.id == device_id)
            .map(|d| d.name.as_str())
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

    /// Full display status for a chat (tab dots, Active list). A send in
    /// flight ([`Self::begin_pending_send`]) reads as Working — the queued
    /// command is as good as running.
    pub fn display_status_for(&self, chat: &Chat, now: DateTime<Utc>) -> ChatIndicator {
        if self.send_pending(&chat.id, now) {
            return ChatIndicator::Working;
        }
        match display_status(chat, self.session_for(&chat.id), now) {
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
            // Zappers list their own threads; projects don't repeat them.
            .filter(|(_, chat)| !self.zapper_hides_chat(chat))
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
    /// Zapper captains and workers retain their own sidebar section.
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
                // A coordinator stays with its Zapper until Standard releases it
                // (`zapper_hides_chat`); a true orphan is then a regular root.
                live_space
                    && in_filter(chat)
                    && !(zuse_protocol::attention::coordinator_shaped(&chat.id)
                        && self.zapper_hides_chat(chat))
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

    /// Staleness-checked status dot for a chat row. A send in flight reads as
    /// Working (see [`Self::display_status_for`]).
    pub fn indicator_for(&self, chat_id: &str, now: DateTime<Utc>) -> Indicator {
        if self.send_pending(chat_id, now) {
            return Indicator::Working;
        }
        effective_indicator(self.session_for(chat_id), now)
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
        let grace = self.pending_sends.values().map(|pending| {
            pending.started + chrono::TimeDelta::milliseconds(UNDELIVERED_GRACE_MS + 1)
        });
        stale.chain(offline).chain(grace)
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

    pub fn selected_chat_row(&self) -> Option<&Chat> {
        let id = self.selected_chat.as_deref()?;
        self.chats.iter().find(|c| c.id == id)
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

    #[cfg(test)]
    pub(crate) fn start_test_desktop_delivery(&mut self, cx: &mut Context<Self>) {
        if let Some(engine) = self.engine.clone() {
            self.start_desktop_delivery(engine, cx);
        }
    }

    pub(crate) fn start_desktop_delivery(&mut self, engine: EngineHandle, cx: &mut Context<Self>) {
        *self.desktop_epoch.lock().unwrap() = None;
        self.desktop_delivery = None;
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

    pub fn engine(&self) -> Option<&EngineHandle> {
        self.engine.as_ref()
    }

    #[cfg(any(test, feature = "image-links-fixture"))]
    pub(crate) fn set_test_engine(&mut self, handle: EngineHandle) {
        self.engine = Some(handle);
    }

    /// Drop every account-scoped view and subscription after its runtime has
    /// stopped. The next bootstrap must never render rows from the previous
    /// account while the local profile is opening.
    pub fn prepare_runtime_replacement(&mut self, cx: &mut Context<Self>) {
        self.runtime_generation = self.runtime_generation.wrapping_add(1);
        if let Some(engine) = &self.engine {
            Self::retire_this_computer_engine(engine, cx);
        }
        self.zappers.clear();
        self.zapper_watches.clear();
        self.zappers_loaded.clear();
        self.zappers_watching_since = None;
        self.engine = None;
        *self.desktop_epoch.lock().unwrap() = None;
        self.desktop_events = None;
        self.desktop_delivery = None;
        self.chat_configuration = Default::default();
        self.watch_tasks.clear();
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
        self.pending_thread_conversations.clear();
        self.pending_chat_archives.clear();
        self.pending_side_chat = None;
        self.unsaved_side_chat = false;
        self.sessions.clear();
        self.background_settled.clear();
        self.clear_sidebar_preferences();
        self.session_presentation = None;
        self.selected_space = None;
        self.no_project = false;
        self.selected_device = None;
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
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.transcript_replayed = false;
        self.transcript_history = NativeHistory::default();
        self.sub_watch_tasks.clear();
        self.sub_transcripts.clear();
        self.sub_history.clear();
        self.echoes.clear();
        self.confirmed_echoes.clear();
        self.optimistic_queue.clear();
        self.removed_queued.clear();
        self.queued_message_ids.clear();
        self.dispatched_queued.clear();
        self.queue_paused = None;
        self.pending_sends.clear();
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
        let source = parent.read(cx);
        let engine = source.engine.clone();
        let mut state = Self::new();
        state.chats = source.chats.clone();
        if !state.chats.iter().any(|c| c.id == chat.id) {
            state.chats.push(chat.clone());
        }
        state.spaces = source.spaces.clone();
        state.devices = source.devices.clone();
        state.data_dir = source.data_dir.clone();
        state.auto_selected = true;
        state.pending_side_chat = Some(chat.clone());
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
        self.unsaved_side_chat
            && self
                .pending_side_chat
                .as_ref()
                .is_some_and(|chat| chat.id == chat_id)
    }

    /// The `Mutate createChat` params that mint the unsaved side chat
    /// `chat_id` on its first send; `None` once it exists.
    pub(crate) fn unsaved_side_chat_create(&self, chat_id: &str) -> Option<serde_json::Value> {
        if !self.is_unsaved_side_chat(chat_id) {
            return None;
        }
        let chat = self.pending_side_chat.as_ref()?;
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

    /// The connection came back: resubscribe the open chat at once instead
    /// of waiting out the watch's retry backoff. Its opening frame (a resume
    /// whose digest must match, else a full snapshot) replaces every entry,
    /// so tool calls and thoughts that settled while it was down update too.
    pub(crate) fn restart_chat_watches(&mut self, cx: &mut Context<Self>) {
        if self.transcript_task.is_none() {
            return;
        }
        let Some(chat_id) = self.selected_chat.clone() else {
            return;
        };
        tracing::info!(%chat_id, "connection restored; resubscribing chat");
        self.start_chat_watches(chat_id, cx);
    }

    fn start_chat_watches(&mut self, chat_id: String, cx: &mut Context<Self>) {
        // An offline computer shows a chat as cached rather than waiting on
        // it; a frame that arrives after it reconnects replaces it.
        if self.computer_offline() {
            self.transcript_replayed = true;
        }
        let Some(handle) = self.engine.clone() else {
            return;
        };
        self.transcript_history.generation = uuid::Uuid::new_v4();
        self.transcript_task = Some(spawn_transcript_watch(
            cx,
            handle.clone(),
            chat_id.clone(),
            self.transcript_history.generation,
        ));
        if handle
            .engine_info()
            .supports(zuse_protocol::capabilities::MESSAGE_QUEUE_V1)
        {
            self.queue_task = Some(spawn_queue_watch(cx, handle, chat_id));
        }
    }

    // ---- gpui glue ----

    /// Kick off (or retry) the engine bootstrap: probe → connect-or-embed on
    /// tokio, then attach subscriptions. Safe to call again after `Failed`.
    pub fn bootstrap(state: Entity<AppState>, config: EngineBootConfig, cx: &mut App) {
        let data_dir = config.data_dir.clone();
        let remote = targets_remote_computer(&config);
        let started = state.update(cx, |s, cx| {
            if s.boot_attempt.in_flight {
                return false;
            }
            s.boot_attempt.in_flight = true;
            if remote {
                s.boot_attempt.remote = Some(config.clone());
            }
            // A computer already shown offline stays that way while the next
            // attempt runs, rather than blanking to a loading state.
            if !(remote && matches!(s.connection, ConnectionStatus::Failed(_))) {
                s.connection = ConnectionStatus::Connecting;
            }
            s.remote_reconnecting = false;
            s.workspace_scope = None;
            s.auth = None;
            s.data_dir = Some(data_dir);
            cx.notify();
            true
        });
        if !started {
            return;
        }
        let boot = Tokio::spawn(cx, EngineHandle::bootstrap(config));
        cx.spawn(async move |cx| {
            let outcome = match boot.await {
                Ok(Ok(handle)) => Ok(handle),
                Ok(Err(err)) => Err((format!("{err:#}"), unreachable_error(&err))),
                Err(join_err) => Err((join_err.to_string(), false)),
            };
            // NB: at the pinned rev `Entity::update(&mut AsyncApp)` returns the
            // closure's value directly (no Result) — AsyncApp implements
            // AppContext like App does.
            state.update(cx, |s, cx| {
                s.boot_attempt.in_flight = false;
                match outcome {
                    Ok(handle) => s.attach_engine(handle, cx),
                    Err((message, unreachable)) => {
                        tracing::error!(%message, "engine bootstrap failed");
                        s.connection = ConnectionStatus::Failed(message);
                        s.boot_attempt.unreachable = unreachable && remote;
                        // Nothing will arrive for an open chat: show what is
                        // cached instead of waiting on it.
                        if s.computer_offline() {
                            s.transcript_replayed = true;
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

    /// A connection attempt is running right now.
    pub(crate) fn connecting_now(&self) -> bool {
        self.boot_attempt.in_flight
    }

    /// This workspace shows a remote computer that isn't connected, from
    /// what it last cached: a live connection reconnecting, or one that
    /// failed to open or was refused.
    pub(crate) fn computer_offline(&self) -> bool {
        self.remote_reconnecting
            || (self.boot_attempt.remote.is_some()
                && matches!(self.connection, ConnectionStatus::Failed(_)))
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

    /// Mark this workspace as a remote computer without opening it.
    #[cfg(test)]
    pub(crate) fn mark_remote_computer(&mut self, config: EngineBootConfig) {
        self.boot_attempt.remote = Some(config);
    }

    /// Try an offline computer again: nudge a live connection's reconnect,
    /// or open it afresh.
    pub(crate) fn retry_computer(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        if s.engine
            .as_ref()
            .is_some_and(|engine| engine.retry_connection())
        {
            return;
        }
        let Some(config) = s.boot_attempt.remote.clone() else {
            return;
        };
        Self::bootstrap(state, config, cx);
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
        self.remote_reconnecting = matches!(status, remote_connection::Status::Reconnecting)
            && matches!(self.gate(), GatePhase::Ready);
        self.connection=match status {
            remote_connection::Status::Ready=>ConnectionStatus::Ready,
            remote_connection::Status::Reconnecting=>ConnectionStatus::Failed("Reconnecting to the selected computer… Local edits are preserved; actions are not resent.".into()),
            remote_connection::Status::Blocked(message)=>ConnectionStatus::Failed(message.clone()),
        };
        if ready {
            self.engine = Some(current);
        }
        true
    }

    /// Retire a cloud computer's execution subscriptions without clearing its
    /// account-owned conversation, transcript, queue or current selection.
    pub(crate) fn detach_cloud_conversation_execution(&mut self, cx: &mut Context<Self>) {
        self.engine = None;
        self.remote_reconnecting = false;
        self.watch_tasks.clear();
        self.transcript_task = None;
        self.change_request_tasks.clear();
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
        self.attach_engine(handle, cx);
        self.select_chat(Some(session), cx);
        cx.notify();
    }

    /// Wire the connected engine: mark Ready and start the standing watches.
    /// Methods the engine doesn't serve yet (chats/devices/auth land with the
    /// workspace doc in M4) fail their subscribe and are skipped gracefully.
    fn attach_engine(&mut self, handle: EngineHandle, cx: &mut Context<Self>) {
        self.remote_reconnecting = false;
        self.boot_attempt.unreachable = false;
        self.project_creation_watches.clear();
        self.project_creations.clear();
        self.reset_configuration_transport();
        self.cloud_account = None;
        self.clear_cloud_sidebar();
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
        self.engine = Some(handle.clone());
        self.start_desktop_delivery(handle.clone(), cx);
        self.watch_project_creations(engine_info.device_id.clone(), cx);
        let mut watch_tasks = Vec::with_capacity(10);
        if let Some(task) = spawn_deferred_engine_watch(cx, handle.clone()) {
            watch_tasks.push(task);
        }
        if let Some(mut status) = handle.inner.remote_status() {
            let active = handle.clone();
            watch_tasks.push(cx.spawn(async move |this, cx| {
                loop {
                    let snapshot = status.borrow_and_update().clone();
                    if this
                        .update(cx, |state, cx| {
                            let was_down = matches!(state.connection, ConnectionStatus::Failed(_));
                            if !state.apply_remote_status(&active, &snapshot) {
                                return;
                            }
                            if matches!(snapshot, remote_connection::Status::Ready) {
                                state.reconcile_configuration_watch(cx);
                                if was_down {
                                    state.restart_chat_watches(cx);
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
        watch_tasks.extend([
            spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_SESSIONS,
                AppState::apply_sessions,
            ),
            spawn_chats_watch(cx, handle.clone()),
            spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_SIDEBAR_PREFERENCES,
                AppState::apply_sidebar_preferences,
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
                methods::WATCH_CONNECTIVITY,
                AppState::apply_connectivity,
            ),
            spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_TRANSFERS,
                AppState::apply_transfers,
            ),
            spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_SPACES,
                AppState::apply_spaces,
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
                handle.controller(),
                methods::CLOUD_ACCOUNT_STATUS,
                AppState::apply_cloud_account,
            ),
            spawn_local_device_probe(cx, handle.clone()),
            cloud_sidebar::spawn(cx, handle.controller()),
            cloud_plan::spawn(cx, handle.controller()),
        ]);
        if supports_harness_updates {
            watch_tasks.push(spawn_watch(
                cx,
                handle.clone(),
                methods::WATCH_HARNESS_UPDATES,
                AppState::apply_harness_updates,
            ));
        }
        self.watch_tasks = watch_tasks;
        self.reconcile_zapper_watches(cx);
        self.reconcile_change_request_watches(cx);
        // EngineInfo is part of the attachment boundary: views must know which
        // data profile they reached before they are allowed to render Ready.
        self.connection = ConnectionStatus::Ready;
        self.reconcile_configuration_watch(cx);
        // Re-subscribe the transcript if a chat was already selected (reconnect path).
        if let Some(chat_id) = self.selected_chat.clone() {
            self.transcript_history.generation = uuid::Uuid::new_v4();
            self.transcript_task = Some(spawn_transcript_watch(
                cx,
                handle.clone(),
                chat_id.clone(),
                self.transcript_history.generation,
            ));
            if handle
                .engine_info()
                .supports(zuse_protocol::capabilities::MESSAGE_QUEUE_V1)
            {
                self.queue_task = Some(spawn_queue_watch(cx, handle, chat_id));
            }
        }
        cx.notify();
    }

    /// Keep sidebar diff sizes live on every device with chats, whichever
    /// panes happen to be open.
    fn reconcile_diff_stat_watches(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.engine.clone() else {
            self.diff_stat_tasks.clear();
            return;
        };
        let local = self.local_device_id.clone();
        let mut targets: HashSet<Option<String>> = self
            .chats
            .iter()
            .filter(|chat| !chat.archived && local.as_deref() != Some(chat.device_id.as_str()))
            .map(|chat| Some(chat.device_id.clone()))
            .collect();
        targets.insert(None);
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
        self.reconcile_diff_stat_watches(cx);
        let Some(handle) = self.engine.clone() else {
            self.change_request_tasks.clear();
            return;
        };
        // Watch even while the sidebar hides pull request badges: a merge
        // is what settles a thread. The badge is hidden where rows render.
        let targets = desired_watch_targets(&self.chats, &self.spaces, |device| {
            !self.change_requests.is_supported(device)
        });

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
            if self.cloud_sidebar_workspace(workspace).is_some() {
                self.pending_deep_link = None;
                self.cloud_deep_link = Some(workspace.to_owned());
                return true;
            }
            if self.cloud_sidebar_stale() || self.cloud_sidebar_loading() {
                return false;
            }
        }
        if self.chats.iter().any(|chat| chat.id == link.chat_id) {
            self.pending_deep_link = None;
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
            self.transcript_replayed = true;
        }
        self.transcript_task = None;
        self.queue.clear();
        self.host_queue.clear();
        self.host_queue_at = None;
        self.queue_task = None;
        if let Some(id) = chat_id.as_deref() {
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
        self.reconcile_configuration_watch(cx);
        cx.notify();
    }

    /// Replace the selected chat's queue subscription without clearing its
    /// current projection. This is used after an optimistic mutation fails:
    /// the authoritative opening frame repairs the local list even though the
    /// document itself did not change and therefore emitted no new frame.
    pub(crate) fn refresh_selected_queue(&mut self, cx: &mut Context<Self>) {
        self.queue_task = None;
        let (Some(chat_id), Some(handle)) = (self.selected_chat.clone(), self.engine.clone())
        else {
            return;
        };
        if handle
            .engine_info()
            .supports(zuse_protocol::capabilities::MESSAGE_QUEUE_V1)
        {
            self.queue_task = Some(spawn_queue_watch(cx, handle, chat_id));
        }
    }

    /// Select a project; the caller (shell) decides which chat to land on.
    /// `Some` clears a "Don't work in a project" opt-out and re-aims the
    /// device pick at the project's host; `None` IS that opt-out.
    pub fn select_space(&mut self, space_id: Option<String>, cx: &mut Context<Self>) {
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

/// Chats watch. Boot selection is the shell's job (it lands on the first
/// restored open tab, device-local state this entity can't see); this task
/// only pumps frames.
fn spawn_chats_watch(cx: &mut Context<AppState>, handle: EngineHandle) -> Task<()> {
    cx.spawn(async move |this, cx| {
        // Resubscribe loop (same contract as the transcript watch): a daemon
        // restart or RPC drop ends the stream, and a bare return here froze
        // the sidebar until app restart — new chats, renames and archives
        // from every device silently stopped arriving.
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
        loop {
            let mut rx = match handle
                .client()
                .subscribe_scoped(methods::WATCH_CHATS, serde_json::json!({"delta":true}))
                .await
            {
                Ok(rx) => rx,
                Err(err) => {
                    tracing::debug!(error = %err, "chats watch unavailable; retrying");
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    cx.background_executor().timer(RETRY_DELAY).await;
                    continue;
                }
            };
            let mut retained = Vec::new();
            while let Some(value) = rx.recv().await {
                if let Err(error) = zuse_protocol::list_delta::apply(&mut retained, &value, "id") {
                    tracing::warn!(error, "chat list delta desync; resubscribing");
                    break;
                }
                let parsed: Vec<Chat> =
                    match serde_json::from_value(serde_json::Value::Array(retained.clone())) {
                        Ok(parsed) => parsed,
                        Err(err) => {
                            tracing::warn!(error = %err, "dropping malformed chats frame");
                            continue;
                        }
                    };
                let alive = this.update(cx, |state, cx| {
                    // Identical re-published lists skip the re-sort fan-out:
                    // watch reconciliation and a whole-shell re-render.
                    let changed = state.apply_chats(parsed);
                    if let Some(id) = state.initial_cloud_chat.clone() {
                        if state.chats.iter().any(|chat| chat.id == id) {
                            state.initial_cloud_chat = None;
                            state.select_chat(Some(id), cx);
                        }
                    }
                    state.reconcile_configuration_watch(cx);
                    let linked = state.apply_pending_deep_link(cx);
                    if changed {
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
            tracing::debug!("chats stream ended; resubscribing");
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            cx.background_executor().timer(RETRY_DELAY).await;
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
        loop {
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
                let published = this.update(cx, |state, cx| {
                    if state.publish_checkout_diff_stats(&diffs) {
                        cx.notify();
                    }
                });
                if published.is_err() {
                    return;
                }
            }
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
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
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
        loop {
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
                    cx.background_executor().timer(RETRY_DELAY).await;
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
                if this
                    .update(cx, |state, cx| {
                        if state.change_requests.store(target.clone(), snapshot) {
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
            cx.background_executor().timer(RETRY_DELAY).await;
        }
    })
}

fn spawn_watch<T: DeserializeOwned + 'static>(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    method: &'static str,
    apply: fn(&mut AppState, T) -> bool,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        // Resubscribe loop: these are the standing Sessions/Devices/Spaces
        // watches — a daemon restart ended the stream and a bare return froze
        // them for the rest of the app's life (remote Working dots staled out
        // to nothing after 45s, and Idle/Completed transitions from other
        // devices never arrived again — "the session never completes").
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
        loop {
            let delta = method == methods::WATCH_SESSIONS;
            let mut rx = match handle
                .client()
                .subscribe_scoped(
                    method,
                    if delta {
                        serde_json::json!({"delta":true})
                    } else {
                        serde_json::json!({})
                    },
                )
                .await
            {
                Ok(rx) => rx,
                Err(err) => {
                    tracing::debug!(method, error = %err, "watch unavailable; retrying");
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    cx.background_executor().timer(RETRY_DELAY).await;
                    continue;
                }
            };
            let mut retained = Vec::new();
            while let Some(value) = rx.recv().await {
                let value = if delta {
                    if let Err(error) =
                        zuse_protocol::list_delta::apply(&mut retained, &value, "chatId")
                    {
                        tracing::warn!(error, "session list delta desync; resubscribing");
                        break;
                    }
                    serde_json::Value::Array(retained.clone())
                } else {
                    value
                };
                let parsed: T = match serde_json::from_value(value) {
                    Ok(parsed) => parsed,
                    Err(err) => {
                        tracing::warn!(method, error = %err, "dropping malformed watch frame");
                        continue;
                    }
                };
                let alive = this.update(cx, |state, cx| {
                    let changed = apply(state, parsed);
                    let linked = state.apply_pending_deep_link(cx);
                    if changed && matches!(method, methods::WATCH_SPACES | methods::WATCH_DEVICES) {
                        state.reconcile_change_request_watches(cx);
                        state.reconcile_zapper_watches(cx);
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
            cx.background_executor().timer(RETRY_DELAY).await;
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

fn spawn_transcript_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    chat_id: String,
    generation: uuid::Uuid,
) -> Task<()> {
    // The scoped subscription cancels even a silent server stream on drop;
    // otherwise a deselected chat would retain its protected sync slot.
    cx.spawn(async move |this, cx| {
        // Outer loop: a delta desync (missed frame) resubscribes immediately
        // and the fresh stream's opening reset heals the copy; a subscribe
        // failure, malformed frame, or stream end retries on a delay. Every
        // path re-enters the loop — a return here freezes the transcript
        // with no banner and no heal short of an app restart (this watch and
        // its engine-side room are the ONLY transcript delivery path). The
        // task itself is dropped by select_chat/apply_chats when the chat is
        // deselected or deleted, so retrying can't outlive relevance.
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
        // Subscribe failures back off to this. A connection that comes back
        // restarts the watch at once (`restart_chat_watches`), so the longer
        // wait only spares a dead connection the 2 s polling and its log.
        const MAX_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(15);
        let mut failures = 0u32;
        'resubscribe: loop {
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
                Ok(rx) => {
                    if failures > 0 {
                        tracing::info!(%chat_id, failures, "transcript watch resubscribed");
                    }
                    failures = 0;
                    rx
                }
                Err(err) => {
                    if failures % 20 == 0 {
                        tracing::warn!(%chat_id, failures, error = %err, "transcript watch failed; retrying");
                    }
                    failures = failures.saturating_add(1);
                    if this.update(cx, |_, _| {}).is_err() {
                        return;
                    }
                    let delay = RETRY_DELAY
                        .saturating_mul(1 << (failures - 1).min(3))
                        .min(MAX_RETRY_DELAY);
                    cx.background_executor().timer(delay).await;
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
                        cx.background_executor().timer(RETRY_DELAY).await;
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
                    continue 'resubscribe;
                }
            }
            // Stream ended: engine restart, RPC drop, or chat purge. Retry;
            // the purge case is cleaned up by apply_chats dropping this task.
            tracing::debug!(%chat_id, "transcript stream ended; resubscribing");
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            cx.background_executor().timer(RETRY_DELAY).await;
        }
    })
}

/// The selected chat's pending-message queue, straight off its doc. Whole-list
/// frames (the queue is a handful of rows at most), retried like the transcript
/// watch — a queue that silently stopped updating would show messages the host
/// has already sent.
fn spawn_queue_watch(
    cx: &mut Context<AppState>,
    handle: EngineHandle,
    chat_id: String,
) -> Task<()> {
    #[derive(serde::Deserialize)]
    struct QueueFrame {
        #[serde(default)]
        items: Vec<zuse_doc::QueuedMessage>,
        /// A cloud queue's reason for waiting.
        #[serde(default, rename = "queueError")]
        queue_error: Option<String>,
        /// Whether Stop holds the queue; absent from older hosts.
        #[serde(default)]
        paused: Option<bool>,
        /// When a cloud queue's read was sent (epoch millis).
        #[serde(default, rename = "readAt")]
        read_at: Option<i64>,
    }
    cx.spawn(async move |this, cx| {
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
        'resubscribe: loop {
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
                    cx.background_executor().timer(RETRY_DELAY).await;
                    continue 'resubscribe;
                }
            };
            while let Some(value) = rx.recv().await {
                let revisions = value["items"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|r| {
                                Some((r["id"].as_str()?.to_owned(), r["revision"].as_i64()?))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                // A cloud row names the transcript message it sends.
                let message_ids = value["items"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|r| {
                                Some((
                                    r["id"].as_str()?.to_owned(),
                                    r["messageId"].as_str()?.to_owned(),
                                ))
                            })
                            .collect::<HashMap<_, _>>()
                    })
                    .unwrap_or_default();
                let frame: QueueFrame = match serde_json::from_value(value) {
                    Ok(frame) => frame,
                    Err(err) => {
                        tracing::warn!(error = %err, "dropping malformed queue frame");
                        continue;
                    }
                };
                let alive = this.update(cx, |state, cx| {
                    // Guard against a stale pump racing a newer selection.
                    if state.selected_chat.as_deref() == Some(chat_id.as_str()) {
                        state
                            .cloud_queue_revisions
                            .retain(|(chat, _), _| chat != &chat_id);
                        for (id, revision) in revisions {
                            state
                                .cloud_queue_revisions
                                .insert((chat_id.clone(), id), revision);
                        }
                        state.cloud_queue_error =
                            frame.queue_error.map(|code| (chat_id.clone(), code));
                        if let Some(paused) = frame.paused {
                            state.set_queue_paused(&chat_id, paused);
                        }
                        state.apply_cloud_queue_read(frame.items, message_ids, frame.read_at);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            cx.background_executor().timer(RETRY_DELAY).await;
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
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
        'resubscribe: loop {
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
                    cx.background_executor().timer(RETRY_DELAY).await;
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
                        cx.background_executor().timer(RETRY_DELAY).await;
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
                        let text_only = is_text_append(&frame);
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
                        if text_only && !desync {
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
                    continue 'resubscribe;
                }
            }
            tracing::debug!(%doc_id, "subagent stream ended; resubscribing");
            if this.update(cx, |_, _| {}).is_err() {
                return;
            }
            cx.background_executor().timer(RETRY_DELAY).await;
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;
    use gpui::AppContext;
    use zuse_engine::{EngineCore, default_registry};
    // `SessionStatus` is only needed to build the fixtures below — the module
    // itself derives everything through `zuse_protocol::view`.
    use zuse_protocol::{SessionStatus, UserProfile};

    /// A localhost port that was just free (bind :0, read, drop).
    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    struct LegacyIdentityRpc;

    #[async_trait]
    impl RpcService for LegacyIdentityRpc {
        async fn handle(
            &self,
            method: &str,
            _params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            match method {
                methods::LOCAL_DEVICE => {
                    RpcReply::value(&serde_json::json!({ "deviceId": "legacy-device" }))
                }
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    struct DeferredIdentityRpc {
        engine_info: EngineInfo,
        state: tokio::sync::watch::Receiver<DeferredEngineState>,
    }

    #[async_trait]
    impl RpcService for DeferredIdentityRpc {
        async fn handle(
            &self,
            method: &str,
            _params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            match method {
                methods::ENGINE_INFO => RpcReply::value(&self.engine_info),
                methods::ENGINE_READY => {
                    let mut state = self.state.clone();
                    wait_for_deferred_engine(&mut state)
                        .await
                        .map_err(RpcError::Failed)?;
                    RpcReply::value(&serde_json::json!({ "ready": true }))
                }
                other => Err(RpcError::UnknownMethod(other.into())),
            }
        }
    }

    #[tokio::test]
    async fn legacy_daemon_identity_falls_back_to_synced_scope() {
        let client = memory_client(Arc::new(LegacyIdentityRpc));

        let info = query_engine_info(&client).await.unwrap();

        assert_eq!(info.device_id, "legacy-device");
        assert_eq!(info.workspace_scope, WorkspaceScope::Synced);
        assert_eq!(
            gate_phase(
                &ConnectionStatus::Ready,
                Some(info.workspace_scope),
                Some(&AuthState::SignedOut),
            ),
            GatePhase::SignIn
        );
    }

    #[tokio::test]
    async fn remote_viewport_treats_legacy_daemon_as_ready() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(zuse_rpc::serve_ws_listener(
            listener,
            Arc::new(LegacyIdentityRpc),
        ));
        let dir = tempfile::tempdir().unwrap();
        let handle = EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        })
        .await
        .expect("legacy daemon remains attachable");

        let mut deferred = handle
            .deferred_state()
            .expect("remote viewport tracks readiness");
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            wait_for_deferred_engine(&mut deferred),
        )
        .await
        .expect("legacy readiness fallback completes")
        .expect("unknown EngineReady means the old daemon is assembled");

        handle.shutdown().await;
        server.abort();
    }

    #[tokio::test]
    async fn bootstrap_embeds_engine_when_port_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let handle = EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: free_port().await,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None, // offline
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        })
        .await
        .unwrap();
        assert_eq!(handle.mode(), EngineMode::InProcess);
        assert!(matches!(
            handle
                .deferred_state()
                .expect("embedded lifecycle")
                .borrow()
                .clone(),
            DeferredEngineState::Ready
        ));
        // Same protocol over the in-memory transport: a real engine answers.
        let harnesses = handle
            .client()
            .call(methods::LIST_HARNESSES, serde_json::json!({}))
            .await
            .unwrap();
        assert!(harnesses.as_array().is_some_and(|h| !h.is_empty()));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn bootstrap_reports_local_assembly_failure_before_returning_a_handle() {
        let dir = tempfile::tempdir().unwrap();
        zuse_engine::EngineProfile::local(dir.path()).unwrap();
        std::fs::create_dir(dir.path().join("profiles")).unwrap();
        std::fs::write(dir.path().join("profiles/local"), b"not a directory").unwrap();
        let port = free_port().await;

        let error = match EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: Some("client_test".into()),
            default_harness: HarnessId::Mock,
        })
        .await
        {
            Ok(handle) => {
                handle.shutdown().await;
                panic!("a corrupt local store must fail bootstrap")
            }
            Err(error) => error,
        };

        assert!(!format!("{error:#}").is_empty());
        // The socket can outlive the aborted accept task by a few milliseconds
        // (a child process forked during assembly holds a copy until it execs),
        // so allow a short grace period; a listener that is never released
        // still fails.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "failed bootstrap must release the IPC listener"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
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
                device_id: "owner-device".into(),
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
    async fn deferred_engine_failure_remains_observable_after_early_attach() {
        let (state_tx, mut state_rx) = tokio::sync::watch::channel(DeferredEngineState::Waiting);
        state_tx.send_replace(DeferredEngineState::Failed("store failed".into()));

        assert_eq!(
            wait_for_deferred_engine(&mut state_rx).await,
            Err("store failed".into())
        );
    }

    #[tokio::test]
    async fn remote_viewport_observes_deferred_engine_failure() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (state_tx, state_rx) = tokio::sync::watch::channel(DeferredEngineState::Waiting);
        let server = tokio::spawn(zuse_rpc::serve_ws_listener(
            listener,
            Arc::new(DeferredIdentityRpc {
                engine_info: EngineInfo {
                    device_id: "owner-device".into(),
                    workspace_scope: WorkspaceScope::Local,
                    cursor_sdk_version: None,
                    capabilities: zuse_protocol::capabilities::current(),
                },
                state: state_rx,
            }),
        ));

        let dir = tempfile::tempdir().unwrap();
        let handle = EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        })
        .await
        .expect("second viewport attaches over IPC");
        assert!(matches!(handle.mode(), EngineMode::Remote { .. }));

        let mut deferred = handle
            .deferred_state()
            .expect("remote viewport tracks engine readiness");
        state_tx.send_replace(DeferredEngineState::Failed("store failed".into()));
        assert_eq!(
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                wait_for_deferred_engine(&mut deferred),
            )
            .await
            .expect("remote readiness probe completes"),
            Err("store failed".into())
        );

        handle.shutdown().await;
        server.abort();
    }

    #[tokio::test]
    async fn an_embedded_engine_serves_the_ipc_port_for_other_viewports() {
        // The whole point of embedding-and-serving: a second viewport (the
        // terminal app) can attach to this window's engine with no setup, no
        // separate daemon, and no launch ordering.
        let dir = tempfile::tempdir().unwrap();
        let port = free_port().await;
        let handle = EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None, // offline
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        })
        .await
        .unwrap();
        assert_eq!(handle.mode(), EngineMode::InProcess);

        // Attach the way an external viewport would, and speak the same protocol.
        let attached = connect_ws(&format!("ws://127.0.0.1:{port}"))
            .await
            .expect("a second viewport must be able to attach");
        let harnesses = attached
            .call(methods::LIST_HARNESSES, serde_json::json!({}))
            .await
            .unwrap();
        assert!(harnesses.as_array().is_some_and(|h| !h.is_empty()));

        // Shutting the window down stops accepting, so the next viewport
        // starts its own engine rather than talking to closing stores.
        handle.shutdown().await;
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err(),
            "the port must be released on shutdown"
        );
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

        let modes = [a.mode(), b.mode()];
        assert_eq!(
            modes
                .iter()
                .filter(|mode| **mode == EngineMode::InProcess)
                .count(),
            1,
            "exactly one viewport embeds: {modes:?}"
        );
        assert_eq!(
            modes
                .iter()
                .filter(|mode| matches!(mode, EngineMode::Remote { .. }))
                .count(),
            1,
            "the other attaches over IPC: {modes:?}"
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
    async fn a_stranger_on_the_ipc_port_does_not_wedge_the_window() {
        // The port probe only proves *something* is listening. A process that
        // accepts TCP and never speaks WebSocket used to hang the dial forever;
        // now it times out and we embed instead, losing only the ability to
        // serve other viewports.
        let squatter = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = squatter.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let handle = EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: dir.path().to_path_buf(),
            ipc_port: port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        })
        .await
        .expect("a taken port must not fail the boot");
        assert_eq!(handle.mode(), EngineMode::InProcess);
        assert!(
            handle
                .client()
                .call(methods::LIST_HARNESSES, serde_json::json!({}))
                .await
                .is_ok(),
            "the window still works over its own transport"
        );
        handle.shutdown().await;
        drop(squatter);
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
        assert!(dir.path().join("profiles/local").is_dir());
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn engine_info_is_available_while_cloud_onboarding_is_deferred() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("session.json"),
            r#"{"refreshToken":"saved","user":{"id":"user_1","email":"u@example.com"}}"#,
        )
        .unwrap();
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

        assert!(matches!(
            handle
                .deferred_state()
                .expect("embedded lifecycle")
                .borrow()
                .clone(),
            DeferredEngineState::Waiting
        ));

        let info: EngineInfo = handle
            .client()
            .call_as(methods::ENGINE_INFO, serde_json::json!({}))
            .await
            .expect("EngineInfo bypasses deferred cloud stores");
        assert_eq!(info.workspace_scope, WorkspaceScope::Synced);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(100),
                handle
                    .client()
                    .call(methods::LIST_HARNESSES, serde_json::json!({})),
            )
            .await
            .is_err(),
            "cloud data waits for organization onboarding"
        );
        assert!(!dir.path().join("orgs").exists());
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn bootstrap_connects_when_daemon_is_listening() {
        // Stand in for `zuse headless`: an engine served over the WS IPC port.
        let daemon_dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble(
            daemon_dir.path(),
            Arc::new(default_registry()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(zuse_rpc::serve_ws_listener(listener, core.rpc_service()));

        let ui_dir = tempfile::tempdir().unwrap();
        let handle = EngineHandle::bootstrap(EngineBootConfig {
            target: None,
            data_dir: ui_dir.path().to_path_buf(),
            ipc_port: port,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        })
        .await
        .unwrap();
        assert_eq!(
            handle.mode(),
            EngineMode::Remote {
                url: format!("ws://127.0.0.1:{port}")
            }
        );
        assert_eq!(
            handle.engine_info().workspace_scope,
            WorkspaceScope::Development
        );
        let harnesses = handle
            .client()
            .call(methods::LIST_HARNESSES, serde_json::json!({}))
            .await
            .unwrap();
        assert!(harnesses.as_array().is_some_and(|h| !h.is_empty()));
        assert!(matches!(
            handle
                .client()
                .call(methods::STOP_ENGINE, serde_json::json!({}))
                .await,
            Err(RpcError::UnknownMethod(method)) if method == methods::STOP_ENGINE
        ));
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

    fn session(
        chat_id: &str,
        status: SessionStatus,
        updated_secs_ago: i64,
        now: DateTime<Utc>,
    ) -> Session {
        Session {
            last_completed_turn_automatic: false,
            last_completed_turn_at: None,
            last_urgent_at: None,
            last_completed_turn: None,
            running_subagents: 0,
            awaiting_input: None,
            background_tasks: Vec::new(),
            notice: None,
            chat_id: chat_id.into(),
            device_id: "dev".into(),
            status,
            started_at: None,
            updated_at: now - TimeDelta::seconds(updated_secs_ago),
        }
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

    fn with_background(mut session: Session, running: bool) -> Session {
        let now = session.updated_at;
        session.background_tasks = vec![zuse_protocol::BackgroundTask {
            id: "watch".into(),
            kind: zuse_protocol::BackgroundTaskKind::Shell,
            description: "Watch CI".into(),
            command: None,
            started_at: now - TimeDelta::seconds(84),
            ended_at: (!running).then_some(now),
            outcome: None,
            stoppable: true,
        }];
        session
    }

    #[gpui::test]
    fn background_work_outliving_the_turn_counts_and_settles_as_done(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| AppState::new());
        let now = Utc::now();
        state.update(cx, |state, cx| {
            // Both chats were seen: no finished turn to report.
            let seen = |id| {
                let mut chat = chat(id, 0, Some(1));
                chat.last_seen_at = chat.last_message_at;
                chat
            };
            state.chats = vec![seen("open"), seen("away")];
            state.select_chat(Some("open".into()), cx);
            // The turns ended; each left a shell running.
            state.apply_sessions_at(
                vec![
                    with_background(session("open", SessionStatus::Idle, 0, now), true),
                    with_background(session("away", SessionStatus::Idle, 0, now), true),
                ],
                now,
            );
            for id in ["open", "away"] {
                assert_eq!(state.background_work_for(id, now), 1, "{id}");
                let chat = state.chats.iter().find(|c| c.id == id).unwrap().clone();
                assert_eq!(state.display_status_for(&chat, now), ChatIndicator::Idle);
            }
            // A running turn is Working, whatever background work it holds.
            state.apply_sessions_at(
                vec![
                    with_background(session("open", SessionStatus::Working, 0, now), true),
                    with_background(session("away", SessionStatus::Idle, 0, now), true),
                ],
                now,
            );
            let open = state.chats[0].clone();
            assert_eq!(state.display_status_for(&open, now), ChatIndicator::Working);
            // The work ends: out of sight it reads done, in front it does not.
            assert!(state.apply_sessions_at(
                vec![
                    with_background(session("open", SessionStatus::Idle, 0, now), false),
                    with_background(session("away", SessionStatus::Idle, 0, now), false),
                ],
                now,
            ));
            let (open, away) = (state.chats[0].clone(), state.chats[1].clone());
            assert_eq!(state.background_work_for("away", now), 0);
            assert_eq!(state.display_status_for(&open, now), ChatIndicator::Idle);
            assert_eq!(
                state.display_status_for(&away, now),
                ChatIndicator::Completed
            );
            // Opening it is seeing it.
            state.select_chat(Some("away".into()), cx);
            assert_eq!(state.display_status_for(&away, now), ChatIndicator::Idle);
        });
    }

    #[gpui::test]
    fn background_work_lost_with_its_engine_is_not_done(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        let now = Utc::now();
        state.update(cx, |state, _| {
            let mut away = chat("away", 0, Some(1));
            away.last_seen_at = away.last_message_at;
            state.chats = vec![away.clone()];
            state.apply_sessions_at(
                vec![with_background(
                    session("away", SessionStatus::Idle, 0, now),
                    true,
                )],
                now,
            );
            // The engine stopped refreshing the row: its work is gone, not
            // finished.
            let later = now + TimeDelta::milliseconds(SESSION_STALE_MS + 1_000);
            assert_eq!(
                state.next_clock_transition(now),
                Some(now + TimeDelta::milliseconds(SESSION_STALE_MS + 1)),
                "the row going stale repaints the mark away"
            );
            state.apply_sessions_at(state.sessions.clone(), later);
            assert_eq!(state.background_work_for("away", later), 0);
            assert_eq!(state.display_status_for(&away, later), ChatIndicator::Idle);
        });
    }

    #[gpui::test]
    fn background_work_on_an_offline_device_counts_none(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        let now = Utc::now();
        state.update(cx, |state, cx| {
            state.chats = vec![chat("open", 0, Some(1))];
            state.select_chat(Some("open".into()), cx);
            state.apply_sessions_at(
                vec![with_background(
                    session("open", SessionStatus::Idle, 0, now),
                    true,
                )],
                now,
            );
            let mut host = device("dev", "Studio");
            host.last_seen_at = Some(now);
            state.devices = vec![host];
            assert!(!state.chat_device_offline("open", now));
            assert_eq!(state.background_work_for("open", now), 1);
            // The host stops checking in: its last report is not live work.
            state.devices[0].last_seen_at = Some(now - TimeDelta::hours(1));
            assert!(state.chat_device_offline("open", now));
            assert_eq!(state.background_work_for("open", now), 0);
            // An attached remote workspace reconnecting reads the same way.
            state.devices[0].last_seen_at = Some(now);
            state.remote_reconnecting = true;
            assert!(state.chat_device_offline("open", now));
            assert_eq!(state.background_work_for("open", now), 0);
        });
    }

    #[gpui::test]
    fn marking_a_future_dated_chat_seen_settles_after_one_notify(cx: &mut gpui::TestAppContext) {
        // A last message dated ahead of this clock (another device's skew,
        // imported history) once stayed unseen after every mark, and the
        // shell re-marked the selected chat on every frame.
        let state = cx.new(|_| AppState::new());
        let ahead = (Utc::now() - chat("x", 0, Some(0)).created_at).num_minutes() + 525_600;
        let notifies = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = notifies.clone();
        let _watch = cx.update(|cx| cx.observe(&state, move |_, _| counter.set(counter.get() + 1)));
        state.update(cx, |state, cx| {
            state.chats = vec![chat("future", 0, Some(ahead))];
            state.mark_chat_seen("future", cx);
        });
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            assert!(
                !state.chats[0].unseen(),
                "seen stamp covers the future-dated message"
            );
            state.mark_chat_seen("future", cx);
        });
        cx.run_until_parked();
        assert_eq!(notifies.get(), 1, "a settled chat is not re-marked");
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
                replay_baseline: None,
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
    fn whale_transcript_revisit_is_synchronous_and_fresh_reset_wins(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.select_chat(Some("whale".into()), cx);
            let entries: Vec<_> = (0..2000)
                .map(|i| {
                    let mut entry = user_entry(&format!("message-{i}"));
                    entry.parts.push(zuse_doc::MessagePart::Text {
                        id: "text".into(),
                        text: "x".repeat(2048),
                    });
                    entry
                })
                .collect();
            state.apply_transcript(entries);
            let allocation = state.transcript.as_ptr();
            for _ in 0..10 {
                state.select_chat(Some("other".into()), cx);
                assert!(
                    state.transcript.is_empty(),
                    "never show another chat's rows"
                );
                state.select_chat(Some("whale".into()), cx);
                assert_eq!(
                    state.transcript.len(),
                    2000,
                    "revisit must render before any RPC frame"
                );
                assert_eq!(
                    state.transcript.as_ptr(),
                    allocation,
                    "move whale payloads, don't copy them"
                );
                assert!(state.transcript_replayed);
                assert!(
                    state
                        .transcript_baseline("whale")
                        .unwrap()
                        .covers(&state.transcript[0])
                );
            }
            state
                .apply_transcript_frame(TranscriptFrame::reset(&[user_entry(
                    "new-authoritative-row",
                )]))
                .unwrap();
            assert_eq!(state.transcript.len(), 1);
            assert_eq!(state.transcript[0].id, "new-authoritative-row");
            state.select_chat(None, cx);
            state.select_chat(Some("whale".into()), cx);
            assert_eq!(state.transcript[0].id, "new-authoritative-row");
            // An authoritative empty reset must still be honored.
            state
                .apply_transcript_frame(TranscriptFrame::reset(&[]))
                .unwrap();
            assert!(state.transcript.is_empty());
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

    #[gpui::test]
    fn transcript_cache_rejects_oversize_and_unloaded_entries(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.select_chat(Some("loading".into()), cx);
            state.select_chat(Some("oversize".into()), cx);
            assert!(state.transcript_cache.is_empty());
            let mut entry = user_entry("large");
            entry.parts.push(zuse_doc::MessagePart::Text {
                id: "text".into(),
                text: "x".repeat(TRANSCRIPT_CACHE_BYTES + 1),
            });
            state.apply_transcript(vec![entry]);
            state.select_chat(None, cx);
            assert!(
                state.transcript_cache.is_empty(),
                "byte budget applies even to one whale"
            );
        });
    }

    #[test]
    fn staged_context_items_replace_by_source_and_stay_per_draft() {
        use crate::context_items::ContextItem;
        let mut state = AppState::new();
        state.add_context_item(
            "c",
            ContextItem::new("pr:checks", "PR #1 · Failing checks", "old"),
        );
        state.add_context_item(
            "c",
            ContextItem::new("pr:comments", "PR #1 · Comments", "b"),
        );
        state.add_context_item(
            "c",
            ContextItem::new("pr:checks", "PR #1 · Failing checks", "new"),
        );
        state.add_context_item(
            "",
            ContextItem::new("pr:checks", "PR #1 · Failing checks", "x"),
        );
        let staged = state.context_items("c");
        assert_eq!(staged.len(), 2);
        assert_eq!(staged[0].body, "new");
        let comments_id = staged[1].id.clone();
        state.remove_context_item("c", &comments_id);
        assert_eq!(state.context_items("c").len(), 1);
        let taken = state.take_context_items("c");
        assert_eq!(taken.len(), 1);
        assert!(state.context_items("c").is_empty());
        assert_eq!(state.context_items("").len(), 1);
    }

    #[test]
    fn transcript_revision_tracks_replay_echoes_and_subagent_content() {
        let mut state = AppState::new();
        state.selected_chat = Some("c".into());
        let initial = state.transcript_revision;
        state.apply_transfers(Vec::new());
        state.apply_auth(AuthState::SignedOut);
        assert_eq!(
            state.transcript_revision, initial,
            "unrelated notifications are inert"
        );

        state.push_echo("c", user_entry("m1"));
        let echo = state.transcript_revision;
        assert_ne!(echo, initial);
        state.push_echo("c", user_entry("m1"));
        state.remove_echo("c", "absent");
        assert_eq!(
            state.transcript_revision, echo,
            "unchanged echoes do not invalidate"
        );
        state.apply_transcript(vec![user_entry("m1")]);
        assert!(state.pending_echoes().is_empty());
        assert_ne!(
            state.transcript_revision, echo,
            "echo-to-replay handoff invalidates"
        );

        let before_reset = state.transcript_revision;
        state
            .apply_transcript_frame(TranscriptFrame::Reset {
                reset: Vec::new().into(),
            })
            .unwrap();
        assert!(state.transcript_replayed);
        assert_ne!(
            state.transcript_revision, before_reset,
            "empty replay is authoritative"
        );

        let before_subagent = state.transcript_revision;
        state.set_subagent_snapshot("sub".into(), vec![user_entry("nested")]);
        assert_ne!(state.transcript_revision, before_subagent);
        let before_close = state.transcript_revision;
        state.unwatch_subagent_doc("sub");
        assert!(state.sub_transcript("sub").is_empty());
        assert_ne!(state.transcript_revision, before_close);
    }

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            platform: "macos".into(),
            last_seen_at: None,
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: Vec::new(),
        }
    }

    #[test]
    fn session_heartbeats_preserve_freshness_without_redrawing_unchanged_status() {
        let mut state = AppState::new();
        let now = Utc::now();
        let mut row = Session {
            last_completed_turn_automatic: false,
            last_completed_turn_at: None,
            last_urgent_at: None,
            last_completed_turn: None,
            running_subagents: 0,
            awaiting_input: None,
            background_tasks: Vec::new(),
            notice: None,
            chat_id: "chat".into(),
            device_id: "host".into(),
            status: SessionStatus::Working,
            started_at: Some(now),
            updated_at: now,
        };
        assert!(state.apply_sessions_at(vec![row.clone()], now));
        row.updated_at = now + TimeDelta::seconds(30);
        assert!(!state.apply_sessions_at(vec![row.clone()], now + TimeDelta::seconds(30)));
        assert_eq!(state.sessions[0].updated_at, row.updated_at);
        assert_eq!(
            state.indicator_for("chat", now + TimeDelta::seconds(60)),
            Indicator::Working
        );
        assert!(state.apply_sessions_at(vec![row.clone()], now + TimeDelta::seconds(76)));
        row.updated_at = now + TimeDelta::seconds(80);
        assert!(state.apply_sessions_at(vec![row.clone()], now + TimeDelta::seconds(80)));
        row.status = SessionStatus::AwaitingInput;
        assert!(state.apply_sessions_at(vec![row.clone()], now + TimeDelta::seconds(80)));
        row.status = SessionStatus::Idle;
        row.started_at = None;
        assert!(state.apply_sessions_at(vec![row], now + TimeDelta::seconds(80)));
        assert!(state.apply_sessions_at(vec![], now + TimeDelta::seconds(80)));
    }

    #[test]
    fn unchanged_device_heartbeat_still_retires_stale_session_indicators() {
        let mut state = AppState::new();
        let now = Utc::now();
        state.sessions = vec![Session {
            last_completed_turn_automatic: false,
            last_completed_turn_at: None,
            last_urgent_at: None,
            last_completed_turn: None,
            running_subagents: 0,
            awaiting_input: None,
            background_tasks: Vec::new(),
            notice: None,
            chat_id: "chat".into(),
            device_id: "host".into(),
            status: SessionStatus::Working,
            started_at: Some(now),
            updated_at: now,
        }];
        let mut row = device("host", "Host");
        row.last_seen_at = Some(now);
        assert!(state.apply_devices_at(vec![row.clone()], now));
        row.last_seen_at = Some(now + TimeDelta::seconds(30));
        assert!(!state.apply_devices_at(vec![row.clone()], now + TimeDelta::seconds(30)));
        row.last_seen_at = Some(now + TimeDelta::seconds(46));
        assert!(state.apply_devices_at(vec![row], now + TimeDelta::seconds(46)));
        assert_eq!(
            state.indicator_for("chat", now + TimeDelta::seconds(46)),
            Indicator::None
        );
        let mut recovered = state.sessions.clone();
        recovered[0].updated_at = now + TimeDelta::seconds(47);
        assert!(
            state.apply_sessions_at(recovered, now + TimeDelta::seconds(47)),
            "a heartbeat must immediately restore an indicator retired by a device tick"
        );
    }

    #[test]
    fn device_heartbeats_keep_freshness_without_repainting_unchanged_presentation() {
        let mut state = AppState::new();
        let now = Utc::now();
        let mut row = device("host", "Host");
        row.last_seen_at = Some(now);
        assert!(state.apply_devices_at(vec![row.clone()], now));
        row.last_seen_at = Some(now + TimeDelta::seconds(15));
        assert!(!state.apply_devices_at(vec![row.clone()], now + TimeDelta::seconds(15)));
        assert_eq!(state.devices[0].last_seen_at, row.last_seen_at);
        // The settings label still advances even before the presence dot expires.
        assert!(state.apply_devices_at(vec![row.clone()], now + TimeDelta::seconds(75)));
        // An identical frame must redraw when presence crosses the expiry boundary.
        assert!(state.apply_devices_at(vec![row.clone()], now + TimeDelta::seconds(86)));
        assert!(!state.device_online("host", now + TimeDelta::seconds(86)));
        row.last_seen_at = Some(now + TimeDelta::seconds(90));
        assert!(state.apply_devices_at(vec![row.clone()], now + TimeDelta::seconds(90)));
        assert!(state.device_online("host", now + TimeDelta::seconds(90)));
        row.name = "Renamed".into();
        assert!(state.apply_devices_at(vec![row.clone()], now + TimeDelta::seconds(90)));
        row.version = Some("9.0.0".into());
        assert!(state.apply_devices_at(vec![row], now + TimeDelta::seconds(90)));
        assert!(state.apply_devices_at(vec![], now + TimeDelta::seconds(90)));
        assert!(!state.apply_devices_at(vec![], now + TimeDelta::seconds(90)));
    }

    #[test]
    fn local_workspace_hides_the_unknown_device_sentinel() {
        let mut state = AppState::new();
        state.workspace_scope = Some(WorkspaceScope::Local);
        state.local_device_id = Some("local".into());

        state.apply_devices(vec![
            device("local", "unknown-device"),
            device("remote", "unknown-device"),
        ]);

        assert_eq!(state.device_name("local"), Some("Local"));
        assert_eq!(state.device_name("remote"), Some("unknown-device"));

        state.apply_devices(vec![device("local", "José's MacBook Pro")]);
        assert_eq!(state.device_name("local"), Some("José's MacBook Pro"));
    }

    #[test]
    fn device_version_change_reenables_change_request_capability() {
        let mut state = AppState::new();
        state
            .change_requests
            .mark_unsupported("remote".into(), Some("0.2.2".into()));
        let mut old = device("remote", "Remote");
        old.version = Some("0.2.2".into());
        state.apply_devices(vec![old]);
        assert!(!state.change_requests.is_supported("remote"));

        let mut upgraded = device("remote", "Remote");
        upgraded.version = Some("0.2.3".into());
        state.apply_devices(vec![upgraded]);
        assert!(state.change_requests.is_supported("remote"));
    }

    #[test]
    fn transfer_percent_tracks_snapshots_by_upload_id() {
        let mut s = AppState::new();
        assert_eq!(s.transfer_percent("u1"), None);

        let frame = |id: &str, done, total| zuse_protocol::TransferProgress {
            upload_id: id.into(),
            file_name: "a.png".into(),
            done,
            total,
        };
        s.apply_transfers(vec![frame("u1", 430, 1_000), frame("u2", 0, 400)]);
        assert_eq!(s.transfer_percent("u1"), Some(43));
        assert_eq!(s.transfer_percent("u2"), Some(0));
        assert_eq!(s.transfer_percent("other"), None);

        // The last point belongs to the commit — never a stuck 100%; b64
        // padding overshoot stays clamped too.
        s.apply_transfers(vec![frame("u1", 1_000, 1_000), frame("u3", 12, 0)]);
        assert_eq!(s.transfer_percent("u1"), Some(99));
        // Zero-total renders indeterminate, not a division blowup.
        assert_eq!(s.transfer_percent("u3"), None);
        // Snapshots REPLACE: u2's transfer retired with its entry.
        assert_eq!(s.transfer_percent("u2"), None);

        s.apply_transfers(Vec::new());
        assert_eq!(s.transfer_percent("u1"), None);
    }

    #[test]
    fn upload_progress_percent_clamps_and_clears() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};
        let mut s = AppState::new();
        assert_eq!(s.upload_progress_percent(), None);

        let done = Arc::new(AtomicU64::new(0));
        s.begin_upload_progress(1_000, done.clone());
        assert_eq!(s.upload_progress_percent(), Some(0));
        done.store(430, Ordering::Relaxed);
        assert_eq!(s.upload_progress_percent(), Some(43));
        // The last point belongs to commit+queue — never show a stuck 100%.
        done.store(1_000, Ordering::Relaxed);
        assert_eq!(s.upload_progress_percent(), Some(99));
        // Overshoot (b64 padding rounding) stays clamped.
        done.store(1_002, Ordering::Relaxed);
        assert_eq!(s.upload_progress_percent(), Some(99));

        s.end_upload_progress();
        assert_eq!(s.upload_progress_percent(), None);

        // A zero-byte total renders as plain "Sending…", not a percent.
        s.begin_upload_progress(0, Arc::new(AtomicU64::new(0)));
        assert_eq!(s.upload_progress_percent(), None);
    }

    #[test]
    fn send_pending_overlays_working_until_the_grace_window() {
        let now = Utc::now();
        let s_chat = chat("c", 0, Some(10)); // unseen, no session row
        let mut s = AppState::new();
        assert_eq!(s.display_status_for(&s_chat, now), ChatIndicator::Completed);
        assert_eq!(s.indicator_for("c", now), Indicator::None);
        s.begin_pending_send("c", "m1", now);
        assert_eq!(s.display_status_for(&s_chat, now), ChatIndicator::Working);
        assert_eq!(s.indicator_for("c", now), Indicator::Working);
        // Time-bounded: an offline host must not leave an eternal spinner —
        // past the grace the overlay yields (and `send_undelivered` takes
        // over with the explicit failed state).
        let later = now + TimeDelta::milliseconds(UNDELIVERED_GRACE_MS + 1);
        assert_eq!(
            s.display_status_for(&s_chat, later),
            ChatIndicator::Completed
        );
        assert_eq!(s.indicator_for("c", later), Indicator::None);
        assert!(s.send_undelivered("c", later));
    }

    #[test]
    fn send_pending_acked_when_the_host_writes_the_message_back() {
        let now = Utc::now();
        let mut s = AppState::new();
        s.selected_chat = Some("c".into());
        s.begin_pending_send("c", "m1", now);
        // A frame without the message keeps the overlay.
        s.apply_transcript(vec![user_entry("other")]);
        assert!(s.send_pending("c", now));
        // The host executed the command: our id comes back in the doc.
        s.apply_transcript(vec![user_entry("other"), user_entry("m1")]);
        assert!(!s.send_pending("c", now));
    }

    #[test]
    fn send_failure_cleanup_only_ends_its_own_overlay() {
        let now = Utc::now();
        let mut s = AppState::new();
        s.begin_pending_send("c", "m1", now);
        s.begin_pending_send("c", "m2", now); // quick resend superseded m1
        s.end_pending_send("c", "m1"); // m1's failure cleanup arrives late
        assert!(s.send_pending("c", now), "m2's overlay must survive");
        s.end_pending_send("c", "m2");
        assert!(!s.send_pending("c", now));
    }

    #[test]
    fn chats_sort_by_last_message_desc_with_created_fallback() {
        let mut chats = vec![
            chat("a", 0, Some(10)),
            chat("b", 5, None), // no messages → keys on created_at (+5min)
            chat("c", 1, Some(30)),
            chat("d", 40, None), // created after every message
        ];
        sort_chats(&mut chats);
        let order: Vec<&str> = chats.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["d", "c", "a", "b"]);
    }

    #[test]
    fn chat_sort_ties_are_deterministic() {
        let mut chats = vec![chat("z", 0, Some(10)), chat("a", 0, Some(10))];
        sort_chats(&mut chats);
        assert_eq!(chats[0].id, "a");
    }

    #[test]
    fn working_indicator_staleness() {
        let now = Utc::now();
        // Fresh working session shows.
        let fresh = session("c", SessionStatus::Working, 10, now);
        assert_eq!(effective_indicator(Some(&fresh), now), Indicator::Working);
        // Stale working session is suppressed — crashed backend, not eternal spinner.
        let stale = session("c", SessionStatus::Working, 46, now);
        assert_eq!(effective_indicator(Some(&stale), now), Indicator::None);
        // Exactly at the boundary still shows (strictly-older-than semantics).
        let edge = session("c", SessionStatus::Working, 45, now);
        assert_eq!(effective_indicator(Some(&edge), now), Indicator::Working);
        // Future timestamps (clock skew) count as fresh.
        let skewed = session("c", SessionStatus::Working, -30, now);
        assert_eq!(effective_indicator(Some(&skewed), now), Indicator::Working);
    }

    #[test]
    fn indicator_kinds() {
        let now = Utc::now();
        assert_eq!(effective_indicator(None, now), Indicator::None);
        let idle = session("c", SessionStatus::Idle, 0, now);
        assert_eq!(effective_indicator(Some(&idle), now), Indicator::None);
        // Errored is not staleness-gated: the error stays visible.
        let errored = session("c", SessionStatus::Errored, 600, now);
        assert_eq!(effective_indicator(Some(&errored), now), Indicator::Errored);
        let awaiting = session("c", SessionStatus::AwaitingInput, 5, now);
        assert_eq!(
            effective_indicator(Some(&awaiting), now),
            Indicator::AwaitingInput
        );
        let awaiting_stale = session("c", SessionStatus::AwaitingInput, 300, now);
        assert_eq!(
            effective_indicator(Some(&awaiting_stale), now),
            Indicator::None
        );
    }

    #[test]
    fn display_status_derivation() {
        let now = Utc::now();
        let mut c = chat("c", 0, Some(10));
        // Live states win regardless of seen.
        let working = session("c", SessionStatus::Working, 5, now);
        assert_eq!(
            display_status(&c, Some(&working), now),
            ChatIndicator::Working
        );
        let awaiting = session("c", SessionStatus::AwaitingInput, 5, now);
        assert_eq!(
            display_status(&c, Some(&awaiting), now),
            ChatIndicator::AwaitingInput
        );
        // Finished + unseen = Completed (no session row at all).
        assert_eq!(display_status(&c, None, now), ChatIndicator::Completed);
        // Idle session + unseen = Completed.
        let idle = session("c", SessionStatus::Idle, 5, now);
        assert_eq!(
            display_status(&c, Some(&idle), now),
            ChatIndicator::Completed
        );
        // Stale working session falls back to the seen check.
        let stale = session("c", SessionStatus::Working, 300, now);
        assert_eq!(
            display_status(&c, Some(&stale), now),
            ChatIndicator::Completed
        );
        // Seen after the last message = Idle.
        c.last_seen_at = c.last_message_at.map(|t| t + TimeDelta::minutes(1));
        assert_eq!(display_status(&c, Some(&idle), now), ChatIndicator::Idle);
        // Errored + unseen = Errored; seen clears it to Idle.
        let errored = session("c", SessionStatus::Errored, 600, now);
        assert_eq!(display_status(&c, Some(&errored), now), ChatIndicator::Idle);
        c.last_seen_at = None;
        assert_eq!(
            display_status(&c, Some(&errored), now),
            ChatIndicator::Errored
        );
        // No messages at all: nothing to see — Idle.
        let fresh = chat("f", 0, None);
        assert_eq!(display_status(&fresh, None, now), ChatIndicator::Idle);
    }

    #[test]
    fn active_list_sorts_by_recency_only_status_never_moves_rows() {
        let a = chat("a", 0, Some(10)); // Completed (older)
        let b = chat("b", 0, Some(20)); // Completed (newer)
        let c = chat("c", 0, Some(5)); // AwaitingInput
        let d = chat("d", 0, Some(1)); // Working
        let mut rows = vec![
            (ChatIndicator::Completed, &a),
            (ChatIndicator::Completed, &b),
            (ChatIndicator::AwaitingInput, &c),
            (ChatIndicator::Working, &d),
        ];
        sort_active(&mut rows);
        let order: Vec<&str> = rows.iter().map(|(_, c)| c.id.as_str()).collect();
        assert_eq!(order, ["b", "a", "c", "d"], "recency desc, status ignored");

        // Opening a completed session (completed → seen → idle) must NOT
        // change its position (user report: rows jumped under the pointer).
        let mut seen = vec![
            (ChatIndicator::Idle, &a),
            (ChatIndicator::Completed, &b),
            (ChatIndicator::AwaitingInput, &c),
            (ChatIndicator::Working, &d),
        ];
        sort_active(&mut seen);
        let order_after: Vec<&str> = seen.iter().map(|(_, c)| c.id.as_str()).collect();
        assert_eq!(order, order_after);
    }

    #[test]
    fn tabs_order_by_creation_not_activity() {
        let a = chat("a", 5, Some(100)); // created later, very active
        let b = chat("b", 1, Some(2));
        let mut tabs = vec![&a, &b];
        sort_tabs(&mut tabs);
        let order: Vec<&str> = tabs.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["b", "a"]);
    }

    #[test]
    fn apply_spaces_sorts_and_heals_selection() {
        let mut state = AppState::new();
        state.apply_spaces(vec![
            space("s2", "dev", "/b", 2),
            space("s1", "dev", "/a", 1),
        ]);
        let ids: Vec<&str> = state.spaces.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["s1", "s2"]);
        // First frame auto-selects the first space.
        assert_eq!(state.selected_space.as_deref(), Some("s1"));
        state.selected_space = Some("s2".into());
        // Vanished selection heals to the first space.
        state.apply_spaces(vec![space("s1", "dev", "/a", 1)]);
        assert_eq!(state.selected_space.as_deref(), Some("s1"));
        // No spaces at all: selection clears.
        state.apply_spaces(vec![]);
        assert_eq!(state.selected_space, None);
    }

    #[test]
    fn file_link_roots_order_chat_parent_then_projects() {
        use crate::workspace_links::FileLinkRoot;
        let mut state = AppState::new();
        state.local_device_id = Some("dev".into());
        let mut parent = chat("parent", 0, None);
        parent.cwd = Some("/repo".into());
        let mut fork = chat("fork", 1, None);
        fork.cwd = Some("/fork/fork".into());
        fork.parent_chat_id = Some("parent".into());
        // A chat hosted on another device still contributes its checkout —
        // reads go through it — but is flagged remote so system-level file
        // actions stay hidden.
        let mut remote = chat("remote", 2, None);
        remote.device_id = "other".into();
        remote.cwd = Some("/far/worktree".into());
        remote.parent_chat_id = Some("fork".into());
        state.apply_chats(vec![parent, fork, remote]);
        state.apply_spaces(vec![
            space("local", "dev", "/projects/zuse", 0),
            space("remote", "other", "/remote/only", 1),
        ]);
        let root = |chat: Option<&str>, root: &str, local: bool| FileLinkRoot {
            chat: chat.map(str::to_owned),
            root: root.into(),
            local,
        };

        let roots = state.file_link_roots("fork");
        assert_eq!(
            roots,
            vec![
                root(Some("fork"), "/fork/fork", true),
                root(Some("parent"), "/repo", true),
                root(None, "/projects/zuse", true),
            ],
            "own checkout, parent, then this device's projects"
        );
        assert!(state.chat_is_local("fork"));
        assert!(!state.chat_is_local("remote"));
        // A remote chat's paths name its own device: this device's projects
        // and a parent hosted here never own them.
        assert_eq!(
            state.file_link_roots("remote"),
            vec![
                root(Some("remote"), "/far/worktree", false),
                root(None, "/remote/only", false),
            ]
        );

        // An absolute path outside every known root is still a file: it
        // resolves as an outside link owned by the linking chat.
        let root_refs: Vec<&str> = roots.iter().map(|root| root.root.as_str()).collect();
        assert!(matches!(
            crate::workspace_links::first_root_owning("/elsewhere/x.md", root_refs.clone()),
            Some(crate::workspace_links::FileLinkResolution::Outside(link))
                if link.path == "/elsewhere/x.md" && link.outside
        ));
        // A path under the parent's checkout resolves to that root.
        assert_eq!(
            match crate::workspace_links::first_root_owning("/repo/src/lib.rs", root_refs) {
                Some(crate::workspace_links::FileLinkResolution::Owned { root, link }) =>
                    Some((roots[root].chat.clone(), link.path)),
                _ => None,
            },
            Some((Some("parent".into()), "src/lib.rs".into()))
        );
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
    fn canvas_terminal_uses_the_selected_project_folder() {
        let mut state = AppState::new();
        state.local_device_id = Some("local".into());
        state.apply_spaces(vec![
            space("s1", "local", "/Users/me/proj", 1),
            space("remote-space", "remote", "/remote/proj", 2),
        ]);
        state.selected_chat = None;
        state.no_project = false;
        state.selected_space = Some("s1".into());

        assert_eq!(state.panel_session_key(), "space-canvas:s1");
        assert_eq!(state.terminal_open_cwd().as_deref(), Some("/Users/me/proj"));
        assert_eq!(
            state.terminal_open_cwd_for("space-canvas:s1").as_deref(),
            Some("/Users/me/proj")
        );
        // Project id is known, row not in the list yet — do not send `~`.
        state.spaces.clear();
        assert_eq!(state.terminal_open_cwd(), None);
        state.apply_spaces(vec![
            space("s1", "local", "/Users/me/proj", 1),
            space("remote-space", "remote", "/remote/proj", 2),
        ]);
        assert_eq!(state.terminal_open_cwd().as_deref(), Some("/Users/me/proj"));
        assert_eq!(
            state.terminal_target_device(&state.panel_session_key()),
            None,
            "local project stays on this engine"
        );

        state.selected_space = Some("remote-space".into());
        assert_eq!(
            state
                .terminal_target_device("space-canvas:remote-space")
                .as_deref(),
            Some("remote")
        );

        state.no_project = true;
        state.selected_space = None;
        state.selected_device = Some("remote".into());
        assert_eq!(state.panel_session_key(), "space-canvas:");
        assert_eq!(state.terminal_open_cwd().as_deref(), Some("~"));
        assert_eq!(
            state.terminal_target_device("space-canvas:").as_deref(),
            Some("remote")
        );

        let mut row = chat("chat-1", 0, None);
        row.device_id = "remote".into();
        state.chats = vec![row];
        state.selected_chat = Some("chat-1".into());
        assert_eq!(state.panel_session_key(), "chat-1");
        assert_eq!(state.terminal_open_cwd(), None);
        assert_eq!(
            state.terminal_target_device("chat-1").as_deref(),
            Some("remote")
        );
    }

    #[test]
    fn projectless_preference_survives_restart_and_space_refreshes() {
        let dir = tempfile::tempdir().unwrap();
        let defaults = crate::settings::composer::ComposerDefaults {
            device: Some("remote".into()),
            // Older versions kept a stale project alongside the opt-out.
            project: Some("old-project".into()),
            no_project: true,
            ..Default::default()
        };
        defaults.save(dir.path()).unwrap();
        let mut state = AppState::new();
        state.restore_composer_target(&crate::settings::composer::ComposerDefaults::load(
            dir.path(),
        ));
        for spaces in [
            vec![],
            vec![space("s1", "remote", "/a", 1)],
            vec![],
            vec![space("s2", "other", "/b", 2)],
        ] {
            state.apply_spaces(spaces);
            assert!(state.no_project);
            assert!(state.selected_space.is_none());
            assert!(state.selected_space_row().is_none());
            assert_eq!(state.effective_device_id().as_deref(), Some("remote"));
        }
    }

    #[gpui::test]
    fn projectless_selection_clears_project_and_survives_device_switch(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.apply_spaces(vec![
                space("s1", "dev", "/a", 1),
                space("s2", "remote", "/b", 2),
            ]);
            state.select_space(Some("s1".into()), cx);
            state.select_space(None, cx);
            assert!(state.selected_space.is_none());
            state.select_device("remote".into(), cx);
            assert!(state.no_project);
            assert!(state.selected_space.is_none());
            assert_eq!(state.effective_device_id().as_deref(), Some("remote"));
            state.select_space(Some("s2".into()), cx);
            assert!(!state.no_project);
            assert_eq!(state.selected_space_row().unwrap().id, "s2");
            state.selected_device = Some("dev".into());
            state.select_space(None, cx);
            assert_eq!(state.effective_device_id().as_deref(), Some("remote"));
            state.select_space(Some("s2".into()), cx);
            state.select_device("empty-device".into(), cx);
            assert!(state.selected_space.is_none());
            assert_eq!(state.effective_device_id().as_deref(), Some("empty-device"));
        });
    }

    #[gpui::test]
    fn canvas_reopens_on_its_own_target_after_visiting_chats(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::new());
        state.update(cx, |state, cx| {
            state.apply_spaces(vec![
                space("s1", "dev", "/a", 1),
                space("s2", "remote", "/b", 2),
            ]);
            let mut remote = chat("remote-chat", 1, None);
            remote.device_id = "remote".into();
            remote.space_id = Some("s2".into());
            let mut loose = chat("loose-chat", 2, None);
            loose.device_id = "remote".into();
            state.apply_chats(vec![remote, loose.clone()]);
            state.select_space(Some("s1".into()), cx);

            // Chats imply their own target while open…
            state.select_chat(Some("remote-chat".into()), cx);
            assert_eq!(state.selected_space.as_deref(), Some("s2"));
            state.select_chat(Some("loose-chat".into()), cx);
            assert!(state.no_project);
            // …and the canvas returns to where it was left.
            state.select_chat(None, cx);
            assert!(!state.no_project);
            assert_eq!(state.selected_space.as_deref(), Some("s1"));
            assert_eq!(state.effective_device_id().as_deref(), Some("dev"));

            // A projectless canvas survives a project chat, and a chat deleted
            // elsewhere lands back on it too.
            state.select_space(None, cx);
            state.select_device("remote".into(), cx);
            state.select_chat(Some("remote-chat".into()), cx);
            state.apply_chats(vec![loose]);
            assert!(state.selected_chat.is_none());
            assert!(state.no_project);
            assert!(state.selected_space.is_none());
            assert_eq!(state.effective_device_id().as_deref(), Some("remote"));
        });
    }

    #[test]
    fn chats_in_space_filters_and_orders() {
        let mut state = AppState::new();
        state.apply_spaces(vec![space("s1", "dev", "/a", 1)]);
        let mut in_space_new = chat("new", 5, None);
        in_space_new.space_id = Some("s1".into());
        let mut in_space_old = chat("old", 1, Some(50)); // active but created first
        in_space_old.space_id = Some("s1".into());
        let mut other = chat("other", 2, None);
        other.space_id = Some("s2".into());
        let mut archived = chat("gone", 0, None);
        archived.space_id = Some("s1".into());
        archived.archived = true;
        let dangling = chat("dangling", 3, None); // no space id
        state.apply_chats(vec![in_space_new, in_space_old, other, archived, dangling]);
        let ids: Vec<&str> = state
            .chats_in_space("s1")
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, ["old", "new"]);
        // The overview shows every live-space chat (idle included) PLUS
        // project-less chats (first-class since the project selectors);
        // chats of unknown spaces stay hidden. Completed ("old") outranks
        // idle ("new"/"dangling").
        let now = Utc::now();
        let overview: Vec<&str> = state
            .overview_chats(now)
            .iter()
            .map(|(_, c)| c.id.as_str())
            .collect();
        assert_eq!(overview, ["old", "new", "dangling"]);
    }

    #[test]
    fn zapper_threads_never_list_under_their_project() {
        let mut state = AppState::new();
        state.apply_spaces(vec![space("s1", "dev", "/a", 1)]);
        let in_space = |id: &str, parent: Option<&str>| {
            let mut c = chat(id, 1, None);
            c.space_id = Some("s1".into());
            c.parent_chat_id = parent.map(str::to_owned);
            c
        };
        state.apply_chats(vec![
            in_space("plain", None),
            in_space("zapper-worker-running", None),
            // Released: no longer a worker of any Zapper, long past creation.
            in_space("zapper-worker-delegate-zap11-ci-fix-1", None),
            in_space(
                "side-of-released",
                Some("zapper-worker-delegate-zap11-ci-fix-1"),
            ),
            // An ordinary chat the Zapper adopted and then released.
            in_space("adopted-then-released", None),
        ]);
        let zapper: zuse_protocol::zappers::Zapper = serde_json::from_value(serde_json::json!({
            "id": "z", "revision": 3,
            "config": {"name": "n", "purpose": "", "homeDeviceId": "dev", "repositories": [],
                "coordinatorModel": {"harness": "mock", "model": null},
                "workerDeviceId": "dev", "maxConcurrentWorkers": 1, "maxFollowups": 1},
            "status": "active", "coordinatorChatId": "zapper-z-0", "previousCoordinatorChats": [],
            "workers": [{"chatId": "zapper-worker-running", "deviceId": "dev", "spaceId": "s1",
                "objective": "o", "followups": 0}],
            "decisions": []
        }))
        .unwrap();
        state.apply_zappers(vec![zapper]);
        let ids: Vec<&str> = state
            .chats_in_space("s1")
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, ["adopted-then-released", "plain"]);
        let mut sidebar: Vec<&str> = state
            .sidebar_chats(Utc::now(), None)
            .iter()
            .map(|(_, c)| c.id.as_str())
            .collect();
        sidebar.sort();
        assert_eq!(sidebar, ["adopted-then-released", "plain"]);
        // Still hidden with no Zapper list at all (e.g. the Zapper deleted).
        state.apply_zappers(vec![]);
        let ids: Vec<&str> = state
            .chats_in_space("s1")
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, ["adopted-then-released", "plain"]);
    }

    #[test]
    fn project_filter_and_projects_span_a_repository_across_devices() {
        let mut state = AppState::new();
        state.local_device_id = Some("laptop".into());
        let mut remote = space("remote", "metal", "/w/anara", 1);
        remote.repository_id = Some("commit:abc".into());
        let mut local = space("local", "laptop", "/h/anara", 2);
        local.repository_id = Some("commit:abc".into());
        let other = space("other", "laptop", "/h/notes", 3);
        state.apply_spaces(vec![remote, local, other]);
        let in_space = |id: &str, space: &str| {
            let mut chat = chat(id, 0, None);
            chat.space_id = Some(space.into());
            chat
        };
        state.apply_chats(vec![
            in_space("on-remote", "remote"),
            in_space("on-local", "local"),
            in_space("on-other", "other"),
        ]);

        // One project per repository, its checkouts local-first.
        let projects: Vec<Vec<&str>> = state
            .projects()
            .iter()
            .map(|members| members.iter().map(|s| s.id.as_str()).collect())
            .collect();
        assert_eq!(projects, vec![vec!["local", "remote"], vec!["other"]]);

        // Filtering on either checkout shows the whole repository's chats.
        for filter in ["remote", "local"] {
            let mut ids: Vec<&str> = state
                .sidebar_chats(Utc::now(), Some(filter))
                .iter()
                .map(|(_, c)| c.id.as_str())
                .collect();
            ids.sort();
            assert_eq!(ids, ["on-local", "on-remote"], "filter {filter}");
        }
        let other_only: Vec<&str> = state
            .sidebar_chats(Utc::now(), Some("other"))
            .iter()
            .map(|(_, c)| c.id.as_str())
            .collect();
        assert_eq!(other_only, ["on-other"]);

        // A two-device project tags both hosts; a one-device one keeps the
        // plain host tag.
        let anara = state.projects().into_iter().next().unwrap();
        let (tag, _) = state.project_device_tag(&anara, Utc::now());
        assert!(tag.starts_with("@ ") && tag.contains(" · "), "{tag}");
        let notes = state.projects().into_iter().nth(1).unwrap();
        assert_eq!(
            state.project_device_tag(&notes, Utc::now()).0,
            state.space_device_tag(notes[0], Utc::now()).0
        );
    }

    #[test]
    fn apply_chats_drops_vanished_selection() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None), chat("b", 1, None)]);
        state.selected_chat = Some("a".into());
        state.transcript = vec![];
        state.apply_chats(vec![chat("b", 1, None)]);
        assert_eq!(state.selected_chat, None);
        // Still-present selection survives.
        state.selected_chat = Some("b".into());
        state.apply_chats(vec![chat("b", 1, None), chat("c", 2, None)]);
        assert_eq!(state.selected_chat.as_deref(), Some("b"));
    }

    #[test]
    fn a_registered_cloud_conversation_stays_selected_until_its_computer_lists_it() {
        let mut state = AppState::new();
        state.pending_cloud_conversation = Some(chat("added", 2, None));
        state.selected_chat = Some("added".into());
        state.apply_chats(vec![chat("first", 0, None)]);
        assert_eq!(state.selected_chat.as_deref(), Some("added"));
        assert!(state.chats.iter().any(|chat| chat.id == "added"));
        // The computer installs it on its first message and lists it.
        state.apply_chats(vec![chat("first", 0, None), chat("added", 3, None)]);
        assert!(state.pending_cloud_conversation.is_none());
        assert_eq!(
            state.chats.iter().filter(|chat| chat.id == "added").count(),
            1
        );
        assert_eq!(state.selected_chat.as_deref(), Some("added"));
    }

    /// A local chat's row reads its own session, not the open chat: it
    /// keeps spinning while another chat is selected and reads done when
    /// its turn ends out of sight.
    #[gpui::test]
    fn a_background_chat_keeps_its_live_status_while_another_is_selected(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        let status = |state: &AppState, id: &str| {
            state
                .sidebar_chats(Utc::now(), None)
                .into_iter()
                .find(|(_, chat)| chat.id == id)
                .map(|(status, _)| status)
        };
        let seen = |id: &str| {
            let mut chat = chat(id, 0, Some(1));
            chat.last_seen_at = chat.last_message_at;
            chat
        };
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.apply_chats(vec![seen("a"), seen("b")]);
            state.apply_sessions(vec![session("a", SessionStatus::Working, 0, Utc::now())]);
            state
        });
        state.update(cx, |state, cx| {
            state.select_chat(Some("a".into()), cx);
            state.select_chat(Some("b".into()), cx);
        });
        state.read_with(cx, |state, _| {
            assert_eq!(status(state, "a"), Some(ChatIndicator::Working));
            assert_eq!(status(state, "b"), Some(ChatIndicator::Idle));
        });
        // A's turn ends while B is open: its reply is unseen.
        state.update(cx, |state, _| {
            let mut a = seen("a");
            a.last_message_at = Some(Utc::now());
            state.apply_chats(vec![a, seen("b")]);
            state.apply_sessions(vec![session("a", SessionStatus::Idle, 0, Utc::now())]);
        });
        state.read_with(cx, |state, _| {
            assert_eq!(status(state, "a"), Some(ChatIndicator::Completed));
            assert_eq!(status(state, "b"), Some(ChatIndicator::Idle));
        });
    }

    fn clock_epoch() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-07-19T12:00:00Z")
            .unwrap()
            .to_utc()
    }

    /// Builds a clock-watching state at the pinned `now` and counts its
    /// notifications.
    fn clock_state(
        cx: &mut gpui::TestAppContext,
        setup: impl FnOnce(&mut AppState),
    ) -> (
        Entity<AppState>,
        std::rc::Rc<std::cell::Cell<usize>>,
        gpui::Subscription,
    ) {
        let state = cx.new(|cx| {
            let mut state = AppState::new();
            setup(&mut state);
            state.watch_clock_transitions(cx);
            state
        });
        let notifies = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = notifies.clone();
        let subscription =
            cx.update(|cx| cx.observe(&state, move |_, _| counter.set(counter.get() + 1)));
        (state, notifies, subscription)
    }

    /// Steps the simulated executor and the pinned wall clock together.
    fn advance_to(
        cx: &mut gpui::TestAppContext,
        clock: &TestClock,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) {
        clock.set(to);
        cx.executor().advance_clock((to - from).to_std().unwrap());
    }

    /// Proves the state notifies exactly once, exactly at `deadline`.
    fn assert_state_notifies_at(
        cx: &mut gpui::TestAppContext,
        now: DateTime<Utc>,
        deadline: DateTime<Utc>,
        setup: impl FnOnce(&mut AppState),
    ) {
        let clock = TestClock::start(now);
        let (_state, notifies, _subscription) = clock_state(cx, setup);
        let before = deadline - TimeDelta::milliseconds(1);
        advance_to(cx, &clock, now, before);
        assert_eq!(notifies.get(), 0, "no notify before the deadline");
        advance_to(cx, &clock, before, deadline);
        assert_eq!(notifies.get(), 1, "one notify at the deadline");
        // Nothing else is due: the next minute passes silently.
        advance_to(cx, &clock, deadline, deadline + TimeDelta::minutes(1));
        assert_eq!(notifies.get(), 1);
    }

    #[gpui::test]
    fn stale_session_notifies_state_at_its_cutoff(cx: &mut gpui::TestAppContext) {
        let now = clock_epoch();
        let row = session("row", SessionStatus::Working, 10, now);
        let cutoff = row.updated_at + TimeDelta::milliseconds(SESSION_STALE_MS + 1);
        let mut probe = AppState::new();
        probe.sessions = vec![row.clone()];
        assert_eq!(
            probe.indicator_for("row", cutoff - TimeDelta::milliseconds(1)),
            Indicator::Working
        );
        assert_eq!(probe.indicator_for("row", cutoff), Indicator::None);
        assert_state_notifies_at(cx, now, cutoff, |state| state.sessions = vec![row]);
    }

    #[gpui::test]
    fn remote_device_notifies_state_when_it_goes_offline(cx: &mut gpui::TestAppContext) {
        let now = clock_epoch();
        let seen = now - TimeDelta::seconds(40);
        let mut remote = device("remote", "Remote");
        remote.last_seen_at = Some(seen);
        // The local device is always online; its stale heartbeat is no deadline.
        let mut local = device("local", "Local");
        local.last_seen_at = Some(now - TimeDelta::seconds(65));
        let offline =
            seen + TimeDelta::seconds(crate::settings::devices::DEVICE_ONLINE_WINDOW_SECS + 1);
        let mut probe = AppState::new();
        probe.devices = vec![remote.clone()];
        assert!(probe.device_online("remote", offline - TimeDelta::milliseconds(1)));
        assert!(!probe.device_online("remote", offline));
        assert_state_notifies_at(cx, now, offline, |state| {
            state.local_device_id = Some("local".into());
            state.devices = vec![local, remote];
        });
    }

    #[gpui::test]
    fn pending_send_notifies_state_when_its_grace_expires(cx: &mut gpui::TestAppContext) {
        let now = clock_epoch();
        let started = now - TimeDelta::seconds(100);
        let expiry = started + TimeDelta::milliseconds(UNDELIVERED_GRACE_MS + 1);
        let mut probe = AppState::new();
        probe.begin_pending_send("chat", "message", started);
        assert!(!probe.send_undelivered("chat", expiry - TimeDelta::milliseconds(1)));
        assert!(probe.send_undelivered("chat", expiry));
        assert_state_notifies_at(cx, now, expiry, |state| {
            state.begin_pending_send("chat", "message", started)
        });
    }

    #[gpui::test]
    fn settled_state_arms_no_clock(cx: &mut gpui::TestAppContext) {
        let now = clock_epoch();
        let clock = TestClock::start(now);
        let (state, notifies, _subscription) = clock_state(cx, |state| {
            state.sessions = vec![
                session("failed", SessionStatus::Errored, 0, now),
                session("idle", SessionStatus::Idle, 0, now),
            ];
        });
        assert!(state.read_with(cx, |state, _| state.clock.task.is_none()));
        advance_to(cx, &clock, now, now + TimeDelta::hours(1));
        assert_eq!(notifies.get(), 0);
    }

    #[gpui::test]
    fn silent_heartbeat_defers_the_stale_notify(cx: &mut gpui::TestAppContext) {
        let now = clock_epoch();
        let clock = TestClock::start(now);
        let row = session("row", SessionStatus::Working, 10, now);
        let first_cutoff = row.updated_at + TimeDelta::milliseconds(SESSION_STALE_MS + 1);
        let (state, notifies, _subscription) = clock_state(cx, |state| {
            state.apply_sessions_at(vec![row], now);
        });
        // A heartbeat only refreshes the lease: the reducer stores it without
        // notifying, so the armed timer is now early.
        let heartbeat = now + TimeDelta::seconds(20);
        advance_to(cx, &clock, now, heartbeat);
        state.update(cx, |state, _| {
            let changed = state.apply_sessions_at(
                vec![session("row", SessionStatus::Working, 0, heartbeat)],
                heartbeat,
            );
            assert!(!changed);
        });
        advance_to(cx, &clock, heartbeat, first_cutoff);
        assert_eq!(notifies.get(), 0, "an obsolete deadline re-arms silently");
        let cutoff = heartbeat + TimeDelta::milliseconds(SESSION_STALE_MS + 1);
        advance_to(
            cx,
            &clock,
            first_cutoff,
            cutoff - TimeDelta::milliseconds(1),
        );
        assert_eq!(notifies.get(), 0);
        advance_to(cx, &clock, cutoff - TimeDelta::milliseconds(1), cutoff);
        assert_eq!(notifies.get(), 1);
    }

    #[gpui::test]
    fn revival_after_a_clock_transition_notifies_and_rearms(cx: &mut gpui::TestAppContext) {
        let now = clock_epoch();
        let clock = TestClock::start(now);
        let row = session("row", SessionStatus::Working, 0, now);
        let stale_at = now + TimeDelta::milliseconds(SESSION_STALE_MS + 1);
        let (state, notifies, _subscription) = clock_state(cx, |state| {
            state.apply_sessions_at(vec![row], now);
        });
        advance_to(cx, &clock, now, stale_at);
        assert_eq!(notifies.get(), 1, "went stale by clock alone");
        // A heartbeat revives it: that is a visible change again, and the
        // revived lease arms its own cutoff.
        let revived = stale_at + TimeDelta::seconds(1);
        advance_to(cx, &clock, stale_at, revived);
        state.update(cx, |state, cx| {
            let changed = state.apply_sessions_at(
                vec![session("row", SessionStatus::Working, 0, revived)],
                revived,
            );
            assert!(changed, "revival is a change");
            cx.notify();
        });
        assert_eq!(notifies.get(), 2);
        let next_cutoff = revived + TimeDelta::milliseconds(SESSION_STALE_MS + 1);
        advance_to(cx, &clock, revived, next_cutoff);
        assert_eq!(notifies.get(), 3, "the revived lease's cutoff fires");
    }

    #[test]
    fn identical_chats_frames_report_no_change() {
        let mut state = AppState::new();
        // The first frame flips `chats_synced` even when empty.
        assert!(state.apply_chats(vec![]));
        assert!(!state.apply_chats(vec![]));
        assert!(state.apply_chats(vec![chat("b", 1, None), chat("a", 0, None)]));
        let revision = state.link_roots_revision;
        // Same rows in a different wire order sort to the same list.
        assert!(!state.apply_chats(vec![chat("a", 0, None), chat("b", 1, None)]));
        assert_eq!(state.link_roots_revision, revision);
        let mut renamed = chat("a", 0, None);
        renamed.title = Some("Renamed".into());
        assert!(state.apply_chats(vec![renamed.clone(), chat("b", 1, None)]));
        assert_ne!(state.link_roots_revision, revision);
        // A selection pointing at no row still heals on an unchanged frame.
        state.selected_chat = Some("gone".into());
        assert!(state.apply_chats(vec![renamed, chat("b", 1, None)]));
        assert_eq!(state.selected_chat, None);
    }

    #[test]
    fn identical_spaces_frames_report_no_change() {
        let mut state = AppState::new();
        assert!(state.apply_spaces(vec![]));
        assert!(!state.apply_spaces(vec![]));
        let frame = vec![space("s2", "dev", "/b", 2), space("s1", "dev", "/a", 1)];
        assert!(state.apply_spaces(frame.clone()));
        assert_eq!(state.selected_space.as_deref(), Some("s1"));
        assert!(!state.apply_spaces(frame.clone()));
        // A vanished selection still heals (and reports it) on an unchanged list.
        state.selected_space = Some("gone".into());
        assert!(state.apply_spaces(frame));
        assert_eq!(state.selected_space.as_deref(), Some("s1"));
    }

    #[test]
    fn identical_connectivity_frames_report_no_change() {
        use zuse_protocol::{Connectivity, ConnectivityState};
        let mut state = AppState::new();
        // The first frame ends the bootstrap gap even when it equals the default.
        assert!(state.apply_connectivity(Connectivity::default()));
        assert!(state.connectivity_observed);
        assert!(!state.apply_connectivity(Connectivity::default()));
        let reconnecting = Connectivity {
            state: ConnectivityState::Reconnecting,
            retry_at_ms: 5_000,
            ..Default::default()
        };
        assert!(state.apply_connectivity(reconnecting.clone()));
        assert!(!state.apply_connectivity(reconnecting.clone()));
        assert!(state.apply_connectivity(Connectivity {
            retry_at_ms: 9_000,
            ..reconnecting
        }));
        // Re-attach reopens the gap: the next frame counts again.
        state.connectivity_observed = false;
        assert!(state.apply_connectivity(state.connectivity.clone()));
    }

    #[test]
    fn identical_transfer_auth_and_harness_frames_report_no_change() {
        use zuse_protocol::{HarnessUpdatePhase, HarnessUpdateStatus, TransferProgress};
        let mut state = AppState::new();
        assert!(!state.apply_transfers(vec![]));
        let progress = |done| TransferProgress {
            upload_id: "u1".into(),
            file_name: "a.png".into(),
            done,
            total: 100,
        };
        assert!(state.apply_transfers(vec![progress(10)]));
        assert!(!state.apply_transfers(vec![progress(10)]));
        assert!(state.apply_transfers(vec![progress(20)]));
        assert_eq!(state.transfer_percent("u1"), Some(20));
        assert!(state.apply_transfers(vec![]));

        assert!(state.apply_auth(AuthState::SignedOut));
        assert!(!state.apply_auth_value(serde_json::json!({ "state": "signedOut" })));
        let user = UserProfile {
            id: "u".into(),
            email: "w@example.com".into(),
            name: None,
        };
        assert!(state.apply_auth(AuthState::NeedsOrganization { user: user.clone() }));
        assert!(!state.apply_auth(AuthState::NeedsOrganization { user }));
        assert!(!state.apply_auth_value(serde_json::json!({ "bogus": true })));

        let status = |phase| HarnessUpdateStatus {
            harness: HarnessId::Codex,
            installed_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            channel: None,
            source: Default::default(),
            policy: Default::default(),
            phase,
            progress: None,
            checked_at: None,
            error: None,
            can_apply: true,
            manual_command: None,
        };
        assert!(!state.apply_harness_updates(vec![]));
        assert!(state.apply_harness_updates(vec![status(HarnessUpdatePhase::Available)]));
        assert!(!state.apply_harness_updates(vec![status(HarnessUpdatePhase::Available)]));
        assert!(state.apply_harness_updates(vec![status(HarnessUpdatePhase::Current)]));
    }

    #[test]
    fn archive_is_immediate_and_stale_frames_cannot_restore_the_row() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None), chat("b", 1, None)]);
        state.selected_chat = Some("a".into());
        let request = state.begin_chat_archive("a", true).unwrap();
        assert_eq!(
            state
                .visible_chats()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            ["b"]
        );
        assert!(state.selected_chat_row().unwrap().archived);
        assert_eq!(state.archivable_selected_chat(), None);
        state.apply_chats(vec![chat("a", 0, None), chat("b", 1, None)]);
        assert!(state.selected_chat_row().unwrap().archived);
        assert_eq!(state.finish_chat_archive("a", request, true, true), None);
        // RPC success alone does not retire the overlay.
        state.apply_chats(vec![chat("a", 0, None), chat("b", 1, None)]);
        assert!(state.selected_chat_row().unwrap().archived);
        let mut confirmed = chat("a", 0, None);
        confirmed.archived = true;
        state.apply_chats(vec![confirmed, chat("b", 1, None)]);
        assert!(state.pending_chat_archives.is_empty());
        // Once confirmed, edits from another device remain authoritative.
        state.apply_chats(vec![chat("a", 0, None), chat("b", 1, None)]);
        assert!(!state.selected_chat_row().unwrap().archived);
    }

    #[test]
    fn archive_confirmation_can_arrive_before_the_rpc_reply() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None)]);
        let request = state.begin_chat_archive("a", true).unwrap();
        let mut confirmed = chat("a", 0, None);
        confirmed.archived = true;
        state.apply_chats(vec![confirmed]);
        assert_eq!(state.pending_chat_archives.len(), 1);
        assert_eq!(state.finish_chat_archive("a", request, true, true), None);
        assert!(state.pending_chat_archives.is_empty());
    }

    #[test]
    fn archive_failure_restores_only_the_archive_flag() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None), chat("b", 1, None)]);
        let request = state.begin_chat_archive("a", true).unwrap();
        assert!(state.begin_chat_archive("b", true).is_some());
        let mut renamed = chat("a", 0, None);
        renamed.title = Some("Updated title".into());
        state.apply_chats(vec![renamed, chat("b", 1, None)]);
        assert_eq!(state.finish_chat_archive("a", request, true, false), None);
        let restored = state.chats.iter().find(|c| c.id == "a").unwrap();
        assert!(!restored.archived);
        assert_eq!(restored.title.as_deref(), Some("Updated title"));
        assert!(state.chats.iter().find(|c| c.id == "b").unwrap().archived);
        assert_eq!(state.pending_chat_archives.len(), 1);
    }

    #[test]
    fn archive_rapid_toggles_share_one_worker_and_send_latest_intent() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None)]);
        let request = state.begin_chat_archive("a", true).unwrap();
        assert!(state.begin_chat_archive("a", false).is_none());
        assert!(!state.chats[0].archived);
        assert_eq!(
            state.finish_chat_archive("a", request, true, true),
            Some(false)
        );
        assert_eq!(state.finish_chat_archive("a", request, false, true), None);
        state.apply_chats(vec![chat("a", 0, None)]);
        assert!(state.pending_chat_archives.is_empty());
    }

    #[test]
    fn archive_new_write_waits_for_its_own_watch_confirmation() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None)]);
        let archive = state.begin_chat_archive("a", true).unwrap();
        assert_eq!(state.finish_chat_archive("a", archive, true, true), None);
        let restore = state.begin_chat_archive("a", false).unwrap();
        assert_ne!(archive, restore);
        assert_eq!(state.finish_chat_archive("a", restore, false, true), None);
        assert!(!state.pending_chat_archives.is_empty());
        let mut stale = chat("a", 0, None);
        stale.archived = true;
        state.apply_chats(vec![stale]);
        assert!(!state.chats[0].archived);
        state.apply_chats(vec![chat("a", 0, None)]);
        assert!(state.pending_chat_archives.is_empty());
    }

    #[test]
    fn archive_followup_failure_rolls_back_to_the_successful_write() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None)]);
        let request = state.begin_chat_archive("a", true).unwrap();
        assert!(state.begin_chat_archive("a", false).is_none());
        assert_eq!(
            state.finish_chat_archive("a", request, true, true),
            Some(false)
        );
        assert_eq!(state.finish_chat_archive("a", request, false, false), None);
        assert!(state.chats[0].archived);
    }

    #[test]
    fn archive_superseded_reply_cannot_roll_back_a_newer_write() {
        let mut state = AppState::new();
        state.apply_chats(vec![chat("a", 0, None)]);
        let old_request = state.begin_chat_archive("a", true).unwrap();
        state.clear_chat_archive_intent("a");
        assert!(!state.chats[0].archived);
        let new_request = state.begin_chat_archive("a", true).unwrap();
        assert_eq!(
            state.finish_chat_archive("a", old_request, true, false),
            None
        );
        assert!(state.chats[0].archived);
        assert_eq!(
            state.finish_chat_archive("a", new_request, true, false),
            None
        );
        assert!(!state.chats[0].archived);
    }

    #[test]
    fn sidebar_row_shows_a_sibling_conversation_working() {
        let now = Utc::now();
        let mut state = AppState::new();
        let mut sibling = chat("sibling", 1, None);
        sibling.thread_id = Some("root".into());
        state.apply_chats(vec![chat("root", 0, None), sibling]);
        let status = |state: &AppState| state.sidebar_chats(now, None)[0].0;
        assert_eq!(status(&state), ChatIndicator::Idle);
        state.begin_pending_send("sibling", "m1", now);
        let rows = state.sidebar_chats(now, None);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1.id, "root");
        assert_eq!(status(&state), ChatIndicator::Working);
    }

    #[test]
    fn a_sibling_conversations_unseen_finish_does_not_badge_the_thread_row() {
        // Opening the thread marks only the tab in front seen, so a check
        // rolled up from another tab would stay on the row being read.
        let now = Utc::now();
        let mut state = AppState::new();
        let mut sibling = chat("sibling", 1, Some(2));
        sibling.thread_id = Some("root".into());
        state.apply_chats(vec![chat("root", 0, None), sibling]);
        assert!(state.chats.iter().any(|c| c.id == "sibling" && c.unseen()));
        assert_eq!(state.sidebar_chats(now, None)[0].0, ChatIndicator::Idle);
    }

    #[test]
    fn visible_chats_hide_spawned_children() {
        let now = Utc::now();
        let mut state = AppState::new();
        let mut child = chat("child", 0, Some(1));
        child.parent_chat_id = Some("parent".into());
        state.apply_chats(vec![child, chat("parent", 1, Some(2))]);
        let visible: Vec<&str> = state.visible_chats().map(|c| c.id.as_str()).collect();
        assert_eq!(visible, ["parent"]);
        // The sidebar list and jump slots follow the same rule.
        let rows: Vec<&str> = state
            .sidebar_chats(now, None)
            .into_iter()
            .map(|(_, c)| c.id.as_str())
            .collect();
        assert_eq!(rows, ["parent"]);
        // The child row itself is still addressable (deep links, tabs).
        assert!(state.chats.iter().any(|c| c.id == "child"));
    }

    #[test]
    fn side_chats_remain_addressable_but_do_not_appear_in_sidebar() {
        let mut state = AppState::new();
        let main = chat("main", 0, None);
        let mut side = chat("side", 1, Some(2));
        side.parent_chat_id = Some(main.id.clone());
        state.apply_chats(vec![main, side]);
        assert_eq!(
            state
                .visible_chats()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            ["main"]
        );
        state.selected_chat = Some("side".into());
        assert_eq!(
            state.selected_chat_row().unwrap().parent_chat_id.as_deref(),
            Some("main")
        );
    }

    #[test]
    fn remote_fork_waits_for_registry_then_observes_deletion() {
        let mut state = AppState::new();
        let mut side = chat("side", 1, None);
        side.parent_chat_id = Some("main".into());
        state.selected_chat = Some(side.id.clone());
        state.pending_side_chat = Some(side.clone());
        state.apply_chats(vec![]);
        assert_eq!(state.selected_chat.as_deref(), Some("side"));
        state.apply_chats(vec![side]);
        assert!(state.pending_side_chat.is_none());
        state.apply_chats(vec![]);
        assert_eq!(state.selected_chat, None);
    }

    #[test]
    fn jump_slots_count_the_rows_the_sidebar_draws() {
        let now = Utc::now();
        let mut state = AppState::new();
        let mut in_space = chat("a", 0, Some(3));
        in_space.space_id = Some("s1".into());
        let mut other_space = chat("b", 1, Some(2));
        other_space.space_id = Some("s2".into());
        let mut archived = chat("gone", 2, Some(1));
        archived.space_id = Some("s1".into());
        archived.archived = true;
        state.apply_spaces(vec![
            space("s1", "d1", "/tmp/s1", 0),
            space("s2", "d1", "/tmp/s2", 1),
        ]);
        state.apply_chats(vec![in_space, other_space, archived]);

        // The archived row is not in the active list, so no slot reaches it.
        let order: Vec<&str> = state
            .sidebar_chats(now, None)
            .iter()
            .map(|(_, c)| c.id.as_str())
            .collect();
        assert_eq!(order.len(), 2);
        assert!(!order.contains(&"gone"));

        // A project filter renumbers: the visible rows only.
        let filtered: Vec<&str> = state
            .sidebar_chats(now, Some("s2"))
            .iter()
            .map(|(_, c)| c.id.as_str())
            .collect();
        assert_eq!(filtered, ["b"]);
    }

    #[test]
    fn archive_shortcut_only_targets_an_open_active_chat() {
        let mut state = AppState::new();
        let mut archived = chat("a", 0, None);
        archived.archived = true;
        state.apply_chats(vec![archived, chat("b", 1, None)]);
        // No chat open: nothing to archive.
        assert_eq!(state.archivable_selected_chat(), None);
        // The open active chat is the target.
        state.selected_chat = Some("b".into());
        assert_eq!(state.archivable_selected_chat(), Some("b"));
        // An already archived chat stays put — the shortcut never unarchives.
        state.selected_chat = Some("a".into());
        assert_eq!(state.archivable_selected_chat(), None);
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
            state: OptimisticState::Sending,
        }
    }

    fn queue_ids(state: &AppState) -> Vec<&str> {
        state.queue.iter().map(|row| row.id.as_str()).collect()
    }

    /// A queued cloud message shows the moment it is sent and is replaced by
    /// the server's row in place: no frame in between drops it, and it is
    /// never listed twice.
    #[test]
    fn a_queued_cloud_message_shows_at_once_and_the_servers_row_replaces_it() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_queue(vec![queued_row("earlier", "earlier")]);
        state.push_optimistic_queued("session", optimistic("q1", "and also"));
        assert_eq!(queue_ids(&state), vec!["earlier", "q1"]);
        // A frame read before the server saved it keeps it.
        state.apply_queue(vec![queued_row("earlier", "earlier")]);
        assert_eq!(queue_ids(&state), vec!["earlier", "q1"]);
        // Saved, still not listed: still shown.
        state.set_optimistic_queued(
            "session",
            "q1",
            OptimisticState::Saved(Utc::now().timestamp_millis()),
        );
        state.apply_queue(vec![queued_row("earlier", "earlier")]);
        assert_eq!(queue_ids(&state), vec!["earlier", "q1"]);
        // The server lists it: one row, the server's.
        state.apply_queue(vec![
            queued_row("earlier", "earlier"),
            queued_row("q1", "and also"),
        ]);
        assert_eq!(queue_ids(&state), vec!["earlier", "q1"]);
        assert!(state.optimistic_queued("q1").is_none());
        // Sent when the turn ends: it leaves the queue for good.
        state.apply_queue(vec![queued_row("earlier", "earlier")]);
        assert_eq!(queue_ids(&state), vec!["earlier"]);
    }

    /// Sent at once by the server (the chat was idle), a saved message
    /// never listed leaves the queue when it reaches the transcript.
    #[test]
    fn a_saved_queued_message_leaves_the_queue_when_it_reaches_the_chat() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.push_optimistic_queued("session", optimistic("q1", "go"));
        state.set_optimistic_queued(
            "session",
            "q1",
            OptimisticState::Saved(Utc::now().timestamp_millis()),
        );
        state.apply_transcript(vec![]);
        assert_eq!(queue_ids(&state), vec!["q1"]);
        state.apply_transcript(vec![SessionMessageEntry {
            id: "message-q1".into(),
            role: zuse_doc::MessageRole::User,
            parts: vec![],
            created_at: 0,
            device_id: "cloud".into(),
            status: None,
            continuation_of: None,
            duration_ms: None,
        }]);
        assert!(state.queue.is_empty());
        // A saved row stays however long no queue read follows its save
        // (the owner's report: messages vanished on a timer while the server
        // still held them)...
        state.push_optimistic_queued("session", optimistic("q2", "late"));
        state.set_optimistic_queued(
            "session",
            "q2",
            OptimisticState::Saved(Utc::now().timestamp_millis() - 10 * 60_000),
        );
        assert_eq!(queue_ids(&state), vec!["q2"]);
        // A read whose send time is unknown never drops it...
        state.apply_queue(vec![]);
        assert_eq!(queue_ids(&state), vec!["q2"]);
        // ...one sent after the save that no longer lists it does (claimed).
        state.apply_queue_read(vec![], Some(Utc::now().timestamp_millis()));
        assert!(state.queue.is_empty());
    }

    /// A message the server refused stays in the queue, marked not sent,
    /// through every frame, until the user retries or removes it.
    #[test]
    fn a_queued_message_the_server_refused_stays_as_not_sent() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.push_optimistic_queued("session", optimistic("q1", "and also"));
        state.set_optimistic_queued("session", "q1", OptimisticState::Failed("not sent".into()));
        state.apply_queue(vec![]);
        assert_eq!(queue_ids(&state), vec!["q1"]);
        assert!(matches!(
            state.optimistic_queued("q1").map(|row| &row.state),
            Some(OptimisticState::Failed(_))
        ));
        // Retry: sending again, same row.
        state.push_optimistic_queued("session", optimistic("q1", "and also"));
        assert_eq!(queue_ids(&state), vec!["q1"]);
        assert_eq!(
            state.optimistic_queued("q1").map(|row| &row.state),
            Some(&OptimisticState::Sending)
        );
        state.drop_optimistic_queued("session", "q1");
        assert!(state.queue.is_empty());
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
    /// first one only that one leaves.
    #[test]
    fn the_queue_lists_every_server_row_and_drops_only_claimed_ones() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        let saved_long_ago = Utc::now().timestamp_millis() - 10 * 60_000;
        // Queued from this app a while ago; the server listed it since.
        state.push_optimistic_queued("session", optimistic("first", "first"));
        state.set_optimistic_queued("session", "first", OptimisticState::Saved(saved_long_ago));
        assert_eq!(
            queue_ids(&state),
            vec!["first"],
            "no queue read yet: the saved message keeps showing, however old"
        );
        state.apply_queue(vec![queued_row("first", "first"), queued_row("yo", "yo")]);
        assert_eq!(queue_ids(&state), vec!["first", "yo"]);
        // A third, just sent and not listed yet.
        state.push_optimistic_queued("session", optimistic("third", "and this"));
        state.set_optimistic_queued(
            "session",
            "third",
            OptimisticState::Saved(Utc::now().timestamp_millis()),
        );
        assert_eq!(queue_ids(&state), vec!["first", "yo", "third"]);
        // A read sent before the third was saved, arriving after the save,
        // still keeps it.
        let saved_at = match state.optimistic_queued("third").map(|row| &row.state) {
            Some(OptimisticState::Saved(at)) => *at,
            other => panic!("saved row expected, got {other:?}"),
        };
        state.apply_queue_read(
            vec![queued_row("first", "first"), queued_row("yo", "yo")],
            Some(saved_at - 1),
        );
        assert_eq!(queue_ids(&state), vec!["first", "yo", "third"]);
        // The running turn claims the first: it leaves, the rest stay in order.
        state.apply_queue_read(
            vec![queued_row("yo", "yo"), queued_row("third", "and this")],
            Some(saved_at + 1),
        );
        assert_eq!(queue_ids(&state), vec!["yo", "third"]);
        // Its message runs and the server lists only the rest.
        state.apply_queue(vec![queued_row("third", "and this")]);
        assert_eq!(queue_ids(&state), vec!["third"]);
    }

    /// The server's message id for each listed cloud row.
    fn message_ids(ids: &[&str]) -> HashMap<String, String> {
        ids.iter()
            .map(|id| ((*id).to_owned(), format!("message-{id}")))
            .collect()
    }

    fn with_files(mut row: zuse_doc::QueuedMessage) -> zuse_doc::QueuedMessage {
        row.attachments = vec!["/home/zuse/.zuse-data/uploads/u1/loader.png".into()];
        row
    }

    /// The owner's report: two messages queued behind a running turn. The
    /// turn ends and the first one runs; its message is in the chat while
    /// the last queue read (the server's queue is re-read on an interval)
    /// still lists it. It leaves the queue at once, the second stays, and
    /// no read sent before it ran (the interval read, the first read after
    /// a reconnect) shows it again.
    #[test]
    fn a_sent_queued_message_leaves_the_queue_once_its_message_is_in_the_chat() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        let before = Utc::now().timestamp_millis() - 1_000;
        let second = with_files(queued_row("second", "there should be timer"));
        state.apply_cloud_queue_read(
            vec![queued_row("first", "and also show image"), second.clone()],
            message_ids(&["first", "second"]),
            Some(before),
        );
        assert_eq!(queue_ids(&state), vec!["first", "second"]);
        // The first runs: its message is in the chat before any queue read.
        state.apply_transcript(vec![user_entry("earlier"), user_entry("message-first")]);
        assert_eq!(queue_ids(&state), vec!["second"]);
        assert_eq!(state.queue[0], second, "the waiting row keeps its files");
        // A read sent before it ran, delivered late, still lists it.
        state.apply_cloud_queue_read(
            vec![queued_row("first", "and also show image"), second.clone()],
            message_ids(&["first", "second"]),
            Some(before),
        );
        assert_eq!(queue_ids(&state), vec!["second"]);
        // A read with no send time (a saved snapshot) doesn't either.
        state.apply_queue(vec![
            queued_row("first", "and also show image"),
            second.clone(),
        ]);
        assert_eq!(queue_ids(&state), vec!["second"]);
        // The server agrees: one row, in order, and the sent one is forgotten.
        let now = Utc::now().timestamp_millis() + 1;
        state.apply_cloud_queue_read(vec![second.clone()], message_ids(&["second"]), Some(now));
        assert_eq!(queue_ids(&state), vec!["second"]);
        assert!(state.dispatched_queued.is_empty());
        // The second runs next, the same way.
        state.apply_transcript(vec![
            user_entry("earlier"),
            user_entry("message-first"),
            user_entry("message-second"),
        ]);
        assert!(state.queue.is_empty());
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
        let after = || Some(Utc::now().timestamp_millis() + 1);
        // The read that no longer lists it first, then the chat.
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_cloud_queue_read(rows(), message_ids(&["a", "b", "c"]), Some(0));
        state.apply_cloud_queue_read(rows()[1..].to_vec(), message_ids(&["b", "c"]), after());
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        state.apply_transcript(vec![user_entry("message-a")]);
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        // The chat first, then the read.
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_cloud_queue_read(rows(), message_ids(&["a", "b", "c"]), Some(0));
        state.apply_transcript(vec![user_entry("message-a")]);
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        state.apply_cloud_queue_read(rows()[1..].to_vec(), message_ids(&["b", "c"]), after());
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
        // A queued message whose id happens to match nothing in the chat stays.
        state.apply_transcript(vec![user_entry("message-a"), user_entry("b")]);
        assert_eq!(queue_ids(&state), vec!["b", "c"]);
    }

    /// Queued from this app and sent by the server before this app heard it
    /// was saved, or before any read listed it: it leaves when its message
    /// is in the chat, and a read sent before that doesn't bring it back.
    #[test]
    fn a_queued_message_sent_before_its_save_was_confirmed_leaves_once() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        state.apply_cloud_queue_read(
            vec![queued_row("first", "first")],
            message_ids(&["first"]),
            Some(0),
        );
        let mut mine = optimistic("mine", "with a file");
        mine.item = with_files(mine.item);
        state.push_optimistic_queued("session", mine);
        assert_eq!(queue_ids(&state), vec!["first", "mine"]);
        state.apply_transcript(vec![
            user_entry("message-first"),
            user_entry("message-mine"),
        ]);
        assert!(state.queue.is_empty(), "both ran: {:?}", queue_ids(&state));
        // The save is confirmed afterwards, and a late read lists it.
        state.set_optimistic_queued(
            "session",
            "mine",
            OptimisticState::Saved(Utc::now().timestamp_millis()),
        );
        state.apply_cloud_queue_read(
            vec![
                queued_row("first", "first"),
                with_files(queued_row("mine", "with a file")),
            ],
            message_ids(&["first", "mine"]),
            Some(1),
        );
        assert!(state.queue.is_empty(), "late read: {:?}", queue_ids(&state));
    }

    /// Each conversation on a computer has its own queue: a message sent in
    /// one doesn't take a row out of another.
    #[test]
    fn a_sent_queued_message_leaves_only_its_own_conversations_queue() {
        let mut state = AppState::new();
        state.selected_chat = Some("one".into());
        state.apply_cloud_queue_read(
            vec![queued_row("one-a", "a")],
            message_ids(&["one-a"]),
            Some(0),
        );
        state.apply_transcript(vec![user_entry("message-one-a")]);
        assert!(state.queue.is_empty());
        // The second conversation: its queue lists its own row, whose
        // message isn't in its chat.
        state.selected_chat = Some("two".into());
        state.apply_transcript(vec![user_entry("message-one-a")]);
        state.apply_cloud_queue_read(
            vec![queued_row("two-a", "a")],
            message_ids(&["two-a"]),
            Some(0),
        );
        assert_eq!(queue_ids(&state), vec!["two-a"]);
        state.push_optimistic_queued("two", optimistic("two-b", "b"));
        assert_eq!(queue_ids(&state), vec!["two-a", "two-b"]);
        state.apply_transcript(vec![user_entry("message-two-a")]);
        assert_eq!(queue_ids(&state), vec!["two-b"]);
    }

    /// The pause Stop puts on a queue is shown for its own chat only.
    #[test]
    fn a_paused_queue_is_reported_for_its_chat() {
        let mut state = AppState::new();
        state.selected_chat = Some("session".into());
        assert!(!state.selected_queue_paused());
        state.set_queue_paused("session", true);
        assert!(state.selected_queue_paused());
        state.selected_chat = Some("other".into());
        assert!(!state.selected_queue_paused());
        state.selected_chat = Some("session".into());
        state.set_queue_paused("session", false);
        assert!(!state.selected_queue_paused());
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
    fn only_network_failures_read_as_an_offline_computer() {
        let network =
            anyhow::Error::from(RpcError::Transport("Could not reach paired engine".into()));
        assert!(unreachable_error(&network));
        assert!(unreachable_error(
            &anyhow::Error::from(RpcError::Closed).context("opening the computer")
        ));
        assert!(!unreachable_error(&anyhow::Error::from(RpcError::Failed(
            "Paired engine authentication failed. Open a new invitation.".into()
        ))));
        assert!(!unreachable_error(&anyhow::anyhow!(
            "The selected computer returned a different identity"
        )));
        // Only a network failure reads as the device being offline.
        let mut state = AppState::new();
        state.connection = ConnectionStatus::Failed(format!("{network:#}"));
        assert!(!state.computer_unreachable());
        state.boot_attempt.unreachable = true;
        assert!(state.computer_unreachable());
        state.connection = ConnectionStatus::Ready;
        assert!(!state.computer_unreachable());
        // A remote computer that isn't connected keeps its workspace on
        // screen, saying why only when retrying alone won't help.
        let mut state = AppState::new();
        state.mark_remote_computer(EngineBootConfig {
            target: None,
            data_dir: std::env::temp_dir(),
            ipc_port: 0,
            edge_url: String::new(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: zuse_protocol::HarnessId::Mock,
        });
        state.connection = ConnectionStatus::Failed(format!("{network:#}"));
        state.boot_attempt.unreachable = true;
        assert!(state.computer_offline());
        assert_eq!(state.gate(), GatePhase::Ready);
        assert_eq!(state.computer_refusal(), None);
        state.boot_attempt.unreachable = false;
        state.connection =
            ConnectionStatus::Failed("Paired access ended. Open a new invitation.".into());
        assert_eq!(
            state.computer_refusal(),
            Some("Paired access ended. Open a new invitation.")
        );
        assert_eq!(state.gate(), GatePhase::Ready);
        // Cached content never bypasses a known sign-in gate.
        state.workspace_scope = Some(WorkspaceScope::Synced);
        state.auth = Some(AuthState::SignedOut);
        assert_eq!(state.gate(), GatePhase::SignIn);
    }

    #[test]
    fn gate_phases() {
        let user = UserProfile {
            id: "u".into(),
            email: "w@example.com".into(),
            name: None,
        };
        assert_eq!(
            gate_phase(&ConnectionStatus::Connecting, None, None),
            GatePhase::Loading
        );
        assert_eq!(
            gate_phase(&ConnectionStatus::Failed("boom".into()), None, None),
            GatePhase::Failed("boom".into())
        );
        assert_eq!(
            gate_phase(
                &ConnectionStatus::Ready,
                Some(WorkspaceScope::Local),
                Some(&AuthState::SignedOut),
            ),
            GatePhase::Ready
        );
        assert_eq!(
            gate_phase(
                &ConnectionStatus::Ready,
                Some(WorkspaceScope::Synced),
                Some(&AuthState::SignedOut),
            ),
            GatePhase::SignIn
        );
        assert_eq!(
            gate_phase(
                &ConnectionStatus::Ready,
                Some(WorkspaceScope::Synced),
                Some(&AuthState::SignedIn {
                    user: user.clone(),
                    org_id: None
                })
            ),
            GatePhase::Ready
        );
        // No org yet → org gate.
        assert_eq!(
            gate_phase(
                &ConnectionStatus::Ready,
                Some(WorkspaceScope::Synced),
                Some(&AuthState::NeedsOrganization { user })
            ),
            GatePhase::OrgGate
        );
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

    fn chat_with_cwd(id: &str, created_min: i64, cwd: Option<&str>) -> Chat {
        let mut c = chat(id, created_min, None);
        c.cwd = cwd.map(str::to_string);
        c
    }

    #[test]
    fn project_labels_from_cwd() {
        assert_eq!(project_label(Some("/home/w/dev/zuse")), "zuse");
        assert_eq!(project_label(Some("/home/w/dev/zuse/")), "zuse");
        assert_eq!(project_label(None), "No project");
        assert_eq!(project_label(Some("~")), "No project");
        assert_eq!(project_label(Some("~/")), "No project");
        assert_eq!(
            project_label(Some("~/.zuse/scratch/2026-10-11-3e4f5a6b")),
            "No project"
        );
        assert_eq!(project_label(Some("   ")), "No project");
        assert_eq!(project_label(Some("/")), "/");
    }

    #[test]
    fn grouped_sidebar_preserves_recency_order() {
        // Input is sidebar-sorted (most recent first).
        let chats = [
            chat_with_cwd("a", 9, Some("/dev/zuse")),
            chat_with_cwd("b", 8, Some("/dev/zed")),
            chat_with_cwd("c", 7, Some("/dev/zuse")),
            chat_with_cwd("d", 6, None),
        ];
        let groups = group_chats(chats.iter());
        let labels: Vec<&str> = groups.iter().map(|g| g.label.as_str()).collect();
        // Groups ordered by their most recent chat; rows keep order.
        assert_eq!(labels, ["zuse", "zed", "No project"]);
        let zuse_ids: Vec<&str> = groups[0].chats.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(zuse_ids, ["a", "c"]);
        assert!(group_chats(std::iter::empty()).is_empty());
    }

    #[test]
    fn relative_times_match_zuse_format() {
        let now = Utc::now();
        let ago = |secs: i64| now - chrono::Duration::seconds(secs);
        assert_eq!(format_time_ago(ago(0), now), "now");
        assert_eq!(format_time_ago(ago(59), now), "now");
        assert_eq!(format_time_ago(ago(60), now), "1m");
        assert_eq!(format_time_ago(ago(59 * 60), now), "59m");
        assert_eq!(format_time_ago(ago(60 * 60), now), "1h");
        assert_eq!(format_time_ago(ago(23 * 3600 + 3599), now), "23h");
        assert_eq!(format_time_ago(ago(24 * 3600), now), "1d");
        assert_eq!(format_time_ago(ago(6 * 86400), now), "6d");
        assert_eq!(format_time_ago(ago(7 * 86400), now), "1w");
        assert_eq!(format_time_ago(ago(30 * 86400), now), "4w");
        assert_eq!(format_time_ago(ago(35 * 86400), now), "1mo");
        assert_eq!(format_time_ago(ago(400 * 86400), now), "1y");
        // Clock skew (future timestamps) clamps to "now".
        assert_eq!(
            format_time_ago(now + chrono::Duration::hours(2), now),
            "now"
        );
    }

    #[test]
    fn chat_location_joins_project_and_branch() {
        let mut c = chat_with_cwd("x", 1, Some("/home/w/dev/soccertcg"));
        c.branch = Some("zuse/rebalance".into());
        assert_eq!(
            chat_location(&c).as_deref(),
            Some("soccertcg · zuse/rebalance")
        );
        c.branch = None;
        assert_eq!(chat_location(&c).as_deref(), Some("soccertcg"));
        c.cwd = None;
        c.branch = Some("main".into());
        assert_eq!(chat_location(&c).as_deref(), Some("main"));
        c.branch = Some("   ".into());
        assert_eq!(chat_location(&c), None);
        c.branch = None;
        assert_eq!(chat_location(&c), None);
        // Projectless: no project name, no folder.
        for cwd in ["~", "~/.zuse/scratch/2026-10-11-3e4f5a6b"] {
            c.cwd = Some(cwd.into());
            assert_eq!(chat_location(&c), None);
        }
    }

    #[test]
    fn org_gate_reducers() {
        assert!(org_name_valid("Acme"));
        assert!(org_name_valid("  padded  "));
        assert!(!org_name_valid(""));
        assert!(!org_name_valid("   "));
        assert!(!org_name_valid(&"x".repeat(65)));

        let rows = parse_orgs(&serde_json::json!({ "orgs": [
            { "id": "m2", "organizationId": "o2", "name": "beta" },
            { "id": "m1", "organizationId": "o1", "name": "Alpha" },
            { "id": "m3", "organizationId": "o1", "name": "Alpha" },
        ]}));
        assert_eq!(rows.len(), 3);
        let sorted = sort_memberships(rows);
        let names: Vec<&str> = sorted.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(
            names,
            ["Alpha", "beta"],
            "case-insensitive sort + dedupe by org id"
        );
        // Bare-array replies parse too; garbage yields empty.
        assert_eq!(
            parse_orgs(&serde_json::json!([{ "id": "m", "organizationId": "o", "name": "n" }]))
                .len(),
            1
        );
        assert!(parse_orgs(&serde_json::json!("nope")).is_empty());
    }

    #[test]
    fn review_comment_body_updates_are_scoped_and_keep_current_metadata() {
        let mut state = AppState::new();
        let original = ReviewComment::file("a.rs", 2, "Original");
        state.add_review_comment("chat-1", original.clone());
        state.add_review_comment("chat-2", original.clone());
        state.begin_review_comment_flush("chat-1", 1);
        state.update_review_comment_line("chat-1", &original.id, 9);
        state.rename_review_comment_path("chat-1", "a.rs", "renamed.rs");
        state.update_review_comment_body("chat-1", &original.id, "Revised".into());
        let mut expected = original.clone();
        expected.path = "renamed.rs".into();
        expected.line = 9;
        expected.body = "Revised".into();
        assert_eq!(state.review_comments("chat-1"), &[expected]);
        assert_eq!(state.review_comments("chat-2"), &[original.clone()]);
        assert!(state.review_comment_flush_pending("chat-1"));
        state.remove_review_comment("chat-1", &original.id);
        state.update_review_comment_body("chat-1", &original.id, "Stale".into());
        state.update_review_comment_body("missing-chat", &original.id, "Stale".into());
        assert!(state.review_comments("chat-1").is_empty());
        assert!(state.review_comments("missing-chat").is_empty());
    }

    #[test]
    fn review_comment_flush_waits_for_every_file_surface() {
        let mut state = AppState::new();

        state.begin_review_comment_flush("chat-1", 1);
        state.begin_review_comment_flush("chat-1", 2);
        assert!(state.review_comment_flush_pending("chat-1"));

        state.finish_review_comment_flush("chat-1", 1);
        assert!(state.review_comment_flush_pending("chat-1"));

        state.finish_review_comment_flush("chat-1", 2);
        assert!(!state.review_comment_flush_pending("chat-1"));
    }

    #[test]
    fn version_triple_parses_and_gates_device_features() {
        assert_eq!(version_triple("0.2.12"), Some((0, 2, 12)));
        assert_eq!(version_triple("0.2.12-beta.1"), Some((0, 2, 12)));
        assert_eq!(version_triple("1.0.0+build7"), Some((1, 0, 0)));
        assert_eq!(version_triple("0.2"), None);
        assert_eq!(version_triple("garbage"), None);

        let mut s = AppState::default();
        assert!(
            !s.device_version_at_least("d1", (0, 2, 12)),
            "unknown device conservatively fails the gate"
        );
        s.devices = vec![Device {
            id: "d1".into(),
            name: "laptop".into(),
            platform: "macos".into(),
            last_seen_at: None,
            created_at: None,
            version: Some("0.2.12".into()),
            cursor_sdk_version: None,
            capabilities: Vec::new(),
        }];
        assert!(s.device_version_at_least("d1", (0, 2, 12)));
        assert!(!s.device_version_at_least("d1", (0, 2, 13)));
        s.devices[0].version = None;
        assert!(
            !s.device_version_at_least("d1", (0, 2, 12)),
            "unstamped version conservatively fails the gate"
        );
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

    #[test]
    fn delivery_degradation_and_queued_sends_tell_the_truth() {
        use zuse_protocol::{ChatConnectivity, ConnectivityState};
        let now = Utc::now();
        let mut s = AppState::default();
        s.local_device_id = Some("local".into());
        let mut remote = chat("c-remote", 0, None);
        remote.device_id = "remote".into();
        let mut local = chat("c-local", 0, None);
        local.device_id = "local".into();
        s.chats = vec![remote, local];
        s.devices = vec![Device {
            id: "remote".into(),
            name: "vps".into(),
            platform: "linux".into(),
            last_seen_at: Some(now),
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: Vec::new(),
        }];
        s.connectivity.state = ConnectivityState::Connected;
        s.connectivity.chats = vec![ChatConnectivity {
            sync_state: zuse_protocol::ChatSyncState::Unknown,
            chat_id: "c-remote".into(),
            connected: true,
            delivery_live: false,
            pending_pushes: 0,
        }];

        // Healthy: nothing degraded.
        assert!(!s.chat_delivery_degraded("c-remote"));
        assert!(!s.chat_delivery_degraded("c-local"));

        // Idle chats can remain without a socket for longer than the engine's
        // grace. A stale down sample during focus must not flash a warning.
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Local;
        s.connectivity.chats[0].connected = false;
        assert!(!s.chat_delivery_degraded("c-remote"));

        // A requested reconnect stays quiet inside its fresh grace window.
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Waiting;
        s.connectivity.chats[0].connected = true;
        assert!(!s.chat_delivery_degraded("c-remote"));
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Connecting;
        assert!(!s.chat_delivery_degraded("c-remote"));

        // A requested or active room down past grace degrades even while
        // globally Connected.
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Waiting;
        s.connectivity.chats[0].connected = false;
        assert!(s.chat_delivery_degraded("c-remote"));
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Connecting;
        assert!(s.chat_delivery_degraded("c-remote"));
        s.connectivity.chats[0].connected = true;

        // Global registry failure and host presence loss still warn for a
        // dormant chat.
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Local;
        s.connectivity.state = ConnectivityState::Reconnecting;
        assert!(s.chat_delivery_degraded("c-remote"));
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Waiting;
        assert!(s.chat_delivery_degraded("c-remote"));

        // A live chat room can deliver while the registry reconnects. The
        // graced `connected` bit alone is not proof, but delivery_live is.
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Synced;
        assert!(s.chat_delivery_degraded("c-remote"));
        s.connectivity.chats[0].delivery_live = true;
        assert!(!s.chat_delivery_degraded("c-remote"));
        s.begin_pending_send("c-remote", "m-live", now);
        assert!(!s.send_queued("c-remote", now));
        s.connectivity.chats[0].sync_state = zuse_protocol::ChatSyncState::Connecting;
        s.connectivity.chats[0].connected = false; // HTTP delivery can outlive the socket.
        assert!(!s.chat_delivery_degraded("c-remote"));
        s.connectivity.chats[0].delivery_live = false;
        assert!(s.chat_delivery_degraded("c-remote"));
        assert!(s.send_queued("c-remote", now));
        s.connectivity.chats[0].connected = true;
        s.connectivity.state = ConnectivityState::Connected;

        // Host gone presence-dark → degraded (a send would queue at best).
        s.connectivity.chats[0].delivery_live = true;
        s.devices[0].last_seen_at = Some(now - TimeDelta::minutes(10));
        assert!(s.chat_delivery_degraded("c-remote"));
        s.devices[0].last_seen_at = Some(now);

        // OS offline: remote degrades; a locally-hosted chat NEVER does (the
        // queued command executes on this device even fully offline).
        s.connectivity.state = ConnectivityState::Offline;
        assert!(s.chat_delivery_degraded("c-remote"));
        assert!(!s.chat_delivery_degraded("c-local"));
        s.connectivity.chats[0].delivery_live = false;

        // Local profile (Disabled): nothing degrades.
        s.connectivity.state = ConnectivityState::Disabled;
        assert!(!s.chat_delivery_degraded("c-remote"));

        // Queued = pending send + degraded path — and degradation HOLDS the
        // overlay past the grace window instead of silently expiring (the
        // no-trace hole).
        s.connectivity.state = ConnectivityState::Offline;
        s.begin_pending_send("c-remote", "m1", now - TimeDelta::seconds(200));
        assert!(s.send_pending("c-remote", now));
        assert!(s.send_queued("c-remote", now));
        // Past the grace: the explicit failed state surfaces alongside.
        assert!(s.send_undelivered("c-remote", now));
        // Retry restarts the clock: back to Queued, no longer failed.
        s.retry_pending_send("c-remote", now);
        assert!(!s.send_undelivered("c-remote", now));
        assert!(s.send_queued("c-remote", now));
        // Path healed with a stale unacked send: the overlay expires after
        // the grace rather than holding forever.
        s.retry_pending_send("c-remote", now - TimeDelta::seconds(200));
        s.connectivity.state = ConnectivityState::Connected;
        assert!(!s.send_pending("c-remote", now));
        assert!(!s.send_queued("c-remote", now));
        // …but the explicit undelivered flag still tells the truth.
        assert!(s.send_undelivered("c-remote", now));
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
    ) -> bool {
        self.engine = Some(EngineHandle::from_test_client(client));
        self.apply_cloud_sidebar_catalog(context, list)
    }
    pub fn fixture_attachment_engine(&mut self, engine: EngineHandle) {
        self.engine = Some(engine);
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
        self.engine = Some(engine);
    }
}

#[cfg(test)]
mod sidebar_diff_stat_tests {
    use super::*;
    use crate::pull_request_test_support::{self as fixture, ScriptedRpc};
    use futures::StreamExt;

    #[gpui::test]
    fn sidebar_sizes_arrive_without_any_changes_view_open(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _runtime = runtime.enter();
        fixture::init(cx);
        let rpc = ScriptedRpc::new(|method, params| async move {
            assert_eq!(method, methods::WATCH_CHECKOUT_DIFFS);
            assert_eq!(
                params["summaryOnly"], true,
                "the sidebar never asks for patches"
            );
            let frame = serde_json::json!([{
                "checkoutId": "checkout", "deviceId": "local", "cwd": "/repo", "patch": "",
                "files": [], "additions": 12, "deletions": 3, "truncated": false,
                "checksum": "sum", "updatedAt": "2026-11-08T00:00:00Z",
            }]);
            Ok(zuse_rpc::RpcReply::Stream(
                futures::stream::once(async move { frame })
                    .chain(futures::stream::pending())
                    .boxed(),
            ))
        });
        let state = cx.update(|cx| fixture::state(cx, Some(rpc.client())));
        state.update(cx, |state, cx| state.reconcile_diff_stat_watches(cx));
        rpc.settle(cx, &runtime, |cx| {
            state.read_with(cx, |state, _| {
                state
                    .checkout_diff_stats
                    .iter()
                    .any(|stat| stat.checkout_id == "checkout" && stat.additions == 12)
            })
        });
    }
}
