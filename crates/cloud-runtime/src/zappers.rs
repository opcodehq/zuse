//! Zappers living on this computer. Their coordinator and worker chats join
//! the computer's thread (see `EngineCore::set_hosted_thread`). These tasks
//! register those chats with the server, so people can read and message them
//! like any other conversation here, and publish a read-only copy of every
//! Zapper after each change, so people can read it while the computer sleeps.
use crate::authority::{Authority, DRIVE_REJECTIONS, Failure};
use anyhow::{Context as _, Result};
use serde_json::json;
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zuse_engine::EngineCore;
use zuse_engine::zappers::{MigrationRejected, RemoteFile, RemoteFiles, RemoteListing};
use zuse_protocol::cloud::CloudRuntimeBootstrap;
use zuse_protocol::zappers::{SNAPSHOT_FILE_BYTES, ZapperSnapshot};

/// Chats in this computer's thread that the server does not know yet, with
/// when each started: the server registers them as they are here, so a
/// message to one later binds to this same conversation.
fn unregistered(
    core: &EngineCore,
    boot: &CloudRuntimeBootstrap,
    registered: &HashSet<String>,
) -> Vec<serde_json::Value> {
    core.workspace
        .watch_chats()
        .borrow()
        .iter()
        .filter(|chat| {
            chat.device_id == core.device_id
                && chat.id != boot.chat_id
                && chat.thread_id.as_deref() == Some(boot.chat_id.as_str())
                && !chat.archived
                && !registered.contains(&chat.id)
        })
        .map(|chat| json!({"sessionId": chat.id, "createdAt": chat.created_at.timestamp_millis()}))
        .collect()
}

pub async fn run(
    core: Arc<EngineCore>,
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
    cancel: CancellationToken,
) -> Result<()> {
    let (sessions, copies) = tokio::join!(
        register_sessions(
            core.clone(),
            authority.clone(),
            credentials.clone(),
            cancel.clone()
        ),
        publish_copies(core, authority, credentials, cancel),
    );
    sessions.and(copies)
}

/// Register this computer's checkout as its project (`cloud-project:<id>`).
/// A Zapper here works in it: creating or configuring one with no
/// repositories names this project. Idempotent; returns the project's id.
pub fn register_checkout(
    core: &EngineCore,
    bootstrap: &CloudRuntimeBootstrap,
    checkout: &std::path::Path,
) -> Result<String> {
    let id = format!("cloud-project:{}", bootstrap.workspace_id);
    core.workspace.create_space(
        &id,
        &core.device_id,
        checkout
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid checkout path"))?,
        Some("Cloud project".into()),
        true,
    )?;
    Ok(id)
}

/// Zappers made here before the checkout was registered have no
/// repository, so their coordinator answers that it has no code. Configure
/// each with its own settings: the computer fills in its checkout.
pub async fn link_checkout(core: &EngineCore) -> Result<usize> {
    use zuse_rpc::RpcService as _;
    let mut linked = 0;
    for zapper in core.zappers.list()? {
        if !zapper.config.repositories.is_empty()
            || zapper.config.home_device_id != core.device_id
            || zapper.status == zuse_protocol::zappers::ZapperStatus::Archived
        {
            continue;
        }
        let command = json!({
            "commandId": format!("cloud-checkout-{}-{}", zapper.id, zapper.revision),
            "zapperId": zapper.id,
            "expectedRevision": zapper.revision,
            "action": {"type": "configure", "config": zapper.config},
        });
        core.rpc_service()
            .handle(zuse_protocol::control::ZAPPER_COMMAND, command)
            .await
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        linked += 1;
    }
    Ok(linked)
}

/// The Zapper link sealed into a thread computer's launch
/// ([`zuse_protocol::zappers::THREAD_FIELD`]): this computer runs that
/// Zapper's thread, so its chats run on the Zapper's access policy. A link
/// that does not parse is no link: the computer stays an ordinary one.
pub fn thread_link(
    bootstrap: &CloudRuntimeBootstrap,
) -> Option<zuse_protocol::cloud_orchestration::ZapperThread> {
    use zuse_protocol::zappers::THREAD_FIELD;
    let sealed = bootstrap.extra.get(THREAD_FIELD)?;
    zuse_protocol::zappers::thread_link(&json!({ THREAD_FIELD: sealed }))
}

/// A Zapper computer's launch carries its Zapper
/// ([`zuse_protocol::zappers::LAUNCH_KEY`]): create it here, through the same
/// command the app used to send once the computer was up. The command id
/// makes a restart, or that app request arriving later, return this Zapper
/// instead of making another.
pub async fn create_launched(
    core: &EngineCore,
    command: &serde_json::Value,
) -> Result<zuse_protocol::zappers::Zapper> {
    use zuse_rpc::RpcService as _;
    let mut params = command.clone();
    params["cloudInitialize"] = json!(true);
    params["introduce"] = json!(true);
    let reply = core
        .rpc_service()
        .handle(zuse_protocol::control::ZAPPER_COMMAND, params)
        .await
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let value = match reply {
        zuse_rpc::RpcReply::Value(value) => value,
        _ => anyhow::bail!("Zapper creation returned no Zapper"),
    };
    serde_json::from_value::<Option<zuse_protocol::zappers::Zapper>>(value)?
        .context("Zapper creation returned no Zapper")
}

