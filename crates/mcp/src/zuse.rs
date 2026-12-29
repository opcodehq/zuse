//! The engine client: a thin, reconnecting wrapper over `zuse_rpc` with the
//! snapshot/resolve helpers the tools share.
//!
//! Watch streams are the engine's only read surface for chats, devices,
//! spaces, sessions, and transcripts — there is no one-shot "get" RPC. A
//! snapshot here is "subscribe, take the first item, drop" (drop cancels
//! server-side), which is exactly what the sidebar does on attach.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use zuse_doc::{
    SessionCommandPayload, SessionMessageEntry, TranscriptFrame, apply_transcript_frame,
};
use zuse_protocol::chat_queue::{QueueMessageParams, Queued};
use zuse_protocol::session_commands::{QueueCommandParams, QueuedCommand};
use zuse_protocol::{
    Chat, Device, HarnessId, Model, ReasoningLevel, SandboxLevel, Session, SessionStatus, Space,
    SteeringMode, permission,
};
use zuse_rpc::{RpcClient, RpcError, RpcSubscription, connect_ws, methods};

/// First-item wait for a watch snapshot. Localhost; the engine answers
/// watch attaches in milliseconds unless it is still assembling stores.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(15);
/// Gap between resubscribes when a watch stream ends at a lifecycle
/// boundary (chat2 cutover etc.) — the same contract the UI follows.
const RESUBSCRIBE_DELAY: Duration = Duration::from_millis(300);

/// Which chat this server speaks for, when the engine injected it into a
/// harness. Unset when a human runs `zuse mcp` from a terminal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origin {
    pub chat_id: Option<String>,
    pub device_id: Option<String>,
}

impl Origin {
    pub fn from_env() -> Self {
        let read = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Self {
            chat_id: read("ZUSE_CHAT_ID"),
            device_id: read("ZUSE_DEVICE_ID"),
        }
    }
}

/// `ListHarnesses` row — the engine's `HarnessDescriptor`, re-declared here
/// so this crate does not link the engine.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessInfo {
    pub id: HarnessId,
    pub name: String,
    #[serde(default)]
    pub supports_steering: bool,
    #[serde(default = "default_steering_mode")]
    pub steering_mode: SteeringMode,
    #[serde(default)]
    pub reasoning_levels: Vec<ReasoningLevel>,
    #[serde(default = "default_true")]
    pub installed: bool,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub claude_default: bool,
}

fn default_true() -> bool {
    true
}

fn default_steering_mode() -> SteeringMode {
    SteeringMode::TurnBoundary
}

impl HarnessInfo {
    /// Offered on this device: installed and not switched off in Settings.
    pub fn available(&self) -> bool {
        self.installed && self.enabled.unwrap_or(true)
    }

    /// Can take a prompt inside the running turn (the composer's "Steer").
    pub fn steers_mid_turn(&self) -> bool {
        self.supports_steering && self.steering_mode == SteeringMode::StepBoundary
    }
}

/// Why a `wait_for_turn` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnOutcome {
    /// The chat finished a turn (or was already idle with nothing pending).
    Completed,
    /// The agent asked a question and is blocked on `respond_to_input`.
    AwaitingInput,
    /// The run failed.
    Errored,
    /// The deadline passed with the chat still working (or never starting).
    TimedOut,
}

pub struct Zuse {
    external_token: Option<String>,
    control_token: Option<String>,
    coordinator: bool,
    worker: bool,
    url: String,
    origin: Origin,
    rpc: Mutex<Option<Arc<RpcClient>>>,
}

/// Whether any of `names` is set and non-empty. The legacy names are what
/// engines from before the rename set (legacy, remove after one release).
fn env_set(names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| std::env::var(name).is_ok_and(|v| !v.is_empty()))
}

use zuse_protocol::interns::legacy;

impl Zuse {
    /// Lazy dialer: nothing connects until the first tool call, so `zuse
    /// mcp` starts (and answers `initialize`) even before the engine is up.
    pub fn new(url: String, origin: Origin) -> Self {
        Self {
            external_token: std::env::var("ZUSE_EXTERNAL_MCP_TOKEN").ok(),
            control_token: std::env::var("ZUSE_CONTROL_TOKEN").ok(),
            coordinator: env_set(&[
                "ZUSE_INTERN_ID",
                legacy::COORDINATOR_ENV,
                legacy::ZOT_COORDINATOR_ENV,
            ]),
            worker: env_set(&[
                "ZUSE_INTERN_WORKER_ID",
                legacy::WORKER_ENV,
                legacy::ZOT_WORKER_ENV,
            ]),
            url,
            origin,
            rpc: Mutex::new(None),
        }
    }

