//! Authenticated initial creation. Existing identities, billing rows and ciphertext remain authoritative.
use super::task_commands::agents;
use super::*;
use crate::inference::LaunchCredits;
use crate::{access::Access, store::Workspace};
use zuse_protocol::cloud::CloudRuntimeMode;

pub use zuse_protocol::cloud::CloudWorkspaceCreateRequest as CreateWorkspace;
/// Files still uploading may only join a server-admitted first turn, which
/// the mailbox holds until they are committed. Their metadata must already
/// be what the later commit records.
fn valid_pending_attachments(body: &CreateWorkspace) -> bool {
    let mut uploads = std::collections::HashSet::new();
    body.initial_message_delivery.as_deref() == Some(zuse_protocol::cloud_task_commands::MODE)
        && body.attachments.len() + body.pending_attachments.len()
            <= zuse_protocol::cloud_assets::MAX_ASSETS
        && body.pending_attachments.iter().all(|file| {
            let name = zuse_protocol::cloud_assets::committed_name(&file.original_name);
            !file.upload_id.is_empty()
                && file.upload_id.len() <= 64
                && file
                    .upload_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                && uploads.insert(file.upload_id.as_str())
                && zuse_protocol::cloud_assets::supported_mime(&file.mime_type)
                && (1..=zuse_protocol::cloud_assets::MAX_BYTES).contains(&file.size_bytes)
                && name == file.original_name
                && !name.is_empty()
                && name.len() <= 255
                && !name.chars().any(char::is_control)
                && canonical_digest(&file.sha256)
        })
}
/// A base64url (unpadded) SHA-256 digest exactly as a commit encodes it.
fn canonical_digest(value: &str) -> bool {
    use base64::Engine as _;
    let codec = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    codec
        .decode(value)
        .is_ok_and(|bytes| bytes.len() == 32 && codec.encode(&bytes) == value)
}
fn validate(body: &CreateWorkspace) -> Result<(), ApiError> {
    if body
        .agent_connection_id
        .as_ref()
        .is_some_and(|id| id.is_empty() || id.len() > 200)
        || body
            .environment_revision
            .is_some_and(|revision| revision < 0)
    {
        return Err(ApiError::bad_request(
            "invalid_cloud_connection_or_environment",
        ));
    }
    if body.attachments.len() > zuse_protocol::cloud_assets::MAX_ASSETS
        || (!body.attachments.is_empty()
            && body.initial_message_delivery.as_deref() == Some("mailbox-v1"))
    {
        return Err(ApiError::bad_request("invalid_launch_attachments"));
    }
    if !body.pending_attachments.is_empty() && !valid_pending_attachments(body) {
        return Err(ApiError::bad_request("invalid_launch_attachments"));
    }
    let held = body
        .attachments
        .iter()
        .map(|a| a.size_bytes)
        .chain(body.pending_attachments.iter().map(|a| a.size_bytes))
        .fold(0usize, usize::saturating_add);
    if held > zuse_protocol::cloud_assets::MAX_MESSAGE_BYTES {
        return Err(ApiError::bad_request("cloud_task_assets_too_large"));
    }
    if body.purpose.as_deref().is_some_and(|p| {
        !matches!(
            p,
            zuse_protocol::machine_setup::PURPOSE
                | zuse_protocol::handoff::WORKSPACE_PURPOSE
                | zuse_protocol::handoff::WORKSPACE_MOVE_PURPOSE
                | zuse_protocol::interns::COMPUTER_PURPOSE
                | zuse_protocol::interns::legacy::COMPUTER_PURPOSE
        )
    }) {
        return Err(ApiError::bad_request("invalid_cloud_workspace_purpose"));
    }
    if body.idempotency_key.is_empty()
        || body.idempotency_key.len() > 512
        || body.project_id.is_empty()
        || body.project_id.len() > 128
        || body.model.is_empty()
        || body.model.len() > 512
        || body
            .first_message
            .as_ref()
            .is_some_and(|s| s.len() > 128 * 1024)
    {
        return Err(ApiError::bad_request("invalid_cloud_workspace_request"));
    }
    if !valid_git_ref(&body.base_ref)
        || body
            .branch
            .as_deref()
            .is_some_and(|s| !valid_git_ref(s) || s == "HEAD")
    {
        return Err(ApiError::bad_request("invalid_git_ref"));
    }
    if !zuse_protocol::cloud_computers::ProviderId::ALL
        .iter()
        .any(|p| p.as_str() == body.provider_id)
    {
        return Err(ApiError::bad_request("cloud_provider_unavailable"));
    }
    if body.size_id.as_deref().is_some_and(|s| {
        s.is_empty()
            || s.len() > 64
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    }) {
        return Err(ApiError::bad_request("cloud_size_unavailable"));
    }
    let agent = if body.agent == "claude" {
        "claude-code"
    } else {
        &body.agent
    };
    let harness = zuse_protocol::HarnessId::try_from(agent.to_owned())
        .map_err(|_| ApiError::bad_request("runtime_agent_unsupported"))?;
    if harness == zuse_protocol::HarnessId::Mock {
        return Err(ApiError::bad_request("runtime_test_harness_disabled"));
    }
    if body.permissions.as_ref().is_some_and(|v| !v.is_empty())
        || matches!(
            body.runtime_mode,
            Some(CloudRuntimeMode::AutoAcceptEdits | CloudRuntimeMode::AutoAcceptEditsAndBash)
        )
    {
        return Err(ApiError::conflict("runtime_permission_import_required"));
    }
    if body.secret_bindings.as_ref().is_some_and(|refs| {
        refs.len() > 64
            || refs.iter().any(|id| {
                id.is_empty()
                    || id.len() > 200
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
    }) {
        return Err(ApiError::bad_request("invalid_workload_secret_binding"));
    }
    if body.local_device_id.is_some() {
        return Err(ApiError::conflict("device_bridge_runtime_update_required"));
    }
    if body.fork_source.is_some() {
        return Err(ApiError::bad_request("cloud_fork_endpoint_required"));
    }
    if body
        .initial_message_delivery
        .as_deref()
        .is_some_and(|s| !matches!(s, "mailbox-v1" | "server-admitted-v2"))
    {
        return Err(ApiError::bad_request("invalid_initial_message_delivery"));
    }
    Ok(())
}

/// The one start decision every entry point shares: the desktop or web app,
/// an Intern, an Intern's thread, Slack and automations all reach it. A managed
/// computer whose agent access the server brokers starts its agent alongside
/// the GitHub checkout instead of after it. Zuse credits are brokered access
/// too (the inference grant), so a credit model starts the same way as a
/// subscription one; the model or payer never selects a slower path. (The
/// computer still needs server-admitted delivery to use it; see the runtime's
/// `preparation::starts_alongside_checkout`.)
/// A chat Slack creates. `request` is the Slack request a server-admitted
/// chat launches with (its first message), when it launches with one.
#[derive(Clone, Copy)]
pub(super) struct SlackLaunch<'a> {
    request: Option<&'a zuse_protocol::slack::MessageSource>,
}

pub(super) fn starts_alongside_checkout(managed: bool, brokered: bool, enabled: bool) -> bool {
    managed && brokered && enabled
}

pub fn valid_git_ref(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && !value.starts_with(['-', '/', '.'])
        && !value.ends_with(['.', '/'])
        && !value.contains("..")
        && !value.contains("//")
        && !value.contains("@{")
        && value
            .split('/')
            .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._/#-".contains(&c))
}
impl RuntimeControl {
    pub fn with_creation_accounts(
        mut self,
        accounts: impl Into<crate::access_policy::Accounts>,
    ) -> Self {
        self.creation_accounts = accounts.into();
        self
    }
    pub fn creation_enabled(&self) -> bool {
        !self.creation_accounts.is_empty()
    }
    pub fn creation_enabled_for(&self, owner: &str) -> bool {
        self.creation_accounts.contains(owner)
    }
    #[tracing::instrument(name="cloud_runtime_request", skip_all, fields(owner=%access.owner_id, operation="create_workspace"))]
    pub async fn create_workspace(
        &self,
        access: &Access,
        body: CreateWorkspace,
        now: i64,
    ) -> Result<(Value, bool), ApiError> {
        self.create_workspace_impl(access, body, now, None, None, None)
            .await
    }
    /// Slack uses the same tenant, billing and sharing checks, and the same
    /// start decision, as other chats. `request` is the Slack request a
    /// server-admitted chat launches with: it titles the chat and labels the
    /// first message on computers that read Slack session commands.
    pub(crate) async fn create_slack_workspace(
        &self,
        access: &Access,
        body: CreateWorkspace,
        request: Option<&zuse_protocol::slack::MessageSource>,
        now: i64,
    ) -> Result<(Value, bool), ApiError> {
        self.create_workspace_impl(access, body, now, Some(SlackLaunch { request }), None, None)
            .await
    }
    pub(super) async fn create_workspace_for_orchestration(
        &self,
        access: &Access,
        body: CreateWorkspace,
        now: i64,
        fence: super::orchestration_creation::SourceFence<'_>,
    ) -> Result<(Value, bool), ApiError> {
        self.create_workspace_impl(access, body, now, None, Some(fence), None)
            .await
    }
    pub(super) async fn create_workspace_for_automation(
        &self,
        access: &Access,
        body: CreateWorkspace,
        author: &str,
        now: i64,
    ) -> Result<(Value, bool), ApiError> {
        self.create_workspace_impl(access, body, now, None, None, Some(author))
            .await
    }

    /// Every entry point's admission, timed: the first phase of a start's
    /// timeline (request to committed computer and allocation job).
    async fn create_workspace_impl(
        &self,
        access: &Access,
        body: CreateWorkspace,
        now: i64,
        slack: Option<SlackLaunch<'_>>,
        source_fence: Option<super::orchestration_creation::SourceFence<'_>>,
        automation_author: Option<&str>,
    ) -> Result<(Value, bool), ApiError> {
        let started = std::time::Instant::now();
        let result = self
            .admit_workspace(access, body, now, slack, source_fence, automation_author)
            .await;
        let workspace = result
            .as_ref()
            .ok()
            .and_then(|(created, _)| created["workspace"]["workspaceId"].as_str())
            .unwrap_or("");
        tracing::info!(
            workspace,
            phase = "create-admission",
            duration_ms = started.elapsed().as_millis() as u64,
            succeeded = result.is_ok(),
            created = result.as_ref().is_ok_and(|(_, created)| *created),
            "Cloud startup phase"
        );
        result
    }

    async fn admit_workspace(
        &self,
        access: &Access,
        body: CreateWorkspace,
        now: i64,
        slack: Option<SlackLaunch<'_>>,
        source_fence: Option<super::orchestration_creation::SourceFence<'_>>,
        automation_author: Option<&str>,
    ) -> Result<(Value, bool), ApiError> {
        if !creation_actor_allowed(access) || !self.creation_accounts.contains(&access.owner_id) {
            return Err(ApiError::forbidden("cloud_workspace_creation_disabled"));
        }
        let mut body = body;
        if let Some(native) = zuse_protocol::cloud_launch::native_agent(&body.model) {
            if !crate::model_catalog::native_models_available(&self.pool).await? {
                return Err(ApiError::conflict("native_models_runtime_required"));
            }
            let provider = agents::agent(&native).unwrap_or_default();
            if body.agent == "zuse" {
                body.agent = provider.into();
            }
            if body.agent != provider {
                return Err(ApiError::bad_request("cloud_task_agent_not_installed"));
            }
        }
        validate(&body)?;
        // Decided once, by the shared rule; everything below reads it.
        let billing = agent_id(&body.agent)
            .and_then(|agent| zuse_protocol::cloud_launch::Billing::of(agent, &body.model));
        let native = billing.filter(|billing| {
            !billing.is_credits() && billing.harness() == zuse_protocol::HarnessId::Zuse
        });
        let credits = billing.is_some_and(|billing| billing.is_credits());
        if body.agent == "zuse"
            && (!credits
                || body.agent_connection_id.is_some()
                || self.authority.is_none()
                || body.initial_message_delivery.as_deref()
                    != Some(zuse_protocol::cloud_task_commands::MODE))
        {
            return Err(ApiError::conflict("managed_inference_launch_unavailable"));
        }
        let launch_choice = launch_choice(&body, credits)?;
        let setup = body.purpose.as_deref() == Some(zuse_protocol::machine_setup::PURPOSE);
        let intern = matches!(
            body.purpose.as_deref(),
            Some(
                zuse_protocol::interns::COMPUTER_PURPOSE
                    | zuse_protocol::interns::legacy::COMPUTER_PURPOSE
            )
        );
        // An Intern runs on "Approve for me" whatever the app sent: routine
        // work goes ahead, what is hard to take back asks (the engine's
        // `interns::autonomy`). Its threads inherit this computer's mode.
        if intern {
            body.runtime_mode = Some(CloudRuntimeMode::Auto);
        }
        // An Intern computer's launch carries its Intern: checked once here,
        // sealed with the computer, created by the computer when it starts.
        let intern_launch = intern_launch(&body, intern)?;
        // Runtimes from before the rename advertise the legacy capability.
        if intern_launch.is_some()
            && !crate::model_catalog::runtime_capability_available(
                &self.pool,
                zuse_protocol::interns::legacy::LAUNCH_CAPABILITY,
            )
            .await?
            && !crate::model_catalog::runtime_capability_available(
                &self.pool,
                zuse_protocol::interns::LAUNCH_CAPABILITY,
            )
            .await?
        {
            return Err(ApiError::conflict("zapper_launch_runtime_required"));
        }
        let staged_checkpoint =
            body.purpose.as_deref() == Some(zuse_protocol::handoff::WORKSPACE_PURPOSE);
        let checkpoint_import =
            body.purpose.as_deref() == Some(zuse_protocol::handoff::WORKSPACE_MOVE_PURPOSE);
        let handoff = staged_checkpoint || checkpoint_import;
        if handoff
            && (slack.is_some()
                || source_fence.is_some()
                || automation_author.is_some()
                || access.membership.is_none())
        {
            return Err(ApiError::forbidden("workspace_handoff_requires_membership"));
        }
        if staged_checkpoint
            && (body
                .first_message
                .as_deref()
                .is_none_or(|message| message.trim().is_empty())
                || !body
                    .attachments
                    .iter()
                    .any(|asset| asset.mime_type == "application/zip")
                    && !body
                        .pending_attachments
                        .iter()
                        .any(|asset| asset.mime_type == "application/zip"))
        {
            return Err(ApiError::bad_request(
                "workspace_handoff_checkpoint_required",
            ));
        }
        if checkpoint_import
            && (body.first_message.is_some()
                || !body.attachments.is_empty()
                || !body.pending_attachments.is_empty()
                || body.fork_source.is_some())
        {
            return Err(ApiError::bad_request("cloud_handoff_session_not_empty"));
        }
        if setup && slack.is_some() {
            return Err(ApiError::forbidden("machine_setup_requires_chat_access"));
        }
        // An accepted idempotent retry must return its original receipt even if
        // repository access later changed. Default admission preflights access;
        // the selected pilot gates repository access during task preparation.
        let github_authority = self
            .scope_authority
            .get()
            .and_then(|a| a.github.clone())
            .filter(|g| g.enabled(&access.owner_id));
        // The selected personal pilot admits compute locally. Repository access
        // remains gated by the fresh selected-user Git grant during preparation.
        let deferred_repository_access = self.fast_start_accounts.contains(&access.owner_id)
            && access.membership.is_none()
            && self.authority.is_some()
            && body.provider_id == "boxd"
            && body.agent == "codex"
            && body.agent_connection_id.is_some()
            && github_authority.is_some();
        let repository_authorization = if deferred_repository_access {
            None
        } else if let Some(github) = &github_authority {
            let prior:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_workspaces WHERE account_id=$1 AND idempotency_key=$2)").bind(&access.owner_id).bind(&body.idempotency_key).fetch_one(&self.pool).await?;
            if prior {
                None
            } else if let Some(error) = self
                .staging_candidate
                .as_ref()
                .filter(|pin| pin.applies(&access.owner_id, &body.provider_id))
                .and_then(|pin| pin.require_actor(&access.actor.account_id).err())
            {
                // Reject a nonselected pilot actor without a GitHub HTTP call.
                // Carry the error until locked idempotency resolution: an already
                // admitted matching request must still return its original receipt.
                Some(Err(error))
            } else {
                self.scope_admission(access).await?;
                let url:Option<String>=sqlx::query_scalar("SELECT repository_url FROM api_cloud_projects WHERE account_id=$1 AND project_id=$2 AND included=true").bind(&access.owner_id).bind(&body.project_id).fetch_optional(&self.pool).await?;
                // Carry a failed observation until AFTER the locked idempotency
                // lookup below. A concurrently admitted/lost-response request
                // must still resolve to its original task instead of a fresh error.
                Some(match url {
                    Some(url) => {
                        github
                            .authorize_repository(&access.owner_id, &access.actor.account_id, &url)
                            .await
                    }
                    None => Err(ApiError::not_found("cloud_project_not_found")),
                })
            }
        } else {
            None
        };
        if access.membership.is_some() && self.authority.is_none() {
            return Err(ApiError::conflict("workspace_runtime_update_required"));
        }
        self.scope_admission(access).await?;
        if self.authority.is_none() {
            if body.provider_id != "boxd" {
                return Err(ApiError::bad_request("cloud_provider_unavailable"));
            }
            if body.size_id.as_deref().is_some_and(|s| s != "default") {
                return Err(ApiError::bad_request("cloud_size_unavailable"));
            }
        }
        let owner = &access.owner_id;
        if self.authority.is_some() && body.agent_connection_id.is_none() && !credits {
            return Err(ApiError::conflict("agent_connection_required"));
        }
        let body_digest = self.master.digest_api(
            &if slack.is_some() {
                format!("rust-slack-workspace-create:{owner}")
            } else if access.membership.is_some() {
                format!(
                    "rust-workspace-create:{owner}:actor:{}",
                    access.actor.account_id
                )
            } else {
                format!("rust-workspace-create:{owner}")
            },
            &serde_json::to_string(&body)
                .map_err(|_| ApiError::bad_request("invalid_cloud_workspace_request"))?,
        );
        // An agent's thread is the request it asked for. What the server
        // derived from its source may differ by the time it is retried.
        let digest = source_fence
            .as_ref()
            .map_or_else(|| body_digest.clone(), |fence| fence.request_digest.clone());
        let intern_thread = source_fence
            .as_ref()
            .and_then(|fence| fence.intern_thread)
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ApiError::bad_request("zapper_thread_invalid"))?;
        let batched = self.authority.is_some() && self.admission_batch_available().await?;
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await?;
        if let Some(fence) = source_fence {
            // Deletion takes the account admission lock before the source
            // ownership fence. Keep that order for delegated creation too.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("cloud-create:{owner}"))
                .execute(&mut *tx)
                .await?;
            self.orchestration_creation_fence_tx(&mut tx, access, fence)
                .await?;
        }
        if body.idempotency_key.starts_with("automation:") {
            // Cancellation and creation must inspect the tombstone under the
            // same lock, including the newer batched admission path.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("cloud-create:{owner}"))
                .execute(&mut *tx)
                .await?;
            self.automation_launch_fence(&mut tx, owner, &body.idempotency_key)
                .await?;
        }
        let facts = if batched {
            Some(
                self.read_admission_batch_tx(&mut tx, access, &body, now)
                    .await?,
            )
        } else {
            None
        };
        let prior = if let Some(facts) = &facts {
            if facts.get("deleted") == true {
                return Err(ApiError::conflict("cloud_workspace_deleted"));
            }
            facts.optional("prior")
        } else {
            // Serializes idempotency and branch admission with other Rust creates for this account.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("cloud-create:{owner}"))
                .execute(&mut *tx)
                .await?;
            let tombstones: bool = crate::db::schema::present_in(
                &mut *tx,
                "SELECT to_regclass('zuse_rust_deletions') IS NOT NULL",
            )
            .await?;
            if tombstones {
                let deleted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_deletions WHERE account_id=$1 AND idempotency_digest=$2 AND (expires_at IS NULL OR expires_at>$3))").bind(owner).bind(self.delete_idempotency(owner,&body.idempotency_key)).bind(now).fetch_one(&mut *tx).await?;
                if deleted {
                    return Err(ApiError::conflict("cloud_workspace_deleted"));
                }
            }
            let prior:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE account_id=$1 AND idempotency_key=$2").bind(owner).bind(&body.idempotency_key).fetch_optional(&mut *tx).await?;
            prior
        };
        if let Some(row) = prior {
            // Threads created before 2026-12-24 recorded the derived body;
            // remove `body_digest` here once no retry of one can still come.
            let recorded = &row["request_config"]["rustCreateRequestDigest"];
            if (*recorded != digest && *recorded != body_digest)
                || (access.membership.is_some()
                    && row["request_config"]["rustActorId"].as_str()
                        != Some(access.actor.account_id.as_str()))
            {
                return Err(ApiError::conflict("cloud_workspace_idempotency_conflict"));
            }
            return Ok((create_response(row), false));
        }
        crate::billing::workspace_plan::require_plan(&mut *tx, owner, now).await?;
        if credits {
            self.require_managed_inference_tx(&mut tx, owner, now)
                .await?;
        }
        let repository_authorization = repository_authorization.transpose()?;
        // Rollback may disable new version-two creation without stranding
        // existing tasks or their idempotent creation receipts.
        if body.initial_message_delivery.as_deref()
            == Some(zuse_protocol::cloud_task_commands::MODE)
            && !self.command_admission_creation
        {
            return Err(ApiError::conflict(
                "cloud_task_command_admission_unavailable",
            ));
        }
        if facts.is_none() {
            crate::images::deletion::snapshot_read_guard(&mut tx, owner, None).await?;
        }
        let candidate_pin = self
            .staging_candidate
            .as_ref()
            .filter(|p| p.applies(owner, &body.provider_id));
        if let Some(pin) = candidate_pin {
            pin.require_actor(&access.actor.account_id)?;
            if pin.expires_at <= now {
                return Err(ApiError::conflict("staging_managed_base_candidate_expired"));
            }
            // The account admission lock is already held. Count retained pilot
            // computers under a fresh snapshot; a failed first task is preserved.
            let count:i64=sqlx::query_scalar("SELECT count(*) FROM api_cloud_workspaces WHERE account_id=$1 AND state<>'deleted' AND request_config ? 'managedCandidateSha256'").bind(owner).fetch_one(&mut *tx).await?;
            if pin.computer_limit().is_some_and(|limit| count >= limit) {
                return Err(ApiError::conflict("staging_candidate_computer_limit"));
            }
        }
        let cache_pilot = crate::project_caches::pilot::current(now)?;
        if let Some(authority) = &cache_pilot {
            if authority.pilot.owner_id != owner.as_str()
                || authority.pilot.actor_id != access.actor.account_id
            {
                return Err(ApiError::forbidden("staging_project_cache_pilot_fenced"));
            }
            if !self.project_cache_control.available_tx(&mut tx).await? {
                return Err(ApiError::unavailable("project_cache_schema_not_ready"));
            }
            authority.candidate_tx(&mut tx, now).await?;
            crate::project_caches::pilot::capacity_tx(&mut tx, None).await?;
        }
        let staging_allowance = candidate_pin.is_some_and(|p| p.allow_staging_compute);
        let entitled = if let Some(facts) = &facts {
            facts.get("entitled") == true
        } else {
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND kind='cloud-workspace' AND (status IN ('active','grace') OR (status='ended' AND paid_through>$2)) AND (paid_through IS NULL OR paid_through>$2))").bind(owner).bind(now).fetch_one(&mut *tx).await?
        };
        if !entitled && !staging_allowance {
            return Err(ApiError::forbidden("cloud_entitlement_required"));
        }
        let mut connection_owner = None;
        let mut advertised = None;
        if let Some(connection) = &body.agent_connection_id {
            let agent = if matches!(body.agent.as_str(), "claude" | "claude-code") {
                "claude"
            } else {
                body.agent.as_str()
            };
            let selected = if let Some(facts) = &facts {
                facts.get("connectionOwner").as_str().map(str::to_owned)
            } else {
                sqlx::query_scalar("SELECT owner_id FROM cloud_agent_connections WHERE owner_id IN ($1,$2) AND connection_id=$3 AND agent=$4 AND state='connected'").bind(owner).bind(&access.actor.account_id).bind(connection).bind(agent).fetch_optional(&mut *tx).await?
            };
            let selected =
                selected.ok_or_else(|| ApiError::conflict("agent_connection_required"))?;
            // The starter's own connection in this workspace, or a shared one.
            let member =
                crate::connections::connection_member(&mut *tx, &selected, connection).await?;
            if !crate::connections::connection_usable(
                agent,
                &selected,
                member.as_deref(),
                owner,
                &access.actor.account_id,
            ) {
                return Err(crate::connections::not_usable(agent));
            }
            if native.is_some() {
                agents::require_native_model_policy(
                    &mut tx,
                    owner,
                    &selected,
                    connection,
                    &body.model,
                )
                .await?;
            }
            // What the agent advertised on this account's computers, so a
            // chat launched on one of those models seals its real name. Read
            // outside the transaction: a failed read only means the curated
            // list applies, and must not abort the creation.
            if agent == "antigravity" {
                advertised =
                    crate::connections::advertised::read(&self.pool, &selected, connection, agent)
                        .await
                        .ok()
                        .flatten();
            }
            connection_owner = Some(selected);
        }
        if !staging_allowance {
            crate::billing::require_hosted_creation_capacity(&mut tx, owner, now).await?;
            if let Some(facts) = &facts {
                crate::billing::require_hosted_capability(&mut tx, owner, now).await?;
                crate::billing::validate_capacity_snapshot(
                    facts.optional("billingPeriod"),
                    facts.get("billingTotals"),
                )?;
            } else {
                crate::billing::require_capacity(&mut tx, owner, now).await?;
            }
            // A workspace member at their own monthly limit cannot start computers.
            crate::billing::require_member_capacity(
                &mut tx,
                owner,
                access.membership.as_ref().map(|m| m.id.as_str()),
                now,
            )
            .await?;
            let plan = if let Some(facts) = &facts {
                facts
                    .optional("billingPeriod")
                    .as_ref()
                    .and_then(crate::billing::plans::period_plan)
            } else {
                crate::billing::plans::current_plan(&mut *tx, owner, now).await?
            };
            crate::billing::plans::size_allowed(
                plan,
                body.size_id.as_deref().unwrap_or("default"),
            )?;
        }
        let project = if let Some(facts) = &facts {
            facts.optional("project")
        } else {
            sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_projects p WHERE project_id=$1 AND account_id=$2 AND included=true FOR SHARE").bind(&body.project_id).bind(owner).fetch_optional(&mut *tx).await?
        };
        let project = project.ok_or_else(|| ApiError::not_found("cloud_project_not_found"))?;
        if let (Some(github), Some(authorization)) = (&github_authority, &repository_authorization)
        {
            github
                .revalidate_repository(
                    &mut tx,
                    authorization,
                    required(&project, "repository_url")?,
                )
                .await?;
        }
        let github_enabled = self
            .scope_authority
            .get()
            .and_then(|authority| authority.github.as_ref())
            .is_some_and(|g| g.enabled(owner));
        let build: Option<Value> = if self.authority.is_some() {
            None
        } else {
            sqlx::query_scalar("SELECT to_jsonb(b) FROM api_cloud_project_builds b WHERE account_id=$1 AND provider=$2 AND state='ready' AND (settings->>'rustRuntimeCheckoutProjectId'=$3 OR settings->'rustRuntimeRepositoryLayouts' ? $3) AND NOT EXISTS(SELECT 1 FROM api_cloud_snapshots s WHERE (s.provider=b.provider OR (b.provider='boxd' AND s.provider='box')) AND s.snapshot_id=b.snapshot_id AND s.state IN ('deleting','deleted')) ORDER BY updated_at DESC,build_id DESC LIMIT 1 FOR SHARE")
            .bind(owner).bind(&body.provider_id).bind(&body.project_id).fetch_optional(&mut *tx).await?
        };
        // Legacy account images have no certified selected-connection/harness contract.
        // The authority path uses a managed release until project caches carry that
        // release identity and their own compatible preparation attestation.
        let build = match build.filter(|_| project["state"] == "ready" && self.authority.is_none())
        {
            Some(build) => build,
            None if self.authority.is_some() && (body.agent_connection_id.is_some() || credits) => {
                if project["visibility"] != "public" && !github_enabled {
                    return Err(ApiError::conflict("github_runtime_credentials_required"));
                }
                if let Some(facts) = &facts {
                    let records = facts
                        .get("bases")
                        .as_array()
                        .ok_or_else(|| ApiError::unavailable("cloud_admission_read_invalid"))?;
                    if let Some(pin) = candidate_pin {
                        let row = records.first().ok_or_else(|| {
                            ApiError::conflict("staging_managed_base_candidate_unavailable")
                        })?;
                        pin.source_from_locked_record(
                            row,
                            owner,
                            &body.provider_id,
                            &body.agent,
                            &body.model,
                            body.size_id.as_deref().unwrap_or("default"),
                            owner.starts_with("organization:"),
                            now,
                        )?
                    } else {
                        crate::managed_bases::source_from_locked_records(
                            records,
                            &body.provider_id,
                            &body.agent,
                            &body.model,
                            body.size_id.as_deref().unwrap_or("default"),
                            owner.starts_with("organization:"),
                        )?
                    }
                } else {
                    crate::managed_bases::candidate::source_for(
                        &mut tx,
                        self.staging_candidate.as_deref(),
                        owner,
                        &body.provider_id,
                        &body.agent,
                        &body.model,
                        body.size_id.as_deref().unwrap_or("default"),
                        owner.starts_with("organization:"),
                        now,
                    )
                    .await?
                }
            }
            None => return Err(ApiError::conflict("cloud_project_not_ready")),
        };
        // The account's user image (built from its setup script) replaces the
        // managed base snapshot when one is ready on a still-verified base. A
        // staging-pinned owner gets an image only when it was built on exactly
        // the pinned base, so the pin still decides the base.
        let pinned =
            candidate_pin.is_some() || !build["settings"]["managedCandidateSha256"].is_null();
        let (build, user_image) = if self.authority.is_some()
            && build["settings"]["managedReleaseId"].is_string()
            && self.user_image_control.available().await?
        {
            let size = body.size_id.as_deref().unwrap_or("default");
            let organization = owner.starts_with("organization:");
            match crate::project_caches::user_images::selection::for_new_computer_tx(
                &mut tx,
                owner,
                &body.provider_id,
                &build,
                pinned,
                |base| {
                    crate::managed_bases::source_from_locked_records(
                        std::slice::from_ref(base),
                        &body.provider_id,
                        &body.agent,
                        &body.model,
                        size,
                        organization,
                    )
                },
                now,
            )
            .await?
            {
                Some((build, hit)) => (build, Some(hit)),
                None => (build, None),
            }
        } else {
            (build, None)
        };
        let managed = build["settings"]["managedReleaseId"].is_string();
        let server_admitted = body.initial_message_delivery.as_deref()
            == Some(zuse_protocol::cloud_task_commands::MODE);
        if server_admitted
            && (!managed
                || facts.is_none()
                || build["settings"]["rustCommandAdmissionVersion"]
                    != zuse_protocol::cloud_task_commands::VERSION
                || !self.task_command_creation_available().await?)
        {
            return Err(ApiError::conflict(
                "cloud_task_command_admission_unavailable",
            ));
        }
        let LaunchCredits {
            catalog: inference_catalog,
            unread: credits_unread,
        } = if server_admitted && build["settings"]["rustManagedInferenceVersion"] == 1 {
            match self.inference.get() {
                Some(inference) => inference.launch_catalog(&mut tx, owner).await?,
                None => Default::default(),
            }
        } else {
            Default::default()
        };
        if credits
            && inference_catalog
                .as_ref()
                .and_then(|catalog| catalog.resolve_model(&body.model))
                .is_none()
        {
            return Err(if credits_unread {
                ApiError::unavailable(zuse_protocol::thread_launch::UNREAD)
            } else {
                ApiError::forbidden("managed_inference_not_enabled")
            });
        }
        if access.membership.is_some() && build["settings"]["rustOrganizationExecutionVersion"] != 1
        {
            return Err(ApiError::conflict("workspace_runtime_update_required"));
        }
        let github_user_id = if github_enabled {
            if let Some(facts) = &facts {
                facts.get("githubUserId").as_i64().filter(|id| *id > 0)
            } else {
                sqlx::query_scalar::<_,Option<i64>>("SELECT github_user_id FROM zuse_rust_github_users WHERE actor_id=$1 AND state='connected' AND NOT refresh_uncertain").bind(&access.actor.account_id).fetch_optional(&mut *tx).await?.flatten().filter(|id|*id>0)
            }
        } else {
            None
        };
        let git_brokered =
            github_user_id.is_some() && build["settings"]["rustGithubCredentialsVersion"] == 1;
        // Where GitHub is configured, every computer uses the connected GitHub
        // identity for Git and PRs. A deployment without it has no identity to
        // require; its computers keep unbrokered Git.
        if github_enabled && !git_brokered {
            return Err(ApiError::conflict("github_runtime_credentials_required"));
        }

        let environment = if self.authority.is_some() || body.environment_revision.is_some() {
            let record: Option<(i64, Value)> = if let Some(facts) = &facts {
                let row = facts
                    .optional("environment")
                    .map(|v| {
                        v["revision"]
                            .as_i64()
                            .map(|revision| (revision, v["recipe"].clone()))
                            .ok_or_else(|| ApiError::unavailable("cloud_admission_read_invalid"))
                    })
                    .transpose()?;
                if body
                    .environment_revision
                    .is_some_and(|revision| revision > 0)
                    && row.is_none()
                {
                    return Err(ApiError::conflict("environment_revision_not_found"));
                }
                row
            } else if let Some(revision) = body.environment_revision {
                if revision == 0 {
                    None
                } else {
                    let row = sqlx::query_as("SELECT revision,recipe FROM cloud_environment_versions WHERE owner_id=$1 AND project_id=$2 AND revision=$3")
                        .bind(owner).bind(&body.project_id).bind(revision).fetch_optional(&mut *tx).await?;
                    if row.is_none() {
                        return Err(ApiError::conflict("environment_revision_not_found"));
                    }
                    row
                }
            } else {
                sqlx::query_as("SELECT revision,recipe FROM cloud_environment_versions WHERE owner_id=$1 AND project_id=$2 ORDER BY revision DESC LIMIT 1")
                    .bind(owner).bind(&body.project_id).fetch_optional(&mut *tx).await?
            };
            if build["settings"]["rustEnvironmentRecipeVersion"] != 1 {
                return Err(ApiError::conflict("environment_runtime_update_required"));
            }
            let (revision, recipe) = record.unwrap_or((
                0,
                serde_json::to_value(zuse_protocol::cloud_computers::EnvironmentRecipe::default())
                    .expect("default recipe serializes"),
            ));
            let parsed: zuse_protocol::cloud_computers::EnvironmentRecipe =
                serde_json::from_value(recipe.clone())
                    .map_err(|_| ApiError::conflict("environment_recipe_invalid"))?;
            parsed.validate().map_err(ApiError::bad_request)?;
            Some((revision, recipe))
        } else {
            None
        };
        let mut workload_bindings = std::collections::BTreeSet::new();
        for id in body.secret_bindings.as_deref().unwrap_or_default() {
            workload_bindings.insert(id.clone());
        }
        for binding in project["secret_bindings"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(
                environment
                    .as_ref()
                    .and_then(|(_, recipe)| recipe["secretBindings"].as_array())
                    .into_iter()
                    .flatten(),
            )
        {
            workload_bindings.insert(
                binding
                    .as_str()
                    .ok_or_else(|| ApiError::conflict("invalid_workload_secret_binding"))?
                    .to_owned(),
            );
        }
        let mut workload_bindings = workload_bindings.into_iter().collect::<Vec<_>>();
        if !workload_bindings.is_empty() {
            if !managed || build["settings"]["rustWorkloadSecretsVersion"] != 1 {
                return Err(ApiError::conflict(
                    "workload_secret_runtime_update_required",
                ));
            }
            if let Some(facts) = &facts {
                self.validate_workload_binding_rows(
                    owner,
                    &body.project_id,
                    &workload_bindings,
                    facts
                        .get("secretRows")
                        .as_array()
                        .ok_or_else(|| ApiError::unavailable("cloud_admission_read_invalid"))?,
                )?;
            } else {
                self.validate_workload_bindings_tx(
                    &mut tx,
                    owner,
                    &body.project_id,
                    &workload_bindings,
                )
                .await?;
            }
        }
        // The creator's personal secrets reach only this creator's chats. Shared
        // bindings stay; the grant prefers the creator's value for a name both
        // have. Runtimes without workload secrets simply don't get them.
        if let Some(member) = &access.membership
            && managed
            && build["settings"]["rustWorkloadSecretsVersion"] == 1
        {
            workload_bindings.extend(
                self.personal_workload_bindings_tx(&mut tx, owner, &body.project_id, &member.id)
                    .await?,
            );
            workload_bindings.truncate(64);
        }
        if slack.is_some()
            && build["settings"]["rustSlackVersion"].as_u64().unwrap_or(0)
                < if access.membership.is_some() { 2 } else { 1 }
        {
            return Err(ApiError::conflict("slack_runtime_update_required"));
        }
        if (body.reasoning.is_some() || !body.model_options.is_empty())
            && build["settings"]["rustLaunchModelConfigVersion"] != 1
        {
            return Err(ApiError::conflict(
                "cloud_model_configuration_runtime_update_required",
            ));
        }
        let layout = build["settings"]["rustRuntimeRepositoryLayouts"].get(&body.project_id);
        if let Some(layout) = layout {
            let cache = layout["cachePath"]
                .as_str()
                .ok_or_else(|| ApiError::conflict("cloud_project_runtime_update_required"))?;
            let commit = layout["sourceCommit"].as_str().unwrap_or("");
            let expected = format!(
                "/home/repos/{:x}.git",
                sha2::Sha256::digest(
                    project["repository_identity"]
                        .as_str()
                        .unwrap_or("")
                        .as_bytes()
                )
            );
            if cache != expected
                || !matches!(commit.len(), 40 | 64)
                || !commit.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(ApiError::conflict("cloud_project_runtime_update_required"));
            }
        }
        // Accept only attested Rust layouts, including legacy single-project images.
        if build["settings"]["runtimeRpcProtocol"] != zuse_protocol::cloud_gateway::RUST_RPC
            || build["settings"]["rustRuntimeStorageFormat"]
                != zuse_protocol::cloud::RUST_RUNTIME_STORAGE_FORMAT
            || build["settings"]["rustSessionCommandVersion"] != 1
            || (!managed
                && layout.is_none()
                && build["settings"]["rustRuntimeCheckoutProjectId"] != body.project_id)
            || super::resolver::connection_id(&build["settings"]).is_some()
        {
            return Err(ApiError::conflict("cloud_project_runtime_update_required"));
        }
        let brokered = build["settings"]["providerAuthDeliveryVersion"] == 1;
        let codex_subscription =
            build["settings"]["providers"]
                .as_array()
                .is_some_and(|providers| {
                    providers
                        .iter()
                        .any(|p| p["providerId"] == "codex" && p["method"] == "subscription")
                });
        let codex_brokered =
            build["settings"]["codexAuthDeliveryVersion"] == 1 && codex_subscription;
        if brokered && body.agent == "codex" && codex_subscription && !codex_brokered {
            return Err(ApiError::conflict("runtime_provider_auth_adapter_required"));
        }
        if !credits
            && (brokered || codex_brokered)
            && body.agent_connection_id.is_none()
            && (self.grant_issuer.is_none()
                || !matches!(body.agent.as_str(), "claude" | "claude-code" | "codex"))
        {
            return Err(ApiError::conflict("runtime_provider_auth_adapter_required"));
        }
        let snapshot = build["snapshot_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::conflict("cloud_project_not_ready"))?;
        // A cache is optional and usable only after its separate runtime/provider
        // certification. Candidate or mutable-ref requests retain managed-base boot.
        // A setup chat edits the account's image, so it boots that image.
        let project_cache = if managed
            && !setup
            && workload_bindings.is_empty()
            && project["visibility"] == "public"
            && build["settings"]["managedCandidateSha256"].is_null()
            && matches!(body.base_ref.len(), 40 | 64)
            && body
                .base_ref
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && self.project_cache_control.available_tx(&mut tx).await?
        {
            if let (Some((_, recipe)), Some(release), Some(repository)) = (
                environment.as_ref(),
                build["settings"]["managedReleaseId"].as_str(),
                project["repository_identity"].as_str(),
            ) {
                crate::project_caches::selection::for_new_task_tx(
                    &mut tx,
                    owner,
                    &body.project_id,
                    repository,
                    &body.provider_id,
                    release,
                    snapshot,
                    &body.base_ref,
                    recipe,
                )
                .await?
            } else {
                None
            }
        } else {
            None
        };
        // A project cache is built from the managed base and wins over it.
        let user_image = user_image.filter(|_| project_cache.is_none());
        let selected_snapshot = project_cache
            .as_ref()
            .map(|hit| hit.artifact_id.as_str())
            .or(user_image.as_ref().map(|hit| hit.artifact_id.as_str()))
            .unwrap_or(snapshot);
        let staging: bool = if facts.is_some() {
            true
        } else {
            crate::db::schema::present_in(
                &mut *tx,
                "SELECT to_regclass('zuse_rust_launch_staging') IS NOT NULL",
            )
            .await?
        };
        let staged: Option<(String, i64)> = if let Some(facts) = &facts {
            facts
                .optional("staging")
                .map(|v| {
                    Ok::<_, ApiError>((
                        v["workspace_id"]
                            .as_str()
                            .ok_or_else(|| ApiError::unavailable("cloud_admission_read_invalid"))?
                            .to_owned(),
                        v["expires_at"]
                            .as_i64()
                            .ok_or_else(|| ApiError::unavailable("cloud_admission_read_invalid"))?,
                    ))
                })
                .transpose()?
        } else if staging {
            sqlx::query_as("SELECT workspace_id,expires_at FROM zuse_rust_launch_staging WHERE account_id=$1 AND idempotency_digest=$2 FOR UPDATE").bind(owner).bind(self.launch_idempotency(access,&body.idempotency_key)).fetch_optional(&mut *tx).await?
        } else {
            None
        };
        if staged.as_ref().is_some_and(|(_, expiry)| *expiry <= now) {
            return Err(ApiError::conflict("cloud_launch_upload_expired"));
        }
        let id = staged.map(|(id, _)| id).unwrap_or_else(|| {
            facts
                .as_ref()
                .and_then(|f| f.get("workspaceId").as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("workspace_{}", uuid::Uuid::new_v4().simple()))
        });
        if !body.attachments.is_empty() {
            if !staging {
                return Err(ApiError::unavailable("cloud_launch_asset_schema_not_ready"));
            }
            if build["settings"]["rustLaunchAssetsVersion"] != 1 {
                return Err(ApiError::conflict(
                    "cloud_launch_attachments_runtime_update_required",
                ));
            }
            if let Some(facts) = &facts {
                self.verify_launch_asset_rows(
                    owner,
                    &id,
                    &body.attachments,
                    facts
                        .get("assetRows")
                        .as_array()
                        .ok_or_else(|| ApiError::unavailable("cloud_admission_read_invalid"))?,
                )?;
            } else {
                self.verify_launch_assets(&mut tx, owner, &id, &body.attachments)
                    .await?;
            }
        }
        // Files still uploading join the first turn under the ids their
        // commit will have; the mailbox holds the turn until they are ready.
        let pending = body
            .pending_attachments
            .iter()
            .map(|file| {
                Ok(zuse_protocol::cloud_assets::Asset {
                    asset_id: self.asset_id(owner, &id, &file.upload_id)?,
                    mime_type: file.mime_type.clone(),
                    original_name: file.original_name.clone(),
                    size_bytes: file.size_bytes,
                    sha256: file.sha256.clone(),
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        if !pending.is_empty() {
            if !server_admitted
                || facts.is_none()
                || !staging
                || !self.launch_attachment_hold_ready(&mut tx).await?
            {
                return Err(ApiError::unavailable(
                    "cloud_launch_attachment_hold_unavailable",
                ));
            }
            if build["settings"]["rustLaunchAssetsVersion"] != 1 {
                return Err(ApiError::conflict(
                    "cloud_launch_attachments_runtime_update_required",
                ));
            }
        }
        let launch_assets: Vec<_> = body
            .attachments
            .iter()
            .chain(pending.iter())
            .cloned()
            .collect();
        // One description per file: a pending upload can't also be named
        // among the committed ones.
        let mut ids = std::collections::HashSet::new();
        if !launch_assets
            .iter()
            .all(|asset| ids.insert(&asset.asset_id))
        {
            return Err(ApiError::bad_request("invalid_launch_attachments"));
        }
        let chat = format!("chat_{}", uuid::Uuid::new_v4());
        let session = format!("s_{}", uuid::Uuid::new_v4());
        let branch = body
            .branch
            .clone()
            .unwrap_or_else(|| format!("cloud-{}", &id[10..22]));
        let in_use = if let Some(facts) = &facts {
            facts.get("branchInUse") == true
        } else {
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_workspaces WHERE project_id=$1 AND branch=$2 AND state<>'deleted')").bind(&body.project_id).bind(&branch).fetch_one(&mut *tx).await?
        };
        if in_use {
            return Err(ApiError::conflict("cloud_branch_in_use"));
        }
        let command = super::launch_command_id(&id);
        let turn = super::launch_turn_id(&id);
        // A Slack chat is named for the request as its sender wrote it, not
        // the attributed prompt around it.
        let slack_request = slack.and_then(|slack| slack.request).filter(|_| {
            body.initial_message_delivery.as_deref()
                == Some(zuse_protocol::cloud_task_commands::MODE)
        });
        let title = match slack_request {
            Some(zuse_protocol::slack::MessageSource::Slack { text, .. }) => {
                launch_title(Some(text), &branch)
            }
            _ => launch_title(body.first_message.as_deref(), &branch),
        };
        let mut intent = json!({"commandId":command,"turnId":turn,"title":title,"agent":body.agent,"model":body.model,"permissions":body.permissions.clone().unwrap_or_default(),"runtimeMode":body.runtime_mode.unwrap_or(CloudRuntimeMode::ApprovalRequired)});
        if let Some(reasoning) = body.reasoning {
            intent["reasoning"] = json!(reasoning);
        }
        if !body.model_options.is_empty() {
            intent["modelOptions"] = json!(body.model_options);
        }
        if !launch_assets.is_empty() {
            intent["attachments"] = json!(launch_assets);
        }
        let mailbox =
            server_admitted || body.initial_message_delivery.as_deref() == Some("mailbox-v1");
        let admitted_message = body.first_message.clone();
        if !mailbox && let Some(message) = body.first_message {
            intent["firstMessage"] = json!(message);
        }
        let ciphertext = self
            .master
            .seal(
                format!("zuse-cloud-workspace-launch-intent-v1\n{owner}\n{id}").as_bytes(),
                intent.to_string().as_bytes(),
            )
            .map_err(|_| ApiError::unavailable("cloud_workspace_launch_intent_unavailable"))?;
        let (_, wrapped) = self
            .master
            .create_transcript_key(owner, &id)
            .map_err(|_| ApiError::unavailable("cloud_transcript_key_unavailable"))?;
        let mut config = json!({"rustActorId":access.actor.account_id,"runtimeGeneration":1,"gatewayEpoch":1,"rustCreateRequestDigest":digest,"rustNativeTranscriptEnabled":self.transcript_objects.is_some(),"rustCommandMailboxEnabled":mailbox,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"title":title,"agent":body.agent,"initialTurnId":turn,"providerAuthMode":if brokered{"broker-v1"}else{"legacy-image"},"runtimeMode":intent["runtimeMode"],"permissions":intent["permissions"],"repositoryCache":"account-image","rustRepositoryCheckout":{"branch":branch,"baseRef":body.base_ref},"startupTimings":{"requestedAt":now}});
        if let Some(author) = automation_author {
            let name: String = author
                .chars()
                .filter(|c| !c.is_control())
                .take(160)
                .collect();
            config["automationAuthor"] = json!(format!("{name} (automation)"));
        }
        // Stored names stay the pre-rename ones: older servers, runtimes and
        // apps read them from this row and its bootstrap.
        if intern {
            config["computerPurpose"] = json!(zuse_protocol::interns::legacy::COMPUTER_PURPOSE);
        }
        // An Intern's thread computer is its Intern's from the first listing.
        if let Some(link) = intern_thread {
            config["computerPurpose"] =
                json!(zuse_protocol::interns::legacy::THREAD_COMPUTER_PURPOSE);
            // Named for its task, not the attributed first message.
            if let Some(name) = link["name"].as_str().filter(|n| !n.trim().is_empty()) {
                config["title"] = json!(name.chars().take(160).collect::<String>());
            }
            config[zuse_protocol::interns::legacy::THREAD_FIELD] = link;
        }
        if let Some(command) = intern_launch {
            config[zuse_protocol::interns::legacy::LAUNCH_KEY] = command;
        }
        if setup {
            config[zuse_protocol::machine_setup::BOOTSTRAP_FLAG] = json!(true);
        }
        if starts_alongside_checkout(managed, brokered, self.fast_start_accounts.contains(owner)) {
            config["rustFastStartVersion"] = json!(1);
        }
        if managed
            && crate::providers::manifest::by_name(&body.provider_id)
                .is_some_and(|m| m.guest_start())
        {
            // The first start waits inside the computer (allocation::guest_start).
            config[crate::runtime::allocation::guest_start::VERSION_KEY] = json!(1);
        }
        if let Some(authority) = &cache_pilot {
            if authority.pilot.project_id == body.project_id && body.provider_id == "boxd" {
                config["stagingProjectCachePilotSha256"] = json!(authority.pilot.fingerprint()?);
            }
        }
        if server_admitted {
            config["commandDeliveryMode"] = json!(zuse_protocol::cloud_task_commands::MODE);
            config["rustCommandAdmissionVersion"] =
                json!(zuse_protocol::cloud_task_commands::VERSION);
        }
        if deferred_repository_access {
            config["rustRepositoryAuthorizationMode"] = json!("preparation-v1");
        }
        if git_brokered {
            config["gitAuthMode"] = json!("broker-v1");
            config["rustGithubUserId"] = json!(github_user_id);
        }
        if let Some(catalog) = inference_catalog {
            config["rustManagedInferenceVersion"] = json!(1);
            config["managedInferenceCatalog"] = json!(catalog);
        }
        if let Some(owner) = connection_owner {
            config["agentConnectionOwnerId"] = json!(owner);
        }
        if let Some(models) = advertised {
            config["advertisedAgentModels"] = json!({ body.agent.as_str(): models });
        }
        if let Some(member) = &access.membership {
            config["rustOrganizationExecutionVersion"] = json!(1);
            // Private unless the workspace chose "Shared with the workspace
            // (read)" for new chats. The creator can change it afterwards.
            let audience =
                if !handoff && new_chats_shared(&mut *tx, &member.organization_id).await? {
                    "organization"
                } else {
                    "private"
                };
            config["sharingPolicy"] = json!({"audience":audience,"permission":"view","creatorSubject":access.actor.account_id,"creatorMembershipId":member.id,"grants":[],"revision":1});
        }
        if managed {
            if build["settings"]["rustGithubCliVersion"] == 1 {
                config["rustGithubCliVersion"] = json!(1);
            }
            if build["settings"]["rustRecreationVersion"] == 1 {
                config["rustRecreationVersion"] = json!(1);
            }
            if build["settings"]["rustRuntimeRepairVersion"] == 1 {
                config["rustRuntimeRepairVersion"] = json!(1);
            }
            if build["settings"]["rustRuntimeSupervisorVersion"] == 1 {
                config["rustRuntimeSupervisorVersion"] = json!(1);
            }
            if build["settings"]["rustToolOutputVersion"] == 1 {
                config["rustToolOutputVersion"] = json!(1);
            }
            if build["settings"]["rustMemorySleepVersion"] == 1 {
                config["rustMemorySleepVersion"] = json!(1);
            }
            config["rustProviderControllerVersion"] = json!(1);
            config["computerSizeId"] = json!(body.size_id.as_deref().unwrap_or("default"));
            config["rustPreparationVersion"] = json!(1);
            config["managedReleaseId"] = build["settings"]["managedReleaseId"].clone();
            for key in [
                "providerArtifactBinding",
                "initialRuntimeBootstrap",
                "managedCandidateSha256",
                "managedCandidateArtifactId",
                "managedBaseReadiness",
            ] {
                if !build["settings"][key].is_null() {
                    config[key] = build["settings"][key].clone();
                }
            }
            config["repositoryCache"] = json!("none");
            config["rustRepositoryCheckout"]["repositoryUrl"] = project["repository_url"].clone();
            config["rustRepositoryCheckout"]["fetchRemote"] = json!(true);
        }
        if let Some(hit) = &project_cache {
            config["rustProjectCache"] = hit.config();
            config["rustProjectCache"]["baseArtifactBinding"] =
                build["settings"]["providerArtifactBinding"].clone();
            config["repositoryCache"] = json!("project-environment-v1");
            config["rustRepositoryCheckout"]["sourceCommit"] = json!(body.base_ref);
            config["rustRepositoryCheckout"]["cachePath"] = json!(format!(
                "/opt/zuse/project-caches/{}/repository.git",
                hit.cache_key
            ));
            config["rustRepositoryCheckout"]["fetchRemote"] = json!(false);
            // Provider-specific bindings belong to the selected artifact itself.
            config
                .as_object_mut()
                .expect("config object")
                .remove("providerArtifactBinding");
            if let Some(binding) = &hit.artifact_binding {
                config["providerArtifactBinding"] = json!(binding);
            }
        }
        if let Some(hit) = &user_image {
            config["rustMachineImage"] = hit.config();
        }
        if let Some(provider) = native
            .and_then(|billing| billing.agent())
            .and_then(|agent| agents::agent(&agent))
        {
            config["nativeModelProvider"] = json!(provider);
        }
        // The Launch choice, decided above, kept with the chat so every later
        // reader (bootstrap after restarts, the picker, admission) reads it
        // instead of re-deriving it. `model` stays for older readers.
        config["model"] = json!(body.model);
        if let Some(choice) = &launch_choice {
            config[zuse_protocol::cloud_launch::LAUNCH_CHOICE_KEY] = json!(choice);
        }
        if let Some(connection) = &body.agent_connection_id {
            if !brokered {
                return Err(ApiError::conflict("runtime_provider_auth_adapter_required"));
            }
            config["agentConnectionId"] = json!(connection);
            if body.agent == "codex" {
                config["codexAuthMode"] = json!("broker-v1");
            }
        }
        if !workload_bindings.is_empty() {
            config["rustWorkloadSecretsVersion"] = json!(1);
            config["workloadSecretBindings"] = json!(workload_bindings);
        }
        if let Some((revision, recipe)) = environment {
            config["environmentRevision"] = json!(revision);
            config["environmentRecipe"] = recipe;
        }
        if codex_brokered {
            config["codexAuthMode"] = json!("broker-v1");
        }
        // The machine image already holds this repository at a recent commit:
        // the checkout starts from that copy and fetches only what changed,
        // through the same authenticated fetch a clone uses.
        if let Some(hit) = &user_image
            && managed
            && layout.is_none()
            && config["rustRepositoryCheckout"]["fetchRemote"] == true
            && let Some(baked) = project["repository_identity"]
                .as_str()
                .and_then(|identity| hit.repository(identity))
        {
            config["repositoryCache"] = json!("machine-image");
            config["rustRepositoryCheckout"]["cachePath"] = json!(baked.path);
            config["rustRepositoryCheckout"]["sourceCommit"] = json!(baked.commit);
        }
        if let Some(layout) = layout {
            config["rustRepositoryCheckout"]["cachePath"] = layout["cachePath"].clone();
            config["rustRepositoryCheckout"]["repositoryUrl"] = project["repository_url"].clone();
            config["rustRepositoryCheckout"]["sourceCommit"] = layout["sourceCommit"].clone();
            if project["visibility"] == "public"
                && build["settings"]["rustRepositoryFetchVersion"] == 1
            {
                config["rustRepositoryCheckout"]["fetchRemote"] = json!(true);
            }
        }
        if let Some(facts) = &facts {
            if facts
                .get("unavailableSnapshots")
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == snapshot))
            {
                return Err(ApiError::conflict("cloud_snapshot_unavailable"));
            }
            let mut admission = intent.clone();
            admission["firstMessage"] = json!(admitted_message);
            let mut plan = self.fresh_admission_plan(
                super::admission_batch::FreshAdmissionWrite {
                    workspace_id: id.clone(),
                    owner_id: owner.clone(),
                    project_id: body.project_id.clone(),
                    build_id: build["build_id"].as_str().map(str::to_owned),
                    managed_release_id: config["managedReleaseId"].as_str().map(str::to_owned),
                    provider: body.provider_id.clone(),
                    chat_id: chat,
                    session_id: session,
                    branch,
                    base_ref: body.base_ref.clone(),
                    wrapped_transcript_key: wrapped,
                    idempotency_key: body.idempotency_key.clone(),
                    request_config: config,
                    command_id: command,
                    turn_id: turn,
                    launch_ciphertext: ciphertext,
                    initial_task_command: None,
                    admission_ciphertext: String::new(),
                    launch_expires_at: now + 86_400_000,
                    operation_id: String::new(),
                    snapshot_id: selected_snapshot.to_owned(),
                    machine_name: String::new(),
                    storage_incarnation_id: String::new(),
                    sealed_boot_token: String::new(),
                    boot_token_hash: String::new(),
                    boot_expires_at: 0,
                    job_id: String::new(),
                    now,
                },
                &admission,
            )?;
            if server_admitted {
                let release_id = plan.request_config["managedReleaseId"]
                    .as_str()
                    .ok_or_else(|| ApiError::conflict("cloud_task_managed_policy_required"))?;
                let record = facts
                    .get("bases")
                    .as_array()
                    .and_then(|rows| rows.iter().find(|row| row["release_id"] == release_id))
                    .ok_or_else(|| ApiError::conflict("cloud_task_managed_policy_required"))?;
                let release = if plan.request_config["managedCandidateSha256"].is_string() {
                    &record["candidate_manifest"]
                } else {
                    &record["runtime_manifest"]
                };
                // The first message runs on the runtime the base boots. One
                // too old for this many files would refuse it only after the
                // computer started; refuse it now, while the draft is open.
                if zuse_protocol::cloud_task_commands::needs_message_attachments_capability(
                    launch_assets.len(),
                    launch_assets
                        .iter()
                        .fold(0usize, |sum, a| sum.saturating_add(a.size_bytes)),
                ) && !self
                    .runtime_takes_many_files(
                        &mut *tx,
                        release["manifest"]["commandAdmission"]["runtimeSha256"]
                            .as_str()
                            .unwrap_or_default(),
                    )
                    .await?
                {
                    return Err(ApiError::conflict(
                        zuse_protocol::cloud_assets::LAUNCH_LIMITED,
                    ));
                }
                // The Slack request keeps its Slack label when the runtime
                // this computer boots reads it; an older one gets the member.
                if let Some(request) = slack_request
                    && Self::runtime_release_has(
                        &mut *tx,
                        release["manifest"]["commandAdmission"]["runtimeSha256"]
                            .as_str()
                            .unwrap_or_default(),
                        zuse_protocol::cloud_task_commands::SLACK_SESSION_SOURCE_CAPABILITY,
                    )
                    .await?
                {
                    admission[zuse_protocol::cloud_task_commands::LAUNCH_SLACK_SOURCE] =
                        json!(request);
                }
                let initial_row = json!({"workspace_id":plan.workspace_id,"account_id":plan.owner_id,"chat_id":plan.chat_id,"initial_session_id":plan.session_id,"wrapped_transcript_key":plan.wrapped_transcript_key,"request_config":plan.request_config,"state":"provisioning","desired_state":"ready","runtime_state":"offline"});
                plan.initial_task_command = Some(self.prepare_initial_task_command(
                    &initial_row,
                    access,
                    &admission,
                    release,
                    now,
                )?);
            }
            let row = self.write_fresh_admission_batch_tx(&mut tx, &plan).await?;
            if !pending.is_empty() {
                self.reserve_pending_assets_tx(&mut tx, owner, &plan.workspace_id, &pending, now)
                    .await?;
            }
            if server_admitted && !launch_assets.is_empty() {
                // The first message's files are bound to its launch command.
                self.hold_assets_tx(
                    &mut tx,
                    &plan.workspace_id,
                    super::assets::Holder::Command {
                        session: &plan.session_id,
                        command: &plan.command_id,
                    },
                    &launch_assets,
                    now,
                )
                .await?;
            }
            tx.commit().await?;
            super::lifecycle::wakeup::send();
            return Ok((create_response(row), true));
        }
        // The legacy path remains usable before the additive managed-base migration.
        let (source_column, source_value) = if managed {
            (",managed_release_id", ",$12->>'managedReleaseId'")
        } else {
            ("", "")
        };
        let statement = format!(
            "INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,runtime_state,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,wrapped_transcript_key,idempotency_key,request_config,next_action_at,revision,created_at,updated_at,last_activity_at{source_column}) VALUES($1,$2,$3,$4,$5,'offline',$6,$7,$8,$9,'queued','ready','provisioning-queued',$10,$11,$12,$13,0,$13,$13,$13{source_value})"
        );
        sqlx::query(&statement)
            .bind(&id)
            .bind(owner)
            .bind(&body.project_id)
            .bind(build["build_id"].as_str())
            .bind(&body.provider_id)
            .bind(&chat)
            .bind(&session)
            .bind(&branch)
            .bind(&body.base_ref)
            .bind(wrapped)
            .bind(&body.idempotency_key)
            .bind(config)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO api_cloud_workspace_launch_intents(workspace_id,account_id,chat_id,session_id,turn_id,command_id,ciphertext,expires_at,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)").bind(&id).bind(owner).bind(&chat).bind(&session).bind(&turn).bind(&command).bind(ciphertext).bind(now+86_400_000).bind(now).execute(&mut *tx).await?;
        let mut admission = intent.clone();
        admission["firstMessage"] = json!(admitted_message);
        self.save_task_admission_tx(&mut tx, owner, &id, &session, &admission, now)
            .await?;
        sqlx::query("INSERT INTO zuse_rust_control_owners(resource_kind,resource_id,backend,generation,updated_at) VALUES('workspace',$1,'rust',1,$2)").bind(&id).bind(now).execute(&mut *tx).await?;
        self.queue_allocation_tx(&mut tx, &id, selected_snapshot, now)
            .await?;
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        super::lifecycle::wakeup::send();
        Ok((create_response(row), true))
    }
}
/// The chat's name until it is renamed: the first line of the first message
/// that has words, whitespace collapsed and capped at 80 characters. Pasted
/// blocks often open with blank lines or table padding, so the literal first
/// line is not enough. Only a message with no text falls back to the branch.
fn launch_title(first_message: Option<&str>, branch: &str) -> String {
    // A delegated thread is named for its task, never for the header that
    // tells its agent where the task came from.
    let text = first_message
        .map(zuse_protocol::presentation::intern_threads::without_delegation_header)
        .map(zuse_protocol::attachment_mentions::attachment_mention_prompt)
        .unwrap_or_default();
    let line = text
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|line| !line.is_empty());
    match line {
        None => branch.to_owned(),
        Some(line) if line.chars().count() > 80 => {
            format!("{}…", line.chars().take(77).collect::<String>().trim_end())
        }
        Some(line) => line,
    }
}
pub(super) fn create_response(row: Value) -> Value {
    let mailbox = row["request_config"]["rustCommandMailboxEnabled"] == true;
    let v2 =
        row["request_config"]["commandDeliveryMode"] == zuse_protocol::cloud_task_commands::MODE;
    let mut response = json!({"workspace":Workspace{row}.public()});
    response["chatId"] = response["workspace"]["chatId"].clone();
    response["initialSessionId"] = response["workspace"]["initialSessionId"].clone();
    if v2 {
        response["initialMessageDelivery"] = json!(zuse_protocol::cloud_task_commands::MODE);
        response["workspace"]["taskCommandCanEdit"] = json!(true);
    } else if mailbox {
        response["initialMessageDelivery"] = json!("mailbox-v1");
    }
    response
}

