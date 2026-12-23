//! Shared interactive cloud transport. Cached projections never acquire one.
use super::*;
use futures::StreamExt;
use std::{
    collections::HashMap,
    sync::{
        Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use zuse_rpc::{RpcClient, RpcError, RpcReply, reconnect::Control};

pub const PAUSED_MESSAGE: &str = "Cloud workspace is paused. Connect to resume.";
pub const PAUSING_MESSAGE: &str =
    "Cloud workspace is pausing. Open saved history to check its state.";
/// An archived computer: no connection can open until the thread is
/// restored, so a reconnect loop must stop on it.
pub const ARCHIVED_MESSAGE: &str = "Unarchive this thread before connecting.";
/// A deleted computer (deleting, or gone with its Intern): nothing restores
/// it, so the connection ends for good and nobody is offered a retry.
pub const DELETED_MESSAGE: &str = "This computer was deleted.";

/// Why a connection stopped trying on its own. Every other failure is
/// transient: the connection retries it on its own timer, however long it
/// lasts, and nobody has to reopen the chat or press Reconnect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    /// Archived: no connection opens until the thread is restored.
    Archived,
    /// Deleted, or being deleted: final. No retry or restore brings it back.
    Deleted,
    /// Nobody is signed in on this controller. Signing in lifts it.
    SignedOut,
    /// The controller's account or organization is not the one this
    /// connection belongs to. Switching back lifts it.
    AccountChanged,
    /// The computer sleeps (or is going to sleep). Only an explicit wake
    /// resumes it; a passive retry never resumes compute.
    Asleep,
    /// Its setup failed for good (repository, environment, a failed start).
    /// An explicit retry or the computer's own Retry restarts it.
    SetupFailed,
}
impl StopReason {
    /// The status state older readers match on.
    fn state(self) -> &'static str {
        match self {
            Self::Asleep => "paused",
            Self::SetupFailed => "failed",
            Self::Archived | Self::Deleted | Self::SignedOut | Self::AccountChanged => "blocked",
        }
    }
}
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    workspace_id: String,
    state: &'static str,
    epoch: u64,
    message: String,
    /// Set only when the connection stopped trying on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<StopReason>,
    /// While it retries on its own: which side is down, so the app never
    /// blames the computer for its own lost connection to Zuse cloud.
    #[serde(skip_serializing_if = "Option::is_none")]
    fault: Option<Fault>,
}
/// Which side of a connection that is retrying is down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Fault {
    /// This app cannot reach Zuse cloud (no network, the service restarting,
    /// a proxy answering for it). The computer keeps working meanwhile.
    Cloud,
    /// Zuse cloud answers, but the computer's runtime is not connected to it:
    /// starting, restarting or updating.
    Computer,
}
pub struct Environment {
    client: Arc<RpcClient>,
    binary_mux: Arc<super::poof_proxy::BinaryMux>,
    status: watch::Receiver<Status>,
    status_send: watch::Sender<Status>,
    retry: Arc<Notify>,
    resume_requested: Arc<AtomicBool>,
    cancel: CancellationToken,
    control: Control,
    task: tokio::task::JoinHandle<()>,
    /// The computer's runtime is known to answer direct requests: a personal
    /// computer's always has. A team computer's runtime answers its members
    /// only since 2026-12-21; an older one ignores them, so for a team
    /// computer this is learned per connection (`answered_on`).
    direct_requests: bool,
    /// One more than the epoch of the connection whose runtime last answered
    /// the health probe (0: none). On a computer not known to answer, only a
    /// probe that fails after this connection has answered proves it broken.
    answered_on: AtomicU64,
}
impl Environment {
    fn updates(self: &Arc<Self>) -> futures::stream::BoxStream<'static, Value> {
        let receiver = self.status.clone();
        futures::stream::unfold(
            (self.clone(), receiver, true),
            |(environment, mut receiver, first)| async move {
                if !first && receiver.changed().await.is_err() {
                    return None;
                }
                // A retained connection can already have an unseen ready value.
                // Consume that version with the initial snapshot as well.
                let value = serde_json::to_value(receiver.borrow_and_update().clone()).ok()?;
                Some((value, (environment, receiver, false)))
            },
        )
        .boxed()
    }
    pub(super) fn ready_client(&self) -> Option<Arc<RpcClient>> {
        (self.status.borrow().state == "ready").then(|| self.client.clone())
    }
    pub(super) fn binary_mux(&self) -> Arc<super::poof_proxy::BinaryMux> {
        self.binary_mux.clone()
    }
    /// Try now. A waiting connection skips the rest of its backoff. A ready
    /// one is shared by every link to this computer, so it is replaced only
    /// when it really is broken: never when it answers, and never when the
    /// caller's failure was on an older connection (`failed_epoch`) that has
    /// already been replaced. Two links asking for a retry used to replace
    /// each other's connection forever. `interactive` may also resume compute.
    async fn retry(&self, interactive: bool, failed_epoch: Option<u64>) -> Retry {
        if interactive {
            self.resume_requested.store(true, Ordering::Release);
        }
        let (ready, epoch) = {
            let status = self.status.borrow();
            (status.state == "ready", status.epoch)
        };
        if ready {
            if failed_epoch.is_some_and(|failed| failed != epoch) {
                return Retry::AlreadyReplaced;
            }
            if self.answers().await {
                self.answered_on
                    .store(epoch.wrapping_add(1), Ordering::Release);
                return Retry::Healthy;
            }
            // A probe proves a connection broken only if its runtime answers
            // probes. A team computer's runtime before 2026-12-21 never did,
            // and replacing its socket on every failed probe closed and
            // reopened it every ~17 s while a team chat stayed open (prod
            // 2026-12-17: 131 of 142 gateway closes in an hour). Until this
            // connection has answered, its socket is kept; keepalive
            // (`SILENCE_LIMIT`) replaces it if it is really dead.
            if !self.direct_requests
                && self.answered_on.load(Ordering::Acquire) != epoch.wrapping_add(1)
            {
                return Retry::Healthy;
            }
            let status = self.status.borrow();
            if status.state != "ready" || status.epoch != epoch {
                return Retry::AlreadyReplaced;
            }
        }
        self.retry.notify_one();
        Retry::Retrying
    }
    /// The ready connection answers a request from the computer.
    async fn answers(&self) -> bool {
        matches!(
            tokio::time::timeout(
                HEALTH_PROBE_LIMIT,
                self.client
                    .call_scoped(zuse_protocol::methods::ENGINE_INFO, json!({})),
            )
            .await,
            Ok(Ok(_))
        )
    }
}
/// What an explicit retry did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum Retry {
    /// The connection was waiting or broken: it is trying again now.
    Retrying,
    /// The ready connection answers: it is kept.
    Healthy,
    /// The failure was on a connection that has since been replaced.
    AlreadyReplaced,
}
/// How long a ready connection may take to answer before a retry replaces it.
const HEALTH_PROBE_LIMIT: Duration = Duration::from_secs(5);
impl Drop for Environment {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.control.close();
        self.task.abort();
    }
}
#[derive(Default)]
pub struct Manager(Mutex<HashMap<(String, String), Weak<Environment>>>);
impl Manager {
    pub(super) fn get(&self, account: &str, workspace: &str) -> Option<Arc<Environment>> {
        self.get_scoped(account, None, workspace)
    }
    fn get_scoped(
        &self,
        account: &str,
        organization: Option<&str>,
        workspace: &str,
    ) -> Option<Arc<Environment>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(scope_key(account, organization), workspace.into()))
            .and_then(Weak::upgrade)
    }
    pub(super) fn retire_scoped(&self, account: &str, organization: Option<&str>, workspace: &str) {
        let environment = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(scope_key(account, organization), workspace.into()))
            .and_then(|v| v.upgrade());
        if let Some(environment) = environment {
            environment.status_send.send_replace(Status {
                workspace_id: workspace.into(),
                state: "blocked",
                epoch: environment.control.generation(),
                message: PAUSING_MESSAGE.into(),
                reason: Some(StopReason::Asleep),
                fault: None,
            });
            environment.cancel.cancel();
            environment.control.close();
            environment.task.abort();
        }
    }
    fn open(
        &self,
        api: Arc<CloudApi>,
        auth: Auth,
        account: String,
        workspace: String,
        interactive_resume: bool,
    ) -> Arc<Environment> {
        let mut entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|_, entry| entry.strong_count() > 0);
        let organization = auth.state().org_id().map(str::to_owned);
        let key = (
            scope_key(&account, organization.as_deref()),
            workspace.clone(),
        );
        if let Some(old) = entries.get(&key).and_then(Weak::upgrade) {
            let state = old.status.borrow().state;
            if state == "ready" {
                old.resume_requested.store(false, Ordering::Release);
            }
            if state != "ready" {
                // A passive reopen may retry transport, but only an explicit
                // request may queue permission to resume compute.
                if interactive_resume {
                    old.resume_requested.store(true, Ordering::Release);
                }
                old.status_send.send_replace(Status {
                    workspace_id: workspace.clone(),
                    state: "connecting",
                    epoch: old.control.generation(),
                    message: "Connecting to cloud workspace…".into(),
                    reason: None,
                    fault: None,
                });
                old.retry.notify_one();
            }
            return old;
        }
        let direct_requests = organization.is_none();
        let (client, control) = RpcClient::reconnecting();
        let cancel = CancellationToken::new();
        let retry = Arc::new(Notify::new());
        let resume_requested = Arc::new(AtomicBool::new(interactive_resume));
        let (status, receiver) = watch::channel(Status {
            workspace_id: workspace.clone(),
            state: "connecting",
            epoch: 0,
            message: "Connecting to cloud workspace…".into(),
            reason: None,
            fault: None,
        });
        let binary_mux = Arc::new(super::poof_proxy::BinaryMux::new());
        let task = tokio::spawn(run(
            api,
            auth,
            account,
            organization,
            workspace,
            control.clone(),
            binary_mux.clone(),
            cancel.clone(),
            retry.clone(),
            resume_requested.clone(),
            status.clone(),
        ));
        let environment = Arc::new(Environment {
            client: Arc::new(client),
            binary_mux,
            control,
            cancel,
            retry,
            resume_requested,
            status: receiver,
            status_send: status,
            task,
            direct_requests,
            answered_on: AtomicU64::new(0),
        });
        entries.insert(key, Arc::downgrade(&environment));
        environment
    }
}
fn scope_key(account: &str, organization: Option<&str>) -> String {
    json!([account, organization]).to_string()
}
struct Failure {
    state: &'static str,
    message: String,
    /// Which side is down; read only while the connection retries.
    fault: Fault,
    /// Set when the connection must stop trying on its own.
    stop: Option<StopReason>,
}
/// A failure the connection retries on its own timer.
fn transient(state: &'static str, message: impl Into<String>) -> Failure {
    Failure {
        state,
        message: message.into(),
        // A computer that is starting is the computer; anything else that
        // fails on the way to it is the connection to Zuse cloud.
        fault: if state == "starting" {
            Fault::Computer
        } else {
            Fault::Cloud
        },
        stop: None,
    }
}
/// A transient failure of the computer itself, with Zuse cloud answering.
fn computer_down(message: impl Into<String>) -> Failure {
    Failure {
        fault: Fault::Computer,
        ..transient("reconnecting", message)
    }
}
/// A failure only an explicit retry or an account change can lift.
fn stopped(reason: StopReason, message: impl Into<String>) -> Failure {
    Failure {
        state: reason.state(),
        message: message.into(),
        fault: Fault::Cloud,
        stop: Some(reason),
    }
}
/// Why no account token could be had for a connection. Only a signed-out
/// account stops the connection until someone signs in again. Anything else
/// (the account service unreachable just after a wake, its short cooldown,
/// a refresh that raced another) passes, so the connection keeps retrying
/// with the real reason instead of parking behind "Sign in".
fn access_failure(workspace: &str, error: &anyhow::Error) -> Failure {
    let signed_out = signed_out(error);
    tracing::warn!(workspace, signed_out, %error, "cloud connection could not get account access");
    if signed_out {
        stopped(
            StopReason::SignedOut,
            "Sign in to connect to cloud workspaces.",
        )
    } else {
        transient(
            "reconnecting",
            format!("Couldn't get cloud access: {error}"),
        )
    }
}
/// The account token failed because nobody is signed in, not because the
/// account service could not be reached or a refresh raced another.
fn signed_out(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<crate::account::AccountError>(),
        Some(crate::account::AccountError::SignedOut)
    ) || matches!(
        error.downcast_ref::<zuse_rpc::TokenError>(),
        Some(zuse_rpc::TokenError::SignedOut)
    )
}
async fn grant(
    api: &CloudApi,
    auth: &Auth,
    account: &str,
    workspace: &str,
    resume: &str,
    interactive_resume: bool,
    organization: Option<&str>,
) -> Result<(zuse_rpc::cloud::Grant, bool), Failure> {
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(stopped(
            StopReason::AccountChanged,
            "The controller account changed. Select the workspace again.",
        ));
    }
    let token = auth
        .access_token()
        .await
        .map_err(|error| access_failure(workspace, &error))?;
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(stopped(
            StopReason::AccountChanged,
            "The controller account or organization changed. Select the workspace again.",
        ));
    }
    let value = api
        .request_scoped(
            &token,
            &["v1", "cloud", "workspaces", workspace],
            None,
            organization,
            &[],
        )
        .await
        .map_err(|e| transient("reconnecting", e.to_string()))?;
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(stopped(
            StopReason::AccountChanged,
            "The controller account or organization changed. Select the workspace again.",
        ));
    }
    let metadata = value.get("workspace").unwrap_or(&value);
    let diagnostics_ready = metadata["runtimeIngressReady"] == true;
    // The computer's runtime is not connected to Zuse cloud right now (it is
    // restarting or updating): a wait for it is the computer's, not ours.
    let runtime_offline = metadata["runtimeState"] == "offline";
    let row: Workspace = serde_json::from_value(metadata.clone())
        .map_err(|_| transient("reconnecting", "Invalid cloud workspace metadata."))?;
    if row.rpc_protocol.as_deref() != Some(zuse_protocol::cloud_gateway::RUST_RPC) {
        // The runtime updates in place; its row then names the protocol.
        return Err(computer_down(
            "This workspace requires a runtime update before connecting.",
        ));
    }
    // Deletion is checked first: a computer deleted while archived is gone.
    if matches!(row.state.as_str(), "deleted" | "deleting") || row.desired_state == "deleted" {
        return Err(stopped(StopReason::Deleted, DELETED_MESSAGE));
    }
    if row.archived() {
        return Err(stopped(StopReason::Archived, ARCHIVED_MESSAGE));
    }
    if let Some(message) = match row.status_code.as_str() {
        "repository_network_unavailable" => Some(
            "The cloud computer couldn't reach GitHub. Retry to restart its setup; repository access is not the problem.",
        ),
        "repository_preparation_failed" => Some(
            "Repository syncing failed. Check repository access before retrying this computer.",
        ),
        "environment_setup_failed" => Some(
            "Environment setup failed. Review the project's Environment settings before starting a new task.",
        ),
        _ => None,
    } {
        return Err(stopped(StopReason::SetupFailed, message));
    }
    if row.state == "failed" {
        return Err(stopped(
            StopReason::SetupFailed,
            format!(
                "Cloud startup failed ({}). Retry after recovering the workspace.",
                row.status_code
            ),
        ));
    }
    if row.state == "paused" || row.desired_state == "paused" {
        if !interactive_resume {
            return Err(stopped(StopReason::Asleep, PAUSED_MESSAGE));
        }
        api.request_scoped(
            &token,
            &["v1", "cloud", "workspaces", workspace, "resume"],
            Some(json!({"workspaceId":workspace,"commandId":resume})),
            organization,
            &[],
        )
        .await
        .map_err(|e| transient("reconnecting", e.to_string()))?;
        return Err(transient("starting", "Resuming cloud workspace…"));
    }
    if row.state != "ready" && !diagnostics_ready {
        let message = match row.status_code.as_str() {
            "repository-syncing" => "Syncing repository…".to_owned(),
            "environment-setup" => "Preparing environment…".to_owned(),
            "allocating" | "provisioning-queued" => "Starting computer…".to_owned(),
            "runtime-starting" | "bootstrapping" => "Connecting runtime…".to_owned(),
            _ => "Preparing cloud computer…".to_owned(),
        };
        return Err(transient("starting", message));
    }
    let value=api.request_scoped(&token,&["v1","cloud","workspaces",workspace,"gateway","ticket"],Some(json!({"protocol":zuse_protocol::cloud_gateway::RUST_PROTOCOL,"rpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC})),organization,&[]).await.map_err(|e|transient("reconnecting", e.to_string()))?;
    let grant: zuse_rpc::cloud::Grant = serde_json::from_value(value)
        .map_err(|_| transient("reconnecting", "Invalid cloud connection authorization."))?;
    let mut expected = api.origin.clone();
    let scheme = if expected.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    expected
        .set_scheme(scheme)
        .map_err(|_| transient("reconnecting", "Invalid cloud connection origin."))?;
    expected
        .path_segments_mut()
        .map_err(|_| transient("reconnecting", "Invalid cloud connection origin."))?
        .clear()
        .extend(["v1", "cloud", "workspaces", workspace, "gateway"]);
    if grant.workspace_id != workspace || grant.ws_url != expected.as_str() {
        return Err(transient(
            "reconnecting",
            "Cloud connection authorization has the wrong destination.",
        ));
    }
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(stopped(
            StopReason::AccountChanged,
            "The controller account or organization changed. Select the workspace again.",
        ));
    }
    Ok((grant, runtime_offline))
}
#[allow(clippy::too_many_arguments)]
async fn run(
    api: Arc<CloudApi>,
    auth: Auth,
    account: String,
    organization: Option<String>,
    workspace: String,
    control: Control,
    binary_mux: Arc<super::poof_proxy::BinaryMux>,
    cancel: CancellationToken,
    retry: Arc<Notify>,
    resume_requested: Arc<AtomicBool>,
    status: watch::Sender<Status>,
) {
    let mut resume = uuid::Uuid::new_v4().to_string();
    let mut failures = 0u32;
    let mut interactive_resume = resume_requested.swap(false, Ordering::AcqRel);
    let mut changes = auth.watch_state();
    let mut kicks = Kicks::subscribe();
    let mut last_failure = None::<(&'static str, String)>;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let result = tokio::select! {biased;_=cancel.cancelled()=>return,result=grant(&api,&auth,&account,&workspace,&resume,interactive_resume,organization.as_deref())=>result};
        let failure = match result {
            Ok((grant, runtime_offline)) => {
                interactive_resume = false;
                resume_requested.store(false, Ordering::Release);
                // This connection alone: replacing it never stops the
                // environment, whose client outlives every socket.
                let link = cancel.child_token();
                // The gateway holds the connection until the runtime joins:
                // say now that the wait is the computer's.
                if runtime_offline && status.borrow().state != "ready" {
                    status.send_modify(|status| {
                        status.state = "reconnecting";
                        status.message = COMPUTER_RECONNECTING.into();
                        status.reason = None;
                        status.fault = Some(Fault::Computer);
                    });
                }
                let channel =
                    zuse_rpc::cloud::connect_channel_with_binary(grant, &workspace, link.clone())
                        .await;
                match channel {
                    Ok((channel, binary_link)) => match control.attach(channel) {
                        Ok(closed) => {
                            binary_mux.attach(binary_link);
                            if failures > 0 {
                                tracing::info!(%workspace, failures, "cloud connection ready");
                            }
                            last_failure = None;
                            let attached_at = tokio::time::Instant::now();
                            status.send_replace(Status {
                                workspace_id: workspace.clone(),
                                state: "ready",
                                epoch: control.generation(),
                                message: String::new(),
                                reason: None,
                                fault: None,
                            });
                            resume_requested.store(false, Ordering::Release);
                            // A retry asked for before this connection opened
                            // was answered by it.
                            drain(&retry);
                            let ended = held(&cancel, &closed, &retry, &mut changes, || {
                                auth.user_id().as_deref() != Some(&account)
                                    || auth.state().org_id() != organization.as_deref()
                            })
                            .await;
                            binary_mux.detach();
                            link.cancel();
                            closed.cancelled().await;
                            // Only a connection that lasted forgets earlier
                            // failures: one that keeps dropping backs off.
                            if attached_at.elapsed() >= STABLE_AFTER {
                                failures = 0;
                            }
                            match ended {
                                Held::Cancelled => return,
                                Held::Dropped => transient(
                                    "reconnecting",
                                    "Cloud connection interrupted. Accepted work continues in the runtime.",
                                ),
                                // Someone asked for it (Reconnect): open the
                                // next connection now, never after a backoff.
                                Held::Replaced => {
                                    status.send_replace(Status {
                                        workspace_id: workspace.clone(),
                                        state: "reconnecting",
                                        epoch: control.generation(),
                                        message: "Reconnecting to the cloud workspace…".into(),
                                        reason: None,
                                        fault: Some(Fault::Cloud),
                                    });
                                    continue;
                                }
                                // The next grant says why, typed.
                                Held::AccountChanged => continue,
                            }
                        }
                        // The environment closed (dropped or retired).
                        Err(_) => return,
                    },
                    // The runtime never joined, or was already gone.
                    Err(e) if runtime_offline || runtime_never_joined(&e) => {
                        computer_down(e.to_string())
                    }
                    Err(e) => transient("reconnecting", e.to_string()),
                }
            }
            Err(error) => error,
        };
        if failure.state != "starting" {
            failures = failures.saturating_add(1);
        }
        let wait = after_failure(&failure, failures);
        // A connection that never comes up must say why: log each new
        // reason, and a repeated one now and then.
        let reason = (failure.state, failure.message.clone());
        if last_failure.as_ref() != Some(&reason)
            || (failures > 0 && failures.is_multiple_of(LOG_EVERY))
        {
            tracing::info!(%workspace, state = failure.state, failures, stop = ?failure.stop,
                message = %failure.message, "cloud connection not ready");
            last_failure = Some(reason);
        }
        status.send_replace(Status {
            workspace_id: workspace.clone(),
            state: failure.state,
            epoch: control.generation(),
            message: failure.message,
            reason: failure.stop,
            fault: failure.stop.is_none().then_some(failure.fault),
        });
        let backoff = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending().await,
            }
        };
        // Only what happens during this wait cuts it short.
        kicks.drain();
        changes.mark_seen();
        tokio::select! {biased;
            _=cancel.cancelled()=>return,
            _=retry.notified()=>{if failure.stop.is_some(){failures=0;}interactive_resume=resume_requested.swap(false, Ordering::AcqRel);if interactive_resume{resume=uuid::Uuid::new_v4().to_string();}},
            // A wake or a returning network is worth trying at once, from
            // the start of the backoff.
            _=kicks.recv(), if wait.is_some()=>{failures=0;},
            // Signing in again (or switching back) may lift the refusal.
            _=account_changed(&mut changes)=>{},
            _=backoff=>{}
        }
    }
}
/// How a ready connection ended.
#[derive(Debug, PartialEq, Eq)]
enum Held {
    Cancelled,
    /// Its socket closed.
    Dropped,
    /// An explicit retry replaced it.
    Replaced,
    /// The controller's account no longer matches: it is closed, and the next
    /// grant refuses with a typed reason until the account matches again.
    AccountChanged,
}
/// Hold a ready connection until it ends.
async fn held(
    cancel: &CancellationToken,
    closed: &CancellationToken,
    retry: &Notify,
    changes: &mut super::identity::Changes,
    account_mismatch: impl Fn() -> bool,
) -> Held {
    // A closed account watch never fires again.
    let mut watching = true;
    loop {
        tokio::select! {biased;
            _=cancel.cancelled()=>return Held::Cancelled,
            _=closed.cancelled()=>return Held::Dropped,
            _=retry.notified()=>return Held::Replaced,
            changed=changes.changed(), if watching=>{
                if changed.is_err() {
                    watching = false;
                } else if account_mismatch() {
                    return Held::AccountChanged;
                }
            }
        }
    }
}
/// Forget a retry already answered.
fn drain(retry: &Notify) {
    use futures::FutureExt as _;
    let _ = retry.notified().now_or_never();
}
/// A change of the controller's account. A closed watch never fires.
async fn account_changed(changes: &mut super::identity::Changes) {
    if changes.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}