    /// Wrap an already-connected client (tests, in-process embedding).
    pub fn with_client(client: RpcClient, origin: Origin) -> Self {
        Self {
            external_token: None,
            control_token: None,
            coordinator: false,
            worker: false,
            url: String::new(),
            origin,
            rpc: Mutex::new(Some(Arc::new(client))),
        }
    }

    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    pub fn with_external_context(mut self, token: Option<String>) -> Self {
        self.external_token = token;
        self
    }

    pub fn is_external(&self) -> bool {
        self.external_token.is_some()
    }

    fn operation(&self, method: &str, params: Value) -> (String, Value) {
        match &self.external_token {
            Some(token) => (
                "ExternalMcpOperation".into(),
                json!({"token":token,"method":method,"params":params}),
            ),
            None => (method.into(), params),
        }
    }

    pub fn with_control_context(mut self, token: Option<String>, coordinator: bool) -> Self {
        self.control_token = token;
        self.coordinator = coordinator;
        self
    }
    pub fn with_worker_context(mut self, worker: bool) -> Self {
        self.worker = worker;
        self
    }
    pub fn is_intern_worker(&self) -> bool {
        self.worker
    }
    pub fn is_coordinator(&self) -> bool {
        self.coordinator
    }

    /// Bind cloud tool requests to the engine-issued credential of this chat.
    pub async fn orchestration(
        &self,
        request: zuse_protocol::cloud_orchestration::Request,
    ) -> anyhow::Result<Value> {
        let chat = self
            .origin
            .chat_id
            .as_deref()
            .context("Cloud orchestration requires an originating chat")?;
        let token = self
            .control_token
            .as_deref()
            .context("Cloud orchestration requires an engine-issued session credential")?;
        self.call_once(
            zuse_protocol::cloud_orchestration::METHOD,
            json!({"chatId":chat,"token":token,"request":request}),
        )
        .await
    }

    pub async fn control(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let token = self
            .control_token
            .as_ref()
            .context("Intern tools require an engine-issued session credential")?;
        self.call_once(
            zuse_protocol::control::CALL,
            json!({"token":token,"method":method,"params":params}),
        )
        .await
    }

    async fn client(&self) -> anyhow::Result<Arc<RpcClient>> {
        let mut slot = self.rpc.lock().await;
        if let Some(client) = slot.as_ref() {
            return Ok(client.clone());
        }
        if self.url.is_empty() {
            bail!("engine connection closed");
        }
        let client = connect_ws(&self.url).await.map_err(|e| {
            anyhow!(
                "no Zuse engine listening at {} ({e}) — is Zuse running?",
                self.url
            )
        })?;
        let client = Arc::new(client);
        *slot = Some(client.clone());
        Ok(client)
    }

    async fn forget_client(&self) {
        self.rpc.lock().await.take();
    }

    /// Unary call with one reconnect on a closed socket (the engine
    /// restarted underneath a long-lived agent session).
    /// A call whose params and reply have protocol types.
    async fn call_typed<P: serde::Serialize, R: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> anyhow::Result<R> {
        let params = serde_json::to_value(params).with_context(|| format!("{method}: params"))?;
        let reply = self.call_once(method, params).await?;
        serde_json::from_value(reply).with_context(|| format!("{method}: unexpected reply"))
    }

    pub async fn call(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let (method, params) = self.operation(method, params);
        let method = method.as_str();
        let client = self.client().await?;
        match client.call(method, params.clone()).await {
            Err(RpcError::Closed) => {
                self.forget_client().await;
                let client = self.client().await?;
                client
                    .call(method, params)
                    .await
                    .map_err(|e| anyhow!("{method}: {e}"))
            }
            other => other.map_err(|e| anyhow!("{method}: {e}")),
        }
    }

    /// Mutating external tools cannot be retried after an uncertain transport failure.
    /// A closed socket is dropped so the next call reconnects; this one is not replayed.
    pub async fn call_once(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let (method, params) = self.operation(method, params);
        let method = method.as_str();
        let reply = self.client().await?.call_scoped(method, params).await;
        if matches!(reply, Err(RpcError::Closed)) {
            self.forget_client().await;
        }
        reply.map_err(|e| anyhow!("{method}: {e}"))
    }

