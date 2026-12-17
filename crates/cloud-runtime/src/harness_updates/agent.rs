//! Background poller: fetch directives, verify, download at low priority,
//! install side by side, adopt each agent's bundle once no turn of that agent
//! is working, and attest.
use super::{ARTIFACT_INVALID, BundleFile, DOWNLOAD_FAILED, Harnesses, store, verify_bundle};
use crate::Authority;
use crate::updates::Activity;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, sync::watch};
use tokio_util::sync::CancellationToken;
use zuse_protocol::{cloud::CloudRuntimeBootstrap, cloud_harness_updates::HarnessDirective};

pub const POLL_INTERVAL: Duration = Duration::from_secs(10 * 60);
pub const ARTIFACT_UNAVAILABLE: &str = "harness_update_artifact_unavailable";
pub const MAX_COMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
/// How often a staged bundle checks for its boundary.
pub const BOUNDARY_CHECK: Duration = Duration::from_secs(2);

pub struct Updater {
    harnesses: Arc<Harnesses>,
    download: reqwest::Client,
    link: std::sync::Mutex<Option<(Authority, watch::Receiver<CloudRuntimeBootstrap>)>>,
}

impl Updater {
    pub fn new(harnesses: Arc<Harnesses>) -> anyhow::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            harnesses,
            link: Default::default(),
            // Presigned object URL: never send the runtime credential, never follow.
            download: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(15 * 60))
                // A transfer that stops sending fails soon and is offered
                // again, rather than holding the update loop.
                .read_timeout(Duration::from_millis(
                    zuse_protocol::cloud_runtime_updates::DOWNLOAD_STALL_MS,
                ))
                .build()?,
        }))
    }

    pub fn run(
        self: Arc<Self>,
        authority: Authority,
        boot: watch::Receiver<CloudRuntimeBootstrap>,
        activity: Arc<dyn Activity>,
        cancel: CancellationToken,
    ) -> impl std::future::Future<Output = ()> {
        *self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((authority.clone(), boot.clone()));
        authority.report_harness_binding(self.harnesses.poll());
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
        loop {
            let generation = authority.update_wake.generation();
            let before_work = checked != Some(generation);
            if before_work {
                self.harnesses.require_confirmation();
            }
            if cancel.is_cancelled() {
                return;
            }
            // Never poll with the credential a sleep left expired.
            if crate::updates::usable_credential(&boot, &cancel)
                .await
                .is_none()
            {
                return;
            }
            self.poll(&authority, &boot, &cancel, generation).await;
            // Adopt staged bundles at the first boundary before the next poll,
            // which comes soon when this check failed.
            let deadline =
                Instant::now() + crate::updates::agent::next_poll(authority.update_retry_after());
            let mut retry = crate::updates::retry::SwapRetry::default();
            while Instant::now() < deadline {
                if cancel.is_cancelled() || authority.update_wake.generation() != generation {
                    break;
                }
                // Per agent: only a working turn of the same agent holds its
                // bundle back. Another agent's turn, or a turn waiting for
                // the user's answer, does not.
                let free: Vec<String> = self
                    .harnesses
                    .staged_agents()
                    .into_iter()
                    .filter(|agent| !activity.agent_working(agent))
                    .collect();
                if retry.ready()
                    && !free.is_empty()
                    && activity.mailbox_quiescent()
                    && boot.borrow().runtime_credential_expires_at > crate::now_ms()
                {
                    let current = boot.borrow().clone();
                    if let Some(lease) = authority.begin_update_swap(&current, "harness").await {
                        if lease.expires_at - crate::now_ms() > 1000 {
                            if let Some(boundary) = activity.try_adopt(&free) {
                                match self.harnesses.adopt_staged_for(Some(&free)) {
                                    Ok(adopted) => boundary.retire_idle_clis(&adopted),
                                    Err(error) => {
                                        tracing::warn!(%error,"harness_update_adoption_failed")
                                    }
                                }
                                drop(boundary);
                                authority.report_harness_binding(self.harnesses.poll());
                            }
                        }
                        authority.end_update_swap(&current, &lease).await;
                        self.harnesses.collect_garbage();
                        self.attest(&authority, &boot).await;
                    }
                    if free
                        .iter()
                        .any(|agent| self.harnesses.staged_agents().contains(agent))
                    {
                        retry.rejected();
                    }
                }
                if checked != Some(generation) {
                    checked = Some(generation);
                }
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = authority.update_wake.changed(generation) => break,
                    _ = activity.idle_hint() => retry.idle_hint(),
                    _ = tokio::time::sleep(if retry.ready(){BOUNDARY_CHECK}else{retry.delay()}) => {}
                }
            }
        }
    }

    async fn poll(
        &self,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
        cancel: &CancellationToken,
        generation: u64,
    ) {
        self.attest(authority, boot).await;
        let poll = self.harnesses.poll();
        if poll.agents.is_empty() {
            return;
        }
        let current = boot.borrow().clone();
        let offer = match authority.harness_updates(&current, &poll).await {
            Ok(offer) => offer,
            // Older servers have no route; keep polling quietly.
            Err(error) => {
                tracing::warn!(%error, "harness_update_poll_failed");
                return;
            }
        };
        if let Err(error) = self.harnesses.confirm_staged(&offer) {
            tracing::warn!(%error, "harness_update_confirmation_failed");
        }
        for directive in offer.directives {
            if cancel.is_cancelled() || authority.update_wake.generation() != generation {
                return;
            }
            self.handle(cancel, directive, &authority.update_wake, generation)
                .await;
        }
        self.attest(authority, boot).await;
    }

    pub async fn adopt(
        &self,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
    ) {
        if let Err(error) = self.harnesses.adopt_staged() {
            tracing::warn!(%error, "harness_update_adoption_failed");
        }
        authority.report_harness_binding(self.harnesses.poll());
        self.attest(authority, boot).await;
    }

    async fn handle(
        &self,
        cancel: &CancellationToken,
        directive: HarnessDirective,
        wake: &crate::updates::wake::Wake,
        generation: u64,
    ) {
        let artifact = &directive.artifact;
        let bundle = &artifact.bundle;
        if self.harnesses.handled(&directive.update_id, &artifact.url) {
            return;
        }
        let config = self.harnesses.config();
        // Trust and compatibility before any byte is downloaded.
        if let Err(error) = verify_bundle(
            bundle,
            &artifact.signature,
            &config.verifying_key,
            &config.architecture,
        )
        .and_then(|()| self.harnesses.compatible(bundle))
        {
            let code = store::code_of(&error);
            let url = (code == ARTIFACT_INVALID).then_some(artifact.url.as_str());
            self.harnesses.fail(&directive.update_id, bundle, code, url);
            return;
        }
        let file = BundleFile {
            bundle: bundle.clone(),
            signature: artifact.signature.clone(),
            update_id: directive.update_id.clone(),
        };
        // Already installed (a rollback to the previous bundle): stage only.
        if self.harnesses.installed(&bundle.sha256) {
            let tree = self.incoming().ok();
            let staged = match tree {
                Some(tree) => self.harnesses.stage(&tree, file),
                None => Err(anyhow::anyhow!(super::INSTALL_FAILED)),
            };
            if let Err(error) = staged {
                self.harnesses
                    .fail(&directive.update_id, bundle, store::code_of(&error), None);
            }
            return;
        }
        if artifact.url_expires_at <= crate::now_ms() + 5_000 {
            // The next poll brings a fresh URL.
            return;
        }
        let result = tokio::select! {
            _ = cancel.cancelled() => return,
            result = self.download_until(&directive, wake.changed(generation)) => result,
        };
        if generation != wake.generation() {
            return;
        }
        match result {
            Ok(()) => {
                tracing::info!(agent = %bundle.agent, version = %bundle.version, "Harness bundle staged")
            }
            Err(code) => {
                let url = (code != DOWNLOAD_FAILED).then_some(artifact.url.as_str());
                if code == DOWNLOAD_FAILED {
                    // Transient (a stalled or dropped transfer): check again
                    // soon, and the server offers it again.
                    tracing::warn!(update = %directive.update_id, "harness_update_download_failed");
                    let link = self
                        .link
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone();
                    if let Some((authority, _)) = link {
                        authority.retry_update_check_soon().await;
                    }
                } else {
                    self.harnesses.fail(&directive.update_id, bundle, code, url);
                }
            }
        }
    }

    fn incoming(&self) -> anyhow::Result<PathBuf> {
        let root = self.harnesses.config().root.join("incoming");
        super::private_directory(&root)?;
        let dir = root.join(uuid::Uuid::new_v4().to_string());
        super::private_directory(&dir)?;
        Ok(dir)
    }

    async fn progress(
        &self,
        directive: &HarnessDirective,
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
                        component: directive.artifact.bundle.agent.clone(),
                        update_id: directive.update_id.clone(),
                        bytes_downloaded: bytes,
                        phase,
                    },
                )
                .await;
        }
    }

    /// Download, decompress, verify, extract and probe, then stage. Errors are codes.
    pub async fn download(&self, directive: &HarnessDirective) -> Result<(), &'static str> {
        self.download_until(directive, std::future::pending()).await
    }

    async fn download_until(
        &self,
        directive: &HarnessDirective,
        wake: impl std::future::Future<Output = ()>,
    ) -> Result<(), &'static str> {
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
        let dir = self.incoming().map_err(|_| DOWNLOAD_FAILED)?;
        let result = async {
            let compressed = dir.join("bundle.tar.zst");
            let transfer = async {
                let mut response = self
                    .download
                    .get(url)
                    .send()
                    .await
                    .map_err(|_| DOWNLOAD_FAILED)?;
                // A missing published object is a release failure, not a
                // transient transport outage. Attest it so two failures stop offers.
                if matches!(response.status().as_u16(), 404 | 410) {
                    return Err(ARTIFACT_UNAVAILABLE);
                }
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
                            directive,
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
            // A dedicated low-priority thread, so verification never competes
            // with a turn and never lowers a shared blocking-pool thread.
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let (harnesses, dir2) = (self.harnesses.clone(), dir.clone());
            let file = BundleFile {
                bundle: artifact.bundle.clone(),
                signature: artifact.signature.clone(),
                update_id: directive.update_id.clone(),
            };
            std::thread::Builder::new()
                .name("harness-update".into())
                .spawn(move || {
                    lower_priority();
                    let _ = sender.send(install(&harnesses, &dir2, &compressed, file));
                })
                .map_err(|_| DOWNLOAD_FAILED)?;
            receiver
                .await
                .map_err(|_| DOWNLOAD_FAILED)?
                .map_err(|error| store::code_of(&error))?;
            self.progress(
                directive,
                artifact.compressed_size_bytes,
                zuse_protocol::cloud_runtime_updates::ProgressPhase::Staged,
            )
            .await;
            Ok(())
        }
        .await;
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    /// POST each pending attestation once; keep undelivered ones for later.
    pub async fn attest(
        &self,
        authority: &Authority,
        boot: &watch::Receiver<CloudRuntimeBootstrap>,
    ) {
        for attestation in self.harnesses.pending_attestations() {
            let current = boot.borrow().clone();
            match authority
                .harness_update_attestation(&current, &attestation)
                .await
            {
                Ok(()) => self.harnesses.attested(&attestation),
                Err(error) if crate::supervisor::retryable(&error) => {
                    tracing::debug!(%error, "harness_update_attestation_deferred");
                    return;
                }
                Err(error) => {
                    // A definitive refusal (for example a stale update) is dropped.
                    tracing::warn!(%error, "harness_update_attestation_refused");
                    self.harnesses.attested(&attestation);
                }
            }
        }
    }
}

/// Blocking: zstd → sha256 → extract → probe → stage.
fn install(
    harnesses: &Harnesses,
    dir: &std::path::Path,
    compressed: &std::path::Path,
    file: BundleFile,
) -> anyhow::Result<()> {
    let tar = dir.join("bundle.tar");
    store::decompress(compressed, &tar, &file.bundle.sha256)?;
    let _ = std::fs::remove_file(compressed);
    let tree = dir.join("tree");
    super::private_directory(&tree)?;
    let executable = store::extract(&tar, &tree, &file.bundle)?;
    let _ = std::fs::remove_file(&tar);
    store::probe(&executable, &file.bundle.version)?;
    harnesses.stage(&tree, file)
}

fn lower_priority() {
    #[cfg(target_os = "linux")]
    unsafe {
        // Raising one's own nice value is always permitted; this thread only.
        libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 10);
    }
}
