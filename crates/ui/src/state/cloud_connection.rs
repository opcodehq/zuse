//! Native tools share the controller's cloud supervisor. No grant or account token enters this backend.
use super::cloud_account::{Check, check};
use super::*;
#[cfg(test)]
mod tests;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};
#[derive(Clone)]
pub struct CloudTarget {
    pub controller: Controller,
    pub subject: String,
    pub organization: Option<String>,
    pub workspace: String,
    pub initial_session: String,
}
impl CloudTarget {
    /// The same conversation of the same account's computer.
    pub(crate) fn same_conversation(&self, other: &CloudTarget) -> bool {
        self.subject == other.subject
            && self.organization == other.organization
            && self.workspace == other.workspace
            && self.initial_session == other.initial_session
    }
    /// Cloud deletion belongs to the account control plane, never guest Mutate.
    pub(crate) async fn delete_session(
        &self,
        chat_id: &str,
        command_id: &str,
    ) -> Result<Value, RpcError> {
        if chat_id != self.initial_session {
            return Err(RpcError::Failed(
                "Delete this cloud task from its Computer menu.".into(),
            ));
        }
        let value = self
            .controller
            .client()
            .call_scoped(
                methods::CLOUD_DELETE,
                json!({
                    "workspaceId": self.workspace,
                    "expectedAccountId": self.subject,
                    "expectedOrganizationId": self.organization,
                    "commandId": command_id,
                }),
            )
            .await?;
        if value["accountId"] != self.subject
            || value["organizationId"].as_str() != self.organization.as_deref()
            || value["workspace"]["workspaceId"] != self.workspace
        {
            return Err(RpcError::Failed(
                "Cloud deletion could not be verified. Refresh to check its state.".into(),
            ));
        }
        Ok(value)
    }
}
impl CloudTarget {
    /// One attempt at a command the server admits for this computer
    /// (`QueueCommand`, `QueueMessage`): straight to the controller, which
    /// admits it on the server. It never rides this computer's relayed
    /// connection, which ends whenever the computer's gateway reconnects (a
    /// runtime restart for an update, a server deploy) although admission
    /// never needs the computer. Only a queued
    /// message's edit lease still uses it; messages and their verbs go through
    /// [`crate::submit::Route`].
    pub(crate) async fn command(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let client = self.controller.client();
        let mut reply = client
            .forward(
                methods::CLOUD_RPC,
                json!({"workspaceId":self.workspace,"expectedAccountId":self.subject,"expectedOrganizationId":self.organization,
                    "logicalCommandId":params["cloudCommandId"],"requestId":1,"method":method,"params":params}),
            )
            .await?;
        while let Some(mut frame) = reply.recv().await {
            let (value, error) = match frame.item.take() {
                Some(item) => (item["ok"].clone(), item["err"].as_str().map(str::to_owned)),
                None => (Value::Null, frame.err.take()),
            };
            if let Some(error) = error {
                tracing::warn!(workspace = %self.workspace, method, %error, "cloud command refused");
                return Err(match error.strip_prefix("capability error: ") {
                    Some(code) => RpcError::Capability(code.to_owned()),
                    None => RpcError::Failed(error),
                });
            }
            if !value.is_null() {
                return Ok(value);
            }
        }
        Err(RpcError::Transport(
            "The cloud service closed the request before answering.".into(),
        ))
    }
    pub(crate) async fn unarchive(&self, command_id: &str) -> Result<Value, RpcError> {
        let value = self
            .controller
            .client()
            .call_scoped(
                methods::CLOUD_UNARCHIVE,
                json!({
                    "workspaceId": self.workspace,
                    "expectedAccountId": self.subject,
                    "expectedOrganizationId": self.organization,
                    "commandId": command_id,
                }),
            )
            .await?;
        if value["accountId"] != self.subject
            || value["organizationId"].as_str() != self.organization.as_deref()
            || value["workspace"]["workspaceId"] != self.workspace
        {
            return Err(RpcError::Failed(
                "Restoring could not be verified. Refresh to check its state.".into(),
            ));
        }
        Ok(value)
    }
    /// Archive this cloud task through the account control plane: its
    /// computer sleeps now and is deleted after the archive retention, while
    /// the chat stays restorable from Archived.
    pub(crate) async fn archive(&self, command_id: &str) -> Result<Value, RpcError> {
        let value = self
            .controller
            .client()
            .call_scoped(
                methods::CLOUD_ARCHIVE,
                json!({
                    "workspaceId": self.workspace,
                    "expectedAccountId": self.subject,
                    "expectedOrganizationId": self.organization,
                    "commandId": command_id,
                }),
            )
            .await?;
        if value["accountId"] != self.subject
            || value["organizationId"].as_str() != self.organization.as_deref()
            || value["workspace"]["workspaceId"] != self.workspace
        {
            return Err(RpcError::Failed(
                "Archiving could not be verified. Refresh to check its state.".into(),
            ));
        }
        Ok(value)
    }
}
struct Source {
    target: CloudTarget,
    closed: CancellationToken,
    status: watch::Receiver<Value>,
    /// The controller's connection the last connect used: a failure on it
    /// names it, so the controller never replaces a newer or healthy one.
    used: std::sync::atomic::AtomicU64,
    /// The message of the typed stop the last connect ended on.
    stopped: std::sync::Mutex<Option<String>>,
    /// The runtime this source was opened on. Sync methods (a retry from a
    /// UI click) spawn on it, since the calling thread may have none.
    runtime: tokio::runtime::Handle,
    /// The connection ended because the controller's client is gone for
    /// good, not because the account changed.
    controller_gone: Arc<std::sync::atomic::AtomicBool>,
    _watch: AbortOnDropHandle<()>,
}
/// The controller's connection stopped trying on its own: a typed reason,
/// or (from an older controller) a state that only an explicit retry lifts.
fn stop_message(value: &Value) -> Option<String> {
    let stopped = value.get("reason").is_some_and(|reason| !reason.is_null())
        || matches!(
            value["state"].as_str(),
            Some("blocked" | "failed" | "paused")
        );
    stopped.then(|| {
        value["message"]
            .as_str()
            .filter(|message| !message.is_empty())
            .unwrap_or("Cloud startup failed")
            .to_owned()
    })
}
pub(crate) const ACCOUNT_CHANGED_MESSAGE: &str =
    "Cloud access ended. Return to the controller and select this workspace again.";
