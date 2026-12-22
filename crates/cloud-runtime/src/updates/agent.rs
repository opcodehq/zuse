//! Background poller: fetch the directive, verify, download at low priority,
//! stage, and attest outcomes once per update id.
use super::{
    ARTIFACT_INVALID, Config, DOWNLOAD_FAILED, Layout, State, UNAVAILABLE, stage, swap, verify,
};
use crate::Authority;
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, sync::watch};
use tokio_util::sync::CancellationToken;
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    cloud_runtime_updates::{Outcome, RuntimeAttestation, UpdateDirective, Urgency},
};

pub const POLL_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// The wait before the next check: the poll interval after an answer, or
/// the retry a failed check asked for.
pub(crate) fn next_poll(retry: Option<Duration>) -> Duration {
    retry.map_or(POLL_INTERVAL, |retry| retry.min(POLL_INTERVAL))
}
/// Without a completed turn, a Background download waits this long after wake.
pub const FIRST_TURN_GRACE: Duration = Duration::from_secs(120);
pub const MAX_COMPRESSED_BYTES: u64 = 256 * 1024 * 1024;
/// The longest a background download waits for the computer to stop
/// working. Past it the release downloads and stages anyway; only the swap
/// itself waits for a boundary.
pub const BACKGROUND_GATE_MAX: Duration = Duration::from_secs(30 * 60);
const GATE_CHECK: Duration = Duration::from_secs(2);

/// See [`Updater::background_gate`]. Returns whether it passed because the
/// computer stopped working (`true`) or at the `max` backstop (`false`).
pub(crate) async fn background_gate(
    activity: &dyn Activity,
    woke: &Mutex<Instant>,
    max: Duration,
    check: Duration,
) -> bool {
    let started = Instant::now();
    let mut saw_turn = false;
    loop {
        let since_wake = woke
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .elapsed();
        if activity.working() {
            saw_turn = true;
        } else if saw_turn || since_wake >= FIRST_TURN_GRACE {
            return true;
        }
        if started.elapsed() >= max {
            tracing::warn!(
                waited_s = started.elapsed().as_secs(),
                "Runtime update download no longer waits for the working turn"
            );
            return false;
        }
        tokio::time::sleep(check).await;
    }
}
/// How long a `now` or sleep swap waits for the root helper's result.
pub const ROOT_WAIT: Duration = Duration::from_secs(2);

/// What updates need to know about the engine. One definition of activity
/// (the engine's): a turn is *working* while it streams or runs tools. A turn
/// waiting for the user's answer is not working. Idle sleep, update
/// downloads and CLI installs wait only for work. The in-place runtime swap
/// also waits for live state a restart cannot bring back; a question waiting
/// for its answer is not such state: the swap carries it.
pub trait Activity: Send + Sync {
    /// A turn is working (streaming, running tools). Waiting on the user's
    /// answer is not working.
    fn working(&self) -> bool;
    /// A turn of `agent` is working. Another agent's turn does not count.
    fn agent_working(&self, _agent: &str) -> bool {
        self.working()
    }
    /// Live state an in-place runtime swap would lose: a working turn, or a
    /// turn waiting for an answer the swap cannot carry (a permission
    /// prompt, or a turn whose conversation cannot be resumed). A turn
    /// waiting only for the answer to a question does not count
    /// (2026-12-21: one held a staged update until the supervisor was
    /// restarted by hand). Only that swap checks it.
    fn swap_would_interrupt(&self) -> bool {
        self.working()
    }
    fn idle_hint(&self) -> futures::future::BoxFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
    /// No leased mailbox command lacks a delivered terminal ACK.
    fn mailbox_quiescent(&self) -> bool;
    /// The runtime may swap itself in place now.
    fn swappable(&self) -> bool {
        !self.swap_would_interrupt() && self.mailbox_quiescent()
    }
    /// Hold the runtime swap boundary: nothing in flight, execution closed.
    fn try_swap(&self) -> Option<Box<dyn SwapBoundary>> {
        self.swappable()
            .then(|| Box::new(IdleBoundary) as Box<dyn SwapBoundary>)
    }
    /// Hold the boundary for adopting new CLI bundles of `agents`: none of
    /// their turns is working. Other agents' turns and turns waiting for the
    /// user do not block it.
    fn try_adopt(&self, agents: &[String]) -> Option<Box<dyn SwapBoundary>> {
        (!agents.iter().any(|agent| self.agent_working(agent)) && self.mailbox_quiescent())
            .then(|| Box::new(IdleBoundary) as Box<dyn SwapBoundary>)
    }
}
pub trait SwapBoundary: Send {
    fn retire_idle_clis(&self, _agents: &[String]) {}
}
struct IdleBoundary;
impl SwapBoundary for IdleBoundary {}

