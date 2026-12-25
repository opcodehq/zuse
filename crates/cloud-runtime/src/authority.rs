//! Runtime-only HTTP grants. Redirects and error bodies never expose credentials.
use crate::{Identity, IdentityBinding, now_ms};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::Duration;
use zuse_protocol::{
    cloud::{CloudRuntimeBootstrap, CloudRuntimeBootstrapAck},
    cloud_gateway::{RUST_PROTOCOL, RUST_RPC},
};
#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub retryable: bool,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)
    }
}
impl std::error::Error for Failure {}
/// Server error codes keep their names from before Zappers were renamed
/// Interns: servers of every version send these.
pub(crate) const DRIVE_REJECTIONS: &[&str] = &[
    "zapper_folder_already_exists",
    "zapper_file_not_found",
    "zapper_file_version_conflict",
    "zapper_file_identity_conflict",
    "zapper_folder_version_conflict",
    "zapper_file_parent_not_folder",
    "drive_name_taken",
    "drive_tree_too_deep",
    "drive_upload_expired",
    "drive_upload_changed",
];
/// Why the server refused an orchestration call (a thread start, message,
/// stop or read). These are refusals of the request, never of this runtime's
/// credential: reporting them as `runtime_authority_fenced` hid a wrong
/// source conversation behind a credential fence.
pub(crate) const ORCHESTRATION_REJECTIONS: &[&str] = &[
    "cloud_orchestration_access_escalation",
    "cloud_orchestration_action_not_supported",
    "cloud_orchestration_archive_target_invalid",
    "cloud_orchestration_config_invalid",
    "cloud_orchestration_create_invalid",
    "cloud_orchestration_create_source_required",
    "cloud_orchestration_cursor_invalid",
    "cloud_orchestration_explicit_resume_unsupported",
    "cloud_orchestration_invalid",
    "cloud_orchestration_plan_mode",
    "cloud_orchestration_plan_read_only",
    "cloud_orchestration_selection_required",
    "cloud_orchestration_self_message",
    "cloud_orchestration_source_actor_unavailable",
    "cloud_orchestration_source_changed",
    "cloud_orchestration_source_config_missing",
    "cloud_orchestration_source_invalid",
    "cloud_orchestration_source_policy_invalid",
    "cloud_orchestration_target_config_missing",
    "cloud_orchestration_transcript_invalid",
    "zapper_thread_coordinator_unknown",
    "zapper_thread_invalid",
];
/// HTTPS, or plain HTTP to this machine, without embedded credentials.
pub(crate) fn secure_endpoint(url: &reqwest::Url) -> bool {
    let loopback = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    (url.scheme() == "https" || (url.scheme() == "http" && loopback))
        && url.username().is_empty()
        && url.password().is_none()
}
/// Runtime API calls that stop once the runtime identity they started with is
/// replaced, closed or expired; renewed credentials are picked up per call.
#[cfg(feature = "engine")]
#[derive(Clone)]
pub(crate) struct Pinned {
    authority: Authority,
    credentials: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    identity: (String, String, i64),
}
#[cfg(feature = "engine")]
impl Pinned {
    pub(crate) fn new(
        authority: Authority,
        credentials: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    ) -> Self {
        let boot = credentials.borrow().clone();
        Self {
            authority,
            credentials,
            identity: (
                boot.workspace_id,
                boot.zuse_account_id,
                boot.runtime_generation,
            ),
        }
    }
    pub(crate) fn workspace_id(&self) -> &str {
        &self.identity.0
    }
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.authority.client
    }
    pub(crate) fn current(&self) -> Option<CloudRuntimeBootstrap> {
        let boot = self.credentials.borrow().clone();
        (self.credentials.has_changed().is_ok()
            && (
                &boot.workspace_id,
                &boot.zuse_account_id,
                boot.runtime_generation,
            ) == (&self.identity.0, &self.identity.1, self.identity.2)
            && boot.runtime_credential_expires_at > now_ms())
        .then_some(boot)
    }
    /// POST with a body, GET without.
    pub(crate) async fn call(&self, suffix: &[&str], body: Option<&Value>) -> Result<Value> {
        let boot = self.current().ok_or_else(|| {
            anyhow::anyhow!("Cloud runtime identity expired; reconnect the computer")
        })?;
        let method = match body {
            Some(_) => reqwest::Method::POST,
            None => reqwest::Method::GET,
        };
        self.authority
            .send(
                method,
                &boot.workspace_id,
                suffix,
                &boot.runtime_credential,
                body,
            )
            .await
    }
}
#[derive(Clone)]
pub struct Authority {
    #[cfg(unix)]
    pub(crate) update_wake: crate::updates::wake::Wake,
    #[cfg(unix)]
    pub(crate) update_checks: std::sync::Arc<crate::updates::checks::Checks>,
    client: reqwest::Client,
    origin: reqwest::Url,
    /// Attachment parts fetched at once, across every file being fetched.
    parts: std::sync::Arc<tokio::sync::Semaphore>,
    /// Held while a renewal is on its way, so a request refused meanwhile
    /// waits for the new credential.
    renewed: std::sync::Arc<tokio::sync::Mutex<Option<Renewed>>>,
}
/// This process's latest renewal. Another process of the same computer never
/// learns the new credential here, so it stays refused.
struct Renewed {
    previous: zeroize::Zeroizing<String>,
    current: zeroize::Zeroizing<String>,
}
/// Object storage takes ~0.5 s to answer any read, so a file arrives as fast
/// as its parts overlap that wait: 32 fetches eight screenshots in one round
/// and a 20 MB file in two.
const PARTS_IN_FLIGHT: usize = 32;
impl Authority {
    #[cfg(feature = "engine")]
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.client
    }
    /// The same server through connections of its own. A pooled connection
    /// is driven by the runtime that opened it, so a client used from a
    /// separate runtime must not share this one's pool.
    pub(crate) fn own_connections(&self) -> Result<Self> {
        let mut own = Self::new(self.origin.as_str())?;
        own.renewed = self.renewed.clone();
        #[cfg(unix)]
        {
            own.update_wake = self.update_wake.clone();
            own.update_checks = self.update_checks.clone();
        }
        Ok(own)
    }
    pub fn new(origin: &str) -> Result<Self> {
        let parsed = reqwest::Url::parse(origin)?;
        ensure!(
            secure_endpoint(&parsed)
                && parsed.path() == "/"
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            "runtime_api_origin_invalid"
        );
        Ok(Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()?,
            #[cfg(unix)]
            update_wake: Default::default(),
            #[cfg(unix)]
            update_checks: Default::default(),
            origin: parsed,
            parts: std::sync::Arc::new(tokio::sync::Semaphore::new(PARTS_IN_FLIGHT)),
            renewed: Default::default(),
        })
    }
    /// Sends a request under the runtime credential. The server refuses the
    /// previous credential the moment it renews, also for a request already
    /// on its way: that one is repeated once with the credential this process
    /// renewed it to. Every other refusal is returned as it is.
    pub(crate) async fn send_as_runtime(
        &self,
        request: reqwest::RequestBuilder,
        credential: &str,
    ) -> reqwest::Result<reqwest::Response> {
        let again = request.try_clone();
        let response = request.bearer_auth(credential).send().await?;
        if response.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        let current = self
            .renewed
            .lock()
            .await
            .as_ref()
            .filter(|renewed| renewed.previous.as_str() == credential)
            .map(|renewed| renewed.current.clone());
        match (again, current) {
            (Some(request), Some(current)) => request.bearer_auth(current.as_str()).send().await,
            _ => Ok(response),
        }
    }
    pub async fn plugin_tools(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        request: &zuse_protocol::plugins::PluginToolRequest,
    ) -> Result<Value> {
        ensure!(
            bootstrap.runtime_credential_expires_at > now_ms(),
            "runtime_plugin_credential_expired"
        );
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("runtime_api_origin_invalid"))?
            .extend(["v1", "plugins", "runtime", &bootstrap.workspace_id, "tools"]);
        let request = self
            .client
            .post(url)
            .timeout(Duration::from_secs(60))
            .json(request);
        let mut response = self
            .send_as_runtime(request, &bootstrap.runtime_credential)
            .await
            .map_err(|_| plugins_busy("runtime_plugins_unavailable"))?;
        let status = response.status();
        let mut body = Vec::new();
        while let Some(part) = response
            .chunk()
            .await
            .map_err(|_| plugins_busy("runtime_plugins_unavailable"))?
        {
            ensure!(
                body.len() + part.len() <= 8 * 1024 * 1024,
                "runtime_plugins_response_too_large"
            );
            body.extend_from_slice(&part);
        }
        if !status.is_success() {
            let failure = Failure {
                code: plugin_failure_code(&body),
                retryable: status.is_server_error() || status.as_u16() == 429,
            };
            // Our plugin service was busy or briefly down; the connection is
            // fine, so the agent is told to retry, not to reconnect it.
            if zuse_protocol::plugins::plugin_failure_is_transient(failure.code) {
                let message = format!(
                    "{} ({})",
                    zuse_protocol::plugins::PLUGINS_BUSY_MESSAGE,
                    failure.code
                );
                return Err(anyhow::Error::new(failure).context(message));
            }
            return Err(failure.into());
        }
        serde_json::from_slice(&body)
            .map_err(|_| anyhow::anyhow!("runtime_plugins_invalid_response"))
    }
    pub async fn asset(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        expected: &zuse_protocol::cloud_assets::Asset,
    ) -> Result<(zuse_protocol::cloud_assets::Asset, Vec<u8>)> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        use sha2::{Digest, Sha256};
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("runtime_api_origin_invalid"))?
            .extend([
                "v1",
                "cloud",
                "workspaces",
                &bootstrap.workspace_id,
                "runtime",
                "attachments",
                &expected.asset_id,
            ]);
        // Directly uploaded files come back as signed links: their bytes come
        // from object storage, never through the API.
        url.query_pairs_mut()
            .append_pair(zuse_protocol::cloud_assets::LINKS_QUERY, "1");
        let mut response = self
            .send_as_runtime(self.client.get(url), &bootstrap.runtime_credential)
            .await
            .map_err(|_| anyhow::anyhow!("runtime_asset_unavailable"))?;
        ensure!(response.status().is_success(), "runtime_asset_unavailable");
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("runtime_asset_unavailable"))?
        {
            ensure!(
                body.len() + chunk.len() <= 32 * 1024 * 1024,
                "runtime_asset_response_too_large"
            );
            body.extend_from_slice(&chunk);
        }
        let download: zuse_protocol::cloud_assets::Download =
            serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("runtime_asset_invalid"))?;
        let mut identity = expected.clone();
        // Original launch envelopes predate a public digest field. The authority
        // authenticates that immutable object's digest before returning its bytes.
        if identity.sha256.is_empty() {
            identity.sha256 = download.asset.sha256.clone();
        }
        ensure!(
            download.asset == identity
                && expected.size_bytes > 0
                && expected.size_bytes <= zuse_protocol::cloud_assets::MAX_BYTES,
            "runtime_asset_identity_mismatch"
        );
        let bytes = match &download.links {
            Some(links) => self.linked_asset(&download.asset, links).await?,
            None => URL_SAFE_NO_PAD
                .decode(&download.bytes)
                .map_err(|_| anyhow::anyhow!("runtime_asset_invalid"))?,
        };
        ensure!(
            bytes.len() == expected.size_bytes
                && URL_SAFE_NO_PAD.encode(Sha256::digest(&bytes)) == download.asset.sha256,
            "runtime_asset_integrity_failed"
        );
        Ok((download.asset, bytes))
    }
    /// A directly uploaded file: every sealed part fetched from object storage
    /// (up to [`PARTS_IN_FLIGHT`] at once, shared with the other files being
    /// fetched) and opened under the file's key. The caller checks
    /// the whole file's size and SHA-256.
    async fn linked_asset(
        &self,
        asset: &zuse_protocol::cloud_assets::Asset,
        links: &zuse_protocol::cloud_assets::Links,
    ) -> Result<Vec<u8>> {
        use futures::{StreamExt as _, TryStreamExt as _};
        use zuse_protocol::cloud_assets::{self as wire, cipher};
        let size = asset.size_bytes;
        ensure!(
            size > 0
                && size <= wire::MAX_BYTES
                && links.parts.len() == wire::part_count(size)
                && links.parts.iter().enumerate().all(|(i, l)| l.seq == i),
            "runtime_asset_invalid"
        );
        let key = zeroize::Zeroizing::new(
            cipher::key(&links.key).ok_or_else(|| anyhow::anyhow!("runtime_asset_invalid"))?,
        );
        let fetches: Vec<_> = links
            .parts
            .iter()
            .map(|link| {
                let fetch = fetch_part(
                    self.client.clone(),
                    link.url.clone(),
                    *key,
                    asset.asset_id.clone(),
                    link.seq,
                    size,
                );
                let parts = self.parts.clone();
                async move {
                    let _turn = parts
                        .acquire_owned()
                        .await
                        .map_err(|_| anyhow::anyhow!("runtime_asset_unavailable"))?;
                    fetch.await
                }
            })
            .collect();
        let parts: Vec<Vec<u8>> = futures::stream::iter(fetches)
            .buffered(PARTS_IN_FLIGHT)
            .try_collect()
            .await?;
        Ok(parts.concat())
    }
    pub async fn lifecycle(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        request: zuse_protocol::cloud_lifecycle::RuntimeRequest,
    ) -> Result<Option<zuse_protocol::cloud_lifecycle::Directive>> {
        let response = self
            .post(
                &bootstrap.workspace_id,
                &["runtime", "lifecycle"],
                &bootstrap.runtime_credential,
                &serde_json::to_value(request)?,
            )
            .await?;
        let directive: Option<zuse_protocol::cloud_lifecycle::Directive> =
            serde_json::from_value(response["directive"].clone())?;
        if let Some(d) = &directive {
            ensure!(
                d.generation == bootstrap.runtime_generation
                    && Some(d.storage_incarnation_id.as_str())
                        == bootstrap
                            .runtime_storage
                            .as_ref()
                            .map(|v| v.storage_incarnation_id.as_str()),
                "runtime_lifecycle_identity_mismatch"
            );
        }
        Ok(directive)
    }
    pub fn origin(&self) -> String {
        self.origin.origin().ascii_serialization()
    }
    pub(crate) async fn post(
        &self,
        workspace: &str,
        suffix: &[&str],
        credential: &str,
        body: &Value,
    ) -> Result<Value> {
        self.send(
            reqwest::Method::POST,
            workspace,
            suffix,
            credential,
            Some(body),
        )
        .await
    }
    /// Same bearer, redirect and error handling as [`Self::post`], without a body.
    pub(crate) async fn get(
        &self,
        workspace: &str,
        suffix: &[&str],
        credential: &str,
    ) -> Result<Value> {
        self.send(reqwest::Method::GET, workspace, suffix, credential, None)
            .await
    }
    async fn send(
        &self,
        method: reqwest::Method,
        workspace: &str,
        suffix: &[&str],
        credential: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        let name = match suffix {
            ["runtime", "bootstrap"] => Some("bootstrap-http"),
            ["runtime", "bootstrap", "ack"] => Some("bootstrap-ack-http"),
            ["runtime", "storage"] => Some("storage-http"),
            ["runtime", "preparation", "ingress"] => Some("preparation-ingress-http"),
            ["runtime", "providers", _, "grant"] => Some("agent-credential-http"),
            ["ready"] => Some("readiness-http"),
            _ => None,
        };
        let mut phase = name.map(|name| crate::startup::Phase::new(workspace, name));
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("runtime_api_origin_invalid"))?
            .clear()
            .extend(["v1", "cloud", "workspaces", workspace])
            .extend(suffix.iter().copied());
        let request = self
            .client
            .request(method, url)
            // A provider grant may wait for a full server-side refresh plus
            // checkpoint writes; its budget comes from the refresh bound.
            // A command lease may long-poll for the server's 25s maximum.
            // A Git grant may refresh the user's GitHub token and read pull
            // requests; it stays under the credential helper's 30s deadline.
            // Keep unrelated control calls at the original ten-second budget.
            .timeout(Duration::from_secs(
                if suffix.len() == 4
                    && suffix[0] == "runtime"
                    && suffix[1] == "providers"
                    && suffix[3] == "grant"
                {
                    zuse_protocol::cloud_auth::refresh_timing::GRANT_REQUEST.as_secs()
                } else if suffix == ["runtime", "commands", "lease"] {
                    35
                } else if suffix == ["runtime", "publications", "commit"] {
                    180
                } else if suffix == ["runtime", "previews"] {
                    120
                } else if matches!(suffix, ["runtime", "publications", _, "visibility"]) {
                    // Updates the hostname's Access policy before answering.
                    60
                } else if suffix == ["runtime", "github", "grant"] {
                    25
                } else {
                    10
                },
            ));
        let request = match body {
            Some(body) => request.json(body),
            None => request,
        };
        // The renewal itself is never repeated here: it holds `renewed`, and
        // its own request id makes it safe to replay.
        let sent = if suffix == ["runtime", "credentials", "renew"] {
            request.bearer_auth(credential).send().await
        } else {
            self.send_as_runtime(request, credential).await
        };
        let mut response = sent.map_err(|_| Failure {
            code: "runtime_authority_unreachable",
            retryable: true,
        })?;
        let status = response.status();
        ensure!(
            response
                .content_length()
                .is_none_or(|l| l <= 8 * 1024 * 1024),
            "runtime_authority_response_invalid"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Failure {
            code: "runtime_authority_unreachable",
            retryable: true,
        })? {
            ensure!(
                bytes.len() + chunk.len() <= 8 * 1024 * 1024,
                "runtime_authority_response_invalid"
            );
            bytes.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            const CODES: &[&str] = &[
                "cloud_command_mailbox_disabled",
                "cloud_workspace_runtime_not_ready",
                "stale-runtime-lease",
                "cloud_task_progress_runtime_fenced",
                "runtime-storage-replaced",
                "workspace_runtime_fenced",
                "workspace_runtime_revoked",
                "workspace_bootstrap_rejected",
                "workspace_bootstrap_key_mismatch",
                "workspace_rpc_protocol_mismatch",
                "runtime_storage_enrollment_required",
                "runtime_storage_recovery_required",
                "runtime_storage_enrollment_rejected",
                "cloud_workspace_launch_failed",
                "cloud_workspace_launch_intent_unavailable",
                "launch_intent_receipt_rejected",
                "github_runtime_update_required",
                "project_cache_runtime_update_required",
                // Why a push to a contributor's fork was refused.
                "github_fork_pull_request_missing",
                "github_fork_edits_not_allowed",
                "github_fork_reconnect_required",
                // Why the task's own Git grant was refused; git and gh show
                // the user what to do.
                "github_reconnect_required",
                "github_account_changed",
                "github_refresh_uncertain",
                "github_repository_access_denied",
                "github_installation_changed",
                "github_scoped_token_failed",
                "github_native_disabled",
                "github_grant_unavailable",
                "cloud_github_unavailable",
                // Why a computer command can't be taken; the agent relays it.
                "no_primary_computer",
                "computer_sender_cannot_run",
                "computer_offline",
                "computer_not_found",
                "task_offline_or_detached",
                "too_many_pending_computer_requests",
                "computer_request_settled",
                // Why a setup chat's proposal was refused; the agent fixes it.
                "machine_setup_chat_required",
                "machine_setup_script_contains_secret",
                "machine_setup_repository_invalid",
                "machine_setup_too_many_repositories",
                "machine_setup_notes_too_long",
                "machine_recipe_text_too_large",
                "invalid_machine_recipe",
                "automation_event_missing",
                "automation_result_not_admitted",
                // The server has automations turned off; shown where they are saved.
                "automations_disabled",
                // Why an Intern file change was refused (see `interns::DriveFiles`).
                "zapper_file_invalid",
                "zapper_file_not_text",
                "drive_move_into_itself",
                "invalid_preview_request_id",
                "invalid_preview_configuration",
                "preview_service_not_found",
                "preview_revision_conflict",
                "preview_idempotency_conflict",
                "cloud_previews_authority_changed",
                "invalid_publication_id",
                "invalid_publication_manifest",
                "publication_private_required",
                "publication_public_update_requires_private",
                "publication_idempotency_conflict",
                "publication_revision_conflict",
                "publication_quota_exceeded",
                "publication_size_limit",
                "publication_upload_checksum_mismatch",
                "publication_upload_incomplete",
                "publication_verification_busy",
                "publication_manifest_invalid",
                "publication_not_found",
                "publication_workspace_mismatch",
                "publication_edit_required",
                "publication_version_not_found",
                "publications_unavailable",
                "publications_disabled",
            ];
            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let code = CODES
                .iter()
                .chain(DRIVE_REJECTIONS)
                .chain(ORCHESTRATION_REJECTIONS)
                // Elsewhere a refused sign-in fences this runtime's own use.
                .chain(
                    zuse_protocol::thread_launch::REFUSALS
                        .iter()
                        .chain([&zuse_protocol::thread_launch::UNREAD])
                        .filter(|_| suffix.last() == Some(&"orchestration")),
                )
                .copied()
                .find(|code| body["error"].as_str() == Some(*code))
                .unwrap_or(if [401, 403, 409].contains(&status.as_u16()) {
                    "runtime_authority_fenced"
                } else {
                    "runtime_authority_unavailable"
                });
            return Err(Failure {
                code,
                retryable: status.is_server_error() || status.as_u16() == 429,
            }
            .into());
        }
        let value = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("runtime_authority_response_invalid"))?;
        if let Some(phase) = &mut phase {
            phase.complete();
        }
        Ok(value)
    }
    pub async fn enroll(
        &self,
        identity: &mut Identity,
        binding: &IdentityBinding,
        boot: Option<&str>,
    ) -> Result<CloudRuntimeBootstrap> {
        ensure!(
            binding.api_url == self.origin(),
            "runtime_api_origin_mismatch"
        );
        if identity.bootstrap().is_none() {
            let response = self
                .post(
                    &binding.workspace,
                    &["runtime", "bootstrap"],
                    boot.ok_or_else(|| anyhow::anyhow!("runtime_boot_token_required"))?,
                    &serde_json::to_value(identity.request())?,
                )
                .await?;
            let response: CloudRuntimeBootstrap = serde_json::from_value(response)
                .map_err(|_| anyhow::anyhow!("runtime_authority_response_invalid"))?;
            self.validate(&response, binding)?;
            identity.commit_bootstrap(response, binding.generation)?;
        }
        let current = identity
            .bootstrap()
            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
        self.validate(current, binding)?;
        let gateway_ack = current.extra.get("bootstrapAckMode") == Some(&json!("gateway-v1"));
        if identity.has_pending_renewal()
            || current.runtime_credential_expires_at <= now_ms() + 60000
        {
            self.renew(identity).await?;
        }
        if !identity.acknowledged() && !gateway_ack {
            let current = identity
                .bootstrap()
                .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
            let ack = self
                .post(
                    &binding.workspace,
                    &["runtime", "bootstrap", "ack"],
                    &current.runtime_credential,
                    &serde_json::to_value(CloudRuntimeBootstrapAck {
                        runtime_generation: current.runtime_generation,
                        gateway_epoch: current.gateway_epoch,
                    })?,
                )
                .await?;
            ensure!(
                ack["acknowledged"] == true,
                "runtime_acknowledgement_invalid"
            );
            identity.acknowledge()?;
        }
        identity
            .bootstrap()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))
    }
    fn validate(&self, bootstrap: &CloudRuntimeBootstrap, binding: &IdentityBinding) -> Result<()> {
        ensure!(
            bootstrap.workspace_id == binding.workspace
                && bootstrap.runtime_generation == binding.generation
                && bootstrap.rpc_protocol.as_deref() == Some(RUST_RPC)
                && bootstrap.gateway_protocol == RUST_PROTOCOL
                && bootstrap
                    .runtime_storage
                    .as_ref()
                    .is_some_and(|s| s.storage_incarnation_id == binding.incarnation
                        && zuse_protocol::cloud::rust_runtime_storage_readable(&s.format)),
            "runtime_bootstrap_binding_mismatch"
        );
        let mut expected = self.origin.clone();
        expected
            .set_scheme(if self.origin.scheme() == "https" {
                "wss"
            } else {
                "ws"
            })
            .map_err(|_| anyhow::anyhow!("runtime_api_origin_invalid"))?;
        expected
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("runtime_api_origin_invalid"))?
            .clear()
            .extend(["v1", "cloud", "workspaces", &binding.workspace, "gateway"]);
        ensure!(
            bootstrap.gateway_url == expected.as_str(),
            "runtime_gateway_origin_mismatch"
        );
        Ok(())
    }
    pub async fn renew(&self, identity: &mut Identity) -> Result<()> {
        let mut renewed = self.renewed.lock().await;
        let request = identity.begin_renewal()?;
        let proof = identity.renewal_proof(&request, now_ms())?;
        let boot = identity
            .bootstrap()
            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
        let response = self
            .post(
                &boot.workspace_id,
                &["runtime", "credentials", "renew"],
                &boot.runtime_credential,
                &json!({"requestId":request,"proof":proof}),
            )
            .await?;
        let previous = boot.runtime_credential.clone().into();
        identity.commit_renewal(&response)?;
        *renewed = identity.bootstrap().map(|boot| Renewed {
            previous,
            current: boot.runtime_credential.clone().into(),
        });
        Ok(())
    }
    pub async fn prepare_storage(&self, bootstrap: &CloudRuntimeBootstrap) -> Result<String> {
        if bootstrap.extra.get("startupBindingVersion") == Some(&json!(2)) {
            let enrollment = bootstrap
                .extra
                .get("storageEnrollmentId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && id.len() <= 512)
                .ok_or_else(|| anyhow::anyhow!("runtime_storage_enrollment_rejected"))?;
            return Ok(enrollment.to_owned());
        }
        self.storage(bootstrap, None).await
    }
    pub async fn commit_storage(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        enrollment: &str,
    ) -> Result<()> {
        if bootstrap.extra.get("startupBindingVersion") == Some(&json!(2)) {
            ensure!(
                bootstrap
                    .extra
                    .get("storageEnrollmentId")
                    .and_then(Value::as_str)
                    == Some(enrollment),
                "runtime_storage_enrollment_rejected"
            );
            // The caller committed local storage. The first authenticated gateway
            // bind durably commits the same enrollment at the authority.
            return Ok(());
        }
        ensure!(
            self.storage(bootstrap, Some(enrollment)).await? == enrollment,
            "runtime_storage_enrollment_rejected"
        );
        Ok(())
    }
    async fn storage(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        enrollment: Option<&str>,
    ) -> Result<String> {
        let body = Self::storage_request(bootstrap, enrollment)?;
        let response = self
            .post(
                &bootstrap.workspace_id,
                &["runtime", "storage", "enroll"],
                &bootstrap.runtime_credential,
                &serde_json::to_value(body)?,
            )
            .await?;
        response["enrollmentId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("runtime_storage_enrollment_rejected"))
    }
    pub async fn launch_ready(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        command: &str,
        head: i64,
    ) -> Result<()> {
        self.post(
            &bootstrap.workspace_id,
            &["ready"],
            &bootstrap.runtime_credential,
            &json!({"phase":"agent-started","launchCommandId":command,"sessionHeadVersion":head}),
        )
        .await?;
        Ok(())
    }
    fn storage_request(
        bootstrap: &CloudRuntimeBootstrap,
        enrollment: Option<&str>,
    ) -> Result<zuse_protocol::cloud::CloudStorageEnrollment> {
        use zuse_protocol::cloud::{CloudStorageEnrollment, CloudStoragePhase};
        Ok(CloudStorageEnrollment {
            phase: if enrollment.is_some() {
                CloudStoragePhase::Commit
            } else {
                CloudStoragePhase::Prepare
            },
            runtime_generation: bootstrap.runtime_generation,
            gateway_epoch: bootstrap.gateway_epoch,
            storage_incarnation_id: bootstrap
                .runtime_storage
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("runtime_storage_enrollment_required"))?
                .storage_incarnation_id
                .clone(),
            enrollment_id: enrollment.map(str::to_owned),
            capabilities: enrollment.map(|_| {
                let mut capabilities = vec![
                    "rust-rpc-v1".into(),
                    "rust-session-commands-v1".into(),
                    zuse_protocol::cloud_lifecycle::CAPABILITY.into(),
                    zuse_protocol::cloud_lifecycle::MEMORY_CAPABILITY.into(),
                    "rust-transcript-projection-v1".into(),
                    "rust-full-state-recovery-v1".into(),
                ];
                if bootstrap.extra.get("commandDeliveryMode")
                    == Some(&json!(zuse_protocol::cloud_task_commands::MODE))
                    && bootstrap.extra.get("commandAdmissionVersion")
                        == Some(&json!(zuse_protocol::cloud_task_commands::VERSION))
                {
                    capabilities.push(zuse_protocol::cloud_task_commands::CAPABILITY.into());
                }
                if bootstrap
                    .extra
                    .get("rustProjectCache")
                    .is_some_and(|v| !v.is_null())
                {
                    capabilities.push(crate::project_cache::CAPABILITY.into());
                }
                if bootstrap.extra.get("rustRecreationVersion") == Some(&json!(1)) {
                    capabilities.push(zuse_protocol::cloud_lifecycle::RECREATION_CAPABILITY.into());
                }
                if bootstrap.extra.get("rustOrganizationExecutionVersion") == Some(&json!(1)) {
                    capabilities.push("rust-organization-execution-v1".into());
                }
                #[cfg(unix)]
                if crate::updates::order::supervisor_carries_out_orders() {
                    capabilities.push(zuse_protocol::computer_control::CAPABILITY.into());
                }
                capabilities
            }),
        })
    }
    pub async fn early_agent_ready(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        command: &str,
    ) -> Result<()> {
        self.post(
            &bootstrap.workspace_id,
            &["ready"],
            &bootstrap.runtime_credential,
            &json!({"phase":"agent-ready","launchCommandId":command,"sessionHeadVersion":0}),
        )
        .await?;
        Ok(())
    }
    pub async fn preparation_ingress(&self, bootstrap: &CloudRuntimeBootstrap) -> Result<Value> {
        self.post(
            &bootstrap.workspace_id,
            &["runtime", "preparation", "ingress"],
            &bootstrap.runtime_credential,
            &json!({"operationId":bootstrap.extra.get("rustAllocationOperationId").cloned().unwrap_or_default()}),
        )
        .await
    }
    pub async fn preparation(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        update: &zuse_protocol::cloud_computers::RuntimePreparationUpdate,
    ) -> Result<()> {
        self.post(
            &bootstrap.workspace_id,
            &["runtime", "preparation"],
            &bootstrap.runtime_credential,
            &serde_json::to_value(update)?,
        )
        .await?;
        Ok(())
    }
    /// `GET /v1/cloud/workspaces/{id}/runtime/update`.
    pub async fn runtime_update(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
    ) -> Result<zuse_protocol::cloud_runtime_updates::UpdateOffer> {
        #[cfg(unix)]
        if self.combined_updates_enabled() {
            return Ok(self.computer_updates(bootstrap).await?.runtime);
        }
        let value = self
            .get(
                &bootstrap.workspace_id,
                &["runtime", "update"],
                &bootstrap.runtime_credential,
            )
            .await?;
        serde_json::from_value(value).map_err(|_| anyhow::anyhow!("runtime_update_offer_invalid"))
    }
    /// `POST /v1/cloud/workspaces/{id}/runtime/update/attestation`.
    pub async fn runtime_update_attestation(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        attestation: &zuse_protocol::cloud_runtime_updates::RuntimeAttestation,
    ) -> Result<()> {
        self.post(
            &bootstrap.workspace_id,
            &["runtime", "update", "attestation"],
            &bootstrap.runtime_credential,
            &serde_json::to_value(attestation)?,
        )
        .await?;
        Ok(())
    }
    /// `POST /v1/cloud/workspaces/{id}/runtime/harness-updates`.
    pub async fn harness_updates(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        poll: &zuse_protocol::cloud_harness_updates::HarnessPoll,
    ) -> Result<zuse_protocol::cloud_harness_updates::HarnessOffer> {
        #[cfg(unix)]
        if self.combined_updates_enabled() {
            self.report_harness_binding(poll.clone());
            return Ok(self.computer_updates(bootstrap).await?.harness);
        }
        let value = self
            .post(
                &bootstrap.workspace_id,
                &["runtime", "harness-updates"],
                &bootstrap.runtime_credential,
                &serde_json::to_value(poll)?,
            )
            .await?;
        serde_json::from_value(value).map_err(|_| anyhow::anyhow!("harness_update_offer_invalid"))
    }
    /// `POST /v1/cloud/workspaces/{id}/runtime/harness-updates/attestation`.
    pub async fn harness_update_attestation(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
        attestation: &zuse_protocol::cloud_harness_updates::HarnessAttestation,
    ) -> Result<()> {
        self.post(
            &bootstrap.workspace_id,
            &["runtime", "harness-updates", "attestation"],
            &bootstrap.runtime_credential,
            &serde_json::to_value(attestation)?,
        )
        .await?;
        Ok(())
    }
    pub fn gateway(&self, bootstrap: &CloudRuntimeBootstrap) -> Result<zuse_rpc::cloud::Grant> {
        Ok(zuse_rpc::cloud::Grant {
            workspace_id: bootstrap.workspace_id.clone(),
            ws_url: bootstrap.gateway_url.clone(),
            protocol: bootstrap.gateway_protocol.clone(),
            rpc_protocol: bootstrap.rpc_protocol.clone().unwrap_or_default(),
            credential: bootstrap.runtime_credential.clone(),
            generation: bootstrap.runtime_generation,
            gateway_epoch: bootstrap.gateway_epoch,
            expires_at: bootstrap.runtime_credential_expires_at,
            storage_binding: if bootstrap.extra.get("startupBindingVersion") == Some(&json!(2)) {
                let id = bootstrap
                    .extra
                    .get("storageEnrollmentId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow::anyhow!("runtime_storage_enrollment_rejected"))?;
                Some(json!(Self::storage_request(bootstrap, Some(id))?))
            } else {
                None
            },
        })
    }
}

/// One sealed part of a directly uploaded file, fetched from its signed link
/// and opened. HTTPS only (plain HTTP just for a loopback test service).
async fn fetch_part(
    client: reqwest::Client,
    link: String,
    key: [u8; 32],
    asset: String,
    seq: usize,
    size: usize,
) -> Result<Vec<u8>> {
    use zuse_protocol::cloud_assets::{self as wire, cipher};
    let key = zeroize::Zeroizing::new(key);
    let url = reqwest::Url::parse(&link)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                || (url.scheme() == "http"
                    && url.host_str().is_some_and(|h| {
                        h == "localhost"
                            || h.parse::<std::net::IpAddr>()
                                .is_ok_and(|ip| ip.is_loopback())
                    }))
        })
        .ok_or_else(|| anyhow::anyhow!("runtime_asset_invalid"))?;
    let limit = wire::PART_BYTES + wire::PART_TAG_BYTES;
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("runtime_asset_unavailable"))?;
    ensure!(response.status().is_success(), "runtime_asset_unavailable");
    let mut sealed = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("runtime_asset_unavailable"))?
    {
        ensure!(
            sealed.len() + chunk.len() <= limit,
            "runtime_asset_response_too_large"
        );
        sealed.extend_from_slice(&chunk);
    }
    cipher::open(&key, &asset, seq, size, &sealed)
        .filter(|plain| plain.len() == wire::part_len(size, seq))
        .ok_or_else(|| anyhow::anyhow!("runtime_asset_integrity_failed"))
}