/// [`create_launched`] until it lands: a failure is retried with the same
/// command, so the computer never stays without its Zapper.
pub async fn keep_creating_launched(
    core: Arc<EngineCore>,
    command: serde_json::Value,
    cancel: CancellationToken,
) {
    let mut wait = Duration::from_secs(1);
    loop {
        match create_launched(&core, &command).await {
            Ok(zapper) => {
                tracing::info!(zapper = %zapper.id, "Launched Zapper is on this computer");
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "Launched Zapper not created yet; retrying");
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

/// Every Zapper here, with its small text files and unhandled events.
fn copies(core: &EngineCore) -> Result<Vec<ZapperSnapshot>> {
    core.zappers
        .list()?
        .into_iter()
        .map(|zapper| {
            // Small previews let clients browse Drive while this computer sleeps.
            // Drive remains authoritative for writes and version checks.
            let files = core
                .zappers
                .files(&zapper.id, false)?
                .into_iter()
                .filter(|f| !f.deleted && f.content.len() <= SNAPSHOT_FILE_BYTES)
                .collect();
            let events = core
                .zappers
                .events(&zapper.id)?
                .into_iter()
                .filter(|e| !e.acknowledged)
                .collect();
            let mut threads = std::collections::BTreeMap::new();
            for worker in &zapper.workers {
                if let Some(thread) = core.zappers.cloud_thread(&worker.chat_id)? {
                    threads.insert(
                        worker.chat_id.clone(),
                        zuse_protocol::zappers::ZapperCloudThread {
                            workspace_id: thread.target.workspace,
                            session_id: thread.target.session,
                        },
                    );
                }
            }
            Ok(ZapperSnapshot {
                threads,
                zapper,
                files,
                events,
            })
        })
        .collect()
}

async fn publish_copies(
    core: Arc<EngineCore>,
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
    cancel: CancellationToken,
) -> Result<()> {
    let mut changes = core.zappers.watch();
    let mut published: Option<String> = None;
    let mut retry = Duration::from_secs(1);
    loop {
        let boot = credentials.borrow().clone();
        let result = async {
            // The copies read the Drive: never on a runtime worker.
            let snapshot = core.clone();
            let copies = tokio::task::spawn_blocking(move || copies(&snapshot)).await??;
            let body = serde_json::to_string(&json!({ "zappers": copies }))?;
            if published.as_deref() != Some(body.as_str()) {
                authority
                    .post(
                        &boot.workspace_id,
                        &["runtime", "zappers"],
                        &boot.runtime_credential,
                        &serde_json::from_str(&body)?,
                    )
                    .await?;
                published = Some(body);
            }
            anyhow::Ok(())
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, "Zapper copy publication deferred");
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = tokio::time::sleep(retry) => {}
            }
            retry = (retry * 2).min(Duration::from_secs(60));
            continue;
        }
        retry = Duration::from_secs(1);
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            changed = changes.changed() => if changed.is_err() { return Ok(()) },
        }
        // Coalesce a burst of changes into one publication.
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
}

async fn register_sessions(
    core: Arc<EngineCore>,
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
    cancel: CancellationToken,
) -> Result<()> {
    let mut chats = core.workspace.watch_chats();
    let mut registered = HashSet::new();
    let mut retry = Duration::from_secs(1);
    loop {
        let boot = credentials.borrow().clone();
        if boot.extra.get("commandAdmissionVersion") != Some(&json!(2)) {
            return Ok(());
        }
        let pending = unregistered(&core, &boot, &registered);
        let mut failed = false;
        for batch in pending.chunks(32) {
            match authority
                .post(
                    &boot.workspace_id,
                    &["runtime", "sessions"],
                    &boot.runtime_credential,
                    // `sessionIds` for servers that predate `sessions`.
                    &json!({
                        "sessions": batch,
                        "sessionIds": batch.iter().map(|session| &session["sessionId"]).collect::<Vec<_>>(),
                    }),
                )
                .await
            {
                Ok(_) => registered.extend(
                    batch
                        .iter()
                        .filter_map(|session| session["sessionId"].as_str().map(str::to_owned)),
                ),
                Err(error) => {
                    tracing::warn!(%error, "Thread conversation registration deferred");
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = tokio::time::sleep(retry) => {}
            }
            retry = (retry * 2).min(Duration::from_secs(60));
            continue;
        }
        retry = Duration::from_secs(1);
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            changed = chats.changed() => if changed.is_err() { return Ok(()) },
        }
    }
}

/// Server calls from the engine's synchronous Zapper code. They run on a
/// runtime of their own, on its own thread and connections, and the caller
/// waits on a plain channel. The answer never depends on the computer's main
/// runtime: a caller may hold a Zapper lock that every main worker is
/// waiting on, and the main runtime may then have no thread left to deliver
/// it.
struct ServerRequests {
    jobs: tokio::sync::mpsc::UnboundedSender<ServerRequest>,
}

struct ServerRequest {
    workspace: String,
    suffix: Vec<String>,
    credential: String,
    body: serde_json::Value,
    reply: std::sync::mpsc::SyncSender<Result<serde_json::Value>>,
}

/// Longest a caller waits for an answer. The client gives up on its own
/// request first; this bounds the wait if its runtime is gone.
const SERVER_REQUEST_WAIT: Duration = Duration::from_secs(30);

impl ServerRequests {
    fn start(name: &str, authority: Authority) -> Self {
        let (jobs, mut queue) = tokio::sync::mpsc::unbounded_channel::<ServerRequest>();
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        tracing::error!(%error, "Zapper server calls unavailable");
                        return;
                    }
                };
                runtime.block_on(async move {
                    // Built here, so its connections belong to this runtime.
                    let authority = match authority.own_connections() {
                        Ok(authority) => std::sync::Arc::new(authority),
                        Err(error) => {
                            tracing::error!(%error, "Zapper server calls unavailable");
                            return;
                        }
                    };
                    while let Some(job) = queue.recv().await {
                        let authority = authority.clone();
                        tokio::spawn(async move {
                            let suffix: Vec<&str> = job.suffix.iter().map(String::as_str).collect();
                            let answer = authority
                                .post(&job.workspace, &suffix, &job.credential, &job.body)
                                .await;
                            let _ = job.reply.send(answer);
                        });
                    }
                });
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "Zapper server calls unavailable");
        }
        Self { jobs }
    }

    /// Blocks this thread until the server answers. Callers are synchronous
    /// engine code: never an async worker that holds nothing else.
    fn post(
        &self,
        workspace: &str,
        suffix: &[&str],
        credential: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        self.jobs
            .send(ServerRequest {
                workspace: workspace.into(),
                suffix: suffix.iter().map(|part| (*part).to_owned()).collect(),
                credential: credential.into(),
                body: body.clone(),
                reply,
            })
            .map_err(|_| anyhow::anyhow!("zapper_server_calls_unavailable"))?;
        match answer.recv_timeout(SERVER_REQUEST_WAIT) {
            Ok(answer) => answer,
            Err(_) => anyhow::bail!("zapper_server_call_timed_out"),
        }
    }
}

