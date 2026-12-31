//! Permanent deletion of one person's account, at their request.
//!
//! A request is durable before it is acknowledged. From then on the account's
//! tokens are refused, and a background pass removes what the account owns:
//! credentials and links, its subscription, its sign-in, its computers and
//! images, and finally its rows. Every step can run again, so a pass that
//! stops halfway is simply repeated until nothing is left.
//!
//! Team resources and subscriptions stay with the workspace. The member's
//! access and personal workspace data are removed before their sign-in.
//! Billing records and content-free tombstones stay too (see [`KEPT`]).
use crate::{
    access::{Access, Scope},
    auth::Principal,
    error::ApiError,
    routes::AppState,
    shared_chats::SharedChats,
};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use std::{sync::Arc, time::Duration};

pub const MIGRATION: &str = include_str!("../migrations/0065_account_deletions.sql");
/// Refused by [`crate::auth::Identity::verify`] once deletion is requested.
pub const DELETED: &str = "account_deleted";
/// The accounts among `accounts` whose deletion has been requested.
pub(crate) async fn deleted(
    db: &mut sqlx::PgConnection,
    accounts: &[&str],
) -> Result<Vec<String>, ApiError> {
    if !crate::db::schema::present_in(
        &mut *db,
        "SELECT to_regclass('zuse_rust_account_deletions') IS NOT NULL",
    )
    .await?
    {
        return Ok(vec![]);
    }
    Ok(sqlx::query_scalar(
        "SELECT account_id FROM zuse_rust_account_deletions WHERE account_id=ANY($1)",
    )
    .bind(accounts)
    .fetch_all(db)
    .await?)
}
/// Refuses work for a person whose deletion has been requested.
pub(crate) async fn ensure_active(
    db: &mut sqlx::PgConnection,
    account: &str,
) -> Result<(), ApiError> {
    if deleted(db, &[account]).await?.is_empty() {
        Ok(())
    } else {
        Err(ApiError::forbidden(DELETED))
    }
}
/// Serialize a new resource or upload grant with the account deletion request.
async fn lock_account(tx: &mut Transaction<'_, Postgres>, account: &str) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,65001))")
        .bind(account)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn lock_active_account(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
) -> Result<(), ApiError> {
    lock_account(tx, account).await?;
    ensure_active(tx, account).await
}

const CLAIM_MS: i64 = 300_000;
const IDLE: Duration = Duration::from_secs(3600);
/// Nothing is final sooner than this, so work already on its way when the
/// request arrived is seen and removed too.
const SETTLE_MS: i64 = 120_000;
/// Access tokens outlive a deleted sign-in by minutes; refuse them far longer.
const REFUSE_MS: i64 = 30 * 86_400_000;

/// Removed before anything else: what could still reach the account or start
/// new work for it.
pub(crate) const ACCESS: &[(&str, &str)] = &[
    ("api_devices", "account_id"),
    ("zuse_rust_progress_phones", "account_id"),
    ("zuse_rust_progress_reports", "account_id"),
    ("zuse_rust_progress_wakes", "account_id"),
    ("api_link_challenges", "account_id"),
    ("api_environment_credentials", "account_id"),
    ("api_bridge_tasks", "owner_id"),
    ("api_bridge_computers", "owner_id"),
    ("zuse_rust_automation_outbox", "account_id"),
    ("zuse_rust_automation_events", "account_id"),
    ("zuse_rust_automation_ingress", "account_id"),
    ("zuse_rust_automation_registrations", "account_id"),
    ("zuse_rust_automation_launch_cancellations", "account_id"),
    ("zuse_rust_slack_links", "actor_id"),
    ("zuse_rust_slack_pending", "actor_id"),
    ("zuse_rust_slack_members", "actor_id"),
    ("zuse_rust_slack_threads", "actor_id"),
    // Personal credentials are removed; workspace installations stay.
    ("zuse_rust_slack_zappers", "account_id"),
    ("zuse_rust_slack_installs", "scope_owner"),
    ("zuse_rust_discord_pairings", "actor_id"),
    ("zuse_rust_discord_pending", "actor_id"),
    ("zuse_rust_discord_members", "actor_id"),
    ("zuse_rust_discord_jobs", "account_id"),
    ("zuse_rust_discord_servers", "account_id"),
    ("zuse_rust_discord_bots", "account_id"),
    ("api_slack_members", "account_id"),
    ("api_slack_installations", "account_id"),
    ("cloud_machine_setup_proposals", "owner_id"),
    // Without a recipe or repositories the image worker retires every image.
    ("cloud_machine_versions", "owner_id"),
];

/// Removed last, once no computer, image or external grant needs them. Rows
/// that others reference come after the rows that reference them.
pub(crate) const RECORDS: &[(&str, &str)] = &[
    ("zuse_rust_signup_campaigns", "account_id"),
    ("zuse_drive_uploads", "owner_id"),
    ("zuse_drive_versions", "owner_id"),
    ("zuse_drive_items", "owner_id"),
    ("zuse_cloud_phones", "owner_id"),
    ("zuse_cloud_phone_settings", "owner_id"),
    ("zuse_rust_pull_request_inbox", "account_id"),
    ("zuse_rust_pull_request_mentions", "account_id"),
    ("zuse_rust_github_threads", "account_id"),
    ("zuse_rust_github_threads", "actor_id"),
    ("zuse_rust_pull_request_owners", "account_id"),
    ("zuse_rust_github_operations", "actor_id"),
    ("zuse_rust_github_operations", "owner_id"),
    ("zuse_rust_github_installations", "owner_id"),
    ("zuse_rust_github_scopes", "owner_id"),
    ("zuse_rust_github_users", "actor_id"),
    ("zuse_rust_chat_handoffs", "owner_id"),
    ("zuse_rust_computer_recreations", "owner_id"),
    ("zuse_rust_provider_grant_receipts", "owner_id"),
    ("zuse_rust_credential_rotations", "owner_id"),
    ("zuse_rust_workload_secrets", "owner_id"),
    ("zuse_rust_project_cache_operations", "owner_id"),
    ("zuse_rust_project_cache_entries", "owner_id"),
    ("zuse_rust_project_preparation_requests", "owner_id"),
    ("cloud_environment_versions", "owner_id"),
    ("cloud_machine_images", "owner_id"),
    ("zuse_rust_image_operations", "account_id"),
    ("cloud_auth_operations", "owner_id"),
    ("cloud_agent_connections", "owner_id"),
    ("zuse_plugin_attempts", "subject"),
    ("api_environments", "account_id"),
    ("api_bridge_request_ids", "owner_id"),
    ("api_cloud_auth_authorities", "account_id"),
    ("api_cloud_github_installations", "account_id"),
    ("zuse_rust_provider_connections", "account_id"),
    ("api_cloud_snapshot_leases", "account_id"),
    ("api_cloud_workspace_api_messages", "account_id"),
    ("api_cloud_workspace_launch_intents", "account_id"),
    ("api_github_enrollments", "account_id"),
    ("api_github_identities", "account_id"),
    ("zuse_rust_account_event_outbox", "owner_id"),
    ("zuse_rust_account_events", "owner_id"),
    ("zuse_rust_account_event_cursors", "owner_id"),
    ("zuse_workspace_personal_secrets", "user_id"),
    ("zuse_workspace_personal_machine", "user_id"),
    ("zuse_workspace_native_chats", "creator_user_id"),
];

/// Account-tied tables this never deletes from, and why. A test checks that
/// every account-tied table is in one of these lists.
#[cfg(test)]
const KEPT: &[&str] = &[
    // Money: charges, usage and what was paid for, kept for tax and disputes.
    "zuse_inference_requests",
    "api_entitlements",
    "api_stripe_customers",
    "api_cloud_trials",
    "api_cloud_billing_ledger",
    "api_cloud_billing_outbox",
    "api_cloud_billing_periods",
    "api_cloud_billing_reservations",
    "api_cloud_billing_usage",
    "api_cloud_model_usage",
    "api_cloud_member_limit_policies",
    "api_cloud_member_limits",
    "api_cloud_member_usage",
    "api_machines",
    "zuse_brokeboy_accounts",
    "zuse_brokeboy_checkout_requests",
    "zuse_brokeboy_agreement_changes",
    "zuse_brokeboy_workspace_agreements",
    "zuse_brokeboy_model_requests",
    "zuse_rust_project_cache_resources",
    // The unlimited add-on's Boundless user: account deletion deletes it
    // upstream first (`cancel_subscription`), clears its key and keeps the
    // row as a `deleted` tombstone; the sync jobs are that deletion's outbox.
    "zuse_boundless_accounts",
    "zuse_boundless_sync_jobs",
    // Which organization a legacy personal space moved into: billing follows
    // it, and the operator reverse reads it.
    "zuse_personal_workspace_migrations",
    // Content-free tombstones that billing rows reference; scrubbed below.
    "api_cloud_workspaces",
    "api_cloud_projects",
    "api_cloud_project_builds",
    "zuse_rust_deletions",
    // Cleanup of remote machines and objects still in progress or uncertain.
    "api_cloud_snapshots",
    "zuse_rust_launch_staging",
    "zuse_rust_object_write_intents",
    "zuse_rust_project_source_bundles",
    // Removed by the publications step once their objects are purged.
    "zuse_rust_publications",
    "zuse_rust_publication_audit",
    // Removed by the shared chats step once their copies are purged.
    "zuse_rust_shared_chats",
    // Removed with their workspace's deletion, by `finish`, or with a listed
    // parent row.
    "zuse_rust_task_command_policies",
    "zuse_rust_task_command_actions",
    "zuse_rust_task_command_queue",
    "zuse_rust_runtime_repairs",
    "api_bridge_always_grants",
    "api_bridge_attachments",
    "api_bridge_primaries",
    "api_bridge_requests",
    "api_bridge_session_grants",
    // Removed through the plugin service, which also revokes them upstream.
    "zuse_plugin_connections",
    "zuse_plugin_servers",
    // A receipt survives account deletion until credential revocation is acknowledged.
    "zuse_plugin_revocations",
    // Workspace-owned settings, billing receipts, and administrative history.
    "zuse_workspace_audit_events",
    "zuse_workspace_deletions",
    "zuse_workspace_member_changes",
    "zuse_workspace_model_connection_preferences",
    "zuse_workspace_provisioning",
    "zuse_workspace_seat_intents",
    // Alerts about machines, not people.
    "zuse_rust_operator_alerts",
    // The request itself.
    "zuse_rust_account_deletions",
];

pub struct AccountDeletions {
    pool: PgPool,
    wake: tokio::sync::Notify,
}

struct Claimed {
    account: String,
    requested_at: i64,
    attempts: i64,
    done: Vec<String>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl AccountDeletions {
    /// `None` until the migration is installed.
    pub async fn open(pool: PgPool) -> Result<Option<Arc<Self>>, ApiError> {
        let ready: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_account_deletions') IS NOT NULL")
                .fetch_one(&pool)
                .await?;
        Ok(ready.then(|| {
            Arc::new(Self {
                pool,
                wake: tokio::sync::Notify::new(),
            })
        }))
    }

    pub async fn require_drive_cleanup(
        &self,
        runtime: Option<&crate::runtime::RuntimeControl>,
    ) -> Result<(), ApiError> {
        if !runtime.is_some_and(crate::runtime::RuntimeControl::supports_drive_cleanup)
            && crate::db::schema::present(
                &self.pool,
                "SELECT to_regclass('zuse_drive_items') IS NOT NULL",
            )
            .await?
        {
            return Err(ApiError::unavailable("drive_storage_unconfigured"));
        }
        Ok(())
    }

    /// Accounts whose tokens must be refused, loaded when the API starts.
    pub async fn refused(&self, now: i64) -> Result<Vec<String>, ApiError> {
        Ok(sqlx::query_scalar("SELECT account_id FROM zuse_rust_account_deletions WHERE completed_at IS NULL OR completed_at>$1")
            .bind(now - REFUSE_MS)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Records the request. Asking again changes nothing.
    pub async fn request(&self, state: &AppState, account: &str, now: i64) -> Result<(), ApiError> {
        if account.is_empty() || account.starts_with("organization:") {
            return Err(ApiError::bad_request("invalid_account"));
        }
        let mut tx = self.pool.begin().await?;
        lock_account(&mut tx, account).await?;
        state
            .account_workspace_departures(&mut tx, account, now, true)
            .await?;
        sqlx::query("INSERT INTO zuse_rust_account_deletions(account_id,requested_at,next_attempt_at) VALUES($1,$2,$2) ON CONFLICT(account_id) DO NOTHING")
            .bind(account)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        if present(&mut tx, "zuse_rust_publications").await? {
            // Existing upload grants can live for ten minutes. A retry of this
            // request must not move that deadline forward indefinitely.
            sqlx::query("UPDATE zuse_rust_publications SET state='unpublished',revision=revision+CASE WHEN state<>'unpublished' THEN 1 ELSE 0 END,upload_expires_at=GREATEST(upload_expires_at,(SELECT requested_at FROM zuse_rust_account_deletions WHERE account_id=$1)+$2),updated_at=GREATEST(updated_at,$3) WHERE owner_id=$1").bind(account).bind(i64::from(zuse_protocol::cloud_assets::LINK_EXPIRES_SECS)*1000).bind(now).execute(&mut *tx).await?;
        }
        // Nobody could stop these after signing out, so they don't wait.
        let shares = if present(&mut tx, "zuse_rust_shared_chats").await? {
            SharedChats::revoke_all(&mut *tx, account).await?
        } else {
            vec![]
        };
        tx.commit().await?;
        if let Some(shared) = &state.store.shared_chats {
            shared.end_each(&shares);
        }
        self.wake.notify_one();
        Ok(())
    }

    pub async fn workspace_impacts(
        &self,
        state: &AppState,
        account: &str,
    ) -> Result<Vec<Value>, ApiError> {
        let mut tx = self.pool.begin().await?;
        let impacts = state
            .account_workspace_departures(&mut tx, account, now(), false)
            .await?;
        tx.commit().await?;
        Ok(impacts)
    }

    /// Works through requests for as long as the API runs.
    pub async fn run(self: Arc<Self>, state: AppState) {
        loop {
            match self.run_once(&state, now()).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => tracing::warn!(code = error.code, "Account deletion deferred"),
            }
            let wait = match self.next_due().await {
                Ok(due) => due
                    .map(|at| Duration::from_millis((at - now()).max(1000) as u64))
                    .unwrap_or(IDLE)
                    .min(IDLE),
                Err(_) => Duration::from_secs(60),
            };
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }

    async fn next_due(&self) -> Result<Option<i64>, ApiError> {
        Ok(sqlx::query_scalar("SELECT min(next_attempt_at) FROM zuse_rust_account_deletions WHERE completed_at IS NULL")
            .fetch_one(&self.pool)
            .await?)
    }

    /// One pass over the request that has waited longest. `false` when none is due.
    pub async fn run_once(&self, state: &AppState, now: i64) -> Result<bool, ApiError> {
        let row: Option<(String, i64, i64, Vec<String>)> = sqlx::query_as("UPDATE zuse_rust_account_deletions SET next_attempt_at=$2,attempts=attempts+1 WHERE account_id=(SELECT account_id FROM zuse_rust_account_deletions WHERE completed_at IS NULL AND next_attempt_at<=$1 ORDER BY next_attempt_at,account_id FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING account_id,requested_at,attempts,done")
            .bind(now)
            .bind(now + CLAIM_MS)
            .fetch_optional(&self.pool)
            .await?;
        let Some((account, requested_at, attempts, done)) = row else {
            return Ok(false);
        };
        let claimed = Claimed {
            account,
            requested_at,
            attempts,
            done,
        };
        let (waiting, error) = match self.pass(state, &claimed, now).await {
            Ok(outcome) => outcome,
            Err(error) => (vec!["access"], Some(error.code)),
        };
        if waiting.is_empty() {
            match self.finish(&claimed.account, now).await {
                Ok(()) => {
                    tracing::info!("Account deletion completed");
                    return Ok(true);
                }
                Err(error) => {
                    self.defer(&claimed, &["records"], Some(error.code), now)
                        .await?;
                    return Err(error);
                }
            }
        }
        if let Some(code) = error {
            tracing::warn!(
                code,
                waiting = waiting.join(","),
                attempts = claimed.attempts,
                "Account deletion step failed"
            );
        }
        self.defer(&claimed, &waiting, error, now).await?;
        Ok(true)
    }

    async fn defer(
        &self,
        claimed: &Claimed,
        waiting: &[&str],
        error: Option<&str>,
        now: i64,
    ) -> Result<(), ApiError> {
        let delay = (15_000_i64 << claimed.attempts.clamp(1, 6).saturating_sub(1)).min(300_000);
        sqlx::query("UPDATE zuse_rust_account_deletions SET next_attempt_at=$2,waiting_on=$3,last_error_code=$4 WHERE account_id=$1 AND completed_at IS NULL")
            .bind(&claimed.account)
            .bind(now + delay)
            .bind(waiting.join(","))
            .bind(error)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Runs every step once and says which still have something left. A step
    /// that fails never holds up the ones that don't depend on it.
    async fn pass(
        &self,
        state: &AppState,
        claimed: &Claimed,
        now: i64,
    ) -> Result<(Vec<&'static str>, Option<&'static str>), ApiError> {
        let account = claimed.account.as_str();
        self.revoke_access(account, now).await?;
        let mut waiting = vec![];
        let mut error = None;
        for step in [
            "workspace-memberships",
            "subscription",
            "sign-in",
            "github",
            "plugins",
            "linked-computers",
            "cloud-computers",
            "cloud-phones",
            "images",
            "publications",
            "shared-chats",
            "drive",
        ] {
            // Steps that reach another company's service stay done once done.
            let external = !matches!(
                step,
                "cloud-computers"
                    | "cloud-phones"
                    | "images"
                    | "publications"
                    | "shared-chats"
                    | "drive"
            );
            if (external || step == "drive") && claimed.done.iter().any(|d| d == step) {
                continue;
            }
            // Nobody is left without a sign-in while still being charged.
            if step == "sign-in"
                && (waiting.contains(&"subscription") || waiting.contains(&"workspace-memberships"))
            {
                waiting.push(step);
                continue;
            }
            let result = match step {
                "workspace-memberships" => state.finish_account_workspace_departures(account).await,
                "subscription" => self.cancel_subscription(state, account, now).await,
                "sign-in" => state.identity.delete_account(account).await.map(|()| true),
                "github" => self.disconnect_github(state, account).await,
                "plugins" => self.remove_plugins(state, account).await,
                "linked-computers" => self.unlink_computers(state, account).await,
                "cloud-computers" => self.delete_computers(state, account, now).await,
                "cloud-phones" => self.remove_phones(state, account, now).await,
                "publications" => self.remove_publications(state, account, now).await,
                "shared-chats" => self.remove_shared_chats(state, account).await,
                "drive" if waiting.contains(&"cloud-computers") => Ok(false),
                "drive" => self.remove_drive(state, account).await,
                // A computer may still be using its image.
                _ if waiting.contains(&"cloud-computers") => Ok(false),
                _ => self.remove_images(state, account, now).await,
            };
            match result {
                Ok(true) if external => {
                    self.record_done(account, step).await?;
                }
                Ok(true) => {}
                Ok(false) => waiting.push(step),
                Err(failure) => {
                    waiting.push(step);
                    error.get_or_insert(failure.code);
                }
            }
        }
        if now - claimed.requested_at < SETTLE_MS {
            waiting.push("settling");
        }
        Ok((waiting, error))
    }

    async fn revoke_access(&self, account: &str, now: i64) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        for (table, column) in ACCESS {
            delete_rows(&mut tx, table, column, account).await?;
        }
        if present(&mut tx, "cloud_agent_connections").await? {
            sqlx::query("UPDATE cloud_agent_connections SET state='revoked',credential_ciphertext=NULL,version=version+1,authority_epoch=authority_epoch+1,refresh_lease_id=NULL,refresh_lease_expires_at=NULL,updated_at=$2 WHERE owner_id=$1 AND (state<>'revoked' OR credential_ciphertext IS NOT NULL)")
                .bind(account).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE cloud_auth_operations SET state='cancelled',operation_ciphertext=NULL,updated_at=$2 WHERE owner_id=$1 AND state IN ('queued','authorizing')")
                .bind(account).bind(now).execute(&mut *tx).await?;
            // The account's own connections inside organization workspaces.
            sqlx::query("UPDATE cloud_agent_connections SET state='revoked',credential_ciphertext=NULL,version=version+1,authority_epoch=authority_epoch+1,refresh_lease_id=NULL,refresh_lease_expires_at=NULL,updated_at=$2 WHERE member_id=$1 AND owner_id<>$1 AND (state<>'revoked' OR credential_ciphertext IS NOT NULL)")
                .bind(account).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE cloud_auth_operations o SET state='cancelled',operation_ciphertext=NULL,updated_at=$2 FROM cloud_agent_connections c WHERE c.connection_id=o.connection_id AND c.member_id=$1 AND o.owner_id<>$1 AND o.state IN ('queued','authorizing')")
                .bind(account).bind(now).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE api_cloud_projects SET included=false,updated_at=$2 WHERE account_id=$1 AND included")
            .bind(account).bind(now).execute(&mut *tx).await?;
        if present(&mut tx, "cloud_machine_images").await? {
            sqlx::query("UPDATE cloud_machine_images SET state='superseded',updated_at=$2 WHERE owner_id=$1 AND state='queued'")
                .bind(account).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn cancel_subscription(
        &self,
        state: &AppState,
        account: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        crate::boundless::delete_or_guard(state.store.boundless.as_deref(), &self.pool, account)
            .await?;
        if let Some(billing) = &state.store.billing {
            billing.cancel_account(account, now).await?;
            return Ok(true);
        }
        // No billing configured here: only fine when nothing is being charged.
        let charged: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND provider_subscription_id IS NOT NULL AND status<>'ended') OR EXISTS(SELECT 1 FROM api_stripe_customers WHERE account_id=$1 AND customer_id IS NOT NULL)")
            .bind(account).fetch_one(&self.pool).await?;
        if charged {
            return Err(ApiError::unavailable("billing_provider_unavailable"));
        }
        Ok(true)
    }

    async fn disconnect_github(&self, state: &AppState, account: &str) -> Result<bool, ApiError> {
        let mut tx = self.pool.begin().await?;
        let connected = present(&mut tx, "zuse_rust_github_users").await?
            && sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_github_users WHERE actor_id=$1 AND sealed_credentials IS NOT NULL)")
                .bind(account).fetch_one(&mut *tx).await?;
        tx.rollback().await?;
        if !connected {
            return Ok(true);
        }
        let github = state
            .store
            .native_github()
            .ok_or_else(|| ApiError::unavailable("cloud_github_unavailable"))?;
        match github.disconnect(&personal(account)).await {
            Ok(()) => Ok(true),
            // GitHub no longer accepts the saved grant, so there is nothing
            // to revoke there; the saved copy goes with the account's rows.
            Err(error) if error.code == "github_reconnect_required" => Ok(true),
            Err(error) => Err(error),
        }
    }

    async fn remove_plugins(&self, state: &AppState, account: &str) -> Result<bool, ApiError> {
        if let Some(plugins) = &state.store.plugins {
            plugins.remove_account(account).await?;
            return Ok(true);
        }
        let mut tx = self.pool.begin().await?;
        let connected = present(&mut tx, "zuse_plugin_connections").await?
            && sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_plugin_connections WHERE tenant_id=$1 OR (subject=$2 AND owner='user'))")
                .bind(format!("personal:{account}")).bind(account).fetch_one(&mut *tx).await?;
        tx.rollback().await?;
        if connected {
            return Err(ApiError::unavailable("plugins_unavailable"));
        }
        Ok(true)
    }

    async fn unlink_computers(&self, state: &AppState, account: &str) -> Result<bool, ApiError> {
        if let Some(devices) = &state.store.devices {
            devices.release_tunnels(account).await?;
        }
        Ok(true)
    }

    /// Asks for every computer to be deleted; `true` once all are gone.
    async fn delete_computers(
        &self,
        state: &AppState,
        account: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let workspaces: Vec<String> = sqlx::query_scalar("SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND state<>'deleted' ORDER BY workspace_id")
            .bind(account).fetch_all(&self.pool).await?;
        if workspaces.is_empty() {
            return Ok(true);
        }
        let runtime = state
            .runtime
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?;
        let access = personal(account);
        let mut failure = None;
        for workspace in workspaces {
            // Also restarts a deletion whose retries ran out.
            if let Err(error) = runtime
                .delete_workspace(&workspace, &access, None, now)
                .await
            {
                failure.get_or_insert(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(false),
        }
    }

    /// Retain a phone's stop and settlement records and its credentials
    /// until its worker has finished using them.
    async fn remove_phones(
        &self,
        state: &AppState,
        account: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let mut tx = self.pool.begin().await?;
        if !present(&mut tx, "zuse_cloud_phones").await? {
            return Ok(true);
        }
        let pending = "SELECT EXISTS(SELECT 1 FROM zuse_cloud_phones WHERE owner_id=$1 AND (state IN ('starting','running','stopping') OR (billing='credits' AND ended_at IS NOT NULL AND settled_at IS NULL)))";
        let remains: bool = sqlx::query_scalar(pending)
            .bind(account)
            .fetch_one(&mut *tx)
            .await?;
        tx.rollback().await?;
        if !remains {
            return Ok(true);
        }
        state
            .store
            .phones()
            .ok_or_else(|| ApiError::unavailable("cloud_phones_unavailable"))?
            .stop_owner(account, None, "Account deletion requested", now)
            .await?;
        Ok(!sqlx::query_scalar::<_, bool>(pending)
            .bind(account)
            .fetch_one(&self.pool)
            .await?)
    }

    /// The image and cache workers retire what no computer or repository
    /// uses, except project snapshots, which wait to be asked. `true` once
    /// none are left.
    async fn remove_images(
        &self,
        state: &AppState,
        account: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let snapshots: Vec<String> = sqlx::query_scalar("SELECT snapshot_id FROM api_cloud_snapshots WHERE account_id=$1 AND state NOT IN ('deleting','deleted') ORDER BY snapshot_id")
            .bind(account).fetch_all(&self.pool).await?;
        for snapshot in snapshots {
            state
                .store
                .images
                .as_ref()
                .ok_or_else(|| ApiError::unavailable("cloud_images_unavailable"))?
                .delete_image(account, &snapshot, now)
                .await?;
        }
        let mut tx = self.pool.begin().await?;
        let mut gone = true;
        for (table, live) in [
            (
                "cloud_machine_images",
                "owner_id=$1 AND state IN ('building','cleaning','ready','retiring')",
            ),
            (
                "zuse_rust_project_cache_operations",
                "owner_id=$1 AND state IN ('queued','running','uncertain','cleaning')",
            ),
            (
                "zuse_rust_project_cache_entries",
                "owner_id=$1 AND state='ready'",
            ),
            ("api_cloud_snapshots", "account_id=$1 AND state<>'deleted'"),
            // Still building, or cleaning up after a build.
            (
                "zuse_rust_image_operations",
                "account_id=$1 AND record->>'phase' IS DISTINCT FROM 'complete'",
            ),
            // Always-on machines have no automatic removal: an operator must.
            (
                "api_machines",
                "account_id=$1 AND state<>'destroyed' AND provider_server_id IS NOT NULL",
            ),
        ] {
            if present(&mut tx, table).await? {
                let remains: bool = sqlx::query_scalar(&format!(
                    "SELECT EXISTS(SELECT 1 FROM {table} WHERE {live})"
                ))
                .bind(account)
                .fetch_one(&mut *tx)
                .await?;
                gone &= !remains;
            }
        }
        tx.rollback().await?;
        Ok(gone)
    }

    /// Publication objects live in their own bucket and namespace. Keep the
    /// durable metadata until every issued upload grant has expired and an
    /// empty scoped listing proves that the bytes are gone.
    async fn remove_publications(
        &self,
        state: &AppState,
        account: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let mut tx = self.pool.begin().await?;
        if !present(&mut tx, "zuse_rust_publications").await? {
            return Ok(true);
        }
        let settled = now - SETTLE_MS;
        let expired:Vec<String>=sqlx::query_scalar("SELECT publication_id FROM zuse_rust_publications WHERE owner_id=$1 AND upload_expires_at<=$2 ORDER BY publication_id LIMIT 16").bind(account).bind(settled).fetch_all(&mut *tx).await?;
        tx.rollback().await?;
        if !expired.is_empty() {
            let objects = &state
                .runtime
                .as_ref()
                .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?
                .publication_config()?
                .objects;
            for id in expired {
                if objects.purge_prefix(&format!("publications/{id}/")).await? {
                    sqlx::query("DELETE FROM zuse_rust_publications WHERE publication_id=$1 AND upload_expires_at<=$2")
                        .bind(&id)
                        .bind(settled)
                        .execute(&self.pool)
                        .await?;
                }
            }
        }
        let remains: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_publications WHERE owner_id=$1)",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await?;
        Ok(!remains)
    }

    /// Links to the account's chats, with the copies kept for them.
    async fn remove_shared_chats(&self, state: &AppState, account: &str) -> Result<bool, ApiError> {
        if let Some(shared) = &state.store.shared_chats {
            return shared.stop_all(account).await.map(|()| true);
        }
        let mut tx = self.pool.begin().await?;
        let remains = present(&mut tx, "zuse_rust_shared_chats").await?
            && sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM zuse_rust_shared_chats WHERE account_id=$1)",
            )
            .bind(account)
            .fetch_one(&mut *tx)
            .await?;
        tx.rollback().await?;
        if remains {
            return Err(ApiError::unavailable("shared_chats_disabled"));
        }
        Ok(true)
    }

    async fn record_done(&self, account: &str, step: &str) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_rust_account_deletions SET done=array_append(done,$2) WHERE account_id=$1 AND NOT $2=ANY(done)")
            .bind(account)
            .bind(step)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn remove_drive(&self, state: &AppState, account: &str) -> Result<bool, ApiError> {
        let mut tx = self.pool.begin().await?;
        if !present(&mut tx, "zuse_drive_items").await? {
            return Ok(true);
        }
        tx.rollback().await?;
        // Always inspect the scoped object prefix, including when a sweep has
        // removed the last upload row before a late part PUT completes.
        if !state
            .runtime
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_runtime_disabled"))?
            .purge_personal_drive(account)
            .await?
        {
            return Ok(false);
        }
        self.record_done(account, "drive").await?;
        Ok(true)
    }

    /// Removes the account's rows and marks the request complete, together.
    async fn finish(&self, account: &str, now: i64) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        lock_account(&mut tx, account).await?;
        if present(&mut tx, "zuse_drive_items").await? {
            let remains: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_drive_items WHERE owner_id=$1) OR EXISTS(SELECT 1 FROM zuse_drive_uploads WHERE owner_id=$1)")
                .bind(account).fetch_one(&mut *tx).await?;
            if remains {
                return Err(ApiError::conflict("drive_cleanup_pending"));
            }
        }

        if present(&mut tx, "zuse_rust_project_preparation_keys").await? {
            sqlx::query("DELETE FROM zuse_rust_project_preparation_keys WHERE request_id IN (SELECT request_id FROM zuse_rust_project_preparation_requests WHERE owner_id=$1) OR cache_key IN (SELECT cache_key FROM zuse_rust_project_cache_entries WHERE owner_id=$1)")
                .bind(account).execute(&mut *tx).await?;
        }
        for (table, column) in ACCESS.iter().chain(RECORDS) {
            delete_rows(&mut tx, table, column, account).await?;
        }
        if present(&mut tx, "zuse_plugin_attempts").await? {
            delete_rows(
                &mut tx,
                "zuse_plugin_attempts",
                "tenant_id",
                &format!("personal:{account}"),
            )
            .await?;
        }
        for table in [
            "zuse_cloud_agent_usage_sessions",
            "zuse_rust_account_event_summaries",
            "zuse_rust_harness_bindings",
            "zuse_rust_harness_update_failures",
            "zuse_rust_harness_updates",
            "zuse_rust_runtime_repairs",
            "zuse_rust_runtime_update_failures",
            "zuse_rust_runtime_updates",
            "zuse_rust_update_attempts",
            "zuse_rust_update_swaps",
            "zuse_rust_zapper_snapshots",
            "zuse_rust_zapper_drive_roots",
            "zuse_rust_zapper_drive_writes",
        ] {
            if present(&mut tx, table).await? {
                sqlx::query(&format!("DELETE FROM {table} WHERE workspace_id IN (SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1)"))
                    .bind(account).execute(&mut *tx).await?;
            }
        }
        // Thread reports cascade from their link. The computers themselves
        // remain as billing tombstones and cannot trigger the cascade.
        if present(&mut tx, "zuse_rust_zapper_threads").await? {
            sqlx::query("DELETE FROM zuse_rust_zapper_threads WHERE parent_workspace IN (SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1) OR child_workspace IN (SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1)")
                .bind(account).execute(&mut *tx).await?;
        }
        // Billing rows reference these, so their names and settings go instead.
        sqlx::query("UPDATE api_cloud_projects SET repository_identity='deleted:'||project_id,repository_url='',display_name='',default_branch='',cloud_environment='{}',secret_bindings='[]',idempotency_key='deleted:'||project_id,last_error_code=NULL,updated_at=$2 WHERE account_id=$1")
            .bind(account).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE api_cloud_project_builds SET log_text=NULL,source_commit=NULL,settings='{}',last_error_code=NULL,updated_at=$2 WHERE account_id=$1")
            .bind(account).bind(now).execute(&mut *tx).await?;
        // The scrub above reported itself to the account's event feed.
        for table in ["zuse_rust_account_event_outbox", "zuse_rust_account_events"] {
            delete_rows(&mut tx, table, "owner_id", account).await?;
        }
        sqlx::query("UPDATE zuse_rust_account_deletions SET completed_at=$2,waiting_on=NULL,last_error_code=NULL WHERE account_id=$1")
            .bind(account).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

fn personal(account: &str) -> Access {
    Access {
        actor: Principal {
            account_id: account.to_owned(),
        },
        scope: Scope::Personal,
        owner_id: account.to_owned(),
        membership: None,
    }
}

async fn present(tx: &mut Transaction<'_, Postgres>, table: &str) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(&mut **tx)
        .await?)
}

/// Tables and columns come only from the lists above, never from a request.
async fn delete_rows(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
    column: &str,
    value: &str,
) -> Result<(), ApiError> {
    if present(tx, table).await? {
        sqlx::query(&format!("DELETE FROM {table} WHERE {column}=$1"))
            .bind(value)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