/// Task creation never enrolls a member or changes seats. Scope authorization has
/// already checked the fresh membership; pin the same actor on the task.
/// The workspace's "New chats start" setting: `true` when new chats are
/// readable by every chat-capable member. Missing settings (or schema) mean
/// private.
pub(crate) async fn new_chats_shared(
    connection: &mut sqlx::PgConnection,
    organization: &str,
) -> Result<bool, ApiError> {
    if !crate::db::schema::present_in(
        &mut *connection,
        "SELECT to_regclass('zuse_workspace_settings') IS NOT NULL",
    )
    .await?
    {
        return Ok(false);
    }
    let setting: Option<String> = sqlx::query_scalar(
        "SELECT new_chat_sharing FROM zuse_workspace_settings WHERE organization_id=$1",
    )
    .bind(organization)
    .fetch_optional(&mut *connection)
    .await?;
    Ok(setting.as_deref() == Some("workspace-view"))
}

pub(super) fn creation_actor_allowed(access: &Access) -> bool {
    match (&access.scope, &access.membership) {
        (crate::access::Scope::Personal, None) => access.owner_id == access.actor.account_id,
        (crate::access::Scope::Organization { organization_id }, Some(member)) => {
            access.owner_id == format!("organization:{organization_id}")
                && member.organization_id == *organization_id
                && member.user_id == access.actor.account_id
                && member.status == "active"
                && zuse_protocol::workspace_account::WorkspaceRole::parse(&member.role.slug)
                    .is_some_and(|role| role.can_run())
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "creation_purpose_tests.rs"]
mod purpose_tests;

/// The sealed Launch choice of an admitted create request. `None` only for
/// legacy-image launches, which carry no connection and no credits.
/// The Intern an Intern computer's launch carries, as sealed in its config.
/// Only an Intern computer carries one, and only a new Intern whose
/// coordinator runs on the computer's own launch model.
fn intern_launch(body: &CreateWorkspace, intern: bool) -> Result<Option<Value>, ApiError> {
    let Some(command) = &body.intern else {
        return Ok(None);
    };
    if !intern {
        return Err(ApiError::bad_request(
            "zapper_launch_requires_zapper_computer",
        ));
    }
    let agent = agent_id(&body.agent)
        .ok_or_else(|| ApiError::bad_request("cloud_task_agent_not_installed"))?;
    let options = body.model_options.clone().into_iter().collect();
    let coordinator = zuse_protocol::interns::InternModel::for_launch(agent, &body.model, &options);
    if let Some(code) = zuse_protocol::interns::launch_refusal(command, &coordinator) {
        return Err(ApiError::bad_request(code));
    }
    // Older runtimes parse the sealed command with its pre-rename fields.
    Ok(Some(zuse_protocol::interns::legacy::to_legacy_params(
        json!(command),
    )))
}

/// The harness a request's agent key names (`claude` is Claude Code).
fn agent_id(agent: &str) -> Option<zuse_protocol::HarnessId> {
    let agent = if agent == "claude" {
        "claude-code"
    } else {
        agent
    };
    zuse_protocol::HarnessId::try_from(agent.to_owned()).ok()
}

fn launch_choice(
    body: &CreateWorkspace,
    credits: bool,
) -> Result<Option<zuse_protocol::cloud_launch::LaunchChoice>, ApiError> {
    use zuse_protocol::cloud_launch::{LaunchChoice, Payer};
    let payer = match (&body.agent_connection_id, credits) {
        (Some(connection_id), false) => Payer::Connection {
            connection_id: connection_id.clone(),
        },
        (None, true) => Payer::Credits,
        _ => return Ok(None),
    };
    let agent = agent_id(&body.agent)
        .ok_or_else(|| ApiError::bad_request("cloud_task_agent_not_installed"))?;
    Ok(Some(LaunchChoice {
        agent,
        model: body.model.clone(),
        payer,
        reasoning: body.reasoning,
        model_options: body.model_options.clone().into_iter().collect(),
    }))
}