    /// Open a watch stream (reconnecting once if the socket is gone).
    pub async fn subscribe(&self, method: &str, params: Value) -> anyhow::Result<RpcSubscription> {
        let (method, params) = self.operation(method, params);
        let method = method.as_str();
        let client = self.client().await?;
        match client.subscribe_scoped(method, params.clone()).await {
            Err(RpcError::Closed) => {
                self.forget_client().await;
                let client = self.client().await?;
                client
                    .subscribe_scoped(method, params)
                    .await
                    .map_err(|e| anyhow!("{method}: {e}"))
            }
            other => other.map_err(|e| anyhow!("{method}: {e}")),
        }
    }

    /// First item of a watch stream, then cancel it.
    pub async fn snapshot(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let mut rx = self.subscribe(method, params).await?;
        match tokio::time::timeout(SNAPSHOT_TIMEOUT, rx.recv()).await {
            Ok(Some(item)) => Ok(item),
            Ok(None) => bail!("{method}: stream ended before its first snapshot"),
            Err(_) => bail!(
                "{method}: no snapshot within {}s",
                SNAPSHOT_TIMEOUT.as_secs()
            ),
        }
    }

    async fn snapshot_as<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> anyhow::Result<T> {
        let value = self.snapshot(method, params).await?;
        serde_json::from_value(value).with_context(|| format!("{method}: unexpected shape"))
    }

    // ---- reads -------------------------------------------------------------

