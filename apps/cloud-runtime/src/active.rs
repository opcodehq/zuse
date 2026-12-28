//! Reconnect/sleep cycles share one engine graph and its lifetime IPC listener.
use anyhow::Result;
use std::{path::Path, sync::Arc};
use tokio::sync::watch;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};
use zuse_cloud_runtime::{Authority, Identity, supervisor};
use zuse_engine::EngineCore;
use zuse_protocol::cloud::CloudRuntimeBootstrap;
use zuse_rpc::RpcService;

#[allow(clippy::too_many_arguments)]
pub async fn run(
    core: &Arc<EngineCore>,
    authority: &Authority,
    identity: &mut Identity,
    rpc: Arc<dyn RpcService>,
    publisher: Option<&Arc<zuse_cloud_runtime::projection::Publisher>>,
    directory: &Path,
    database: &Path,
    checkout: &Path,
    allow_test: bool,
    cancel: &CancellationToken,
    credentials: &watch::Sender<CloudRuntimeBootstrap>,
    updates: &watch::Receiver<CloudRuntimeBootstrap>,
    broker: Option<&zuse_cloud_runtime::grants::ProviderBrokers>,
    workload: &zuse_cloud_runtime::workload_secrets::Broker,
    progress: Option<&Arc<zuse_cloud_runtime::task_progress::Publisher>>,
    runtime_updates: Option<&RuntimeUpdates>,
    preview_startup: bool,
    carried: Option<supervisor::Link>,
) -> Result<()> {
    #[cfg(not(target_os = "linux"))]
    let _ = preview_startup;
    // The socket startup served preparation on: the first cycle carries it on.
    let mut carried = carried;
    loop {
        let boot = identity
            .bootstrap()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
        let cycle = cancel.child_token();
        let mailbox = mailbox(
            core, authority, identity, &boot, database, checkout, allow_test, updates, progress,
            broker,
        )?;
        #[cfg(target_os = "linux")]
        let preview_startup_task = preview_startup.then(|| {
            AbortOnDropHandle::new(tokio::spawn(zuse_cloud_runtime::preview_startup::run(
                core.clone(),
                authority.clone(),
                updates.clone(),
                checkout.to_path_buf(),
                cycle.clone(),
            )))
        });
        let projection = publisher.map(|publisher| {
            let publisher = publisher.clone();
            let core = core.clone();
            let authority = authority.clone();
            let updates = updates.clone();
            let cancel = cycle.clone();
            AbortOnDropHandle::new(tokio::spawn(async move {
                publisher.run(core, authority, updates, cancel).await
            }))
        });
        let result = {
            let supervisor = supervisor::serve(
                authority,
                identity,
                rpc.clone(),
                cycle.clone(),
                None,
                credentials.clone(),
                carried.take(),
            );
            tokio::pin!(supervisor);
            let reporter = async {
                match progress {
                    Some(progress) => {
                        progress
                            .run(authority.clone(), updates.clone(), cycle.clone())
                            .await
                    }
                    None => std::future::pending::<Result<()>>().await,
                }
            };
            tokio::pin!(reporter);
            // Keep serving while the prepared update acquires both idle fences.
            let swap = RuntimeUpdates::now_ready(runtime_updates);
            tokio::pin!(swap);
            if let Some(mailbox) = mailbox {
                tokio::select! {result=&mut supervisor=>Cycle::Ended(result.map(drop)),result=&mut reporter=>Cycle::Ended(result),result=mailbox.run(authority.clone(),updates.clone(),cycle.clone())=>Cycle::Ended(result),permit=&mut swap=>Cycle::SwapNow(permit)}
            } else {
                tokio::select! {result=&mut supervisor=>Cycle::Ended(result.map(drop)),result=&mut reporter=>Cycle::Ended(result),permit=&mut swap=>Cycle::SwapNow(permit)}
            }
        };
        cycle.cancel();
        if let Cycle::SwapNow(permit) = result {
            // Durable publisher outboxes resume after exec. Never wait on a
            // network flush after disconnecting delivery for a bounded swap.
            drop(projection);
            #[cfg(target_os = "linux")]
            drop(preview_startup_task);
            if cancel.is_cancelled() {
                return Ok(());
            }
            if let Some(updates) = runtime_updates {
                updates.swap_now(cancel, permit).await;
            }
            continue;
        }
        workload.clear_inference().await;
        #[cfg(target_os = "linux")]
        if let Some(task) = preview_startup_task {
            let _ = task.await;
        }
        if let Some(mut projection) = projection {
            let _ = (&mut projection).await;
        }
        if cancel.is_cancelled() {
            return Ok(());
        }
        let result = match result {
            Cycle::Ended(result) => result,
            Cycle::SwapNow(_) => unreachable!(),
        };
        let current = identity
            .bootstrap()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
        #[cfg(unix)]
        if current.extra.get("rustMemorySleepVersion") == Some(&serde_json::json!(1)) {
            if let Some(d) = authority
                .lifecycle(
                    &current,
                    zuse_protocol::cloud_lifecycle::RuntimeRequest::Query,
                )
                .await?
            {
                if d.action == zuse_protocol::cloud_lifecycle::Action::Pause
                    && !d.full_shutdown
                    && d.phase == "quiescing"
                {
                    if zuse_cloud_runtime::lifecycle::memory_sleep(
                        core,
                        authority,
                        identity,
                        directory,
                        d,
                        publisher.map(Arc::as_ref),
                        credentials,
                        broker,
                        cancel,
                        progress.map(Arc::as_ref),
                    )
                    .await?
                    {
                        RuntimeUpdates::woke(runtime_updates);
                        continue;
                    }
                    return Ok(());
                }
            }
        }
        return result;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn mailbox(
    core: &Arc<EngineCore>,
    authority: &Authority,
    identity: &Identity,
    boot: &CloudRuntimeBootstrap,
    database: &Path,
    checkout: &Path,
    allow_test: bool,
    updates: &watch::Receiver<CloudRuntimeBootstrap>,
    progress: Option<&Arc<zuse_cloud_runtime::task_progress::Publisher>>,
    accounts: Option<&zuse_cloud_runtime::grants::ProviderBrokers>,
) -> Result<Option<zuse_cloud_runtime::mailbox::Mailbox>> {
    Ok(
        if boot.extra.get("commandMailboxEnabled") == Some(&serde_json::json!(true)) {
            let key = identity.open_transcript_key(&boot.sealed_transcript_key)?;
            Some(zuse_cloud_runtime::mailbox::Mailbox::new(
                database,
                &boot,
                zuse_cloud_runtime::mailbox::CommandKey::parse(&key)?,
                Arc::new(zuse_cloud_runtime::engine::EngineExecutor {
                    core: core.clone(),
                    thread: boot.chat_id.clone(),
                    checkout: checkout.into(),
                    allow_test,
                    progress: progress.cloned(),
                    accounts: accounts.cloned(),
                    task_context: if boot.extra.get("commandAdmissionVersion")
                        == Some(&serde_json::json!(2))
                    {
                        Some(zuse_cloud_runtime::engine::TaskContext::new(
                            authority.clone(),
                            updates.clone(),
                            checkout,
                        )?)
                    } else {
                        None
                    },
                }),
            )?)
        } else {
            None
        },
    )
}

struct SwapPermit {
    #[cfg(unix)]
    updater: Arc<zuse_cloud_runtime::updates::Updater>,
    #[cfg(unix)]
    authority: Authority,
    #[cfg(unix)]
    boot: CloudRuntimeBootstrap,
    #[cfg(unix)]
    lease: zuse_protocol::cloud_runtime_updates::SwapLease,
    #[cfg(unix)]
    boundary: Box<dyn zuse_cloud_runtime::updates::agent::SwapBoundary>,
}

enum Cycle {
    Ended(Result<()>),
    /// A `now` runtime update is staged and the engine is quiescent.
    SwapNow(SwapPermit),
}

/// The runtime-update poller and what the swap boundaries need from it.
pub struct RuntimeUpdates {
    #[cfg(unix)]
    updater: watch::Receiver<Option<Arc<zuse_cloud_runtime::updates::Updater>>>,
    #[cfg(unix)]
    activity: Arc<dyn zuse_cloud_runtime::updates::Activity>,
    #[cfg(unix)]
    _poller: AbortOnDropHandle<()>,
}
impl RuntimeUpdates {
    /// Start polling for the server-pinned release. `None` when this process
    /// cannot run the updater (it keeps serving without updates).
    pub async fn start(
        directory: &Path,
        core: &Arc<EngineCore>,
        database: &Path,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
        cancel: &CancellationToken,
    ) -> Option<Self> {
        #[cfg(unix)]
        {
            use zuse_cloud_runtime::updates::{Activity, Updater};
            let data = directory.to_path_buf();
            let activity: Arc<dyn Activity> = Arc::new(EngineActivity {
                core: core.clone(),
                database: database.into(),
            });
            let (ready, updater) = watch::channel(None);
            let (authority, boot, activity2, token) = (
                authority.clone(),
                boot.clone(),
                activity.clone(),
                cancel.child_token(),
            );
            // Detection hashes a large executable. Even that local work belongs
            // to the background path; serving must connect immediately.
            let poller = AbortOnDropHandle::new(tokio::spawn(async move {
                let (send, receive) = tokio::sync::oneshot::channel();
                let _ = std::thread::Builder::new()
                    .name("runtime-update-detect".into())
                    .spawn(move || {
                        #[cfg(target_os = "linux")]
                        unsafe {
                            libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 10);
                        }
                        let _ = send.send(Updater::detect(&data));
                    });
                let updater = match receive.await {
                    Ok(Ok(updater)) => updater,
                    _ => {
                        tracing::warn!("runtime_update_poller_unavailable");
                        return;
                    }
                };
                ready.send_replace(Some(updater.clone()));
                updater.run(authority, boot, activity2, token).await;
            }));
            Some(Self {
                updater,
                activity,
                _poller: poller,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (directory, core, database, authority, boot, cancel);
            None
        }
    }
    async fn now_ready(this: Option<&Self>) -> SwapPermit {
        #[cfg(unix)]
        if let Some(this) = this {
            let mut ready = this.updater.clone();
            if ready.wait_for(|updater| updater.is_some()).await.is_ok() {
                let updater = ready.borrow().clone().unwrap();
                let mut retry = zuse_cloud_runtime::updates::retry::SwapRetry::default();
                loop {
                    if !retry.ready() {
                        retry.wait(this.activity.as_ref()).await;
                        continue;
                    }
                    updater.now_ready(this.activity.as_ref()).await;
                    // Lease acquisition and retries happen while the gateway
                    // still serves work. Disconnect only after both fences hold.
                    if let Some((authority, boot)) = updater.authority() {
                        if let Some(lease) = authority.begin_update_swap(&boot, "runtime").await {
                            if lease.expires_at - zuse_cloud_runtime::now_ms() > 3500 {
                                if let Some(boundary) = this.activity.try_swap() {
                                    return SwapPermit {
                                        updater,
                                        authority,
                                        boot,
                                        lease,
                                        boundary,
                                    };
                                }
                            }
                            authority.end_update_swap(&boot, &lease).await;
                        }
                    }
                    retry.rejected();
                }
            }
        }
        let _ = this;
        std::future::pending().await
    }
    fn woke(this: Option<&Self>) {
        #[cfg(unix)]
        if let Some(this) = this {
            if let Some(updater) = this.updater.borrow().as_ref() {
                updater.woke();
            }
        }
        let _ = this;
    }
    /// Both fences hold; commit locally and exec without shutdown waits.
    async fn swap_now(&self, cancel: &CancellationToken, permit: SwapPermit) {
        #[cfg(unix)]
        {
            let SwapPermit {
                updater,
                authority,
                boot,
                lease,
                boundary,
            } = permit;
            if let Some(binary) = updater.install(cancel, lease.order.clone()).await {
                let error = zuse_cloud_runtime::updates::exec_after_swap(&binary, &lease.token);
                tracing::warn!(%error,"runtime_update_exec_failed");
                updater.exec_failed().await;
            }
            drop(boundary);
            authority.end_update_swap(&boot, &lease).await;
        }
        #[cfg(not(unix))]
        let _ = (cancel, permit);
    }
}

/// Start the harness bundle poller. Bundles download in the background and
/// each agent's is adopted once no turn of that agent is working and every
/// command is acknowledged.
#[cfg(unix)]
pub fn harness_updates(
    harnesses: &Arc<zuse_cloud_runtime::harness_updates::Harnesses>,
    core: &Arc<EngineCore>,
    database: &Path,
    authority: &Authority,
    boot: &watch::Receiver<CloudRuntimeBootstrap>,
    cancel: &CancellationToken,
) -> Option<AbortOnDropHandle<()>> {
    let updater = match zuse_cloud_runtime::harness_updates::Updater::new(harnesses.clone()) {
        Ok(updater) => updater,
        Err(error) => {
            tracing::warn!(%error, "harness_update_poller_unavailable");
            return None;
        }
    };
    let activity: Arc<dyn zuse_cloud_runtime::updates::Activity> = Arc::new(EngineActivity {
        core: core.clone(),
        database: database.into(),
    });
    Some(AbortOnDropHandle::new(tokio::spawn(updater.run(
        authority.clone(),
        boot.clone(),
        activity,
        cancel.child_token(),
    ))))
}

/// Swap gate backed by the engine's run statuses and the durable mailbox.
#[cfg(unix)]
struct EngineActivity {
    core: Arc<EngineCore>,
    database: std::path::PathBuf,
}
#[cfg(unix)]
impl zuse_cloud_runtime::updates::Activity for EngineActivity {
    fn idle_hint(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(self.core.chat_runtime.idle_hint())
    }
    fn working(&self) -> bool {
        self.core.chat_runtime.any_working()
    }
    fn agent_working(&self, agent: &str) -> bool {
        match harness(agent) {
            Some(harness) => self.core.chat_runtime.agents_working(&[harness]),
            // An agent this runtime cannot name: any working turn may be it.
            None => self.working(),
        }
    }
    fn swap_would_interrupt(&self) -> bool {
        self.core.chat_runtime.update_would_interrupt()
    }
    fn mailbox_quiescent(&self) -> bool {
        zuse_cloud_runtime::updates::agent::mailbox_quiescent(&self.database)
    }
    fn try_swap(&self) -> Option<Box<dyn zuse_cloud_runtime::updates::agent::SwapBoundary>> {
        let parked = self.core.chat_runtime.try_park_for_update()?;
        self.boundary(parked)
    }
    fn try_adopt(
        &self,
        agents: &[String],
    ) -> Option<Box<dyn zuse_cloud_runtime::updates::agent::SwapBoundary>> {
        let harnesses: Option<Vec<_>> = agents.iter().map(|agent| harness(agent)).collect();
        let parked = match harnesses {
            Some(harnesses) => self.core.chat_runtime.try_park_for_cli(&harnesses)?,
            None => self.core.chat_runtime.try_park_idle()?,
        };
        self.boundary(parked)
    }
}
#[cfg(unix)]
impl EngineActivity {
    fn boundary(
        &self,
        parked: zuse_engine::chat_runtime::ParkedExecution,
    ) -> Option<Box<dyn zuse_cloud_runtime::updates::agent::SwapBoundary>> {
        if !zuse_cloud_runtime::updates::Activity::mailbox_quiescent(self) {
            let _ = self.core.chat_runtime.resume(parked);
            return None;
        }
        Some(Box::new(EngineBoundary {
            core: self.core.clone(),
            parked: Some(parked),
        }))
    }
}
/// The engine harness a CLI update names.
#[cfg(unix)]
fn harness(agent: &str) -> Option<zuse_protocol::HarnessId> {
    match agent {
        "codex" => Some(zuse_protocol::HarnessId::Codex),
        "claude" => Some(zuse_protocol::HarnessId::ClaudeCode),
        "grok" => Some(zuse_protocol::HarnessId::Grok),
        _ => None,
    }
}
#[cfg(unix)]
struct EngineBoundary {
    core: Arc<EngineCore>,
    parked: Option<zuse_engine::chat_runtime::ParkedExecution>,
}
#[cfg(unix)]
impl zuse_cloud_runtime::updates::agent::SwapBoundary for EngineBoundary {
    fn retire_idle_clis(&self, agents: &[String]) {
        let targets: Vec<_> = agents.iter().filter_map(|a| harness(a)).collect();
        self.core.chat_runtime.retire_idle_for_cli_update(&targets);
    }
}
#[cfg(unix)]
impl Drop for EngineBoundary {
    fn drop(&mut self) {
        if let Some(parked) = self.parked.take() {
            let _ = self.core.chat_runtime.resume(parked);
        }
    }
}