/// Leased commands without an acknowledgment, or acknowledgments the server
/// has not received, block a swap. Unreadable means busy.
pub fn mailbox_quiescent(database: &Path) -> bool {
    let Ok(db) =
        rusqlite::Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return false;
    };
    let _ = db.busy_timeout(Duration::ZERO);
    let table: rusqlite::Result<i64> = db.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='zuse_cloud_command_receipts'",
        [],
        |row| row.get(0),
    );
    match table {
        Ok(0) => true,
        Ok(_) => db
            .query_row(
                "SELECT COUNT(*) FROM zuse_cloud_command_receipts WHERE acknowledgment IS NULL OR delivered=0",
                [],
                |row| row.get::<_, i64>(0),
            )
            .is_ok_and(|open| open == 0),
        Err(_) => false,
    }
}

/// A verified release staged and waiting for its boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub update_id: String,
    pub sha256: String,
    pub urgency: Urgency,
}

pub struct Updater {
    config: Config,
    /// SHA-256 of the image this process runs.
    running: String,
    capabilities: Vec<String>,
    ready: watch::Sender<Option<Ready>>,
    poll: tokio::sync::Notify,
    woke: Mutex<Instant>,
    /// A release was already staged when this process started (a cold start
    /// after a pause without memory). Cold boot no longer installs it on its
    /// own; the first offer that still names it promotes it to `now`.
    staged_at_start: AtomicBool,
    /// The authority link of the running poller, for the provisional
    /// `installed` report a swap sends before it restarts.
    link: Mutex<Option<(Authority, watch::Receiver<CloudRuntimeBootstrap>)>>,
    download: reqwest::Client,
}
impl Updater {
    pub fn new(config: Config, running: String, capabilities: Vec<String>) -> Result<Arc<Self>> {
        let staged_at_start = AtomicBool::new(stage::latest(&config).is_some());
        Ok(Arc::new(Self {
            staged_at_start,
            link: Mutex::new(None),
            config,
            running,
            capabilities,
            ready: watch::channel(None).0,
            poll: tokio::sync::Notify::new(),
            woke: Mutex::new(Instant::now()),
            // Presigned object URL: never send the runtime credential, never follow.
            download: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(10 * 60))
                // A transfer that stops sending fails soon and is offered
                // again, rather than holding the update loop.
                .read_timeout(Duration::from_millis(
                    zuse_protocol::cloud_runtime_updates::DOWNLOAD_STALL_MS,
                ))
                .build()?,
        }))
    }
    /// Production configuration for the serving process.
    pub fn detect(data: &Path) -> Result<Arc<Self>> {
        Self::new(
            Config::detect(data)?,
            swap::running_sha()?,
            crate::identity::bootstrap_capabilities(),
        )
    }
    pub fn config(&self) -> &Config {
        &self.config
    }
    pub fn poll_now(&self) {
        self.poll.notify_one();
    }
    /// Memory resume already triggered a fresh poll via the wake generation.
    /// Reset the grace clock for subsequent background downloads.
    pub fn woke(&self) {
        *self
            .woke
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Instant::now();
    }
    pub fn authority(&self) -> Option<(Authority, CloudRuntimeBootstrap)> {
        self.link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|(a, b)| (a.clone(), b.borrow().clone()))
    }
    pub fn ready(&self) -> Option<Ready> {
        self.ready.borrow().clone()
    }
    pub fn run(
        self: Arc<Self>,
        authority: Authority,
        boot: watch::Receiver<CloudRuntimeBootstrap>,
        activity: Arc<dyn Activity>,
        cancel: CancellationToken,
    ) -> impl std::future::Future<Output = ()> {
        self.poll_loop(authority, boot, activity, cancel)
    }

    async fn poll_loop(
        self: Arc<Self>,
        authority: Authority,
        boot: watch::Receiver<CloudRuntimeBootstrap>,
        activity: Arc<dyn Activity>,
        cancel: CancellationToken,
    ) {
        let mut checked = None;
        let nudges = zuse_rpc::cloud::runtime_update_poll_requests();
        *self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((authority.clone(), boot.clone()));
        loop {
            if cancel.is_cancelled() {
                return;
            }
            let generation = authority.update_wake.generation();
            let before_work = checked != Some(generation);
            if before_work {
                // Never act on a pre-sleep offer until it is reconfirmed.
                self.ready.send_replace(None);
            }
            // Never poll with the credential a sleep left expired.
            if super::usable_credential(&boot, &cancel).await.is_none() {
                return;
            }
            self.attest_pending(&authority, &boot).await;
            let current = boot.borrow().clone();
            match authority.runtime_update(&current).await {
                Ok(offer) => match offer.directive {
                    Some(directive) => {
                        self.handle(
                            &authority,
                            &boot,
                            activity.as_ref(),
                            &cancel,
                            directive,
                            generation,
                        )
                        .await
                    }
                    None => self.withdrawn(),
                },
                // Older servers have no route; keep polling quietly.
                Err(error) => tracing::warn!(%error, "runtime_update_poll_failed"),
            }
            if before_work {
                checked = Some(generation);
            }
            tokio::select! {
                _ = authority.update_wake.changed(generation) => {}
                _ = cancel.cancelled() => return,
                _ = self.poll.notified() => {}
                _ = nudges.notified() => {}
                // A failed check is tried again soon, not a poll interval later.
                _ = tokio::time::sleep(next_poll(authority.update_retry_after())) => {}
            }
        }
    }

    async fn handle(
        &self,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
        activity: &dyn Activity,
        cancel: &CancellationToken,
        directive: UpdateDirective,
        generation: u64,
    ) {
        let id = directive.update_id.clone();
        let release = directive.artifact.release.clone();
        let state = State::load(&self.config);
        if state.attested.contains(&id)
            || state.rejected.contains(&id)
            || state.rejected_urls.contains(&directive.artifact.url)
        {
            return;
        }
        if release.sha256 == self.running {
            // Already serving it (for example after a lost pending record).
            self.attest(
                authority,
                boot,
                &id,
                Outcome::Committed,
                None,
                None,
                &release.version,
            )
            .await;
            return;
        }
        if stage::read_pending(&self.config).is_some_and(|p| p.update_id == id) {
            return;
        }
        if self.config.layout == Layout::Unsupported {
            self.refuse(authority, boot, &directive, UNAVAILABLE).await;
            return;
        }
        if let Err(error) = verify::release(
            &release,
            &directive.artifact.signature,
            &self.config.verifying_key,
            &self.config.architecture,
        ) {
            let code = known_code(&error.to_string());
            self.refuse(authority, boot, &directive, code).await;
            return;
        }
        let mut ready = Ready {
            update_id: id.clone(),
            sha256: release.sha256.clone(),
            urgency: directive.urgency,
        };
        if stage::load(&self.config, &release.sha256).is_some_and(|s| s.file.update_id == id) {
            ready.urgency = self.confirmed_urgency(directive.urgency);
            if let Some(staged) = stage::load(&self.config, &release.sha256) {
                match self.prepare(staged).await {
                    Ok(()) if generation == authority.update_wake.generation() => {
                        self.ready.send_replace(Some(ready));
                    }
                    Err(code)
                        if code != UNAVAILABLE
                            && generation == authority.update_wake.generation() =>
                    {
                        self.refuse(authority, boot, &directive, code).await
                    }
                    _ => {}
                }
            }
            return;
        }
        // The server targets another release: the staged one is stale. Stop
        // offering it to the swap boundary now, or an idle moment during the
        // download installs it and the computer steps through a release the
        // server no longer offers, restarting twice (ZUSE-303).
        self.staged_at_start.store(false, Ordering::Relaxed);
        self.ready.send_if_modified(|ready| {
            let stale = ready.as_ref().is_some_and(|ready| ready.update_id != id);
            if stale {
                *ready = None;
            }
            stale
        });
        if directive.urgency == Urgency::Background {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = authority.update_wake.changed(generation) => return,
                _ = self.background_gate(activity) => {}
            }
        }
        if directive.artifact.url_expires_at <= crate::now_ms() + 5_000 {
            // Poll again for a fresh URL.
            self.poll_now();
            return;
        }
        let downloaded = tokio::select! {
            _ = cancel.cancelled() => return,
            result = self.download_until(&directive, authority.update_wake.changed(generation)) => result,
        };
        if generation != authority.update_wake.generation() {
            return;
        }
        match downloaded {
            Ok(staged) => {
                tracing::info!(update = %id, "Runtime update staged");
                match self.prepare(staged).await {
                    Ok(()) if generation == authority.update_wake.generation() => {
                        self.ready.send_replace(Some(ready));
                    }
                    Err(code)
                        if code != UNAVAILABLE
                            && generation == authority.update_wake.generation() =>
                    {
                        self.refuse(authority, boot, &directive, code).await
                    }
                    _ => {}
                }
            }
            Err(code) => self.refuse(authority, boot, &directive, code).await,
        }
    }

    /// The server offers nothing: forget a staged release (it may have been
    /// retired) so neither a later cold start nor a pause acts on it. A swap
    /// already in flight keeps its files until it is attested.
    pub fn withdrawn(&self) {
        self.ready.send_replace(None);
        self.staged_at_start.store(false, Ordering::Relaxed);
        if stage::read_pending(&self.config).is_none() {
            stage::discard_others(&self.config, None);
        }
    }

    /// Urgency for a staged release the server just confirmed. The first
    /// confirmation after a cold start installs it at once (the swap this
    /// start was meant for); later ones keep the server's urgency.
    pub fn confirmed_urgency(&self, offered: Urgency) -> Urgency {
        if self.staged_at_start.swap(false, Ordering::Relaxed) {
            Urgency::Now
        } else {
            offered
        }
    }

    /// Never during the first turn after wake: wait until a working turn
    /// finished, or the computer did no work for [`FIRST_TURN_GRACE`]. A turn
    /// waiting for the user's answer is not work. However busy the computer
    /// stays, the download starts after [`BACKGROUND_GATE_MAX`]: it runs at
    /// low priority and only stages, which never interrupts a turn.
    async fn background_gate(&self, activity: &dyn Activity) {
        background_gate(activity, &self.woke, BACKGROUND_GATE_MAX, GATE_CHECK).await;
    }

    async fn prepare(&self, staged: stage::Staged) -> Result<(), &'static str> {
        let (config, own) = (self.config.clone(), self.running.clone());
        let (send, receive) = tokio::sync::oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("runtime-prepare".into())
            .spawn(move || {
                lower_priority();
                let result = match &config.layout {
                    Layout::Owned { journal } => {
                        swap::prepare_owned(&config, journal, &staged, &own)
                            .map_err(|_| super::PROBE_FAILED)
                    }
                    Layout::Root { .. } => {
                        if !swap::root_command(
                            &config,
                            "capabilities",
                            &staged,
                            Duration::from_secs(2),
                        )
                        .unwrap_or(false)
                        {
                            Err(UNAVAILABLE)
                        } else {
                            match swap::root_command(
                                &config,
                                "prepare",
                                &staged,
                                Duration::from_secs(30),
                            ) {
                                Ok(true) => Ok(()),
                                Ok(false) => Err(super::PROBE_FAILED),
                                Err(_) => Err(UNAVAILABLE),
                            }
                        }
                    }
                    Layout::Unsupported => Err(UNAVAILABLE),
                };
                let _ = send.send(result);
            });
        receive.await.unwrap_or(Err(UNAVAILABLE))
    }

    async fn progress(
        &self,
        update_id: &str,
        bytes: u64,
        phase: zuse_protocol::cloud_runtime_updates::ProgressPhase,
    ) {
        let link = self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some((authority, boot)) = link {
            let current = boot.borrow().clone();
            authority
                .update_progress(
                    &current,
                    zuse_protocol::cloud_runtime_updates::UpdateProgress {
                        component: "runtime".into(),
                        update_id: update_id.into(),
                        bytes_downloaded: bytes,
                        phase,
                    },
                )
                .await;
        }
    }

    /// Download, decompress and verify into `staged/<sha256>`. Errors are codes.
    pub async fn download(
        &self,
        directive: &UpdateDirective,
    ) -> std::result::Result<stage::Staged, &'static str> {
        self.download_until(directive, std::future::pending()).await
    }

    async fn download_until(
        &self,
        directive: &UpdateDirective,
        wake: impl std::future::Future<Output = ()>,
    ) -> std::result::Result<stage::Staged, &'static str> {
        let artifact = &directive.artifact;
        let url = reqwest::Url::parse(&artifact.url).map_err(|_| ARTIFACT_INVALID)?;
        let loopback = url.host_str().is_some_and(|h| {
            h == "localhost"
                || h.parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
            || artifact.compressed_size_bytes == 0
            || artifact.compressed_size_bytes > MAX_COMPRESSED_BYTES
        {
            return Err(ARTIFACT_INVALID);
        }
        let dir = stage::incoming(&self.config).map_err(|_| DOWNLOAD_FAILED)?;
        let result = async {
            let compressed = dir.join("artifact.zst");
            // Interrupt only the network transfer. Once verification has begun,
            // join the worker before re-polling to avoid competing stage writers.
            let transfer = async {
                let mut response = self
                    .download
                    .get(url)
                    .send()
                    .await
                    .map_err(|_| DOWNLOAD_FAILED)?;
                if !response.status().is_success() {
                    return Err(DOWNLOAD_FAILED);
                }
                let mut file = tokio::fs::File::create(&compressed)
                    .await
                    .map_err(|_| DOWNLOAD_FAILED)?;
                let mut total = 0u64;
                let mut reported = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
                while let Some(chunk) = response.chunk().await.map_err(|_| DOWNLOAD_FAILED)? {
                    total += chunk.len() as u64;
                    if total > artifact.compressed_size_bytes {
                        return Err(ARTIFACT_INVALID);
                    }
                    file.write_all(&chunk).await.map_err(|_| DOWNLOAD_FAILED)?;
                    if reported.elapsed() >= Duration::from_secs(5) {
                        self.progress(
                            &directive.update_id,
                            total,
                            zuse_protocol::cloud_runtime_updates::ProgressPhase::Downloading,
                        )
                        .await;
                        reported = Instant::now();
                    }
                }
                file.sync_all().await.map_err(|_| DOWNLOAD_FAILED)?;
                drop(file);
                if total != artifact.compressed_size_bytes {
                    return Err(DOWNLOAD_FAILED);
                }
                Ok(())
            };
            tokio::select! {
                _ = wake => return Err(DOWNLOAD_FAILED),
                result = transfer => result?,
            }
            // A dedicated low-priority thread: a reused blocking-pool thread
            // would keep the lowered priority for unrelated work.
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let (config, release, dir2) =
                (self.config.clone(), artifact.release.clone(), dir.clone());
            let file = stage::ReleaseFile {
                release: artifact.release.clone(),
                signature: artifact.signature.clone(),
                update_id: directive.update_id.clone(),
            };
            std::thread::Builder::new()
                .name("runtime-update".into())
                .spawn(move || {
                    lower_priority();
                    let staged = stage::decompress(&compressed, &dir2, &release).and_then(|b| {
                        let _ = std::fs::remove_file(&compressed);
                        stage::stage(&config, file, &b)
                    });
                    let _ = sender.send(staged);
                })
                .map_err(|_| DOWNLOAD_FAILED)?;
            match receiver.await.map_err(|_| DOWNLOAD_FAILED)? {
                Ok(staged) => {
                    self.progress(
                        &directive.update_id,
                        artifact.compressed_size_bytes,
                        zuse_protocol::cloud_runtime_updates::ProgressPhase::Staged,
                    )
                    .await;
                    Ok(staged)
                }
                Err(error) if error.to_string() == ARTIFACT_INVALID => Err(ARTIFACT_INVALID),
                Err(_) => Err(DOWNLOAD_FAILED),
            }
        }
        .await;
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    /// Resolves once a release is staged and the runtime may swap in place.
    pub async fn now_ready(&self, activity: &dyn Activity) -> Ready {
        let mut changes = self.ready.subscribe();
        loop {
            let ready = changes.borrow_and_update().clone();
            if let Some(ready) = ready {
                if activity.swappable() {
                    return ready;
                }
            }
            tokio::select! {
                _ = changes.changed() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    /// Install the ready release. The caller proved quiescence and closed
    /// execution admission. Returns the binary to exec.
    pub async fn install(
        &self,
        cancel: &CancellationToken,
        order: Option<zuse_protocol::computer_control::CommandFrame>,
    ) -> Option<PathBuf> {
        let ready = self.ready()?;
        let Some(staged) = stage::load(&self.config, &ready.sha256) else {
            self.ready.send_replace(None);
            self.poll_now();
            return None;
        };
        let (config, running, token) = (self.config.clone(), self.running.clone(), cancel.clone());
        let installed = tokio::task::spawn_blocking(move || {
            if let Some(order) = order {
                super::order::hand_over(
                    &config.data,
                    &order,
                    &staged.file.update_id,
                    &staged.file.release.sha256,
                    &running,
                );
            }
            swap::install(&config, &staged, &running, ROOT_WAIT, &|| {
                token.is_cancelled()
            })
        })
        .await;
        self.ready.send_replace(None);
        match installed {
            Ok(Ok(Some(binary))) => {
                self.announce_installed(&ready).await;
                Some(binary)
            }
            Ok(Ok(None)) => {
                // Attest whatever the helper or journal decided.
                self.poll_now();
                None
            }
            Ok(Err(error)) => {
                tracing::warn!(%error, "runtime_update_install_failed");
                self.poll_now();
                None
            }
            Err(_) => None,
        }
    }

    pub async fn exec_failed(&self) {
        let Some(pending) = stage::read_pending(&self.config) else {
            return;
        };
        let Some(staged) = stage::load(&self.config, &pending.sha256) else {
            return;
        };
        let config = self.config.clone();
        let _ = tokio::task::spawn_blocking(move || swap::rollback_exec(&config, &staged)).await;
        self.poll_now();
    }

    /// Tell the server the new binary is on disk before restarting into it,
    /// so a computer stopped before the new runtime commits still resumes
    /// against the file it has. One bounded attempt; never blocks the swap,
    /// and older servers that reject the outcome change nothing.
    async fn announce_installed(&self, ready: &Ready) {
        let link = self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some((authority, boot)) = link else {
            return;
        };
        let attestation = RuntimeAttestation {
            update_id: Some(ready.update_id.clone()),
            outcome: Outcome::Installed,
            sha256: ready.sha256.clone(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: self.capabilities.clone(),
            previous_sha256: Some(self.running.clone()),
            error_code: None,
        };
        let current = boot.borrow().clone();
        match tokio::time::timeout(
            Duration::from_millis(750),
            authority.runtime_update_attestation(&current, &attestation),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::info!(%error, "runtime_update_installed_report_failed"),
            Err(_) => tracing::info!("runtime_update_installed_report_timed_out"),
        }
    }

    /// Attest the outcome of a swap this runtime (or its predecessor) requested.
    async fn attest_pending(
        &self,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
    ) {
        let Some(pending) = stage::read_pending(&self.config) else {
            return;
        };
        let Some((outcome, code)) =
            swap::attestation_outcome(&self.config, &pending, &self.running)
        else {
            return;
        };
        let (previous, version) = if outcome == Outcome::Committed {
            (
                Some(pending.previous_sha256.clone()),
                pending.version.clone(),
            )
        } else {
            (None, env!("CARGO_PKG_VERSION").to_owned())
        };
        if self
            .attest(
                authority,
                boot,
                &pending.update_id,
                outcome,
                code,
                previous,
                &version,
            )
            .await
        {
            stage::clear_pending(&self.config);
            if outcome == Outcome::Committed {
                stage::discard_others(&self.config, None);
            } else {
                let mut state = State::load(&self.config);
                State::push(&mut state.rejected, &pending.update_id);
                let _ = state.save(&self.config);
                stage::discard(&self.config, &pending.sha256);
            }
        }
    }

    async fn refuse(
        &self,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
        directive: &UpdateDirective,
        code: &'static str,
    ) {
        tracing::warn!(update = %directive.update_id, code, "runtime_update_refused");
        let mut state = State::load(&self.config);
        State::push(&mut state.rejected, &directive.update_id);
        if code != DOWNLOAD_FAILED {
            // Never retry the same URL after a digest or signature failure.
            State::push(&mut state.rejected_urls, &directive.artifact.url);
        }
        let _ = state.save(&self.config);
        self.attest(
            authority,
            boot,
            &directive.update_id,
            Outcome::Failed,
            Some(code.into()),
            None,
            env!("CARGO_PKG_VERSION"),
        )
        .await;
    }

    /// POST once per update id; `true` once delivered (or already delivered).
    #[allow(clippy::too_many_arguments)]
    async fn attest(
        &self,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
        update_id: &str,
        outcome: Outcome,
        error_code: Option<String>,
        previous_sha256: Option<String>,
        version: &str,
    ) -> bool {
        if State::load(&self.config)
            .attested
            .iter()
            .any(|id| id == update_id)
        {
            return true;
        }
        let attestation = RuntimeAttestation {
            update_id: Some(update_id.into()),
            outcome,
            sha256: self.running.clone(),
            version: version.into(),
            capabilities: self.capabilities.clone(),
            previous_sha256,
            error_code,
        };
        for attempt in 0..3 {
            let current = boot.borrow().clone();
            match authority
                .runtime_update_attestation(&current, &attestation)
                .await
            {
                Ok(()) => {
                    let mut state = State::load(&self.config);
                    State::push(&mut state.attested, update_id);
                    let _ = state.save(&self.config);
                    return true;
                }
                Err(error) if crate::supervisor::retryable(&error) && attempt < 2 => {
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                }
                Err(error) => {
                    tracing::warn!(%error, "runtime_update_attestation_failed");
                    return false;
                }
            }
        }
        false
    }
}

fn known_code(message: &str) -> &'static str {
    match message {
        super::STORAGE_INCOMPATIBLE => super::STORAGE_INCOMPATIBLE,
        _ => ARTIFACT_INVALID,
    }
}

fn lower_priority() {
    #[cfg(target_os = "linux")]
    unsafe {
        // Raising one's own nice value is always permitted; this thread only.
        libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 10);
    }
}
