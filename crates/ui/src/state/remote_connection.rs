//! Stable native remote clients; each authentication mode supplies its own channel.
use super::*;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};
pub(super) mod routes;
#[cfg(test)]
mod tests;
#[async_trait]
pub(super) trait Source: Send + Sync {
    /// Whether account sign-in is served by an engine on this machine.
    fn signs_in_on_this_machine(&self) -> bool {
        false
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
    fn cancellation(&self) -> CancellationToken;
    fn closed_message(&self) -> &'static str;
    fn blocked_error(&self, _: &RpcError) -> bool {
        false
    }
    fn legacy_identity(&self) -> bool {
        false
    }
    /// Whether the far side already retries this connection on its own
    /// timer (a cloud computer's controller). Then this side keeps no
    /// backoff of its own: `connect` waits for the next usable connection,
    /// and a failed attempt asks that owner to `retry` instead.
    fn owns_retry(&self) -> bool {
        false
    }
    /// Ask the owner of the retries to try again now. `failed`: this side
    /// could not use the connection it last got (its failure names that
    /// connection, so the owner never replaces a newer or healthy one).
    fn retry(&self, _failed: bool) {}
    async fn connect(self: Arc<Self>) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError>;
    async fn connected(&self, _origin: &str) {}
    /// How long `connect` may take when that is longer than for a computer
    /// that only has to answer.
    fn connect_limit(&self) -> Option<std::time::Duration> {
        None
    }
    fn link_status(&self) -> Option<LinkWatch> {
        None
    }
    /// The distribution, when this is this computer's own engine in WSL.
    fn wsl_only(&self) -> Option<&str> {
        None
    }
    /// The app is quitting: stop what only ran for it.
    async fn shut_down(&self) {}
}
pub(super) type LinkWatch = tokio::sync::watch::Receiver<Option<zuse_rpc::paired_link::LinkStatus>>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Ready,
    Reconnecting,
    Blocked(String),
}
/// What the computer last said about itself, refreshed on every reconnect.
type SharedInfo = Arc<std::sync::RwLock<EngineInfo>>;

const RUNTIME_BINDING: &str = "workspace-runtime-binding:";

fn runtime_binding(info: &EngineInfo) -> Option<&str> {
    info.capabilities
        .iter()
        .find_map(|value| value.strip_prefix(RUNTIME_BINDING))
}

/// Whether `now` is the computer and workspace `before` was. Its name, its
/// features and the versions it runs may differ: it updated.
fn same_computer(before: &EngineInfo, now: &EngineInfo) -> bool {
    before.device_id == now.device_id
        && before.profile_id == now.profile_id
        && before.workspace_scope == now.workspace_scope
        && runtime_binding(before) == runtime_binding(now)
}