    pub async fn local_device_id(&self) -> anyhow::Result<String> {
        let value = self.call(methods::LOCAL_DEVICE, json!({})).await?;
        value
            .get("deviceId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("LocalDevice reply missing deviceId"))
    }

    pub async fn engine_info(&self) -> anyhow::Result<Value> {
        self.call(methods::ENGINE_INFO, json!({})).await
    }

    pub async fn devices(&self) -> anyhow::Result<Vec<Device>> {
        self.snapshot_as(methods::WATCH_DEVICES, json!({})).await
    }

    pub async fn spaces(&self) -> anyhow::Result<Vec<Space>> {
        self.snapshot_as(methods::WATCH_SPACES, json!({})).await
    }

    pub async fn chats(&self) -> anyhow::Result<Vec<Chat>> {
        self.snapshot_as(methods::WATCH_CHATS, json!({})).await
    }

    /// The access of the turn this server's chat is running. Asking when that
    /// can't be told: a chat must not hand out more than it has.
    pub async fn running_access(&self) -> SandboxLevel {
        let ask = SandboxLevel::WorkspaceWrite;
        // An external connection never gets more.
        let Some(chat) = self
            .origin
            .chat_id
            .as_deref()
            .filter(|_| !self.is_external())
        else {
            return ask;
        };
        self.call(permission::LIST, json!({ "chatId": chat }))
            .await
            .ok()
            .and_then(|rules| serde_json::from_value(rules["runningAccess"].clone()).ok())
            .unwrap_or(ask)
    }

    pub async fn sessions(&self) -> anyhow::Result<Vec<Session>> {
        self.snapshot_as(methods::WATCH_SESSIONS, json!({})).await
    }

    pub async fn harnesses(&self) -> anyhow::Result<Vec<HarnessInfo>> {
        self.harnesses_on(None).await
    }

    pub async fn harnesses_on(&self, device: Option<&str>) -> anyhow::Result<Vec<HarnessInfo>> {
        let mut params = json!({});
        if let Some(device) = device {
            params["targetDeviceId"] = json!(device);
        }
        let value = self
            .call(methods::LIST_HARNESSES, params)
            .await
            .with_context(|| format!("harness catalog on device {}", device.unwrap_or("local")))?;
        serde_json::from_value(value).with_context(|| {
            format!(
                "ListHarnesses: unexpected catalog on device {}",
                device.unwrap_or("local")
            )
        })
    }

    pub async fn models(&self, harness: HarnessId) -> anyhow::Result<Vec<Model>> {
        self.models_on(harness, None).await
    }

    pub async fn models_on(
        &self,
        harness: HarnessId,
        device: Option<&str>,
    ) -> anyhow::Result<Vec<Model>> {
        let mut params = json!({ "harness": harness });
        if let Some(device) = device {
            params["targetDeviceId"] = json!(device);
        }
        let value = self
            .call(methods::LIST_MODELS, params)
            .await
            .with_context(|| format!("model catalog on device {}", device.unwrap_or("local")))?;
        serde_json::from_value(value).with_context(|| {
            format!(
                "ListModels: unexpected catalog on device {}",
                device.unwrap_or("local")
            )
        })
    }

    /// The full transcript: attach, take the opening `reset` frame, detach.
    pub async fn transcript(&self, chat_id: &str) -> anyhow::Result<Vec<SessionMessageEntry>> {
        self.transcript_on(chat_id, None).await
    }

    pub async fn transcript_on(
        &self,
        chat_id: &str,
        device: Option<&str>,
    ) -> anyhow::Result<Vec<SessionMessageEntry>> {
        let mut params = json!({ "chatId": chat_id });
        if let Some(device) = device {
            params["targetDeviceId"] = json!(device);
        }
        let mut rx = self.subscribe(methods::WATCH_DOC_MESSAGES, params).await?;
        let mut entries = Vec::new();
        let deadline = Instant::now() + SNAPSHOT_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!(
                    "WatchDocMessages: no transcript within {}s",
                    SNAPSHOT_TIMEOUT.as_secs()
                );
            }
            let item = match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Some(item)) => item,
                Ok(None) => bail!("WatchDocMessages: stream ended before the transcript arrived"),
                Err(_) => bail!(
                    "WatchDocMessages: no transcript within {}s",
                    SNAPSHOT_TIMEOUT.as_secs()
                ),
            };
            let is_reset = item.get("reset").is_some();
            let frame: TranscriptFrame =
                serde_json::from_value(item).context("WatchDocMessages: bad frame")?;
            apply_transcript_frame(&mut entries, frame).map_err(|e| anyhow!("transcript: {e}"))?;
            if is_reset {
                return Ok(entries);
            }
        }
    }

    // ---- writes ------------------------------------------------------------

    pub async fn mutate(&self, params: Value) -> anyhow::Result<Value> {
        self.call_once(methods::MUTATE, params).await
    }

    /// Durable command into the chat doc; the host device drains it.
    pub async fn queue_command(
        &self,
        chat_id: &str,
        payload: &SessionCommandPayload,
    ) -> anyhow::Result<String> {
        let params = QueueCommandParams {
            chat_id: chat_id.to_owned(),
            command: payload.clone(),
            transfers: Vec::new(),
            automated: true,
        };
        let reply: QueuedCommand = self.call_typed(methods::QUEUE_COMMAND, &params).await?;
        Ok(reply.command_id)
    }

    /// Queue-row send for a busy chat whose harness cannot steer mid-turn:
    /// the host promotes it when the live turn ends.
    pub async fn queue_message(&self, chat_id: &str, text: &str) -> anyhow::Result<String> {
        let params = QueueMessageParams {
            chat_id: chat_id.to_owned(),
            text: text.to_owned(),
            attachments: Vec::new(),
            hold_for_turn_end: true,
            automated: true,
        };
        let reply: Queued = self.call_typed(methods::QUEUE_MESSAGE, &params).await?;
        Ok(reply.id)
    }

    // ---- resolution --------------------------------------------------------

    /// Full id, unique id prefix, or exact (case-insensitive) title.
    pub async fn resolve_chat(&self, key: &str) -> anyhow::Result<Chat> {
        let key = key.trim();
        if key.is_empty() {
            bail!("chat is required");
        }
        let chats = self.chats().await?;
        resolve_chat_in(&chats, key)
    }

    /// Space id, exact path, display name, or unique path suffix.
    pub async fn resolve_space(&self, key: &str) -> anyhow::Result<Space> {
        let spaces = self.spaces().await?;
        resolve_space_in(&spaces, key.trim())
    }

    /// Resolve the host first when specified, so repeated project names/paths
    /// on other machines cannot influence selection.
    pub async fn resolve_target(
        &self,
        project: Option<&str>,
        device: Option<&str>,
    ) -> anyhow::Result<(Option<Space>, String)> {
        let device = device.map(str::trim).filter(|d| !d.is_empty());
        let host = match device {
            Some(key) => Some(self.resolve_device_id(Some(key)).await?),
            None => None,
        };
        if let Some(project) = project {
            let mut spaces = self.spaces().await?;
            if let Some(host) = &host {
                if let Some(space) = spaces.iter().find(|s| s.id == project.trim()) {
                    anyhow::ensure!(
                        space.device_id == *host,
                        "project {} belongs to device {}, not device {host}",
                        space.id,
                        space.device_id
                    );
                }
                spaces.retain(|s| s.device_id == *host);
            }
            let space = resolve_space_in(&spaces, project.trim())?;
            return Ok((Some(space.clone()), space.device_id));
        }
        Ok((
            None,
            match host {
                Some(host) => host,
                None => self.local_device_id().await?,
            },
        ))
    }

    /// Device id or exact name; `None` means this engine's own device.
    pub async fn resolve_device_id(&self, key: Option<&str>) -> anyhow::Result<String> {
        let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
            return self.local_device_id().await;
        };
        let devices = self.devices().await?;
        if let Some(device) = devices.iter().find(|d| d.id == key) {
            return Ok(device.id.clone());
        }
        let by_name: Vec<&Device> = devices
            .iter()
            .filter(|d| d.name.eq_ignore_ascii_case(key))
            .collect();
        match by_name.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => bail!(
                "no device matches {key:?}; known: {}",
                devices
                    .iter()
                    .map(|d| format!("{} ({})", d.name, d.id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            many => bail!(
                "{} devices are named {key:?}; use an id: {}",
                many.len(),
                many.iter()
                    .map(|d| d.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    // ---- turn waiting ------------------------------------------------------

    /// Block until `chat`'s turn settles.
    ///
    /// `expect_turn` says a send is in flight: the wait then ends only when
    /// the session row moves past `baseline` (a new `last_completed_turn`,
    /// an `awaitingInput`/`errored` stamp newer than the baseline, or a
    /// working→idle edge) — a chat with no row yet, or an idle row identical
    /// to the baseline, is a run that has not started and keeps waiting.
    /// Without `expect_turn` the current posture is answered immediately
    /// unless the chat is working.
    pub async fn wait_for_turn(
        &self,
        chat: &Chat,
        baseline: Option<&Session>,
        expect_turn: bool,
        timeout: Duration,
    ) -> anyhow::Result<(TurnOutcome, Option<Session>)> {
        let deadline = Instant::now() + timeout;
        let mut saw_working = false;
        let mut last: Option<Session> = baseline.cloned();
        'resubscribe: loop {
            if deadline.saturating_duration_since(Instant::now()).is_zero() {
                return Ok((TurnOutcome::TimedOut, last));
            }
            let mut rx = self.subscribe(methods::WATCH_SESSIONS, json!({})).await?;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok((TurnOutcome::TimedOut, last));
                }
                let item = match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Some(item)) => item,
                    Ok(None) => {
                        tokio::time::sleep(RESUBSCRIBE_DELAY).await;
                        continue 'resubscribe;
                    }
                    Err(_) => return Ok((TurnOutcome::TimedOut, last)),
                };
                let sessions: Vec<Session> = match serde_json::from_value(item) {
                    Ok(sessions) => sessions,
                    Err(err) => {
                        tracing::warn!(error = %err, "WatchSessions: unexpected item");
                        continue;
                    }
                };
                let Some(session) = session_for(&sessions, chat) else {
                    // No row at all: the chat never ran. With a send in
                    // flight the row appears when the host picks it up.
                    if expect_turn {
                        continue;
                    }
                    return Ok((TurnOutcome::Completed, None));
                };
                let advanced = baseline.is_none_or(|b| {
                    session.updated_at > b.updated_at
                        || session.last_completed_turn != b.last_completed_turn
                });
                match session.status {
                    SessionStatus::Working => {
                        saw_working = true;
                        last = Some(session);
                    }
                    SessionStatus::AwaitingInput if advanced || saw_working => {
                        return Ok((TurnOutcome::AwaitingInput, Some(session)));
                    }
                    SessionStatus::Errored if advanced || saw_working => {
                        return Ok((TurnOutcome::Errored, Some(session)));
                    }
                    SessionStatus::Idle => {
                        let turn_changed = match baseline {
                            Some(b) => b.last_completed_turn != session.last_completed_turn,
                            // A row that did not exist at send time only
                            // counts once it records a finished turn.
                            None if expect_turn => session.last_completed_turn.is_some(),
                            None => true,
                        };
                        if turn_changed || saw_working {
                            return Ok((TurnOutcome::Completed, Some(session)));
                        }
                        last = Some(session);
                    }
                    _ => {
                        last = Some(session);
                    }
                }
            }
        }
    }
}