/// A Zapper's files on the scope Drive, through this computer's runtime
/// credential (`runtime/zappers/{zapper}/files`). The engine's file code is
/// synchronous, so each call blocks its thread until the server answers.
pub struct DriveFiles {
    requests: ServerRequests,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
}

impl DriveFiles {
    pub fn new(authority: Authority, credentials: watch::Receiver<CloudRuntimeBootstrap>) -> Self {
        Self {
            requests: ServerRequests::start("zapper-drive", authority),
            credentials,
        }
    }
    fn request(&self, zapper: &str, body: &serde_json::Value) -> Result<serde_json::Value> {
        let boot = self.credentials.borrow().clone();
        self.requests.post(
            &boot.workspace_id,
            &["runtime", "zappers", zapper, "files"],
            &boot.runtime_credential,
            body,
        )
    }
    fn migration_call(&self, zapper: &str, body: serde_json::Value) -> Result<serde_json::Value> {
        self.request(zapper, &body).map_err(|error| {
            if error.downcast_ref::<Failure>().is_some_and(|failure| {
                !failure.retryable && DRIVE_REJECTIONS.contains(&failure.code)
            }) {
                error.context(MigrationRejected)
            } else {
                error
            }
        })
    }
    fn call(&self, zapper: &str, body: serde_json::Value) -> Result<serde_json::Value> {
        self.request(zapper, &body).map_err(|error| match error.to_string().as_str() {
            "zapper_file_version_conflict" => anyhow::anyhow!(
                "file version conflict: re-read it with zapper_files and write with its current version"
            ),
            "zapper_file_not_found" => anyhow::anyhow!("no Zapper file at {}", body["path"].as_str().unwrap_or_default()),
            "drive_name_taken" => anyhow::anyhow!("{} already exists", body["to"].as_str().or(body["path"].as_str()).unwrap_or_default()),
            _ => error,
        })
    }
}

/// The Slack channels this computer's Zappers are linked to
/// (`runtime/slack`). The server decides which channel, and as whom.
pub struct ChannelSlack {
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
}
impl ChannelSlack {
    pub fn new(authority: Authority, credentials: watch::Receiver<CloudRuntimeBootstrap>) -> Self {
        Self {
            authority,
            credentials,
        }
    }
}
impl zuse_engine::zappers::RemoteSlack for ChannelSlack {
    fn call(
        &self,
        zapper: &zuse_protocol::zappers::Zapper,
        mut request: zuse_protocol::slack::ZapperSlackRequest,
    ) -> futures::future::BoxFuture<'static, Result<serde_json::Value>> {
        request.zapper_id = Some(zapper.id.clone());
        let authority = self.authority.clone();
        let boot = self.credentials.borrow().clone();
        Box::pin(async move {
            authority
                .post(
                    &boot.workspace_id,
                    &["runtime", "slack"],
                    &boot.runtime_credential,
                    &serde_json::to_value(request)?,
                )
                .await
                .context("Slack isn't reachable from this computer right now")
        })
    }
}

pub struct ChannelDiscord {
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
}
impl ChannelDiscord {
    pub fn new(authority: Authority, credentials: watch::Receiver<CloudRuntimeBootstrap>) -> Self {
        Self {
            authority,
            credentials,
        }
    }
}
impl zuse_engine::zappers::RemoteDiscord for ChannelDiscord {
    fn call(
        &self,
        zapper: &zuse_protocol::zappers::Zapper,
        mut request: zuse_protocol::discord::ZapperDiscordRequest,
    ) -> futures::future::BoxFuture<'static, Result<serde_json::Value>> {
        request.zapper_id = Some(zapper.id.clone());
        let authority = self.authority.clone();
        let boot = self.credentials.borrow().clone();
        Box::pin(async move {
            authority
                .post(
                    &boot.workspace_id,
                    &["runtime", "discord"],
                    &boot.runtime_credential,
                    &serde_json::to_value(request)?,
                )
                .await
                .context("Discord isn't reachable from this computer right now")
        })
    }
}

fn version(value: &serde_json::Value) -> Result<u32> {
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| anyhow::anyhow!("zapper_file_response_invalid"))
}