/// Process events after which a connection that is waiting to retry should
/// try now: the system woke from sleep, a network path came back, or the
/// network changed.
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
    fn drain(&mut self) {
        while self.woke.try_recv().is_ok() {}
        while self.online.try_recv().is_ok() {}
        while self.network.try_recv().is_ok() {}
    }
    async fn recv(&mut self) {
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
            _ = next(&mut self.woke) => {}
            _ = next(&mut self.online) => {}
            _ = next(&mut self.network) => {}
        }
    }
}

/// What a wait for the computer's own runtime says.
const COMPUTER_RECONNECTING: &str = "The computer is reconnecting to Zuse cloud…";
/// The gateway answered but the runtime did not join within its wait.
fn runtime_never_joined(error: &RpcError) -> bool {
    matches!(error, RpcError::Transport(message) if message == zuse_rpc::cloud::RUNTIME_UNAVAILABLE)
}
/// A repeated failure reason is logged once per this many attempts.
const LOG_EVERY: u32 = 20;
/// Consecutive failures after which retries slow to `SLOW_RETRY`: about a
/// minute of fast retries, longer than a deploy's restart.
const SLOW_AFTER: u32 = 16;
/// The longest wait between fast retries. A restarted service is back within
/// a few seconds; a longer wait only added to how long a chat said
/// "Reconnecting" after it was back.
const FAST_RETRY_MAX: Duration = Duration::from_secs(4);
/// How often a long outage is still retried on its own. A gateway outage (a
/// runtime restarting, a network change) outlives the fast retries; the
/// connection must come back without anyone reopening it.
const SLOW_RETRY: Duration = Duration::from_secs(15);
/// A connection that stayed up this long forgets earlier failures.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// How long a failed attempt waits before the next; `None` only for a typed
/// stop, which waits for an explicit retry or an account change. Everything
/// else retries on this timer however long it lasts. A passive retry never
/// resumes compute (only an interactive request can), so retrying costs a
/// metadata read and a ticket, never a running machine.
fn after_failure(failure: &Failure, failures: u32) -> Option<Duration> {
    match failure.stop {
        Some(_) => None,
        None if failure.state == "starting" => Some(Duration::from_millis(500)),
        None if failures < SLOW_AFTER => Some(Duration::from_millis(
            (500u64 << failures.min(5)).min(FAST_RETRY_MAX.as_millis() as u64),
        )),
        None => Some(SLOW_RETRY),
    }
}