struct RemoteEngine {
    client: Arc<RpcClient>,
    info: SharedInfo,
    origin: Arc<std::sync::RwLock<String>>,
    source: Arc<dyn Source>,
    control: zuse_rpc::reconnect::Control,
    status: tokio::sync::watch::Receiver<Status>,
    retry: Arc<tokio::sync::Notify>,
    _reconnect: AbortOnDropHandle<()>,
}
#[async_trait]
impl EngineBackend for RemoteEngine {
    fn signs_in_on_this_machine(&self) -> bool {
        self.source.signs_in_on_this_machine()
    }
    fn cloud_workspace(&self) -> Option<String> {
        self.source.cloud_workspace()
    }
    fn cloud_target(&self) -> Option<CloudTarget> {
        self.source.cloud_target()
    }
    fn initial_chat(&self) -> Option<String> {
        self.source.initial_chat()
    }
    fn client(&self) -> &RpcClient {
        &self.client
    }
    fn remote_status(&self) -> Option<tokio::sync::watch::Receiver<Status>> {
        Some(self.status.clone())
    }
    fn link_status(&self) -> Option<LinkWatch> {
        self.source.link_status()
    }
    fn connection_revision(&self) -> u64 {
        self.control.generation()
    }
    fn latest_info(&self) -> Option<EngineInfo> {
        Some(self.info.read().unwrap_or_else(|e| e.into_inner()).clone())
    }
    fn retry_connection(&self) -> bool {
        if self.source.cancellation().is_cancelled() || self.control.stopped().is_cancelled() {
            return false;
        }
        // One retry, the owner's: a cloud computer's controller tries again
        // (keeping a connection that answers) and this side follows it.
        self.source.retry(false);
        self.retry.notify_one();
        true
    }
    fn connection_stopped(&self) -> bool {
        self.source.cancellation().is_cancelled() || self.control.stopped().is_cancelled()
    }
    fn mode(&self) -> EngineMode {
        EngineMode::Remote {
            url: self
                .origin
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }
    async fn media_client(&self) -> Result<RpcClient, RpcError> {
        let (channel, info, _) = verified(self.source.clone()).await?;
        let same = same_computer(&self.info.read().unwrap_or_else(|e| e.into_inner()), &info);
        if !same {
            self.source.cancellation().cancel();
            return Err(RpcError::Failed(
                "This is a different computer now. Reopen this connection.".into(),
            ));
        }
        Ok(RpcClient::new(channel.outgoing, channel.incoming))
    }
    fn wsl_only(&self) -> Option<&str> {
        self.source.wsl_only()
    }
    async fn shutdown(&self) {
        self.source.cancellation().cancel();
        self.control.close();
        self.source.shut_down().await;
    }
}
/// The first connection of a link, under the same rule as a reconnect: a
/// connection its owner replaced is not a failure.
///
/// A source whose owner retries (a cloud computer's controller) can hand
/// out a connection that ends under the identity check: a new computer's
/// runtime coming up makes the gateway end the controller's channel
/// (`availability_changed`) and the controller opens the next one on its
/// own. That lost connection (`RpcError::Closed`) asks the owner to retry,
/// as `reconnect` does, and waits for its next one. Before, the first
/// connection tried once, so a new cloud Intern's computer failed to attach
/// the moment it became available and its chat stayed empty (0.28.0).
///
/// Any other failure (a typed stop, a computer that does not answer) ends
/// the attempt: the caller shows the computer offline and retries it. A
/// source whose owner does not retry tries once.
async fn first_connection(
    source: Arc<dyn Source>,
) -> Result<(zuse_rpc::reconnect::Channel, EngineInfo, String), RpcError> {
    let mut attempt = 0u32;
    loop {
        // No deadline of its own: the caller bounds the whole first
        // connection (or, for a cloud computer, the controller reports ready
        // or why not).
        let error = match verified(source.clone()).await {
            Ok(connected) => return Ok(connected),
            Err(error) => error,
        };
        if !replaced_under_us(source.as_ref(), &error) {
            return Err(error);
        }
        source.retry(true);
        if attempt % LOG_EVERY == 0 {
            tracing::info!(
                attempt,
                %error,
                "first connection ended while it opened; waiting for the next"
            );
        }
        attempt = attempt.saturating_add(1);
        tokio::time::sleep(owned_delay(attempt)).await;
    }
}

/// The connection ended under this link while its owner keeps retrying,
/// so the owner's next connection is the one to use. A computer whose
/// runtime enrolls during the identity check either closes that connection
/// or answers the check with an error (0.28.6, a new cloud Intern showed
/// "Couldn't connect: Computer identity unavailable" about 8 s after
/// start); both are the same replaced connection.
fn replaced_under_us(source: &dyn Source, error: &RpcError) -> bool {
    source.owns_retry()
        && (matches!(error, RpcError::Closed)
            || matches!(error, RpcError::Failed(message) if message == IDENTITY_UNAVAILABLE))
        && !source.cancellation().is_cancelled()
        && !source.blocked_error(error)
}

/// Identity is verified before a channel can enter the stable RPC client.
/// The computer answered the identity check with an error instead of its
/// identity. A cloud computer does this while its runtime enrolls: the
/// gateway connection the check went out on is replaced under it.
const IDENTITY_UNAVAILABLE: &str = "Computer identity unavailable";

async fn verified(
    source: Arc<dyn Source>,
) -> Result<(zuse_rpc::reconnect::Channel, EngineInfo, String), RpcError> {
    let cancelled = source.cancellation();
    tokio::select! {biased;_=cancelled.cancelled()=>Err(RpcError::Closed),value=verify_identity(source)=>value}
}
async fn verify_identity(
    source: Arc<dyn Source>,
) -> Result<(zuse_rpc::reconnect::Channel, EngineInfo, String), RpcError> {
    let legacy = source.legacy_identity();
    let (mut channel, origin) = source.connect().await?;
    let delivered = channel.engine_info.take();
    let verify = async {
        async fn query(
            channel: &mut zuse_rpc::reconnect::Channel,
            method: &str,
        ) -> Result<serde_json::Value, RpcError> {
            channel
                .outgoing
                .send(serde_json::json!({"id":0,"method":method,"params":{}}).to_string())
                .await
                .map_err(|_| RpcError::Closed)?;
            let text = channel.incoming.recv().await.ok_or(RpcError::Closed)?;
            let frame: zuse_rpc::ServerFrame = serde_json::from_str(&text)
                .map_err(|_| RpcError::Transport("Invalid computer identity response".into()))?;
            if frame.id != 0 {
                return Err(RpcError::Transport(
                    "Unexpected computer identity response".into(),
                ));
            }
            if let Some(error) = frame.err {
                if error == format!("unknown method: {method}") {
                    return Err(RpcError::UnknownMethod(method.into()));
                }
                return Err(RpcError::Failed(IDENTITY_UNAVAILABLE.into()));
            }
            frame
                .ok
                .ok_or_else(|| RpcError::Transport("Computer identity unavailable".into()))
        }
        if let Some(info) = delivered {
            return serde_json::from_value(info)
                .map_err(|_| RpcError::Transport("Invalid computer identity".into()));
        }
        match query(&mut channel, methods::ENGINE_INFO).await {
            Ok(value) => serde_json::from_value(value)
                .map_err(|_| RpcError::Transport("Invalid computer identity".into())),
            Err(RpcError::UnknownMethod(_)) if legacy => {
                let value = query(&mut channel, methods::LOCAL_DEVICE).await?;
                let device = value["deviceId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| RpcError::Transport("Invalid computer identity".into()))?;
                Ok(EngineInfo {
                    profile_id: None,
                    device_id: device.into(),
                    device_name: None,
                    workspace_scope: WorkspaceScope::Synced,
                    cursor_sdk_version: None,
                    capabilities: vec![],
                })
            }
            Err(error) => Err(error),
        }
    };
    let info = tokio::time::timeout(std::time::Duration::from_secs(10), verify)
        .await
        .map_err(|_| RpcError::Transport("Computer identity timed out".into()))??;
    Ok((channel, info, origin))
}
/// How long a paired link may stay in `LinkState::Reattaching` before the UI
/// treats the computer as reconnecting (holding drafts, clearing pending chat
/// spinners, and showing Retry) instead of appearing ready while RPCs stall.
const REATTACH_STATUS_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

enum LeaseEnd {
    Stopped,
    Cancelled,
    Lost,
}

fn link_is_reattaching(status: &Option<zuse_rpc::paired_link::LinkStatus>) -> bool {
    matches!(
        status,
        Some(link) if link.state == zuse_rpc::paired_link::LinkState::Reattaching
    )
}

fn link_is_connected(status: &Option<zuse_rpc::paired_link::LinkStatus>) -> bool {
    matches!(
        status,
        Some(link) if link.state == zuse_rpc::paired_link::LinkState::Connected
    )
}

/// Wait for an attached lease to end while surfacing sustained paired-link
/// reattach attempts as `Status::Reconnecting` so the UI never hangs silently.
async fn wait_for_lease_end(
    stopped: &CancellationToken,
    cancelled: &CancellationToken,
    lease: &CancellationToken,
    status: &tokio::sync::watch::Sender<Status>,
    mut link: Option<LinkWatch>,
    reattach_grace: std::time::Duration,
) -> LeaseEnd {
    let mut reattach_deadline = link
        .as_mut()
        .is_some_and(|watch| link_is_reattaching(&*watch.borrow_and_update()))
        .then(|| tokio::time::Instant::now() + reattach_grace);
    let mut reported_reconnecting = false;
    loop {
        let grace = async {
            match reattach_deadline {
                Some(deadline) if !reported_reconnecting => {
                    tokio::time::sleep_until(deadline).await;
                }
                _ => std::future::pending::<()>().await,
            }
        };
        let link_changed = async {
            match link.as_mut() {
                Some(watch) => watch.changed().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            _ = stopped.cancelled() => return LeaseEnd::Stopped,
            _ = cancelled.cancelled() => return LeaseEnd::Cancelled,
            _ = lease.cancelled() => return LeaseEnd::Lost,
            _ = grace => {
                reported_reconnecting = true;
                status.send_replace(Status::Reconnecting);
            }
            changed = link_changed => {
                if changed.is_err() {
                    link = None;
                    reattach_deadline = None;
                    continue;
                }
                if let Some(watch) = link.as_mut() {
                    let snapshot = watch.borrow_and_update().clone();
                    if link_is_reattaching(&snapshot) {
                        reattach_deadline
                            .get_or_insert_with(|| tokio::time::Instant::now() + reattach_grace);
                    } else {
                        reattach_deadline = None;
                        if reported_reconnecting && link_is_connected(&snapshot) {
                            reported_reconnecting = false;
                            status.send_replace(Status::Ready);
                        }
                    }
                }
            }
        }
    }
}

async fn reconnect(
    source: Arc<dyn Source>,
    known: SharedInfo,
    origin: Arc<std::sync::RwLock<String>>,
    control: zuse_rpc::reconnect::Control,
    status: tokio::sync::watch::Sender<Status>,
    retry: Arc<tokio::sync::Notify>,
    mut lease: CancellationToken,
    reattach_grace: std::time::Duration,
) {
    let stopped = control.stopped();
    let cancelled = source.cancellation();
    // Held for the connection's lifetime: a wake, a returning network path or
    // a changed network during a backoff tries again at once, from the start.
    let mut kicks = Kicks::subscribe();
    loop {
        match wait_for_lease_end(
            &stopped,
            &cancelled,
            &lease,
            &status,
            source.link_status(),
            reattach_grace,
        )
        .await
        {
            LeaseEnd::Stopped => return,
            LeaseEnd::Cancelled | LeaseEnd::Lost => {}
        }
        if cancelled.is_cancelled() {
            control.close();
            status.send_replace(Status::Blocked(source.closed_message().into()));
            tracing::info!("remote connection ended");
            return;
        }
        status.send_replace(Status::Reconnecting);
        let lost_at = tokio::time::Instant::now();
        tracing::info!("remote connection lost; reconnecting");
        let mut attempt = 0u32;
        let owned = source.owns_retry();
        loop {
            // A source whose owner retries keeps no backoff here: its
            // `connect` waits for the owner's next connection.
            let delay = if owned {
                // Never a spin while an old socket retires, nor on a shared
                // connection this side keeps failing to use.
                owned_delay(attempt)
            } else {
                std::time::Duration::from_millis(zuse_protocol::browser_link::retry_delay_ms(
                    attempt,
                ) as u64)
            };
            kicks.drain();
            let kicked = tokio::select! {biased;
                _=stopped.cancelled()=>return,
                _=cancelled.cancelled()=>break,
                _=retry.notified()=>true,
                fresh=kicks.recv()=>fresh,
                _=tokio::time::sleep(delay)=>false,
            };
            // A wake or a new network starts the backoff over. Another
            // socket's success only cuts this wait short, so two reconnecting
            // links cannot keep resetting each other.
            if kicked {
                attempt = 0;
            }
            let result = tokio::select! {biased;
                _=stopped.cancelled()=>return,
                _=cancelled.cancelled()=>break,
                result=tokio::time::timeout(source.connect_limit().unwrap_or(ATTEMPT_LIMIT), verified(source.clone()))=>result
                    .unwrap_or_else(|_| Err(RpcError::Transport("Reconnect attempt timed out".into()))),
            };
            match result {
                Ok((channel, info, next)) => {
                    if !same_computer(&known.read().unwrap_or_else(|e| e.into_inner()), &info) {
                        cancelled.cancel();
                        control.close();
                        status.send_replace(Status::Blocked("This is a different computer now. Reopen it from Remote access before continuing; local edits are preserved.".into()));
                        tracing::info!("remote connection identity changed; stopped");
                        return;
                    }
                    let _ = tokio::time::timeout(ATTEMPT_LIMIT, source.connected(&next)).await;
                    if cancelled.is_cancelled() {
                        break;
                    }
                    // Before the new connection is announced, so whoever takes
                    // it up also has the features the computer has now.
                    *known.write().unwrap_or_else(|e| e.into_inner()) = info;
                    match control.attach(channel) {
                        Ok(next) => lease = next,
                        Err(error) => {
                            if stopped.is_cancelled() {
                                return;
                            }
                            // Never leave the client without a socket and
                            // without anyone trying to get it one.
                            tracing::warn!(%error, "remote connection could not attach; retrying");
                            attempt = attempt.saturating_add(1);
                            continue;
                        }
                    }
                    *origin.write().unwrap_or_else(|e| e.into_inner()) = next;
                    status.send_replace(Status::Ready);
                    tracing::info!(
                        attempts = attempt + 1,
                        down_ms = lost_at.elapsed().as_millis() as u64,
                        "remote connection restored"
                    );
                    break;
                }
                Err(error) => {
                    if source.blocked_error(&error) {
                        cancelled.cancel();
                        control.close();
                        tracing::info!(%error, "remote connection blocked");
                        status.send_replace(Status::Blocked(error.to_string()));
                        return;
                    }
                    if owned {
                        // That connection could not be used: the owner
                        // replaces it if it is really broken, on its own
                        // backoff. Every link shares it, so one that answers
                        // is kept.
                        source.retry(true);
                    }
                    if attempt % LOG_EVERY == 0 {
                        tracing::warn!(
                            attempt,
                            %error,
                            down_ms = lost_at.elapsed().as_millis() as u64,
                            "remote reconnect attempt failed"
                        );
                    }
                    attempt = attempt.saturating_add(1);
                }
            }
        }
    }
}
/// The wait before attempt `attempt` (from 0) of a link whose owner retries:
/// at once, then 250 ms doubling to 4 s.
fn owned_delay(attempt: u32) -> std::time::Duration {
    if attempt == 0 {
        return std::time::Duration::ZERO;
    }
    std::time::Duration::from_millis(250u64 << (attempt - 1).min(4))
}
/// One attempt may never outlive this. Each step inside has its own timeout,
/// but an attempt that hangs must not leave the connection "reconnecting"
/// forever with no fresh try. Above the cloud source's 120 s wait for its
/// computer to report ready.
const ATTEMPT_LIMIT: std::time::Duration = std::time::Duration::from_secs(150);
/// Failed attempts are logged on the first and then every this many.
const LOG_EVERY: u32 = 10;
/// Process events that make a reconnect worth trying now: the system woke,
/// a network path came back (or any socket in the process reconnected), or
/// the network changed.
struct Kicks {
    woke: tokio::sync::broadcast::Receiver<()>,
    online: tokio::sync::broadcast::Receiver<()>,
    network: tokio::sync::broadcast::Receiver<()>,
}
impl Kicks {
    fn subscribe() -> Self {
        Self {
            woke: zuse_sync::wake::subscribe(),
            online: zuse_sync::wake::subscribe_online(),
            network: zuse_sync::wake::subscribe_network_changed(),
        }
    }
    /// Only events during the coming wait cut it short.
    fn drain(&mut self) {
        while self.woke.try_recv().is_ok() {}
        while self.online.try_recv().is_ok() {}
        while self.network.try_recv().is_ok() {}
    }
    /// True for a wake or a network change, false for another socket's success.
    async fn recv(&mut self) -> bool {
        // A lagged receiver still saw an event; a closed one never fires.
        async fn next(rx: &mut tokio::sync::broadcast::Receiver<()>) {
            loop {
                match rx.recv().await {
                    Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        std::future::pending::<()>().await
                    }
                }
            }
        }
        tokio::select! {
            _ = next(&mut self.woke) => true,
            _ = next(&mut self.network) => true,
            _ = next(&mut self.online) => false,
        }
    }
}
pub(super) async fn bootstrap(
    source: Arc<dyn Source>,
    expected_device: Option<&str>,
) -> anyhow::Result<EngineHandle> {
    bootstrap_with_reattach_grace(source, expected_device, REATTACH_STATUS_GRACE).await
}

async fn bootstrap_with_reattach_grace(
    source: Arc<dyn Source>,
    expected_device: Option<&str>,
    reattach_grace: std::time::Duration,
) -> anyhow::Result<EngineHandle> {
    let (channel, info, origin) = first_connection(source.clone()).await?;
    anyhow::ensure!(
        expected_device.is_none_or(|device| info.device_id == device),
        "The selected computer returned a different identity"
    );
    source.connected(&origin).await;
    anyhow::ensure!(
        !source.cancellation().is_cancelled(),
        "The controller account connection closed"
    );
    let (client, control) = RpcClient::reconnecting();
    client.bind_workspace_profile(runtime_binding(&info).map(str::to_owned));
    let lease = control.attach(channel)?;
    let (status, snapshots) = tokio::sync::watch::channel(Status::Ready);
    let retry = Arc::new(tokio::sync::Notify::new());
    let origin = Arc::new(std::sync::RwLock::new(origin));
    let known = Arc::new(std::sync::RwLock::new(info.clone()));
    let task = tokio::spawn(reconnect(
        source.clone(),
        known.clone(),
        origin.clone(),
        control.clone(),
        status,
        retry.clone(),
        lease,
        reattach_grace,
    ));
    let connection_revision = control.generation();
    Ok(EngineHandle {
        connection_revision,
        inner: Arc::new(RemoteEngine {
            client: Arc::new(client),
            info: known,
            origin,
            source,
            control,
            status: snapshots,
            retry,
            _reconnect: AbortOnDropHandle::new(task),
        }),
        engine_info: info,
        deferred_state: None,
    })
}

struct Pairing {
    target: zuse_remote::PairedTarget,
    host: zuse_rpc::paired_link::PairedHost,
    closed: CancellationToken,
}
#[async_trait]
impl Source for Pairing {
    fn cancellation(&self) -> CancellationToken {
        self.closed.clone()
    }
    fn closed_message(&self) -> &'static str {
        "Paired access ended. Open a new invitation before reconnecting."
    }
    fn blocked_error(&self, error: &RpcError) -> bool {
        matches!(error, RpcError::Failed(_))
    }
    fn legacy_identity(&self) -> bool {
        true
    }
    fn retry(&self, _failed: bool) {
        self.host.retry();
    }
    async fn connect(self: Arc<Self>) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
        let channel = self.host.connect(self.closed.clone()).await?;
        let origin = self
            .host
            .status()
            .borrow()
            .as_ref()
            .map_or_else(|| self.target.origin().into(), |s| s.route.origin.clone());
        Ok((channel, origin))
    }
    fn link_status(&self) -> Option<LinkWatch> {
        Some(self.host.status())
    }
}
/// A computer reached over one paired link.
#[cfg(test)]
pub(super) async fn paired(
    target: zuse_remote::PairedTarget,
    data_dir: &std::path::Path,
) -> anyhow::Result<EngineHandle> {
    routes::connect(
        super::ComputerRoutes::single(super::RouteTarget::Paired(target)),
        data_dir,
    )
    .await
}