impl RemoteFiles for DriveFiles {
    fn migration_write(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        content: &str,
        expected: Option<&RemoteFile>,
    ) -> Result<RemoteFile> {
        let reply = self.migration_call(zapper,json!({"op":"write","commandId":change,"path":path,"content":content,
            "expectedVersion":expected.map_or(0,|f|f.version),"expectedItemId":expected.and_then(|f|f.item_id.as_deref())}))?;
        Ok(RemoteFile {
            item_id: Some(
                reply["itemId"]
                    .as_str()
                    .context("zapper_file_response_invalid")?
                    .into(),
            ),
            path: path.into(),
            version: version(&reply["version"])?,
        })
    }
    fn migration_create_folder(&self, zapper: &str, change: &str, path: &str) -> Result<String> {
        let reply = self.migration_call(
            zapper,
            json!({"op":"createFolder","commandId":change,"path":path,"mustBeNew":true}),
        )?;
        Ok(reply["itemId"]
            .as_str()
            .context("zapper_file_response_invalid")?
            .into())
    }
    fn migration_delete(
        &self,
        zapper: &str,
        change: &str,
        item: &RemoteFile,
        folder: bool,
        files: &[zuse_protocol::zappers::ZapperFileVersion],
    ) -> Result<()> {
        self.migration_call(zapper,if folder {
            json!({"op":"deleteFolder","commandId":change,"path":item.path,"files":files,"expectedItemId":item.item_id})
        } else {
            json!({"op":"delete","commandId":change,"path":item.path,"expectedVersion":item.version,"expectedItemId":item.item_id})
        })?;
        Ok(())
    }
    fn snapshot(&self, zapper: &str) -> Result<(Vec<zuse_protocol::zappers::ZapperFile>, usize)> {
        let snapshot = self.call(zapper, json!({"op": "snapshot"}))?;
        let files = snapshot["files"]
            .as_array()
            .context("zapper_file_response_invalid")?
            .iter()
            .map(|file| {
                let item = file["itemId"]
                    .as_str()
                    .context("zapper_file_response_invalid")?;
                let version = version(&file["version"])?;
                let reply = self.call(
                    zapper,
                    json!({"op":"readItem","itemId":item,"version":version}),
                )?;
                Ok(zuse_protocol::zappers::ZapperFile {
                    item_id: Some(item.into()),
                    path: file["path"]
                        .as_str()
                        .context("zapper_file_response_invalid")?
                        .into(),
                    version,
                    content: reply["content"]
                        .as_str()
                        .context("zapper_file_response_invalid")?
                        .into(),
                    deleted: false,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let others = snapshot["otherFileCount"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| anyhow::anyhow!("zapper_file_response_invalid"))?;
        Ok((files, others))
    }
    fn delete_folder(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        files: &[zuse_protocol::zappers::ZapperFileVersion],
    ) -> Result<()> {
        self.call(
            zapper,
            json!({"op":"deleteFolder", "commandId":change, "path":path, "files":files}),
        )?;
        Ok(())
    }
    fn move_folder(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        to: &str,
        files: &[zuse_protocol::zappers::ZapperFileVersion],
    ) -> Result<()> {
        self.call(
            zapper,
            json!({"op":"moveFolder", "commandId":change, "path":path, "to":to, "files":files}),
        )?;
        Ok(())
    }
    fn list(&self, zapper: &str) -> Result<RemoteListing> {
        let listing = self.call(zapper, json!({"op": "list"}))?;
        let files = listing["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                Ok(RemoteFile {
                    item_id: f["itemId"].as_str().map(str::to_owned),
                    path: f["path"].as_str().unwrap_or_default().into(),
                    version: version(&f["version"])?,
                })
            })
            .collect::<Result<_>>()?;
        let folders = serde_json::from_value(listing["folders"].clone())?;
        let folder_ids = serde_json::from_value(listing["folderIds"].clone()).unwrap_or_default();
        Ok(RemoteListing {
            files,
            folders,
            folder_ids,
        })
    }
    fn read(
        &self,
        zapper: &str,
        path: &str,
        at: Option<u32>,
    ) -> Result<zuse_protocol::zappers::ZapperFile> {
        let file = self.call(zapper, json!({"op": "read", "path": path, "version": at}))?;
        Ok(zuse_protocol::zappers::ZapperFile {
            item_id: file["itemId"].as_str().map(str::to_owned),
            path: path.into(),
            version: version(&file["version"])?,
            content: file["content"].as_str().unwrap_or_default().into(),
            deleted: false,
        })
    }
    fn history(&self, zapper: &str, path: &str) -> Result<Vec<u32>> {
        let history = self.call(zapper, json!({"op": "history", "path": path}))?;
        history["versions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| version(&v["version"]))
            .collect()
    }
    fn write(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        content: &str,
        expected: u32,
    ) -> Result<u32> {
        let written = self.call(
            zapper,
            json!({"op": "write", "commandId": change, "path": path, "content": content, "expectedVersion": expected}),
        )?;
        version(&written["version"])
    }
    fn delete(&self, zapper: &str, change: &str, path: &str, expected: Option<u32>) -> Result<()> {
        self.call(
            zapper,
            json!({"op": "delete", "commandId": change, "path": path, "expectedVersion": expected}),
        )?;
        Ok(())
    }
    fn rename(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        to: &str,
        expected: Option<u32>,
    ) -> Result<()> {
        self.call(
            zapper,
            json!({"op": "move", "commandId": change, "path": path, "to": to, "expectedVersion": expected}),
        )?;
        Ok(())
    }
    fn create_folder(&self, zapper: &str, change: &str, path: &str) -> Result<()> {
        self.call(
            zapper,
            json!({"op": "createFolder", "commandId": change, "path": path}),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Path, http::StatusCode, routing::post};

    /// The sealed Zapper is created once, on this computer, with this
    /// computer's repositories; a restart (or the app's own later request)
    /// returns the same Zapper.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_launched_zapper_is_created_here_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(
            EngineCore::assemble_with_profile(
                zuse_engine::EngineProfile::local(dir.path()).unwrap(),
                Arc::new(zuse_engine::registry::HarnessRegistry::new()),
                zuse_protocol::HarnessId::Mock,
                None,
            )
            .unwrap(),
        );
        core.doc_host.disable_native_provider_import();
        core.set_hosted_thread("session");
        let command = json!({
            "commandId": "create-captain",
            "zapperId": "captain",
            "action": {"type": "create", "config": {
                "name": "Captain",
                "purpose": "Ship it",
                "homeDeviceId": "the-app",
                "workerDeviceId": "the-app",
                "repositories": [],
                "coordinatorModel": {"harness": "mock", "model": "fixture"},
                "maxConcurrentWorkers": 4,
                "maxFollowups": 3
            }}
        });
        let first = create_launched(&core, &command).await.unwrap();
        let again = create_launched(&core, &command).await.unwrap();
        assert_eq!(first.id, "captain");
        assert_eq!(again.coordinator_chat_id, first.coordinator_chat_id);
        assert_eq!(first.config.home_device_id, core.device_id);
        assert_eq!(core.zappers.list().unwrap().len(), 1);
        // The app's own request for the same command finds it too.
        let mut app = command.clone();
        app["cloudInitialize"] = json!(true);
        app["introduce"] = json!(true);
        use zuse_rpc::RpcService as _;
        core.rpc_service()
            .handle(zuse_protocol::control::ZAPPER_COMMAND, app)
            .await
            .unwrap();
        assert_eq!(core.zappers.list().unwrap().len(), 1);
    }

    /// Until its computer publishes the Zapper, the app shows and opens the
    /// Zapper from its launch (`launch_placeholder`). The Zapper this
    /// computer creates from that same launch must be the one the app
    /// already shows: same id, same name, and the same coordinator
    /// conversation. #1006: the placeholder named no coordinator, so opening
    /// a new cloud Zapper read the computer's first chat and showed "You no
    /// longer have access to this chat."
    #[tokio::test(flavor = "multi_thread")]
    async fn the_app_opens_the_coordinator_its_launch_creates() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(
            EngineCore::assemble_with_profile(
                zuse_engine::EngineProfile::local(dir.path()).unwrap(),
                Arc::new(zuse_engine::registry::HarnessRegistry::new()),
                zuse_protocol::HarnessId::Mock,
                None,
            )
            .unwrap(),
        );
        core.doc_host.disable_native_provider_import();
        core.set_hosted_thread("session");
        // What the server seals into the launch (`zapper-launch-<id>`), with
        // the empty device ids a desktop sends for a cloud Zapper.
        let launch = json!({
            "commandId": "zapper-launch-seo",
            "zapperId": "seo",
            "action": {"type": "create", "config": {
                "name": "seo agent",
                "purpose": "",
                "homeDeviceId": "",
                "workerDeviceId": "",
                "repositories": [],
                "coordinatorModel": {"harness": "mock", "model": "fixture"},
                "maxConcurrentWorkers": 4,
                "maxFollowups": 3
            }}
        });
        let shown = zuse_protocol::zappers::launch_placeholder(&launch)
            .expect("a create launch stands in for its Zapper");
        let created = create_launched(&core, &launch).await.unwrap();
        assert_eq!(
            (
                created.id.as_str(),
                created.config.name.as_str(),
                created.coordinator_chat_id.as_str(),
            ),
            (
                shown.id.as_str(),
                shown.config.name.as_str(),
                shown.coordinator_chat_id.as_str(),
            ),
            "the app opens the conversation this computer created"
        );
        assert!(!created.coordinator_chat_id.is_empty());
        // The published Zapper replaces the placeholder in place: still one
        // Zapper, and its coordinator is the conversation already open.
        let listed = core.zappers.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].coordinator_chat_id, shown.coordinator_chat_id);
    }

    /// A launched Zapper seeds its files on a slow Drive while the app polls
    /// the Zapper store, on a runtime with few workers. Polls must not wait
    /// behind the Drive calls: if every worker waits, nothing delivers the
    /// Drive's answers and the computer never gets its Zapper.
    #[test]
    fn a_launched_zapper_is_created_while_the_app_polls() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static WRITES: AtomicUsize = AtomicUsize::new(0);
        async fn drive(Json(body): Json<serde_json::Value>) -> Json<serde_json::Value> {
            if body["op"] == "write" {
                WRITES.fetch_add(1, Ordering::SeqCst);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            Json(
                json!({"files": [], "folders": [], "otherFileCount": 0, "itemId": "item", "version": 1, "content": ""}),
            )
        }
        // The server answers from its own runtime, as the real one does.
        let (bound, address) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    bound.send(listener.local_addr().unwrap()).unwrap();
                    let app = Router::new().fallback(axum::routing::any(drive));
                    axum::serve(listener, app).await.unwrap()
                })
        });
        let origin = format!("http://{}/", address.recv().unwrap());
        let (done, created) = std::sync::mpsc::channel();
        // A starved runtime can't fire its own timeout: wait from outside it.
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(zuse_engine::RUNTIME_STACK_SIZE)
                .enable_all()
                .build()
                .unwrap();
            let result = runtime.block_on(async move {
                let dir = tempfile::tempdir().unwrap();
                let core = Arc::new(
                    EngineCore::assemble_with_profile(
                        zuse_engine::EngineProfile::local(dir.path()).unwrap(),
                        Arc::new(zuse_engine::registry::HarnessRegistry::new()),
                        zuse_protocol::HarnessId::Mock,
                        None,
                    )
                    .unwrap(),
                );
                core.doc_host.disable_native_provider_import();
                core.set_hosted_thread("session");
                let (_updates, credentials) = watch::channel(boot());
                let files: Arc<dyn zuse_engine::zappers::RemoteFiles> = Arc::new(DriveFiles::new(
                    Authority::new(&origin).unwrap(),
                    credentials,
                ));
                let mover = core.clone();
                tokio::task::spawn_blocking(move || mover.zappers.use_remote_files(files))
                    .await
                    .unwrap()
                    .unwrap();
                let command = json!({
                    "commandId": "zapper-launch-captain", "zapperId": "captain",
                    "action": {"type": "create", "config": {
                        "name": "Captain", "purpose": "Ship it", "homeDeviceId": "",
                        "workerDeviceId": "", "repositories": [],
                        "coordinatorModel": {"harness": "mock", "model": "fixture"},
                        "maxConcurrentWorkers": 4, "maxFollowups": 3}}
                });
                let creating = {
                    let core = core.clone();
                    tokio::spawn(async move { create_launched(&core, &command).await })
                };
                while WRITES.load(Ordering::SeqCst) == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                for _ in 0..4 {
                    let core = core.clone();
                    tokio::spawn(async move { core.zappers.list().map(|all| all.len()) });
                }
                let zapper = creating.await.unwrap().map(|zapper| zapper.id);
                (zapper, core.zappers.list().unwrap().len())
            });
            let _ = done.send(result);
            runtime.shutdown_background();
        });
        let (zapper, stored) = created
            .recv_timeout(Duration::from_secs(30))
            .expect("the launched Zapper was never created");
        assert_eq!(zapper.unwrap(), "captain");
        assert_eq!(stored, 1);
        assert_eq!(WRITES.load(Ordering::SeqCst), 8);
    }

    /// A cloud computer runs only admitted commands. The launched Zapper is
    /// still created there, and its introduction is admitted as a turn the
    /// computer started itself, once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_cloud_computer_creates_and_introduces_its_launched_zapper() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(
            EngineCore::assemble_with_profile(
                zuse_engine::EngineProfile::local(dir.path()).unwrap(),
                Arc::new(zuse_engine::registry::HarnessRegistry::new()),
                zuse_protocol::HarnessId::Mock,
                None,
            )
            .unwrap(),
        );
        core.doc_host.disable_native_provider_import();
        core.set_hosted_thread("session");
        core.chat_runtime.require_canonical_commands();
        let command = json!({
            "commandId": "create-captain",
            "zapperId": "captain",
            "action": {"type": "create", "config": {
                "name": "Captain",
                "purpose": "Ship it",
                "homeDeviceId": "the-app",
                "workerDeviceId": "the-app",
                "repositories": [],
                "coordinatorModel": {"harness": "mock", "model": "fixture"},
                "maxConcurrentWorkers": 4,
                "maxFollowups": 3
            }}
        });
        let zapper = create_launched(&core, &command).await.unwrap();
        create_launched(&core, &command).await.unwrap();
        let commands = core
            .doc_host
            .open(&zapper.coordinator_chat_id)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap();
        assert_eq!(commands.len(), 1, "{commands:?}");
        assert_eq!(commands[0].issued_by, "zapper:captain");
        assert!(matches!(
            commands[0].payload,
            zuse_doc::SessionCommandPayload::Run { .. }
        ));
    }

    fn boot() -> CloudRuntimeBootstrap {
        serde_json::from_value(json!({"workspaceId":"task","zuseAccountId":"owner","chatId":"thread","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"}})).unwrap()
    }

    /// A thread computer's sealed launch names its Zapper; an ordinary
    /// computer's, or an unreadable link, names none.
    #[test]
    fn a_thread_computers_launch_names_its_zapper() {
        assert!(thread_link(&boot()).is_none());
        let mut thread = boot();
        thread.extra.insert(
            zuse_protocol::zappers::THREAD_FIELD.into(),
            json!({"zapperId":"seo","coordinatorChatId":"zapper-seo-0","workerChatId":"zapper-worker-1","name":"Audit titles"}),
        );
        let link = thread_link(&thread).unwrap();
        assert_eq!(
            (link.zapper_id.as_str(), link.name.as_str()),
            ("seo", "Audit titles")
        );
        thread.extra.insert(
            zuse_protocol::zappers::THREAD_FIELD.into(),
            json!({"zapperId":""}),
        );
        assert!(thread_link(&thread).is_none());
    }

    /// The engine calls the Drive from synchronous code on a runtime thread;
    /// answers and refusals come back as the Zapper should read them.
    #[tokio::test(flavor = "multi_thread")]
    async fn drive_files_call_the_server_from_synchronous_code() {
        async fn files(
            Path(zapper): Path<String>,
            Json(body): Json<serde_json::Value>,
        ) -> (StatusCode, Json<serde_json::Value>) {
            assert_eq!(zapper, "release");
            if body["commandId"] == "unavailable" {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"error":"drive_upload_expired"})),
                );
            }
            if body["op"] == "createFolder" {
                return (StatusCode::CONFLICT, Json(json!({"error":body["path"]})));
            }
            match body["op"].as_str() {
                Some("list") => (
                    StatusCode::OK,
                    Json(
                        json!({"files":[{"path":"NOTES.md","version":2,"sizeBytes":4}],"folders":["reports"]}),
                    ),
                ),
                Some("read") => (
                    StatusCode::OK,
                    Json(json!({"path":"NOTES.md","version":2,"content":"plan"})),
                ),
                Some("write") if body["expectedVersion"] == 2 => {
                    (StatusCode::OK, Json(json!({"path":"NOTES.md","version":3})))
                }
                _ => (
                    StatusCode::CONFLICT,
                    Json(json!({"error":"zapper_file_version_conflict"})),
                ),
            }
        }
        let app = Router::new().route(
            "/v1/cloud/workspaces/task/runtime/zappers/{zapper}/files",
            post(files),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (_tx, credentials) = watch::channel(boot());
        let drive = DriveFiles::new(authority, credentials);
        // Synchronous callers wait on a blocking thread, never a worker.
        let drive = tokio::task::spawn_blocking(move || {
            let listing = drive.list("release").unwrap();
            assert_eq!(
                listing.files,
                [RemoteFile {
                    item_id: None,
                    path: "NOTES.md".into(),
                    version: 2
                }]
            );
            assert_eq!(listing.folders, ["reports"]);
            assert_eq!(
                drive.read("release", "NOTES.md", None).unwrap().content,
                "plan"
            );
            assert_eq!(
                drive.write("release", "c1", "NOTES.md", "next", 2).unwrap(),
                3
            );
            let conflict = drive
                .write("release", "c2", "NOTES.md", "stale", 1)
                .unwrap_err();
            assert!(conflict.to_string().contains("re-read it"), "{conflict}");
            for code in DRIVE_REJECTIONS {
                let error = drive
                    .migration_create_folder("release", "c3", code)
                    .unwrap_err();
                assert!(error.is::<MigrationRejected>(), "{code}");
                assert_eq!(error.downcast_ref::<Failure>().unwrap().code, *code);
            }
            for command in ["unknown", "unavailable"] {
                let error = drive
                    .migration_create_folder("release", command, "reports")
                    .unwrap_err();
                assert!(!error.is::<MigrationRejected>());
            }
            drive
        })
        .await
        .unwrap();
        server.abort();
        let _ = server.await;
        let error = tokio::task::spawn_blocking(move || {
            drive.migration_create_folder("release", "lost", "reports")
        })
        .await
        .unwrap()
        .unwrap_err();
        assert!(!error.is::<MigrationRejected>());
    }

    /// The Drive answers a synchronous caller even while every worker of the
    /// computer's runtime is blocked, as when they all wait on a Zapper lock
    /// that this caller holds. The answer must not depend on those workers.
    #[test]
    fn drive_answers_while_every_runtime_worker_is_blocked() {
        async fn files(Json(_): Json<serde_json::Value>) -> Json<serde_json::Value> {
            tokio::time::sleep(Duration::from_millis(300)).await;
            Json(json!({"files":[{"path":"NOTES.md","version":2}],"folders":[]}))
        }
        // The server is another machine: its own runtime.
        let server = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let listener = server
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/v1/cloud/workspaces/task/runtime/zappers/{zapper}/files",
            post(files),
        );
        server.spawn(async move { axum::serve(listener, app).await.unwrap() });

        let computer = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let drive = {
            let _inside = computer.enter();
            let (_tx, credentials) = watch::channel(boot());
            Arc::new(DriveFiles::new(
                Authority::new(&origin).unwrap(),
                credentials,
            ))
        };
        // The computer has used the Drive before.
        let warm = drive.clone();
        computer
            .block_on(async { tokio::task::spawn_blocking(move || warm.list("release")).await })
            .unwrap()
            .unwrap();

        // A Zapper lock, held by the caller below; both workers wait on it.
        let lock = Arc::new(std::sync::Mutex::new(()));
        let held = lock.lock().unwrap();
        let (entered, waiting) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let (lock, entered) = (lock.clone(), entered.clone());
            computer.spawn(async move {
                entered.send(()).unwrap();
                drop(lock.lock().unwrap());
            });
        }
        for _ in 0..2 {
            waiting
                .recv_timeout(Duration::from_secs(10))
                .expect("a worker never started");
        }
        std::thread::sleep(Duration::from_millis(100));

        let (answered, answer) = std::sync::mpsc::channel();
        let caller = drive.clone();
        let _inside = computer.handle().clone();
        std::thread::spawn(move || {
            let _inside = _inside.enter();
            let _ = answered.send(caller.list("release").map(|listing| listing.files.len()));
        });
        let answer = answer.recv_timeout(Duration::from_secs(20));
        drop(held);
        assert_eq!(
            answer
                .expect("the Drive never answered while the workers were blocked")
                .unwrap(),
            1
        );
        computer.shutdown_background();
        server.shutdown_background();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn worker_threads_start_message_stop_and_read_on_their_own_computers() {
        use zuse_engine::zappers::RemoteThreads;
        type Seen = std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>;
        async fn orchestration(
            axum::extract::State(seen): axum::extract::State<Seen>,
            Json(body): Json<serde_json::Value>,
        ) -> Json<serde_json::Value> {
            seen.lock().unwrap().push(body.clone());
            Json(match body["request"]["action"]["type"].as_str() {
                Some("create-thread") => {
                    json!({"workspace":{"workspaceId":"child"},"initialSessionId":"child-chat"})
                }
                Some("transcript") => {
                    json!({"messages":[{"id":"turn-one","role":"assistant","text":"Status: done\nPR #4"},{"id":"turn-two","role":"assistant","text":"Later reply"}]})
                }
                _ => json!({"commandId":"ok"}),
            })
        }
        let seen: Seen = Default::default();
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces/task/runtime/orchestration",
                post(orchestration),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (_tx, credentials) = watch::channel(boot());
        let threads = OrchestrationThreads::new(authority, credentials);
        // Synchronous callers wait on a blocking thread, never a worker.
        tokio::task::spawn_blocking(move || {
            let link = zuse_protocol::cloud_orchestration::ZapperThread {
                zapper_id: "release".into(),
                coordinator_chat_id: "zapper-release-0".into(),
                worker_chat_id: "zapper-worker-1".into(),
                name: "Fix login".into(),
            };
            let thread = threads.start(&link, "d1", "Fix the login").unwrap();
            assert_eq!(
                (thread.workspace.as_str(), thread.session.as_str()),
                ("child", "child-chat")
            );
            let thread = zuse_engine::zappers::CloudThread {
                zapper_id: "release".into(),
                chat: "zapper-worker-1".into(),
                coordinator: "zapper-release-0".into(),
                target: thread,
            };
            threads.message(&thread, "m1", "Also add a test").unwrap();
            threads.stop(&thread, "s1").unwrap();
            threads.archive(&thread, "a1").unwrap();
            let transcript = threads.transcript(&thread).unwrap();
            assert_eq!(transcript.reply("turn-one"), Some("Status: done\nPR #4"));
            assert_eq!(transcript.reply("missing-turn"), None);
        })
        .await
        .unwrap();
        let seen = seen.lock().unwrap();
        // The coordinator conversation is the source of every call, never
        // the computer's thread id; the Zapper link rides along.
        assert!(
            seen.iter().all(|call| call["chatId"] == "zapper-release-0"),
            "{seen:?}"
        );
        assert_eq!(
            seen[0]["request"]["action"]["zapper"]["workerChatId"],
            "zapper-worker-1"
        );
        assert_eq!(seen[3]["request"]["action"]["type"], "archive-thread");
        assert_eq!(seen[1]["request"]["workspaceId"], "child");
        assert_eq!(
            seen[1]["request"]["action"]["request"]["action"]["type"],
            "queue"
        );
        // A follow-up names no agent: the server continues the thread on
        // the one it started with.
        assert!(
            seen[1]["request"]["action"]["request"]["action"]["input"]
                .get("runSelection")
                .is_none()
        );
        assert_eq!(seen[4]["request"]["action"]["sessionId"], "child-chat");
        assert_eq!(
            seen[2]["request"]["action"]["request"]["action"]["payload"]["kind"],
            "interrupt"
        );
        drop(seen);
        server.abort();
    }
}