pub(crate) const CONTROLLER_GONE_MESSAGE: &str =
    "The app's cloud connection restarted. Retry to reconnect.";
/// The first wait for a settled account status when a connection opens.
const ACCOUNT_SETTLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
/// Reopening an ended watch: 250 ms doubling to 15 s, the controller's own
/// steady retry interval.
fn reopen_delay(attempt: u32) -> std::time::Duration {
    std::time::Duration::from_millis(250u64 << attempt.min(6)).min(REOPEN_CEILING)
}
const REOPEN_CEILING: std::time::Duration = std::time::Duration::from_secs(15);

/// One controller watch this connection depends on, opened again whenever
/// it ends or cannot be opened. Its end is never news by itself: a token
/// refresh, a workspace profile being reassembled, a controller restart or
/// an engine reconnect all end a watch while nothing about this computer or
/// its account changed. Before, an ended watch ended the connection for
/// good and showed "Cloud access ended" (2026-12-21).
struct Watch {
    controller: Controller,
    /// The controller's engine was replaced (a workspace switch): this
    /// watch belongs to the engine that is gone.
    replaced: watch::Receiver<EngineHandle>,
    method: &'static str,
    params: Value,
    current: Option<zuse_rpc::RpcSubscription>,
    attempt: u32,
    /// When the next open may go out. Kept across a dropped `next` (it runs
    /// inside a `select!`), so the backoff is never restarted.
    next_open: Option<tokio::time::Instant>,
}
impl Watch {
    fn new(
        controller: Controller,
        replaced: watch::Receiver<EngineHandle>,
        method: &'static str,
        params: Value,
        current: zuse_rpc::RpcSubscription,
    ) -> Self {
        Self {
            controller,
            replaced,
            method,
            params,
            current: Some(current),
            attempt: 0,
            next_open: None,
        }
    }
    /// The next value, reopening the watch as often as it takes. `None`
    /// only once the controller's client is gone for good (it never sends
    /// again, so no watch can open on it). Cancel safe: a dropped call
    /// loses no value and keeps its backoff.
    async fn next(&mut self) -> Option<Value> {
        loop {
            if let Some(current) = self.current.as_mut() {
                let value = tokio::select! {biased;
                    Ok(()) = self.replaced.changed() => {
                        self.reopen_now();
                        continue;
                    }
                    value = current.recv() => value,
                };
                if let Some(value) = value {
                    self.attempt = 0;
                    return Some(value);
                }
                self.current = None;
                self.ended("ended");
            }
            if let Some(at) = self.next_open {
                tokio::select! {biased;
                    Ok(()) = self.replaced.changed() => {
                        self.reopen_now();
                        continue;
                    }
                    _ = tokio::time::sleep_until(at) => {}
                }
            }
            let client = self.controller.client();
            match client
                .subscribe_scoped(self.method, self.params.clone())
                .await
            {
                Ok(subscription) => {
                    self.next_open = None;
                    self.current = Some(subscription);
                }
                // Closed under us by the replacement: open on the new one.
                Err(RpcError::Closed) if self.replaced.has_changed().unwrap_or(false) => {}
                Err(RpcError::Closed) => return None,
                Err(error) => self.ended(&error.to_string()),
            }
        }
    }
    /// The controller has another engine: whatever the old one refused or was
    /// being waited for no longer counts.
    fn reopen_now(&mut self) {
        self.current = None;
        self.next_open = None;
        self.attempt = 0;
    }
    fn ended(&mut self, why: &str) {
        if self.attempt % 10 == 0 {
            tracing::info!(
                method = self.method,
                attempt = self.attempt,
                why,
                "cloud computer watch reopening"
            );
        }
        self.next_open = Some(tokio::time::Instant::now() + reopen_delay(self.attempt));
        self.attempt = self.attempt.saturating_add(1);
    }
}