impl Authority {
    pub(crate) fn model_proxy_url(
        &self,
        provider: zuse_protocol::cloud_auth::CloudAuthProvider,
        value: &str,
    ) -> Result<reqwest::Url> {
        let url = reqwest::Url::parse(value)?;
        let expected = format!("/v1/runtime/models/{}", provider.id());
        ensure!(
            url.origin() == self.origin.origin()
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == expected
                && url.query().is_none()
                && url.fragment().is_none(),
            "provider_proxy_origin_invalid"
        );
        Ok(url)
    }
}

/// The API couldn't be reached or broke off mid-answer: retry later.
fn plugins_busy(code: &'static str) -> anyhow::Error {
    anyhow::Error::new(Failure {
        code,
        retryable: true,
    })
    .context(format!(
        "{} ({code})",
        zuse_protocol::plugins::PLUGINS_BUSY_MESSAGE
    ))
}

/// The authority returns safe codes, but an intermediary can return arbitrary bodies.
/// Never expose a body, message, URL or unrecognized code to the agent.
fn plugin_failure_code(body: &[u8]) -> &'static str {
    const CODES: &[&str] = &[
        "plugin_operation_failed",
        "plugin_invalid_input",
        "plugin_tool_not_found",
        "plugin_tool_blocked",
        "plugin_approval_required",
        "plugin_tool_policy_failed",
        "plugin_tool_execution_failed",
        "plugin_app_evaluation_failed",
        "plugin_protocol_failed",
        "plugin_needs_auth",
        "plugin_client_registration_unsupported",
        "plugin_auth_unsupported",
        "plugin_unreachable",
        "plugin_url_rejected",
        "plugin_credentials_rejected",
        "plugin_limit_reached",
        "plugins_busy",
        "plugins_unavailable",
        "plugin_operation_interrupted",
        "executor_unavailable",
        "executor_start_failed",
        "executor_protocol_failed",
        "cloud_database_unavailable",
    ];
    let value: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    CODES
        .iter()
        .copied()
        .find(|code| value["error"].as_str() == Some(*code))
        .unwrap_or("runtime_plugins_rejected")
}
#[cfg(all(test, unix, feature = "engine"))]
mod renewal_tests;