/// A Zapper's worker threads, each on its own cloud computer, through this
/// computer's cloud orchestration (`runtime/orchestration`). The Zapper's
/// coordinator conversation is the source, so a thread inherits its project,
/// agent and access. The server authorizes the source as a conversation
/// registered in this computer's thread; the bootstrap's `chat_id` is that
/// thread itself, never a conversation, so it can't be the source. Each call
/// blocks its thread until the server answers.
pub struct OrchestrationThreads {
    requests: ServerRequests,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
}

impl OrchestrationThreads {
    pub fn new(authority: Authority, credentials: watch::Receiver<CloudRuntimeBootstrap>) -> Self {
        Self {
            requests: ServerRequests::start("zapper-threads", authority),
            credentials,
        }
    }
    fn call(
        &self,
        coordinator: &str,
        target: Option<&str>,
        action: zuse_protocol::cloud_orchestration::Action,
    ) -> Result<serde_json::Value> {
        let boot = self.credentials.borrow().clone();
        let body = json!({
            "chatId": coordinator,
            "request": zuse_protocol::cloud_orchestration::Request {
                workspace_id: target.unwrap_or(&boot.workspace_id).into(),
                action,
            },
        });
        self.requests.post(
            &boot.workspace_id,
            &["runtime", "orchestration"],
            &boot.runtime_credential,
            &body,
        )
    }
    /// `wake` brings a sleeping thread computer up for the action.
    fn submit(
        &self,
        thread: &zuse_engine::zappers::CloudThread,
        request: &str,
        action: serde_json::Value,
        wake: bool,
    ) -> Result<()> {
        let request = serde_json::from_value(json!({
            "commandId": request,
            "sessionId": thread.target.session,
            "action": action,
            "wake": if wake { "explicit-resume" } else { "preserve-sleep" },
        }))?;
        self.call(
            &thread.coordinator,
            Some(&thread.target.workspace),
            zuse_protocol::cloud_orchestration::Action::Submit { request },
        )?;
        Ok(())
    }
}