impl Source {
    async fn open(target: CloudTarget) -> Result<Arc<Self>, RpcError> {
        let replaced = target.controller.changes();
        let mut auth = target
            .controller
            .client()
            .subscribe_scoped(methods::CLOUD_ACCOUNT_STATUS, json!({}))
            .await?;
        let settled = |value: &Value| check(value, &target.subject, target.organization.as_deref());
        // Wait for a settled status: one published while signing in or
        // refreshing names no account yet. A change refuses at once; a
        // status that never settles is transient, and the caller retries.
        tokio::time::timeout(ACCOUNT_SETTLE_LIMIT, async {
            loop {
                let value = auth.recv().await.ok_or(RpcError::Closed)?;
                match settled(&value) {
                    Check::Owner { .. } => return Ok(()),
                    change if change.ends_connection() => {
                        return Err(RpcError::Failed(
                            "Select this cloud workspace from its original account and organization."
                                .into(),
                        ));
                    }
                    _ => {}
                }
            }
        })
        .await
        .map_err(|_| RpcError::Transport("Account status timed out".into()))??;
        let environment_params = json!({"workspaceId":target.workspace,"expectedAccountId":target.subject,"expectedOrganizationId":target.organization,"interactiveResume":false});
        let updates = target
            .controller
            .client()
            .subscribe_scoped(methods::CLOUD_ENVIRONMENT, environment_params.clone())
            .await?;
        let mut auth = Watch::new(
            target.controller.clone(),
            replaced.clone(),
            methods::CLOUD_ACCOUNT_STATUS,
            json!({}),
            auth,
        );
        let mut updates = Watch::new(
            target.controller.clone(),
            replaced,
            methods::CLOUD_ENVIRONMENT,
            environment_params,
            updates,
        );
        let closed = CancellationToken::new();
        let cancel = closed.clone();
        let (send, status) = watch::channel(json!({"state":"connecting"}));
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let controller_gone = gone.clone();
        let (subject, organization, workspace) = (
            target.subject.clone(),
            target.organization.clone(),
            target.workspace.clone(),
        );
        // Ends this connection for good only on a real account change.
        // Every other status, and a watch that ends, keeps it: the last
        // computer status stays until the reopened watch reports the next.
        let task = tokio::spawn(async move {
            // The computer's workspace is the open one. While another is,
            // the engine refuses this watch: it rests until the return.
            let mut open = true;
            loop {
                tokio::select! {biased;
                    _=cancel.cancelled()=>return,
                    value=auth.next()=>{
                        let Some(value)=value else{
                            tracing::warn!(%workspace, "cloud computer connection ended: its controller is gone");
                            controller_gone.store(true,std::sync::atomic::Ordering::Release);
                            cancel.cancel();
                            return;
                        };
                        let check=check(&value,&subject,organization.as_deref());
                        if check.ends_connection(){
                            tracing::info!(%workspace, ?check, "cloud computer connection ended: the account changed");
                            cancel.cancel();
                            return;
                        }
                        open=!matches!(check,Check::OtherScope{..});
                    },
                    value=updates.next(),if open=>match value {
                        Some(value)=>{send.send_replace(value);},
                        None=>{
                            tracing::warn!(%workspace, "cloud computer connection ended: its controller is gone");
                            controller_gone.store(true,std::sync::atomic::Ordering::Release);
                            cancel.cancel();
                            return;
                        }
                    },
                }
            }
        });
        Ok(Arc::new(Self {
            target,
            closed,
            status,
            used: std::sync::atomic::AtomicU64::new(0),
            stopped: std::sync::Mutex::new(None),
            runtime: tokio::runtime::Handle::current(),
            controller_gone: gone,
            _watch: AbortOnDropHandle::new(task),
        }))
    }
}
#[async_trait]
impl super::remote_connection::Source for Source {
    /// A typed stop (asleep, archived, signed out, another account, a failed
    /// setup) cannot be lifted by connecting again: the link stops and the
    /// chat follows the controller's status, which says when it can.
    fn blocked_error(&self, error: &RpcError) -> bool {
        let stopped = self.stopped.lock().unwrap_or_else(|e| e.into_inner());
        matches!(error, RpcError::Failed(message) if stopped.as_deref() == Some(message.as_str()))
    }
    /// The controller's connection retries on its own timer; this side only
    /// waits for its next ready connection.
    fn owns_retry(&self) -> bool {
        true
    }
    /// Ask the controller to try again now: the same retry its timer runs.
    /// Its one connection is shared by every link to this computer, so it is
    /// replaced only when it does not answer, and a failure on an older
    /// connection never replaces the current one.
    fn retry(&self, failed: bool) {
        let controller = self.target.controller.clone();
        let mut params = json!({"workspaceId":self.target.workspace,"expectedAccountId":self.target.subject,"expectedOrganizationId":self.target.organization});
        if failed {
            params["failedEpoch"] = json!(self.used.load(std::sync::atomic::Ordering::Acquire));
        }
        self.runtime.spawn(async move {
            if let Err(error) = controller
                .client()
                .call_scoped(methods::CLOUD_ENVIRONMENT_RETRY, params)
                .await
            {
                tracing::info!(%error, "cloud connection retry not delivered");
            }
        });
    }
    fn cancellation(&self) -> CancellationToken {
        self.closed.clone()
    }
    /// Only a real account change (another user, or the owner in another
    /// named organization) or a controller that is gone ends the
    /// connection; Retry opens it again through the current controller.
    fn closed_message(&self) -> &'static str {
        if self
            .controller_gone
            .load(std::sync::atomic::Ordering::Acquire)
        {
            CONTROLLER_GONE_MESSAGE
        } else {
            ACCOUNT_CHANGED_MESSAGE
        }
    }
    /// Account methods are forwarded to the controller.
    fn signs_in_on_this_machine(&self) -> bool {
        self.target
            .controller
            .engine()
            .inner
            .signs_in_on_this_machine()
    }
    fn cloud_workspace(&self) -> Option<String> {
        Some(self.target.workspace.clone())
    }
    fn initial_chat(&self) -> Option<String> {
        Some(self.target.initial_session.clone())
    }
    fn cloud_target(&self) -> Option<CloudTarget> {
        Some(self.target.clone())
    }
    async fn connect(self: Arc<Self>) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
        let mut status = self.status.clone();
        // No timer of its own: the controller retries until it is ready or
        // says why it stopped.
        let epoch = loop {
            let value = status.borrow_and_update().clone();
            if value["state"] == "ready" {
                let epoch = value["epoch"]
                    .as_u64()
                    .ok_or_else(|| RpcError::Failed("Invalid cloud connection epoch".into()))?;
                self.used.store(epoch, std::sync::atomic::Ordering::Release);
                break epoch;
            } else if let Some(message) = stop_message(&value) {
                tracing::warn!(workspace = %self.target.workspace, state = %value["state"], reason = %value["reason"], %message, "cloud computer connection stopped");
                *self.stopped.lock().unwrap_or_else(|e| e.into_inner()) = Some(message.clone());
                return Err(RpcError::Failed(message));
            }
            tokio::select! {biased;_=self.closed.cancelled()=>return Err(RpcError::Closed),result=status.changed()=>result.map_err(|_|RpcError::Closed)?}
        };
        let (outgoing, mut requests) = mpsc::channel::<String>(16);
        let (replies, incoming) = mpsc::channel::<String>(16);
        let closed = self.closed.child_token();
        let stop = closed.clone();
        let source = self.clone();
        tokio::spawn(async move {
            let _closed = stop.clone().drop_guard();
            let mut tasks = HashMap::<u64, AbortOnDropHandle<()>>::new();
            loop {
                tokio::select! {biased;
                    _=stop.cancelled()=>return,
                    changed=status.changed()=>{
                        if changed.is_err(){return;}
                        let value=status.borrow_and_update().clone();
                        if value["state"]!="ready" || value["epoch"].as_u64()!=Some(epoch){return;}
                    },
                    request=requests.recv()=>{
                        let Some(request)=request else{return;};
                        for line in request.lines(){
                            let frame: zuse_rpc::ClientFrame=match serde_json::from_str(line){Ok(frame)=>frame,Err(_)=>continue};
                            tasks.retain(|_,task|!task.is_finished());
                            if frame.cancel {tasks.remove(&frame.id);continue;}
                            let id=frame.id;let reply=replies.clone();let controller=source.target.controller.clone();let workspace=source.target.workspace.clone();let subject=source.target.subject.clone();let organization=source.target.organization.clone();
                            tasks.insert(id,AbortOnDropHandle::new(tokio::spawn(async move{forward(controller,workspace,subject,organization,frame,reply).await;})));
                        }
                    }
                }
            }
        });
        Ok((
            zuse_rpc::reconnect::Channel {
                outgoing,
                incoming,
                closed,
                engine_info: None,
            },
            format!("cloud:{}", self.target.workspace),
        ))
    }
}
async fn forward(
    controller: Controller,
    workspace: String,
    subject: String,
    organization: Option<String>,
    frame: zuse_rpc::ClientFrame,
    replies: mpsc::Sender<String>,
) {
    let id = frame.id;
    let Some(method) = frame.method else {
        return;
    };
    // Authentication, account scope and cloud administration belong to the controller.
    let authority = matches!(
        methods::spec(&method).route,
        methods::Route::Cloud | methods::Route::Auth | methods::Route::Account
    );
    let local_chat = frame.params["targetDeviceId"]
        .as_str()
        .and_then(|s| s.strip_prefix(crate::terminal::panel::LOCAL_MIRROR_PREFIX));
    let (method, params) = if let Some(chat) = local_chat {
        (
            methods::CLOUD_LOCAL_TERMINAL.into(),
            json!({"workspaceId":workspace,"expectedAccountId":subject,"expectedOrganizationId":organization,"chatId":chat,"requestId":id,"method":method,"params":frame.params}),
        )
    } else if authority {
        (method, frame.params)
    } else {
        (
            methods::CLOUD_RPC.into(),
            json!({"workspaceId":workspace,"expectedAccountId":subject,"expectedOrganizationId":organization,"logicalCommandId":uuid::Uuid::new_v4().to_string(),"requestId":id,"method":method,"params":frame.params}),
        )
    };
    // Held until the reply ends: it arrives on this connection.
    let client = controller.client();
    let result = client.forward(&method, params).await;
    let mut stream = match result {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(%workspace, %method, %error, "relayed cloud call failed");
            let frame = zuse_rpc::ServerFrame {
                id,
                err: Some(error.to_string()),
                ..Default::default()
            };
            let _ = replies.send(serde_json::to_string(&frame).unwrap()).await;
            return;
        }
    };
    while let Some(mut frame) = stream.recv().await {
        let wire = if authority {
            frame.id = id;
            serde_json::to_string(&frame)
        } else if let Some(value) = frame.item.take() {
            serde_json::to_string(&value)
        } else if let Some(error) = frame.err.take() {
            tracing::warn!(%workspace, %method, %error, "relayed cloud call answered with an error");
            serde_json::to_string(&zuse_rpc::ServerFrame {
                id,
                err: Some(error),
                ..Default::default()
            })
        } else {
            continue;
        };
        if let Ok(wire) = wire {
            if replies.send(wire).await.is_err() {
                return;
            }
        }
    }
}
/// A cloud computer refused this window: its controller stopped trying on
/// its own (archived, deleted, asleep, signed out, another account, a
/// failed setup), or the controller is signed in to another account. Every
/// other failure to open a cloud computer is transient: the computer is
/// still coming up, so it is retried on its own and a message sent
/// meanwhile waits for it.
#[derive(Debug)]
pub(crate) struct CloudRefusal(pub String);
impl std::fmt::Display for CloudRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CloudRefusal {}

pub(super) async fn bootstrap(target: CloudTarget) -> anyhow::Result<EngineHandle> {
    let source = Source::open(target).await.map_err(|error| match error {
        RpcError::Failed(message) => anyhow::Error::new(CloudRefusal(message)),
        error => anyhow::Error::new(error),
    })?;
    let stopped = source.clone();
    super::remote_connection::bootstrap(source, None)
        .await
        .map_err(|error| {
            match stopped
                .stopped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
            {
                Some(message) => anyhow::Error::new(CloudRefusal(message)),
                None => error,
            }
        })
}
