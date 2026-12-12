//! Shared interactive cloud transport. Cached projections never acquire one.
use super::*;
use futures::StreamExt;
use std::{
    collections::HashMap,
    sync::{
        Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use zuse_rpc::{RpcClient, RpcError, RpcReply, reconnect::Control};

pub const PAUSED_MESSAGE: &str = "Cloud workspace is paused. Connect to resume.";
pub const PAUSING_MESSAGE: &str =
    "Cloud workspace is pausing. Open saved history to check its state.";
/// An archived or deleted computer: no connection can open until the thread
/// is restored, so a reconnect loop must stop on it.
pub const ARCHIVED_MESSAGE: &str = "Unarchive this thread before connecting.";

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    workspace_id: String,
    state: &'static str,
    epoch: u64,
    message: String,
}
pub struct Environment {
    client: Arc<RpcClient>,
    status: watch::Receiver<Status>,
    status_send: watch::Sender<Status>,
    retry: Arc<Notify>,
    resume_requested: Arc<AtomicBool>,
    cancel: CancellationToken,
    control: Control,
    task: tokio::task::JoinHandle<()>,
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
}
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
                });
                old.retry.notify_one();
            }
            return old;
        }
        let (client, control) = RpcClient::reconnecting();
        let cancel = CancellationToken::new();
        let retry = Arc::new(Notify::new());
        let resume_requested = Arc::new(AtomicBool::new(interactive_resume));
        let (status, receiver) = watch::channel(Status {
            workspace_id: workspace.clone(),
            state: "connecting",
            epoch: 0,
            message: "Connecting to cloud workspace…".into(),
        });
        let task = tokio::spawn(run(
            api,
            auth,
            account,
            organization,
            workspace,
            control.clone(),
            cancel.clone(),
            retry.clone(),
            resume_requested.clone(),
            status.clone(),
        ));
        let environment = Arc::new(Environment {
            client: Arc::new(client),
            control,
            cancel,
            retry,
            resume_requested,
            status: receiver,
            status_send: status,
            task,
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
    retry: bool,
}
fn failed(state: &'static str, message: impl Into<String>, retry: bool) -> Failure {
    Failure {
        state,
        message: message.into(),
        retry,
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
        failed("blocked", "Sign in to connect to cloud workspaces.", false)
    } else {
        failed(
            "reconnecting",
            format!("Couldn't get cloud access: {error}"),
            true,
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
) -> Result<zuse_rpc::cloud::Grant, Failure> {
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(failed(
            "blocked",
            "The controller account changed. Select the workspace again.",
            false,
        ));
    }
    let token = auth
        .access_token()
        .await
        .map_err(|error| access_failure(workspace, &error))?;
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(failed(
            "blocked",
            "The controller account or organization changed. Select the workspace again.",
            false,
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
        .map_err(|e| failed("reconnecting", e.to_string(), true))?;
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(failed(
            "blocked",
            "The controller account or organization changed. Select the workspace again.",
            false,
        ));
    }
    let metadata = value.get("workspace").unwrap_or(&value);
    let diagnostics_ready = metadata["runtimeIngressReady"] == true;
    let row: Workspace = serde_json::from_value(metadata.clone())
        .map_err(|_| failed("blocked", "Invalid cloud workspace metadata.", false))?;
    if row.rpc_protocol.as_deref() != Some(zuse_protocol::cloud_gateway::RUST_RPC) {
        return Err(failed(
            "blocked",
            "This workspace requires a runtime update before connecting.",
            false,
        ));
    }
    if row.archived()
        || matches!(row.state.as_str(), "deleted" | "deleting")
        || row.desired_state == "deleted"
    {
        return Err(failed("blocked", ARCHIVED_MESSAGE, false));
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
        return Err(failed("failed", message, false));
    }
    if row.state == "failed" {
        return Err(failed(
            "failed",
            format!(
                "Cloud startup failed ({}). Retry after recovering the workspace.",
                row.status_code
            ),
            false,
        ));
    }
    if row.state == "paused" || row.desired_state == "paused" {
        if !interactive_resume {
            return Err(failed("paused", PAUSED_MESSAGE, false));
        }
        api.request_scoped(
            &token,
            &["v1", "cloud", "workspaces", workspace, "resume"],
            Some(json!({"workspaceId":workspace,"commandId":resume})),
            organization,
            &[],
        )
        .await
        .map_err(|e| failed("reconnecting", e.to_string(), true))?;
        return Err(failed("starting", "Resuming cloud workspace…", true));
    }
    if row.state != "ready" && !diagnostics_ready {
        let message = match row.status_code.as_str() {
            "repository-syncing" => "Syncing repository…".to_owned(),
            "environment-setup" => "Preparing environment…".to_owned(),
            "allocating" | "provisioning-queued" => "Starting computer…".to_owned(),
            "runtime-starting" | "bootstrapping" => "Connecting runtime…".to_owned(),
            _ => "Preparing cloud computer…".to_owned(),
        };
        return Err(failed("starting", message, true));
    }
    let value=api.request_scoped(&token,&["v1","cloud","workspaces",workspace,"gateway","ticket"],Some(json!({"protocol":zuse_protocol::cloud_gateway::RUST_PROTOCOL,"rpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC})),organization,&[]).await.map_err(|e|failed("reconnecting",e.to_string(),true))?;
    let grant: zuse_rpc::cloud::Grant = serde_json::from_value(value)
        .map_err(|_| failed("blocked", "Invalid cloud connection authorization.", false))?;
    let mut expected = api.origin.clone();
    let scheme = if expected.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    expected
        .set_scheme(scheme)
        .map_err(|_| failed("blocked", "Invalid cloud connection origin.", false))?;
    expected
        .path_segments_mut()
        .map_err(|_| failed("blocked", "Invalid cloud connection origin.", false))?
        .clear()
        .extend(["v1", "cloud", "workspaces", workspace, "gateway"]);
    if grant.workspace_id != workspace || grant.ws_url != expected.as_str() {
        return Err(failed(
            "blocked",
            "Cloud connection authorization has the wrong destination.",
            false,
        ));
    }
    if auth.user_id().as_deref() != Some(account) || auth.state().org_id() != organization {
        return Err(failed(
            "blocked",
            "The controller account or organization changed. Select the workspace again.",
            false,
        ));
    }
    Ok(grant)
}
async fn run(
    api: Arc<CloudApi>,
    auth: Auth,
    account: String,
    organization: Option<String>,
    workspace: String,
    control: Control,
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
            Ok(grant) => {
                interactive_resume = false;
                resume_requested.store(false, Ordering::Release);
                let channel =
                    zuse_rpc::cloud::connect_channel(grant, &workspace, cancel.child_token()).await;
                match channel {
                    Ok(channel) => match control.attach(channel) {
                        Ok(closed) => {
                            if failures > 0 {
                                tracing::info!(%workspace, failures, "cloud connection ready");
                            }
                            failures = 0;
                            last_failure = None;
                            status.send_replace(Status {
                                workspace_id: workspace.clone(),
                                state: "ready",
                                epoch: control.generation(),
                                message: String::new(),
                            });
                            resume_requested.store(false, Ordering::Release);
                            loop {
                                tokio::select! {biased;
                                    _=cancel.cancelled()=>return,
                                    _=closed.cancelled()=>{resume_requested.store(false, Ordering::Release);break;},
                                    changed=changes.changed()=>{
                                        if changed.is_err()||auth.user_id().as_deref()!=Some(&account)||auth.state().org_id()!=organization.as_deref(){control.close();status.send_replace(Status{workspace_id:workspace.clone(),state:"blocked",epoch:control.generation(),message:"The controller account changed. Select the workspace again.".into()});return;}
                                    }
                                }
                            }
                            failed(
                                "reconnecting",
                                "Cloud connection interrupted. Accepted work continues in the runtime.",
                                true,
                            )
                        }
                        Err(_) => return,
                    },
                    Err(e) => failed("reconnecting", e.to_string(), true),
                }
            }
            Err(error) => error,
        };
        if failure.state != "starting" {
            failures = failures.saturating_add(1);
        }
        let (state, wait) = after_failure(failure.state, failure.retry, failures);
        // A connection that never comes up must say why: log each new
        // reason, and a repeated one now and then.
        let reason = (state, failure.message.clone());
        if last_failure.as_ref() != Some(&reason)
            || (failures > 0 && failures.is_multiple_of(LOG_EVERY))
        {
            tracing::info!(%workspace, state, failures, retry = wait.is_some(),
                message = %failure.message, "cloud connection not ready");
            last_failure = Some(reason);
        }
        status.send_replace(Status {
            workspace_id: workspace.clone(),
            state,
            epoch: control.generation(),
            message: failure.message,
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
            _=retry.notified()=>{if matches!(state,"blocked"|"paused"){failures=0;}interactive_resume=resume_requested.swap(false, Ordering::AcqRel);if interactive_resume{resume=uuid::Uuid::new_v4().to_string();}},
            // A wake or a returning network is worth trying at once, from
            // the start of the backoff. Nothing else asks this loop to try
            // again while a chat's connection only reads its status.
            _=kicks.recv(), if wait.is_some()=>{failures=0;},
            // Signing in again (or a refreshed account) may lift the refusal.
            _=account_changed(&mut changes)=>{},
            _=backoff=>{}
        }
    }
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

/// A repeated failure reason is logged once per this many attempts.
const LOG_EVERY: u32 = 20;
/// Consecutive transport failures after which a connection reads as blocked,
/// so a wait for the computer ends with a reason instead of spinning.
const BLOCKED_AFTER: u32 = 8;
/// How often a blocked but retryable connection still tries again on its
/// own. A gateway outage (a runtime restarting, a network change) outlives the
/// fast retries; the connection must come back without anyone reopening it.
const SLOW_RETRY: Duration = Duration::from_secs(30);
/// The state a failed attempt publishes and how long it waits before trying
/// again; `None` waits for an explicit retry. Transport failures never stop
/// retrying while someone watches the connection: they only slow down. A
/// passive retry never resumes compute (only an interactive request can), so
/// retrying costs a metadata read and a ticket, never a running machine.
fn after_failure(
    state: &'static str,
    retry: bool,
    failures: u32,
) -> (&'static str, Option<Duration>) {
    match (retry, state) {
        (true, "starting") => (state, Some(Duration::from_millis(500))),
        (true, _) if failures < BLOCKED_AFTER => (
            state,
            Some(Duration::from_millis(
                (500u64 << failures.min(5)).min(10000),
            )),
        ),
        (true, _) => ("blocked", Some(SLOW_RETRY)),
        (false, "paused") => ("paused", None),
        (false, _) => ("blocked", None),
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
        .await?;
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
            "paused" | "blocked" if message == ARCHIVED_MESSAGE => anyhow::bail!("{message}"),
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
        });
        let environment = Arc::new(Environment {
            client: Arc::new(client),
            control,
            status,
            status_send,
            retry: Arc::new(Notify::new()),
            resume_requested: Arc::new(AtomicBool::new(false)),
            cancel: CancellationToken::new(),
            task: tokio::spawn(std::future::pending()),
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
    fn transport_failures_slow_down_but_never_stop_retrying() {
        // Fast retries first, with the transient state visible.
        assert_eq!(
            after_failure("reconnecting", true, 1),
            ("reconnecting", Some(Duration::from_millis(1000)))
        );
        assert_eq!(
            after_failure("reconnecting", true, 7),
            ("reconnecting", Some(Duration::from_millis(10000)))
        );
        // A sustained outage reads as blocked (a wake stops waiting) but the
        // connection keeps trying on its own, so it recovers when the
        // gateway does without anyone reopening the chat.
        for failures in [BLOCKED_AFTER, BLOCKED_AFTER + 1, 1000] {
            assert_eq!(
                after_failure("reconnecting", true, failures),
                ("blocked", Some(SLOW_RETRY))
            );
        }
        // A starting computer is polled quickly however long it takes.
        assert_eq!(
            after_failure("starting", true, 50),
            ("starting", Some(Duration::from_millis(500)))
        );
        // Refusals wait for an explicit retry; a paused computer is never
        // retried passively (that could resume it).
        assert_eq!(after_failure("blocked", false, 1), ("blocked", None));
        assert_eq!(after_failure("failed", false, 1), ("blocked", None));
        assert_eq!(after_failure("paused", false, 1), ("paused", None));
    }
    #[test]
    fn only_a_signed_out_account_stops_a_connection() {
        use crate::account::AccountError;
        let signed_out = access_failure("w", &AccountError::SignedOut.into());
        assert_eq!(
            (signed_out.state, signed_out.retry),
            ("blocked", false),
            "Nothing but signing in again can lift this one"
        );
        assert_eq!(
            signed_out.message,
            "Sign in to connect to cloud workspaces."
        );
        let workspace_signed_out = access_failure("w", &zuse_rpc::TokenError::SignedOut.into());
        assert_eq!(workspace_signed_out.state, "blocked");
        for error in [
            anyhow::Error::from(AccountError::Unavailable),
            AccountError::Changed.into(),
            AccountError::InvalidResponse.into(),
            anyhow::anyhow!("Your account changed. Reopen this view."),
        ] {
            let text = error.to_string();
            let failure = access_failure("w", &error);
            assert_eq!(
                (failure.state, failure.retry),
                ("reconnecting", true),
                "{text}"
            );
            assert!(failure.message.contains(&text), "{}", failure.message);
            assert!(!failure.message.contains("Sign in"), "{}", failure.message);
        }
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
                retry: false,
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