impl zuse_engine::zappers::RemoteThreads for OrchestrationThreads {
    fn start(
        &self,
        link: &zuse_protocol::cloud_orchestration::ZapperThread,
        request: &str,
        prompt: &str,
    ) -> Result<zuse_engine::zappers::RemoteThread> {
        let created = self.call(
            &link.coordinator_chat_id,
            None,
            zuse_protocol::cloud_orchestration::Action::CreateThread {
                request_id: request.into(),
                prompt: prompt.into(),
                branch: None,
                zapper: Some(link.clone()),
            },
        )?;
        let workspace = created["workspace"]["workspaceId"].as_str();
        let session = created["initialSessionId"]
            .as_str()
            .or(created["workspace"]["initialSessionId"].as_str());
        match (workspace, session) {
            (Some(workspace), Some(session)) => Ok(zuse_engine::zappers::RemoteThread {
                workspace: workspace.into(),
                session: session.into(),
            }),
            _ => anyhow::bail!("zapper_thread_response_invalid"),
        }
    }
    fn message(
        &self,
        thread: &zuse_engine::zappers::CloudThread,
        request: &str,
        text: &str,
    ) -> Result<()> {
        // No agent choice: the server continues the thread on the agent it
        // started with, under the access its Zapper link fixed.
        self.submit(
            thread,
            request,
            json!({"type": "queue", "queueId": format!("{request}:queue"), "messageId": format!("{request}:message"), "holdForTurnEnd": false, "input": {"text": text}}),
            true,
        )
    }
    fn stop(&self, thread: &zuse_engine::zappers::CloudThread, request: &str) -> Result<()> {
        self.submit(
            thread,
            request,
            json!({"type": "submit", "messageId": format!("{request}:message"), "payload": {"kind": "interrupt"}}),
            false,
        )
    }
    fn archive(&self, thread: &zuse_engine::zappers::CloudThread, request: &str) -> Result<()> {
        self.call(
            &thread.coordinator,
            Some(&thread.target.workspace),
            zuse_protocol::cloud_orchestration::Action::ArchiveThread {
                request_id: request.into(),
            },
        )?;
        Ok(())
    }
    fn transcript(
        &self,
        thread: &zuse_engine::zappers::CloudThread,
    ) -> Result<zuse_engine::zappers::ThreadTranscript> {
        let transcript = self.call(
            &thread.coordinator,
            Some(&thread.target.workspace),
            zuse_protocol::cloud_orchestration::Action::Transcript {
                session_id: thread.target.session.clone(),
                epoch: None,
                version: None,
                before_sequence: None,
            },
        )?;
        Ok(serde_json::from_value(transcript)?)
    }
}