pub async fn handle(auth: &Auth, method: &str, params: Value) -> Result<RpcReply, RpcError> {
    let api = CloudApi::shared().map_err(|e| RpcError::Failed(e.to_string()))?;
    handle_with_api(auth, method, params, api).await
}
pub(crate) async fn handle_with_api(
    auth: &Auth,
    method: &str,
    params: Value,
    api: Arc<CloudApi>,
) -> Result<RpcReply, RpcError> {
    if !auth.workos_enabled() && !api.loopback {
        return Err(RpcError::Failed(
            "Sign in to access cloud workspaces.".into(),
        ));
    }
    let account = auth
        .user_id()
        .ok_or_else(|| RpcError::Failed("Sign in to access cloud workspaces.".into()))?;
    let organization = auth.state().org_id().map(str::to_owned);
    if params["expectedOrganizationId"].as_str() != organization.as_deref()
        || params
            .get("expectedAccountId")
            .is_some_and(|v| v.as_str() != Some(account.as_str()))
        || (organization.is_some()
            && params["expectedAccountId"].as_str() != Some(account.as_str()))
    {
        return Err(RpcError::Failed(
            "The account or organization changed. Select the workspace again.".into(),
        ));
    }
    let workspace = params["workspaceId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or_else(|| RpcError::BadParams("Select a cloud workspace.".into()))?
        .to_owned();
    if method == zuse_protocol::methods::CLOUD_ENVIRONMENT {
        let interactive_resume = match params.get("interactiveResume") {
            None => true,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(RpcError::BadParams(
                    "interactiveResume must be a boolean.".into(),
                ));
            }
        };
        let environment = api.environments.open(
            api.clone(),
            auth.clone(),
            account,
            workspace,
            interactive_resume,
        );
        let stream = environment.updates();
        return Ok(RpcReply::Stream(stream));
    }
    if method == zuse_protocol::methods::CLOUD_ENVIRONMENT_RETRY {
        // The same retry the connection's own timer runs. Nothing to retry
        // when no one watches this computer: opening a watch starts one.
        let environment =
            api.environments
                .get_scoped(&account, organization.as_deref(), &workspace);
        let Some(environment) = environment else {
            return RpcReply::value(&json!({"retrying": false}));
        };
        let outcome = environment
            .retry(
                params["interactiveResume"] == true,
                params["failedEpoch"].as_u64(),
            )
            .await;
        return RpcReply::value(
            &json!({"retrying": outcome == Retry::Retrying, "outcome": outcome}),
        );
    }
    if method == zuse_protocol::methods::CLOUD_POOF_OPEN {
        let environment = api
            .environments
            .get_scoped(&account, organization.as_deref(), &workspace)
            .ok_or_else(|| {
                RpcError::Failed("Connect to the computer before opening Desktop.".into())
            })?;
        let client = environment.ready_client().ok_or_else(|| {
            RpcError::Failed("Connecting to the computer. Try again in a moment.".into())
        })?;
        let attached = client
            .call(zuse_protocol::methods::POOF_ATTACH, json!({}))
            .await?;
        let token = attached["token"]
            .as_str()
            .filter(|t| t.len() == 43)
            .ok_or_else(|| RpcError::Capability("poof_direct_unsupported".into()))?
            .to_owned();
        if attached["directBinary"] != true {
            return Err(RpcError::Capability("poof_direct_unsupported".into()));
        }
        let display_token = attached["displayToken"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let (port, cancel) = super::poof_proxy::open_local_proxy(
            environment.binary_mux(),
            token.clone(),
            display_token,
        )
        .await
        .map_err(|e| RpcError::Failed(e.to_string()))?;
        let url = format!("http://127.0.0.1:{port}/#{token}");
        let guard = cancel.drop_guard();
        let stream = futures::stream::once(async move { json!({"url": url}) }).chain(
            futures::stream::unfold(Some((guard, environment)), |state| async move {
                let _held = state;
                std::future::pending::<Option<(Value, _)>>().await
            }),
        );
        return Ok(RpcReply::Stream(stream.boxed()));
    }
    let name = params["method"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| RpcError::BadParams("Missing cloud RPC method.".into()))?;
    let id = params["requestId"]
        .as_u64()
        .ok_or_else(|| RpcError::BadParams("Missing cloud request ID.".into()))?;
    let mut command_params = params["params"].clone();
    if let (Some(logical), Some(object)) = (
        params["logicalCommandId"].as_str(),
        command_params.as_object_mut(),
    ) {
        object
            .entry("cloudCommandId")
            .or_insert_with(|| json!(logical));
    }
    if let Some(reply) = super::task_commands::maybe_forward(
        api.clone(),
        auth.clone(),
        account.clone(),
        organization.clone(),
        workspace.clone(),
        name,
        command_params,
        id,
    )
    .await?
    {
        return Ok(reply);
    }
    let environment = api
        .environments
        .get_scoped(&account, organization.as_deref(), &workspace)
        .ok_or_else(|| {
            RpcError::Failed("Select the cloud environment before using its tools.".into())
        })?;
    let forward = environment
        .client
        .forward(name, params["params"].clone())
        .await
        .inspect_err(|error| {
            if let Some(repeats) =
                super::failure_log::admit(&format!("forward {workspace} {name} {error}"))
            {
                tracing::warn!(%workspace, method = name, repeats, %error, "cloud computer call failed");
            }
        })?;
    let stream = futures::stream::unfold(
        (environment, forward),
        move |(environment, mut forward)| async move {
            let mut frame = forward.recv().await?;
            frame.id = id;
            Some((serde_json::to_value(frame).ok()?, (environment, forward)))
        },
    )
    .boxed();
    Ok(RpcReply::Stream(stream))
}

/// The connection to `workspace`'s computer, when this engine has one that is
/// ready now. Never opens one and never wakes a computer.
pub(super) fn connected(
    api: &CloudApi,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
) -> Option<Arc<RpcClient>> {
    api.environments
        .get_scoped(account, organization, workspace)?
        .ready_client()
}

/// Connect to `workspace` (waking a sleeping computer) and call `method` on
/// it once it is ready, holding the connection for the call.
pub(crate) async fn call_when_ready(
    api: Arc<CloudApi>,
    auth: &Auth,
    workspace: &str,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value> {
    let account = auth
        .user_id()
        .ok_or_else(|| anyhow::anyhow!("Sign in to access cloud workspaces."))?;
    let environment = api.environments.open(
        api.clone(),
        auth.clone(),
        account,
        workspace.to_owned(),
        true,
    );
    let mut status = environment.status.clone();
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let (state, message) = {
            let current = status.borrow_and_update();
            (current.state, current.message.clone())
        };
        match state {
            "ready" => break,
            "paused" | "blocked" if message == ARCHIVED_MESSAGE || message == DELETED_MESSAGE => {
                anyhow::bail!("{message}")
            }
            _ => {}
        }
        match tokio::time::timeout_at(deadline, status.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => anyhow::bail!("The cloud computer's connection closed."),
            Err(_) => anyhow::bail!("The cloud computer didn't connect in time. {message}"),
        }
    }
    tokio::time::timeout_at(deadline, environment.client.call_scoped(method, params))
        .await
        .map_err(|_| anyhow::anyhow!("The cloud computer didn't answer the handoff in time."))?
        .map_err(Into::into)
}

/// Pause is admitted on the controller and outlives a disappearing UI waiter.
pub async fn pause(auth: &Auth, params: Value) -> Result<Value> {
    let api = CloudApi::shared()?;
    pause_with_api(auth, params, api).await
}
pub(crate) async fn pause_with_api(
    auth: &Auth,
    params: Value,
    api: Arc<CloudApi>,
) -> Result<Value> {
    ensure!(
        auth.workos_enabled() || api.loopback,
        "Sign in to access cloud workspaces."
    );
    let account = auth
        .user_id()
        .ok_or_else(|| anyhow::anyhow!("Sign in to access cloud workspaces."))?;
    let organization = auth.state().org_id().map(str::to_owned);
    ensure!(
        params["expectedAccountId"].as_str() == Some(account.as_str())
            && params["expectedOrganizationId"].as_str() == organization.as_deref(),
        "The account changed. Select the workspace again."
    );
    let workspace = params["workspaceId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or_else(|| anyhow::anyhow!("Select a workspace."))?
        .to_owned();
    let command = params["commandId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| anyhow::anyhow!("Pause request is missing."))?
        .to_owned();
    let token = auth.access_token().await.map_err(|error| {
        if signed_out(&error) {
            anyhow::anyhow!("Sign in to access cloud workspaces.")
        } else {
            tracing::warn!(%error, "cloud pause could not get account access");
            anyhow::anyhow!("Couldn't get cloud access: {error}")
        }
    })?;
    ensure!(
        auth.user_id().as_deref() == Some(account.as_str())
            && auth.state().org_id() == organization.as_deref(),
        "The account changed. Select the workspace again."
    );
    api.environments
        .retire_scoped(&account, organization.as_deref(), &workspace);
    tokio::spawn(async move {
        let value = api
            .request_scoped(
                &token,
                &["v1", "cloud", "workspaces", &workspace, "pause"],
                Some(json!({"workspaceId":workspace,"commandId":command})),
                organization.as_deref(),
                &[],
            )
            .await?;
        Ok(json!({"accountId":account,"organizationId":organization,"workspace":value}))
    })
    .await
    .map_err(|_| {
        anyhow::anyhow!("Pause was interrupted. Retry the same request to check its state.")
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    #[tokio::test]
    async fn retained_connections_are_isolated_by_actor_and_organization() {
        let manager = Manager::default();
        let (client, control) = RpcClient::reconnecting();
        let (status_send, status) = watch::channel(Status {
            workspace_id: "same-computer".into(),
            state: "ready",
            epoch: 1,
            message: String::new(),
            reason: None,
            fault: None,
        });
        let environment = Arc::new(Environment {
            client: Arc::new(client),
            binary_mux: Arc::new(super::poof_proxy::BinaryMux::new()),
            control,
            status,
            status_send,
            retry: Arc::new(Notify::new()),
            resume_requested: Arc::new(AtomicBool::new(false)),
            cancel: CancellationToken::new(),
            task: tokio::spawn(std::future::pending()),
            direct_requests: false,
            answered_on: AtomicU64::new(0),
        });
        manager.0.lock().unwrap().insert(
            (scope_key("actor", Some("org-a")), "same-computer".into()),
            Arc::downgrade(&environment),
        );
        assert!(
            manager
                .get_scoped("actor", Some("org-a"), "same-computer")
                .is_some()
        );
        assert!(manager.get("actor", "same-computer").is_none());
        assert!(
            manager
                .get_scoped("actor", Some("org-b"), "same-computer")
                .is_none()
        );
        assert!(
            manager
                .get_scoped("another-actor", Some("org-a"), "same-computer")
                .is_none()
        );
        manager.retire_scoped("actor", Some("org-b"), "same-computer");
        assert!(!environment.cancel.is_cancelled());
        manager.retire_scoped("actor", Some("org-a"), "same-computer");
        assert!(environment.cancel.is_cancelled());
        assert!(
            manager
                .get_scoped("actor", Some("org-a"), "same-computer")
                .is_none()
        );
    }
    #[test]
    fn transient_failures_slow_down_but_never_stop_retrying() {
        let interrupted = transient("reconnecting", "interrupted");
        assert_eq!(
            after_failure(&interrupted, 1),
            Some(Duration::from_millis(1000))
        );
        // A restarting service is back within seconds: the next attempt
        // is never more than a few seconds after it returns.
        assert_eq!(after_failure(&interrupted, 7), Some(FAST_RETRY_MAX));
        let fast: Duration = (1..SLOW_AFTER)
            .map(|n| after_failure(&interrupted, n).unwrap())
            .sum();
        assert!(fast >= Duration::from_secs(45), "{fast:?}");
        // A sustained outage keeps trying on its own, so it recovers when
        // the gateway does without anyone reopening the chat.
        for failures in [SLOW_AFTER, SLOW_AFTER + 1, 1000] {
            assert_eq!(after_failure(&interrupted, failures), Some(SLOW_RETRY));
        }
        // A starting computer is polled quickly however long it takes.
        assert_eq!(
            after_failure(&transient("starting", "starting"), 50),
            Some(Duration::from_millis(500))
        );
    }
    /// The status says which side is down, so the app can tell "can't reach
    /// Zuse cloud" from "the computer is restarting".
    #[test]
    fn a_retrying_status_names_the_side_that_is_down() {
        assert_eq!(transient("reconnecting", "x").fault, Fault::Cloud);
        assert_eq!(transient("starting", "x").fault, Fault::Computer);
        assert_eq!(computer_down("x").fault, Fault::Computer);
        assert!(runtime_never_joined(&RpcError::Transport(
            zuse_rpc::cloud::RUNTIME_UNAVAILABLE.into()
        )));
        assert!(!runtime_never_joined(&RpcError::Closed));
        let status = serde_json::to_value(Status {
            workspace_id: "w".into(),
            state: "reconnecting",
            epoch: 1,
            message: String::new(),
            reason: None,
            fault: Some(Fault::Computer),
        })
        .unwrap();
        assert_eq!(status["fault"], "computer");
    }
    /// Only a typed stop waits for an explicit retry or an account change;
    /// it says which, and keeps the state older readers match on.
    #[test]
    fn only_typed_stops_wait_for_someone() {
        for (reason, state) in [
            (StopReason::Archived, "blocked"),
            (StopReason::Deleted, "blocked"),
            (StopReason::SignedOut, "blocked"),
            (StopReason::AccountChanged, "blocked"),
            (StopReason::Asleep, "paused"),
            (StopReason::SetupFailed, "failed"),
        ] {
            let failure = stopped(reason, "why");
            assert_eq!(failure.state, state, "{reason:?}");
            assert_eq!(after_failure(&failure, 1), None, "{reason:?}");
        }
        let status = serde_json::to_value(Status {
            workspace_id: "w".into(),
            state: "blocked",
            epoch: 1,
            message: String::new(),
            reason: Some(StopReason::SignedOut),
            fault: None,
        })
        .unwrap();
        assert_eq!(status["reason"], "signedOut");
        let status = serde_json::to_value(Status {
            workspace_id: "w".into(),
            state: "reconnecting",
            epoch: 1,
            message: String::new(),
            reason: None,
            fault: None,
        })
        .unwrap();
        assert!(status.get("reason").is_none());
    }
    #[test]
    fn only_a_signed_out_account_stops_a_connection() {
        use crate::account::AccountError;
        let signed_out = access_failure("w", &AccountError::SignedOut.into());
        assert_eq!(
            (signed_out.state, signed_out.stop),
            ("blocked", Some(StopReason::SignedOut)),
            "Nothing but signing in again can lift this one"
        );
        assert_eq!(
            signed_out.message,
            "Sign in to connect to cloud workspaces."
        );
        let workspace_signed_out = access_failure("w", &zuse_rpc::TokenError::SignedOut.into());
        assert_eq!(workspace_signed_out.stop, Some(StopReason::SignedOut));
        for error in [
            anyhow::Error::from(AccountError::Unavailable),
            AccountError::Changed.into(),
            AccountError::InvalidResponse.into(),
            anyhow::anyhow!("Your account changed. Reopen this view."),
        ] {
            let text = error.to_string();
            let failure = access_failure("w", &error);
            assert_eq!(
                (failure.state, failure.stop),
                ("reconnecting", None),
                "{text}"
            );
            assert!(failure.message.contains(&text), "{}", failure.message);
            assert!(!failure.message.contains("Sign in"), "{}", failure.message);
        }
    }
    fn row(state: &str, status_code: &str, rpc: &str) -> Value {
        json!({"workspaceId":"computer","chatId":"thread","initialSessionId":"session","branch":"feature","state":state,"desiredState":if state == "paused" {"paused"} else {"ready"},"statusCode":status_code,"revision":3,"rpcProtocol":rpc})
    }
    /// A fixture API whose `n`th read of the computer answers `answer(n)`,
    /// and whose ticket route refuses. Returns its origin and read counter.
    async fn fixture(
        answer: impl Fn(usize) -> (axum::http::StatusCode, Value) + Clone + Send + Sync + 'static,
    ) -> (
        String,
        Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use axum::http::StatusCode;
        use std::sync::atomic::AtomicUsize;
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = reads.clone();
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces/computer",
                get(move || {
                    let n = counter.fetch_add(1, Ordering::AcqRel);
                    let (code, body) = answer(n);
                    async move { (code, Json(body)) }
                }),
            )
            .route(
                "/v1/cloud/workspaces/computer/gateway/ticket",
                post(|| async { (StatusCode::SERVICE_UNAVAILABLE, Json(json!({}))) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (origin, reads, server)
    }
    fn local_auth(origin: &str, data: &std::path::Path) -> Auth {
        let mut config = crate::auth::AuthConfig::new(origin, data);
        config.workos_client_id = None;
        Auth::new(config)
    }
    /// Every transient class of failure (each used to park the connection as
    /// blocked until someone pressed Reconnect) is retried on the
    /// connection's own timer: the computer is asked for again with nobody
    /// reopening the chat or pressing anything.
    #[tokio::test]
    async fn every_transient_failure_retries_on_its_own() {
        use axum::http::StatusCode;
        let classes: [(&str, fn(usize) -> (StatusCode, Value)); 4] = [
            ("the API is unavailable", |_| {
                (StatusCode::SERVICE_UNAVAILABLE, json!({}))
            }),
            ("the computer's record is unreadable", |_| {
                (StatusCode::OK, json!({"workspace": {"state": 7}}))
            }),
            ("the runtime is mid-update", |_| {
                (StatusCode::OK, row("ready", "ready", "zuse-rpc-legacy"))
            }),
            ("the ticket is refused", |_| {
                (StatusCode::OK, row("ready", "ready", "zuse-rpc-v1"))
            }),
        ];
        for (class, answer) in classes {
            let (origin, reads, server) = fixture(answer).await;
            let data = tempfile::tempdir().unwrap();
            let auth = local_auth(&origin, data.path());
            let account = auth.user_id().unwrap();
            let api = Arc::new(CloudApi::new(&origin).unwrap());
            let environment =
                api.environments
                    .open(api.clone(), auth, account, "computer".into(), false);
            tokio::time::timeout(Duration::from_secs(20), async {
                while reads.load(Ordering::Acquire) < 3 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{class}: the connection retries on its own"));
            let status = environment.status.borrow().clone();
            assert_eq!(status.reason, None, "{class}: {}", status.message);
            assert_ne!(status.state, "blocked", "{class}");
            drop(environment);
            server.abort();
        }
    }
    /// A ready connection whose computer answers (or `answering: false`, one
    /// that does not), as the environment holds it.
    fn ready_environment(answering: bool, epoch: u64) -> Arc<Environment> {
        environment_with(answering, epoch, true)
    }
    fn environment_with(answering: bool, epoch: u64, direct_requests: bool) -> Arc<Environment> {
        environment_answering(Arc::new(AtomicBool::new(answering)), epoch, direct_requests)
    }
    /// Like `environment_with`, with whether the computer answers switchable.
    fn environment_answering(
        answering: Arc<AtomicBool>,
        epoch: u64,
        direct_requests: bool,
    ) -> Arc<Environment> {
        let (client, control) = RpcClient::reconnecting();
        let (outgoing, mut requests) = tokio::sync::mpsc::channel::<String>(16);
        let (replies, incoming) = tokio::sync::mpsc::channel::<String>(16);
        tokio::spawn(async move {
            while let Some(request) = requests.recv().await {
                let frame: zuse_rpc::ClientFrame = serde_json::from_str(&request).unwrap();
                if answering.load(Ordering::SeqCst) {
                    let reply = zuse_rpc::ServerFrame {
                        id: frame.id,
                        ok: Some(json!({"deviceId":"computer"})),
                        ..Default::default()
                    };
                    let _ = replies.send(serde_json::to_string(&reply).unwrap()).await;
                }
            }
        });
        control
            .attach(zuse_rpc::reconnect::Channel {
                outgoing,
                incoming,
                closed: CancellationToken::new(),
                engine_info: None,
            })
            .unwrap();
        let (status_send, status) = watch::channel(Status {
            workspace_id: "computer".into(),
            state: "ready",
            epoch,
            message: String::new(),
            reason: None,
            fault: None,
        });
        Arc::new(Environment {
            client: Arc::new(client),
            binary_mux: Arc::new(super::poof_proxy::BinaryMux::new()),
            status,
            status_send,
            retry: Arc::new(Notify::new()),
            resume_requested: Arc::new(AtomicBool::new(false)),
            cancel: CancellationToken::new(),
            control,
            task: tokio::spawn(async {}),
            direct_requests,
            answered_on: AtomicU64::new(0),
        })
    }
    fn retry_pending(environment: &Environment) -> bool {
        use futures::FutureExt as _;
        environment.retry.notified().now_or_never().is_some()
    }
    /// Every link to a computer shares the controller's one connection. Two
    /// links asking for a retry after a restart (a chat's link reconnecting,
    /// and its Reconnect path) each replaced the connection the other had
    /// just opened: "restored", then "lost", every ~180 ms for minutes. A
    /// retry now never replaces a connection that answers, nor one newer
    /// than the connection the caller's failure was on.
    #[tokio::test]
    async fn a_retry_never_replaces_a_healthy_shared_connection() {
        let healthy = ready_environment(true, 7);
        // Link A's Reconnect and link B's, as after a restart.
        assert_eq!(healthy.retry(false, None).await, Retry::Healthy);
        assert_eq!(healthy.retry(false, Some(7)).await, Retry::Healthy);
        // A failure on the connection before this one says nothing about it.
        assert_eq!(healthy.retry(false, Some(6)).await, Retry::AlreadyReplaced);
        assert!(!retry_pending(&healthy), "a healthy connection is kept");
        // A connection that does not answer is replaced, once.
        let broken = ready_environment(false, 7);
        let started = tokio::time::Instant::now();
        assert_eq!(broken.retry(false, Some(7)).await, Retry::Retrying);
        assert!(started.elapsed() >= HEALTH_PROBE_LIMIT);
        assert!(retry_pending(&broken), "a broken connection is replaced");
        // A waiting connection tries now, with no probe.
        let waiting = ready_environment(false, 7);
        waiting
            .status_send
            .send_modify(|status| status.state = "reconnecting");
        assert_eq!(waiting.retry(false, None).await, Retry::Retrying);
        assert!(retry_pending(&waiting));
    }
    /// REGRESSION GUARD (prod 2026-12-17): a team computer's runtime before
    /// 2026-12-21 never answered direct requests, so a chat link's identity
    /// check timed out (10 s), asked for a retry, the health probe timed out
    /// (5 s) and the shared socket was replaced: a close every ~16.7 s,
    /// forever, on every open team chat. A team connection that has never
    /// answered is never replaced by a retry; its keepalive alone decides
    /// it is dead.
    #[tokio::test(start_paused = true)]
    async fn a_retry_never_replaces_a_team_connection_that_never_answered() {
        let team = environment_with(false, 3, false);
        assert_eq!(team.retry(false, Some(3)).await, Retry::Healthy);
        assert_eq!(team.retry(false, None).await, Retry::Healthy);
        assert!(!retry_pending(&team), "the shared socket is kept");
        // A failure on an older connection still says nothing about this one.
        assert_eq!(team.retry(false, Some(2)).await, Retry::AlreadyReplaced);
        // A waiting team connection still tries now.
        team.status_send
            .send_modify(|status| status.state = "reconnecting");
        assert_eq!(team.retry(false, None).await, Retry::Retrying);
        assert!(retry_pending(&team));
    }
    /// A team computer's runtime answers its members since 2026-12-21. Once
    /// a team connection has answered, it is treated like a personal one: a
    /// probe it then fails proves it broken, and it is replaced once.
    #[tokio::test(start_paused = true)]
    async fn a_team_connection_that_answered_is_replaced_when_it_stops() {
        let answering = Arc::new(AtomicBool::new(true));
        let team = environment_answering(answering.clone(), 4, false);
        assert_eq!(team.retry(false, Some(4)).await, Retry::Healthy);
        assert!(!retry_pending(&team), "an answering connection is kept");
        answering.store(false, Ordering::SeqCst);
        assert_eq!(team.retry(false, Some(4)).await, Retry::Retrying);
        assert!(
            retry_pending(&team),
            "a proven-broken connection is replaced"
        );
        // The next connection has not answered yet, so it is kept again
        // (a runtime rolled back to a version that ignores members).
        team.status_send.send_modify(|status| status.epoch = 5);
        assert_eq!(team.retry(false, Some(5)).await, Retry::Healthy);
        assert!(!retry_pending(&team));
    }
    /// INVARIANT: one retry state machine. On the desktop only this
    /// controller dials a cloud computer's gateway; every chat, tool panel
    /// and Intern link shares its connection and asks it to retry. A second
    /// dialer is how the stacked loops of 2026-11/12 came back (#418, #581,
    /// #991, #1009): each retried on its own timer and replaced the others'
    /// sockets.
    #[test]
    fn only_the_controller_dials_a_cloud_computer() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    if text.contains("cloud::connect_channel(")
                        || text.contains("cloud::connect_channel_with_binary(")
                        || text.contains("cloud::connect(")
                    {
                        found.push(path.display().to_string());
                    }
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = Vec::new();
        // The desktop's crates: the app, its views, the client and this engine.
        for desktop in ["ui", "client", "viewport", "engine"] {
            walk(&crates.join(desktop).join("src"), &mut found);
        }
        assert_eq!(found.len(), 1, "gateway dialers: {found:?}");
        assert!(found[0].ends_with("cloud/environment.rs"), "{found:?}");
    }
    /// Real stops are typed, and an explicit retry (the strip's Reconnect,
    /// the same retry the timer runs) tries again at once.
    #[tokio::test]
    async fn a_typed_stop_waits_and_an_explicit_retry_tries_at_once() {
        use axum::http::StatusCode;
        let classes: [(StopReason, fn(usize) -> (StatusCode, Value)); 4] = [
            (StopReason::Deleted, |_| {
                (StatusCode::OK, row("deleted", "deleted", "zuse-rpc-v1"))
            }),
            (StopReason::Archived, |_| {
                let mut archived = row("archived", "archived", "zuse-rpc-v1");
                archived["desiredState"] = json!("archived");
                (StatusCode::OK, archived)
            }),
            (StopReason::SetupFailed, |_| {
                (
                    StatusCode::OK,
                    row("setup", "repository_preparation_failed", "zuse-rpc-v1"),
                )
            }),
            (StopReason::Asleep, |_| {
                (StatusCode::OK, row("paused", "paused", "zuse-rpc-v1"))
            }),
        ];
        for (reason, answer) in classes {
            let (origin, reads, server) = fixture(answer).await;
            let data = tempfile::tempdir().unwrap();
            let auth = local_auth(&origin, data.path());
            let account = auth.user_id().unwrap();
            let api = Arc::new(CloudApi::new(&origin).unwrap());
            let environment =
                api.environments
                    .open(api.clone(), auth, account, "computer".into(), false);
            let mut status = environment.status.clone();
            tokio::time::timeout(Duration::from_secs(10), async {
                while status.borrow_and_update().reason.is_none() {
                    status.changed().await.unwrap();
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{reason:?} is reported"));
            assert_eq!(status.borrow().reason, Some(reason));
            let before = reads.load(Ordering::Acquire);
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert_eq!(
                reads.load(Ordering::Acquire),
                before,
                "{reason:?} waits for someone"
            );
            assert_eq!(environment.retry(false, None).await, Retry::Retrying);
            tokio::time::timeout(Duration::from_secs(5), async {
                while reads.load(Ordering::Acquire) == before {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{reason:?}: an explicit retry tries at once"));
            drop(environment);
            server.abort();
        }
    }
    /// REGRESSION GUARD (2026-12-17): deleting a cloud Intern fenced its
    /// computer's gateway (4101 "workspace generation changed"), the
    /// connection went back to reading the row, and the row said deleted.
    /// That stopped as "archived", so the chat offered "Unarchive this
    /// thread before connecting" with Reconnect. A computer deleted while
    /// the connection retries now ends for good as deleted: typed, final,
    /// and never read again on its own.
    #[tokio::test]
    async fn a_computer_deleted_under_a_retrying_connection_ends_for_good() {
        use axum::http::StatusCode;
        // Up (its ticket refused, as a fenced gateway leaves it), then gone.
        let (origin, reads, server) = fixture(|n| {
            if n < 2 {
                (StatusCode::OK, row("ready", "ready", "zuse-rpc-v1"))
            } else {
                (StatusCode::OK, row("deleted", "deleted", "zuse-rpc-v1"))
            }
        })
        .await;
        let data = tempfile::tempdir().unwrap();
        let auth = local_auth(&origin, data.path());
        let account = auth.user_id().unwrap();
        let api = Arc::new(CloudApi::new(&origin).unwrap());
        let environment =
            api.environments
                .open(api.clone(), auth, account, "computer".into(), false);
        let mut status = environment.status.clone();
        tokio::time::timeout(Duration::from_secs(20), async {
            while status.borrow_and_update().reason.is_none() {
                status.changed().await.unwrap();
            }
        })
        .await
        .expect("the deletion is reported");
        let stopped = status.borrow().clone();
        assert_eq!(stopped.reason, Some(StopReason::Deleted));
        assert_eq!(stopped.state, "blocked");
        assert_eq!(stopped.message, DELETED_MESSAGE);
        assert!(!stopped.message.contains("Unarchive"));
        let before = reads.load(Ordering::Acquire);
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(
            reads.load(Ordering::Acquire),
            before,
            "a deleted computer is not retried on a timer"
        );
        drop(environment);
        server.abort();
    }
    /// After a sleep the access token has run out and the account service is
    /// not reachable yet for the first refresh. That attempt used to park the
    /// connection as blocked ("Sign in to connect…") with no retry, and a
    /// chat's reconnect loop only re-read that status: no grant was asked
    /// for again until the app restarted. It now retries with the real
    /// reason and connects once the account service answers.
    #[tokio::test]
    async fn a_connection_recovers_after_wake_once_the_account_service_answers() {
        use axum::{http::StatusCode, response::IntoResponse};
        use std::sync::atomic::AtomicUsize;
        let identity_up = Arc::new(AtomicBool::new(false));
        let refreshes = Arc::new(AtomicUsize::new(0));
        let workspace_reads = Arc::new(AtomicUsize::new(0));
        let payload = {
            use base64::Engine as _;
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(
                    &json!({"sub":"owner","exp":chrono::Utc::now().timestamp()+3600}),
                )
                .unwrap(),
            )
        };
        let app = Router::new()
            .route(
                "/user_management/authenticate",
                post({
                    let up = identity_up.clone();
                    let refreshes = refreshes.clone();
                    move || {
                        let up = up.load(Ordering::Acquire);
                        refreshes.fetch_add(1, Ordering::AcqRel);
                        let token = format!("header.{payload}.signature");
                        async move {
                            if !up {
                                return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})))
                                    .into_response();
                            }
                            Json(json!({
                                "access_token": token,
                                "refresh_token": "refresh-owner",
                                "user": {"id": "owner", "email": "owner@example.test"},
                            }))
                            .into_response()
                        }
                    }
                }),
            )
            .route(
                "/v1/cloud/workspaces/asleep-computer",
                get({
                    let reads = workspace_reads.clone();
                    move || {
                        reads.fetch_add(1, Ordering::AcqRel);
                        async { StatusCode::SERVICE_UNAVAILABLE }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let data = tempfile::tempdir().unwrap();
        let account = crate::account::Account::configured(
            data.path(),
            origin.clone(),
            "fixture-client".into(),
            origin.clone(),
        )
        .unwrap();
        account.fixture_install("owner");
        // The machine slept past the access token's expiry.
        account.fixture_expire_access();
        let mut config = crate::auth::AuthConfig::new(&origin, data.path());
        config.workos_client_id = None;
        let auth = Auth::new(config).with_account(Some(account));
        assert_eq!(auth.user_id().as_deref(), Some("owner"));
        let api = Arc::new(CloudApi::new(&origin).unwrap());
        let environment = api.environments.open(
            api.clone(),
            auth,
            "owner".into(),
            "asleep-computer".into(),
            false,
        );
        let mut status = environment.status.clone();
        let first = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                {
                    let current = status.borrow_and_update();
                    if current.state != "connecting" {
                        return current.clone();
                    }
                }
                status.changed().await.unwrap();
            }
        })
        .await
        .expect("the first attempt ends");
        assert_eq!(first.state, "reconnecting", "{}", first.message);
        assert!(
            first.message.contains("Account service is unavailable"),
            "the real reason is kept: {}",
            first.message
        );
        assert_eq!(workspace_reads.load(Ordering::Acquire), 0);
        // The network is back. Nobody reopens the chat or presses Reconnect.
        identity_up.store(true, Ordering::Release);
        tokio::time::timeout(Duration::from_secs(20), async {
            while workspace_reads.load(Ordering::Acquire) == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the connection asks for its computer again on its own");
        assert!(refreshes.load(Ordering::Acquire) >= 2);
        drop(environment);
        server.abort();
    }
    #[tokio::test]
    async fn paused_workspace_requires_interactive_resume() {
        let resumes = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let captured = resumes.clone();
        let row = json!({"workspaceId":"paused-workspace","chatId":"thread","initialSessionId":"session","branch":"feature","state":"paused","desiredState":"paused","statusCode":"paused","revision":3,"rpcProtocol":"zuse-rpc-v1"});
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces/paused-workspace",
                get(move || {
                    let row = row.clone();
                    async move { Json(row) }
                }),
            )
            .route(
                "/v1/cloud/workspaces/paused-workspace/resume",
                post(move |Json(body): Json<Value>| {
                    let captured = captured.clone();
                    async move {
                        captured.lock().unwrap().push(body);
                        Json(json!({}))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let data = tempfile::tempdir().unwrap();
        let mut config = crate::auth::AuthConfig::new(&origin, data.path());
        config.workos_client_id = None;
        let auth = Auth::new(config);
        let account = auth.user_id().unwrap();
        let api = CloudApi::new(&origin).unwrap();
        let result = grant(
            &api,
            &auth,
            &account,
            "paused-workspace",
            "resume-once",
            false,
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(Failure {
                state: "paused",
                stop: Some(StopReason::Asleep),
                ..
            })
        ));
        assert!(
            resumes.lock().unwrap().is_empty(),
            "A background reconnect cannot wake compute"
        );
        let result = grant(
            &api,
            &auth,
            &account,
            "paused-workspace",
            "resume-once",
            true,
            None,
        )
        .await;
        assert!(matches!(
            result,
            Err(Failure {
                state: "starting",
                ..
            })
        ));
        assert_eq!(
            *resumes.lock().unwrap(),
            vec![json!({"workspaceId":"paused-workspace","commandId":"resume-once"})]
        );
        server.abort();
    }
}