/// The session row that speaks for `chat`: the host device's, else the
/// freshest one (a chat re-homed mid-flight can briefly have two).
pub fn session_for(sessions: &[Session], chat: &Chat) -> Option<Session> {
    let mine: Vec<&Session> = sessions.iter().filter(|s| s.chat_id == chat.id).collect();
    mine.iter()
        .find(|s| s.device_id == chat.device_id)
        .or_else(|| mine.iter().max_by_key(|s| s.updated_at))
        .map(|s| (*s).clone())
}

pub fn resolve_chat_in(chats: &[Chat], key: &str) -> anyhow::Result<Chat> {
    if let Some(chat) = chats.iter().find(|c| c.id == key) {
        return Ok(chat.clone());
    }
    let by_prefix: Vec<&Chat> = chats.iter().filter(|c| c.id.starts_with(key)).collect();
    if let [one] = by_prefix.as_slice() {
        return Ok((*one).clone());
    }
    let by_title: Vec<&Chat> = chats
        .iter()
        .filter(|c| {
            c.title
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(key))
        })
        .collect();
    if let [one] = by_title.as_slice() {
        return Ok((*one).clone());
    }
    if by_prefix.len() > 1 {
        bail!(
            "{} chats start with {key:?}; be more specific: {}",
            by_prefix.len(),
            by_prefix
                .iter()
                .map(|c| short(&c.id))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if by_title.len() > 1 {
        bail!(
            "{} chats are titled {key:?}; use an id: {}",
            by_title.len(),
            by_title
                .iter()
                .map(|c| short(&c.id))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    bail!("no chat matches {key:?} (id, id prefix, or exact title); try list_chats")
}

pub fn resolve_space_in(spaces: &[Space], key: &str) -> anyhow::Result<Space> {
    if key.is_empty() {
        bail!("project is required");
    }
    if let Some(space) = spaces.iter().find(|s| s.id == key) {
        return Ok(space.clone());
    }
    let normalized = key.trim_end_matches(['/', '\\']);
    let by_path: Vec<&Space> = spaces
        .iter()
        .filter(|s| s.path.trim_end_matches(['/', '\\']) == normalized)
        .collect();
    let by_name: Vec<&Space> = spaces
        .iter()
        .filter(|s| s.display_name().eq_ignore_ascii_case(normalized))
        .collect();
    let by_suffix: Vec<&Space> = spaces
        .iter()
        .filter(|s| {
            let path = s.path.trim_end_matches(['/', '\\']);
            path.ends_with(normalized) || path.contains(normalized)
        })
        .collect();
    let candidates = if !by_path.is_empty() {
        &by_path
    } else if !by_name.is_empty() {
        &by_name
    } else {
        &by_suffix
    };
    if let [one] = candidates.as_slice() {
        return Ok((*one).clone());
    }
    if candidates.len() > 1 {
        bail!(
            "{} projects match {key:?}; use an id: {}",
            candidates.len(),
            candidates
                .iter()
                .map(|s| format!("{} (id {}, device {})", s.path, s.id, s.device_id))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    bail!("no project matches {key:?} (id, path, or name); try list_projects")
}

/// Eight-char id prefix, the sidebar's convention.
pub fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use futures::{SinkExt, StreamExt};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn lost_queue_reply_does_not_reconnect_and_replay_an_accepted_message() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        let server = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let count = count.clone();
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
                    while let Some(Ok(frame)) = ws.next().await {
                        let frame: zuse_rpc::ClientFrame =
                            serde_json::from_str(frame.to_text().unwrap()).unwrap();
                        // Connecting asks for the engine's profile binding first.
                        if frame.method.as_deref() == Some(methods::ENGINE_INFO) {
                            let reply = json!({"id":frame.id,"ok":{"capabilities":[]}});
                            ws.send(reply.to_string().into()).await.unwrap();
                            continue;
                        }
                        assert_eq!(frame.method.as_deref(), Some(methods::QUEUE_MESSAGE));
                        count.fetch_add(1, Ordering::SeqCst);
                        // The row committed, but the reply never reaches the sender.
                        drop(ws);
                        break;
                    }
                });
            }
        });
        let zuse = Zuse::new(url, Origin::default());
        assert!(zuse.queue_message("chat", "one message").await.is_err());
        assert_eq!(accepted.load(Ordering::SeqCst), 1);
        // A different message afterwards reconnects instead of failing on the dead socket.
        assert!(zuse.queue_message("chat", "next message").await.is_err());
        assert_eq!(accepted.load(Ordering::SeqCst), 2);
        server.abort();
    }
}
