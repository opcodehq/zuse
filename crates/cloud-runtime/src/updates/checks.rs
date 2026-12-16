//! Shared background status. Every cached result expires, including timeouts.
use crate::Authority;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Mutex as AsyncMutex;
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    cloud_harness_updates::HarnessPoll,
    cloud_runtime_updates::{
        CHECK_CLIENT_TIMEOUT_MS, CHECK_RETRY_FIRST_MS, ComputerUpdates, PROGRESS_CLIENT_TIMEOUT_MS,
        SWAP_CLIENT_TIMEOUT_MS, UpdatePoll, UpdateProgress,
    },
};

/// How long a successful check is reused before asking again.
const ANSWER_TTL: Duration = Duration::from_secs(600);
/// The wait before trying a check again after `failures` failed in a row:
/// 30 s, doubling, never longer than a successful answer is reused.
pub(crate) fn retry_after(failures: u32) -> Duration {
    let first = Duration::from_millis(CHECK_RETRY_FIRST_MS);
    first
        .saturating_mul(1u32 << failures.saturating_sub(1).min(8))
        .min(ANSWER_TTL)
}

#[derive(Default)]
pub(crate) struct Checks {
    enabled: AtomicBool,
    harness: Mutex<Option<HarnessPoll>>,
    cached: AsyncMutex<Option<Cached>>,
    /// Checks failed in a row since the last answer.
    failures: std::sync::atomic::AtomicU32,
}
struct Cached {
    generation: u64,
    at: Instant,
    result: Result<ComputerUpdates, String>,
    /// How long `result` stands: a failure only until its retry is due.
    ttl: Duration,
}
impl Authority {
    pub fn enable_combined_updates(&self, harness: Option<HarnessPoll>) {
        *self
            .update_checks
            .harness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = harness;
        self.update_checks.enabled.store(true, Ordering::Release);
    }
    pub(crate) fn report_harness_binding(&self, harness: HarnessPoll) {
        *self
            .update_checks
            .harness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(harness);
    }
    pub(crate) fn combined_updates_enabled(&self) -> bool {
        self.update_checks.enabled.load(Ordering::Acquire)
    }
    pub async fn computer_updates(
        &self,
        boot: &CloudRuntimeBootstrap,
    ) -> anyhow::Result<ComputerUpdates> {
        let generation = self.update_wake.generation();
        let mut cached = self.update_checks.cached.lock().await;
        if let Some(c) = cached.as_ref().filter(|c| {
            c.generation == generation
                && c.at.elapsed() < c.ttl
                && c.result.as_ref().map_or(true, |offers| {
                    let fresh = crate::now_ms() + 5000;
                    offers
                        .runtime
                        .directive
                        .as_ref()
                        .is_none_or(|d| d.artifact.url_expires_at > fresh)
                        && offers
                            .harness
                            .directives
                            .iter()
                            .all(|d| d.artifact.url_expires_at > fresh)
                })
        }) {
            return c.result.clone().map_err(anyhow::Error::msg);
        }
        let harness = self
            .update_checks
            .harness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let body = serde_json::to_value(UpdatePoll {
            harness,
            launcher_verified: Some(super::launcher::verified_at_boot()),
        })?;
        let request = self.post(
            &boot.workspace_id,
            &["runtime", "updates"],
            &boot.runtime_credential,
            &body,
        );
        // The server answers within its own budget; this adds the network.
        let wait = Duration::from_millis(CHECK_CLIENT_TIMEOUT_MS);
        let result = match tokio::time::timeout(wait, request).await {
            Ok(Ok(value)) => {
                serde_json::from_value(value).map_err(|_| "computer_updates_invalid".to_owned())
            }
            Err(_) => Err("computer_updates_timed_out".to_owned()),
            _ => Err("computer_updates_unavailable".to_owned()),
        };
        let ttl = if result.is_ok() {
            self.update_checks.failures.store(0, Ordering::Release);
            ANSWER_TTL
        } else {
            retry_after(
                self.update_checks
                    .failures
                    .fetch_add(1, Ordering::AcqRel)
                    .saturating_add(1),
            )
        };
        *cached = Some(Cached {
            generation,
            at: Instant::now(),
            result: result.clone(),
            ttl,
        });
        result.map_err(anyhow::Error::msg)
    }
    /// Acting on the last answer failed for a transient reason (a download
    /// stalled): forget the answer and check again after the first retry
    /// delay, instead of a whole poll interval later.
    pub(crate) async fn retry_update_check_soon(&self) {
        *self.update_checks.cached.lock().await = None;
        self.update_checks.failures.fetch_max(1, Ordering::AcqRel);
    }
    /// When the last check failed, how soon to check again; `None` after an
    /// answer (the regular poll interval applies).
    pub(crate) fn update_retry_after(&self) -> Option<Duration> {
        match self.update_checks.failures.load(Ordering::Acquire) {
            0 => None,
            failures => Some(retry_after(failures)),
        }
    }
    pub async fn begin_update_swap(
        &self,
        boot: &CloudRuntimeBootstrap,
        component: &str,
    ) -> Option<zuse_protocol::cloud_runtime_updates::SwapLease> {
        // Old servers cannot grant a safe fence: keep serving without a swap.
        let body = serde_json::json!({"component":component});
        let value = tokio::time::timeout(
            Duration::from_millis(SWAP_CLIENT_TIMEOUT_MS),
            self.post(
                &boot.workspace_id,
                &["runtime", "updates", "swap"],
                &boot.runtime_credential,
                &body,
            ),
        )
        .await
        .ok()?
        .ok()?;
        serde_json::from_value(value).ok().flatten()
    }
    pub async fn end_update_swap(
        &self,
        boot: &CloudRuntimeBootstrap,
        lease: &zuse_protocol::cloud_runtime_updates::SwapLease,
    ) {
        let body = serde_json::json!({"release":lease.token});
        let _ = tokio::time::timeout(
            Duration::from_millis(SWAP_CLIENT_TIMEOUT_MS),
            self.post(
                &boot.workspace_id,
                &["runtime", "updates", "swap"],
                &boot.runtime_credential,
                &body,
            ),
        )
        .await;
    }
    pub(crate) async fn update_progress(
        &self,
        boot: &CloudRuntimeBootstrap,
        progress: UpdateProgress,
    ) {
        // Progress is advisory and only runs on a downloader task. A slow
        // control plane must not block download or adoption indefinitely.
        let _ = tokio::time::timeout(
            Duration::from_millis(PROGRESS_CLIENT_TIMEOUT_MS),
            self.post(
                &boot.workspace_id,
                &["runtime", "updates", "progress"],
                &boot.runtime_credential,
                &serde_json::json!([progress]),
            ),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::post};
    use std::sync::{Arc, atomic::AtomicUsize};
    fn boot() -> CloudRuntimeBootstrap {
        serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"chat","initialSessionId":"session","runtimeCredential":"test","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+600_000,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap()
    }
    #[tokio::test]
    async fn both_background_pollers_share_one_call_on_each_wake() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app=Router::new().route("/v1/cloud/workspaces/workspace/runtime/updates",post(move|| {let seen=seen.clone();async move {
            seen.fetch_add(1,Ordering::SeqCst);
            Json(serde_json::json!({"runtime":{"directive":null},"harness":{"directives":[]}}))
        }}));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let authority = Authority::new(&origin).unwrap();
        let boot = boot();
        let poll = HarnessPoll {
            architecture: "x86_64".into(),
            agents: vec![],
        };
        authority.enable_combined_updates(Some(poll.clone()));
        for wake in 1..=2 {
            let (runtime, harness) = tokio::join!(
                authority.runtime_update(&boot),
                authority.harness_updates(&boot, &poll)
            );
            assert!(runtime.unwrap().directive.is_none());
            assert!(harness.unwrap().directives.is_empty());
            assert_eq!(calls.load(Ordering::SeqCst), wake);
            authority.update_wake.wake();
        }
        server.abort();
    }
    #[test]
    fn a_failed_check_is_retried_soon_then_less_often() {
        assert_eq!(retry_after(1), Duration::from_secs(30));
        assert_eq!(retry_after(2), Duration::from_secs(60));
        assert_eq!(retry_after(4), Duration::from_secs(240));
        assert_eq!(retry_after(6), ANSWER_TTL);
        assert_eq!(retry_after(u32::MAX), ANSWER_TTL);
        // The computer waits for the server's whole budget plus the network,
        // and a swap fence always arrives with half its lease left.
        assert!(
            CHECK_CLIENT_TIMEOUT_MS > zuse_protocol::cloud_runtime_updates::CHECK_SERVER_BUDGET_MS
        );
        assert!(
            SWAP_CLIENT_TIMEOUT_MS as i64 * 2
                <= zuse_protocol::cloud_runtime_updates::SWAP_LEASE_MS
        );
    }
    /// A check that failed used to stand for 10 minutes: a computer whose
    /// first check timed out (the server busy at boot) got no update for
    /// that long, and the offer the server had recorded sat "in flight".
    #[tokio::test]
    async fn a_failed_check_is_asked_again_once_its_retry_is_due() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app=Router::new().route("/v1/cloud/workspaces/workspace/runtime/updates",post(move||{let seen=seen.clone();async move {
            if seen.fetch_add(1,Ordering::SeqCst)==0 {
                return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
            }
            Ok(Json(serde_json::json!({"runtime":{"directive":null},"harness":{"directives":[]}})))
        }}));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let authority = Authority::new(&origin).unwrap();
        authority.enable_combined_updates(None);
        let boot = boot();
        assert!(authority.runtime_update(&boot).await.is_err());
        assert_eq!(
            authority.update_retry_after(),
            Some(Duration::from_secs(30))
        );
        // Within the retry delay the failure stands.
        assert!(authority.runtime_update(&boot).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        authority
            .update_checks
            .cached
            .lock()
            .await
            .as_mut()
            .unwrap()
            .at = Instant::now() - Duration::from_secs(31);
        assert!(authority.runtime_update(&boot).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            authority.update_retry_after(),
            None,
            "an answer resets the retry"
        );
        // A stalled download asks again soon, past the cached answer.
        authority.retry_update_check_soon().await;
        assert_eq!(
            authority.update_retry_after(),
            Some(Duration::from_secs(30))
        );
        assert!(authority.runtime_update(&boot).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        server.abort();
    }
    #[tokio::test]
    async fn a_timed_out_check_is_remembered_until_wake() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let reply = Arc::new(AtomicBool::new(false));
        let can_reply = reply.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app=Router::new().route("/v1/cloud/workspaces/workspace/runtime/updates",post(move|| {let seen=seen.clone();let reply=can_reply.clone();async move {
            seen.fetch_add(1,Ordering::SeqCst);
            if !reply.load(Ordering::SeqCst) {std::future::pending::<()>().await;}
            Json(serde_json::json!({"runtime":{"directive":null},"harness":{"directives":[]}}))
        }}));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let authority = Authority::new(&origin).unwrap();
        let boot = boot();
        authority.enable_combined_updates(None);
        assert!(authority.runtime_update(&boot).await.is_err());
        reply.store(true, Ordering::SeqCst);
        assert!(authority.runtime_update(&boot).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        authority.update_wake.wake();
        assert!(authority.runtime_update(&boot).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        server.abort();
    }
    #[tokio::test]
    async fn expiring_artifact_urls_refresh_without_a_busy_retry_loop() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app=Router::new().route("/v1/cloud/workspaces/workspace/runtime/updates",post(move||{let seen=seen.clone();async move {
            let number=seen.fetch_add(1,Ordering::SeqCst);
            Json(serde_json::json!({"runtime":{"directive":{"updateId":"attempt","urgency":"background","artifact":{"release":{"sha256":"a".repeat(64),"version":"1.0.0","architecture":"x86_64","storageFormats":["zuse-rust-engine-v1"]},"signature":"synthetic","url":"https://artifact.invalid/runtime","compressedSizeBytes":1,"urlExpiresAt":crate::now_ms()+if number==0 {1000} else {600000}}}},"harness":{"directives":[]}}))
        }}));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let authority = Authority::new(&origin).unwrap();
        authority.enable_combined_updates(None);
        let boot = boot();
        assert!(
            authority
                .runtime_update(&boot)
                .await
                .unwrap()
                .directive
                .is_some()
        );
        assert!(
            authority
                .runtime_update(&boot)
                .await
                .unwrap()
                .directive
                .is_some()
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "an expired URL cannot trap the background poller in its cached offer"
        );
        authority.runtime_update(&boot).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        server.abort();
    }
    #[tokio::test]
    async fn review_awake_computer_retries_after_cached_timeout_expires() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener,Router::new().route("/v1/cloud/workspaces/workspace/runtime/updates",post(move||{let seen=seen.clone();async move{seen.fetch_add(1,Ordering::SeqCst);Json(serde_json::json!({"runtime":{"directive":null},"harness":{"directives":[]}}))}}))).await.unwrap()
        });
        let authority = Authority::new(&origin).unwrap();
        authority.enable_combined_updates(None);
        *authority.update_checks.cached.lock().await = Some(Cached {
            generation: authority.update_wake.generation(),
            at: Instant::now(),
            result: Err("computer_updates_timed_out".into()),
            ttl: ANSWER_TTL,
        });
        assert!(authority.runtime_update(&boot()).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        authority
            .update_checks
            .cached
            .lock()
            .await
            .as_mut()
            .unwrap()
            .at = Instant::now() - Duration::from_secs(601);
        assert!(authority.runtime_update(&boot()).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            authority.update_wake.generation(),
            0,
            "no memory resume required"
        );
        server.abort();
    }
}
