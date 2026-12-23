//! One-time move of an account's legacy personal space into a real
//! organization workspace (docs/adr/0001).
//!
//! Before workspaces, an account owned its data under its bare account id (and
//! its plugins under `personal:<account>`). The first launch of an updated app
//! calls `POST /v1/workspaces/migrate-personal`, which creates the account's
//! organization (or finds it again by its deterministic external id), makes
//! the account its owner, and moves every legacy owner row to
//! `organization:<id>` in one transaction. Off unless [`FLAG`] is set.
//!
//! Every column that can hold the legacy owner is listed in [`OWNER_COLUMNS`]
//! with what happens to it. Rows bound to their owner by ciphertext or a hash
//! are never rewritten in place: billing and cloud computers move through the
//! billing cutover, GitHub installations through the GitHub cutover proof and
//! plugins through the plugin service, each of which reseals or re-proves what
//! it moves. Anything else bound that way blocks the move, and the account
//! keeps working through the legacy mapping until an operator batch moves it.
use crate::{
    access::{Access, Scope},
    auth::{Membership, MembershipRole},
    error::ApiError,
    routes::AppState,
};
use serde_json::{Map, Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::BTreeMap;

/// Set to `1` or `true` to accept `POST /v1/workspaces/migrate-personal`.
pub const FLAG: &str = "ZUSE_CLOUD_PERSONAL_WORKSPACE_MIGRATION";
pub const MIGRATION: &str = include_str!("../migrations/0090_personal_workspace_migrations.sql");
/// The provisioning request key (and external id seed) of a migrated
/// account's organization. Ordinary workspace creation refuses this prefix.
pub const REQUEST_KEY: &str = "personal-migration";
const REASON: &str = "personal workspace migration";

pub fn enabled_from(raw: Option<&str>) -> bool {
    matches!(raw.map(str::trim), Some("1" | "true"))
}
pub fn enabled() -> bool {
    enabled_from(std::env::var(FLAG).ok().as_deref())
}

/// How a column spells the legacy personal owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The bare account id.
    Account,
    /// `personal:<account>` (plugin tenants).
    Tenant,
}
impl Form {
    pub fn legacy(self, account: &str) -> String {
        match self {
            Self::Account => account.to_owned(),
            Self::Tenant => format!("personal:{account}"),
        }
    }
}

/// What the migration does with a column's legacy owner rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Treatment {
    /// A plain owner key: rewritten in place.
    Rekey,
    /// Moved by the plugin service ([`crate::plugins::PluginControl::move_tenant`]).
    Plugins,
    /// Moved by the GitHub cutover proof, which re-verifies installation access.
    Github,
    /// Moved (and resealed) by the billing cutover, which keeps the payment
    /// customer through `zuse_brokeboy_financial_bindings`.
    Cutover,
    /// Owner-bound ciphertext or hashes with no reseal path yet. Any row
    /// blocks the self-serve move; an operator batch moves these accounts.
    Blocked(&'static str),
    /// Stays with the account: the member's own identity, a member-owned
    /// connection that is connected again per workspace, or history that
    /// is never read again under a workspace owner.
    Stays(&'static str),
}

pub struct OwnerColumn {
    pub table: &'static str,
    pub column: &'static str,
    pub form: Form,
    pub treatment: Treatment,
}
const fn col(table: &'static str, column: &'static str, treatment: Treatment) -> OwnerColumn {
    OwnerColumn {
        table,
        column,
        form: Form::Account,
        treatment,
    }
}
const fn tenant(table: &'static str, column: &'static str, treatment: Treatment) -> OwnerColumn {
    OwnerColumn {
        table,
        column,
        form: Form::Tenant,
        treatment,
    }
}
use Treatment::*;
const MEMBER: Treatment = Stays("member connection; connected again in each workspace");
const IDENTITY: Treatment = Stays("the person's own sign-in, device or identity");
const HISTORY: Treatment = Stays("short-lived or historical; not read under a workspace owner");
const LEGACY: Treatment = Stays("legacy table without a reader");
const TEAM: Treatment = Stays("team member minute limits; a personal space sets none");
const CACHE: Treatment = Blocked("personal_migration_cache_rebuild_required");
const SEALED: Treatment = Blocked("personal_migration_reseal_required");

/// Every column that can hold a legacy personal owner, and its treatment.
pub const OWNER_COLUMNS: &[OwnerColumn] = &[
    // Drive contents and phone credentials bind the original owner.
    col("zuse_drive_items", "owner_id", SEALED),
    col("zuse_drive_versions", "owner_id", SEALED),
    col("zuse_drive_uploads", "owner_id", SEALED),
    col("zuse_cloud_phone_settings", "owner_id", SEALED),
    col(
        "zuse_cloud_phones",
        "owner_id",
        Stays("phone stop and billing stay under the original owner"),
    ),
    // Plain owner keys.
    col("cloud_environment_versions", "owner_id", Rekey),
    col("cloud_machine_versions", "owner_id", Rekey),
    col("cloud_machine_setup_proposals", "owner_id", Rekey),
    col("zuse_rust_computer_recreations", "owner_id", Rekey),
    col("zuse_rust_publications", "owner_id", Rekey),
    col("zuse_rust_image_operations", "account_id", Rekey),
    col("zuse_rust_slack_installs", "scope_owner", Rekey),
    col("zuse_rust_slack_links", "account_id", Rekey),
    col("zuse_rust_slack_pending", "account_id", Rekey),
    col("zuse_rust_slack_members", "account_id", Rekey),
    col("zuse_rust_slack_threads", "account_id", Rekey),
    col("zuse_rust_slack_zappers", "account_id", Rekey),
    col("zuse_rust_discord_bots", "account_id", Rekey),
    col("zuse_rust_discord_members", "account_id", MEMBER),
    col("zuse_rust_discord_pairings", "account_id", HISTORY),
    col("zuse_rust_discord_pending", "account_id", HISTORY),
    col("zuse_rust_discord_jobs", "account_id", Rekey),
    col("zuse_rust_discord_servers", "account_id", Rekey),
    col("zuse_rust_github_threads", "account_id", Rekey),
    col("api_slack_installations", "account_id", Rekey),
    col("api_slack_members", "account_id", Rekey),
    col("api_bridge_always_grants", "account_id", Rekey),
    col("api_cloud_trials", "account_id", Rekey),
    // Plugins: sign-ins stay sealed under their credential tenant.
    tenant("zuse_plugin_connections", "tenant_id", Plugins),
    tenant("zuse_plugin_servers", "tenant_id", Plugins),
    tenant(
        "zuse_plugin_attempts",
        "tenant_id",
        Stays("sign-in attempts expire within minutes"),
    ),
    tenant(
        "zuse_plugin_revocations",
        "tenant_id",
        Stays("revocation receipts finish under the tenant that signed in"),
    ),
    // GitHub installations: re-verified with the provider, then moved.
    col("zuse_rust_github_installations", "owner_id", Github),
    col(
        "zuse_rust_github_scopes",
        "owner_id",
        Stays("epoch fence; the cutover proof opens the workspace's own"),
    ),
    col(
        "zuse_rust_github_operations",
        "owner_id",
        Stays("the cutover proof cancels pending operations"),
    ),
    // Billing and cloud computers: the billing cutover reseals and moves these
    // (and every other account_id column it discovers, see
    // `crate::billing::native::CUTOVER_ACCOUNT_TABLES`).
    col("api_cloud_workspaces", "account_id", Cutover),
    col("api_cloud_projects", "account_id", Cutover),
    col("api_cloud_project_builds", "account_id", Cutover),
    col("api_cloud_snapshots", "account_id", Cutover),
    col("api_cloud_snapshot_leases", "account_id", Cutover),
    col("api_cloud_workspace_launch_intents", "account_id", Cutover),
    col("api_cloud_github_installations", "account_id", Cutover),
    col("api_cloud_workspace_usage", "account_id", Cutover),
    col("api_cloud_catalog_heads", "account_id", Cutover),
    col("api_cloud_catalog_changes", "account_id", Cutover),
    col("api_entitlements", "account_id", Cutover),
    col("api_cloud_billing_periods", "account_id", Cutover),
    col("api_cloud_billing_usage", "account_id", Cutover),
    col("api_cloud_billing_ledger", "account_id", Cutover),
    col("api_cloud_billing_reservations", "account_id", Cutover),
    col("api_cloud_billing_outbox", "account_id", Cutover),
    col("api_stripe_customers", "account_id", Cutover),
    col("api_stripe_subscription_migrations", "account_id", Cutover),
    col("zuse_brokeboy_accounts", "account_id", Cutover),
    col("zuse_brokeboy_model_requests", "account_id", Cutover),
    col("zuse_brokeboy_checkout_requests", "account_id", Cutover),
    col("zuse_brokeboy_compute_charges", "account_id", Cutover),
    col("zuse_brokeboy_workspace_agreements", "account_id", Cutover),
    col("zuse_brokeboy_agreement_changes", "account_id", Cutover),
    col("zuse_rust_workload_secrets", "owner_id", Cutover),
    col("zuse_rust_task_command_policies", "owner_id", Cutover),
    // Owner-bound ciphertext or hashes this move cannot reseal yet.
    col("zuse_rust_provider_connections", "account_id", SEALED),
    col("zuse_rust_automation_registrations", "account_id", SEALED),
    col("zuse_rust_object_write_intents", "account_id", SEALED),
    col("cloud_machine_images", "owner_id", CACHE),
    col("zuse_rust_project_cache_entries", "owner_id", CACHE),
    col("zuse_rust_project_preparation_requests", "owner_id", CACHE),
    col("zuse_rust_project_cache_operations", "owner_id", CACHE),
    col("zuse_rust_project_source_bundles", "owner_id", CACHE),
    col("zuse_rust_project_cache_resources", "owner_id", CACHE),
    // Minute limits for team members (limits reference policies without ON
    // UPDATE CASCADE); a personal space has none to carry over.
    col("api_cloud_member_limit_policies", "account_id", TEAM),
    col("api_cloud_member_limits", "account_id", TEAM),
    col("api_cloud_member_usage", "account_id", TEAM),
    // Money budgets, the same.
    col("api_cloud_budgets", "account_id", TEAM),
    col("api_cloud_member_budgets", "account_id", TEAM),
    col("api_cloud_local_spend", "account_id", TEAM),
    // Member connections (docs/adr/0001: connected again per workspace).
    col("cloud_agent_connections", "owner_id", MEMBER),
    col("cloud_auth_operations", "owner_id", MEMBER),
    col("zuse_rust_credential_rotations", "owner_id", MEMBER),
    col(
        "zuse_workspace_model_connection_preferences",
        "owner_id",
        MEMBER,
    ),
    // The person's own identity, devices and computers.
    col("api_bridge_computers", "owner_id", IDENTITY),
    col("api_bridge_tasks", "owner_id", IDENTITY),
    col("api_bridge_request_ids", "owner_id", IDENTITY),
    col("api_environments", "account_id", IDENTITY),
    col("api_api_keys", "account_id", IDENTITY),
    col("api_api_webhooks", "account_id", IDENTITY),
    col("api_api_webhook_deliveries", "account_id", IDENTITY),
    col("api_devices", "account_id", IDENTITY),
    col("api_link_challenges", "account_id", IDENTITY),
    col("api_environment_credentials", "account_id", IDENTITY),
    col("api_github_enrollments", "account_id", IDENTITY),
    col("api_github_identities", "account_id", IDENTITY),
    col("api_cloud_github_users", "account_id", IDENTITY),
    col("api_cloud_auth_authorities", "account_id", IDENTITY),
    col("api_master_ownership", "account_id", IDENTITY),
    col(
        "api_organization_domain_enrollments",
        "account_id",
        IDENTITY,
    ),
    // Short-lived queues, receipts and history.
    col("zuse_rust_account_events", "owner_id", HISTORY),
    col("zuse_rust_account_event_outbox", "owner_id", HISTORY),
    col("zuse_rust_account_event_cursors", "owner_id", HISTORY),
    // Its inbox references it without ON UPDATE CASCADE and is sealed to the
    // account, so routing for pull requests opened before the move stays.
    col(
        "zuse_rust_pull_request_owners",
        "account_id",
        Stays("pull requests opened before the move; their inbox is sealed to the account"),
    ),
    col("zuse_rust_pull_request_inbox", "account_id", HISTORY),
    col("zuse_rust_pull_request_mentions", "account_id", HISTORY),
    col("zuse_rust_automation_events", "account_id", HISTORY),
    col("zuse_rust_automation_outbox", "account_id", HISTORY),
    col("zuse_rust_automation_ingress", "account_id", HISTORY),
    col(
        "zuse_rust_automation_launch_cancellations",
        "account_id",
        HISTORY,
    ),
    col("zuse_rust_chat_handoffs", "owner_id", HISTORY),
    col("zuse_rust_provider_grant_receipts", "owner_id", HISTORY),
    col("zuse_rust_deletions", "account_id", HISTORY),
    col("zuse_rust_launch_staging", "account_id", HISTORY),
    col("api_agent_activity", "account_id", HISTORY),
    col(
        "zuse_rust_control_owners",
        "resource_id",
        Stays("writer fence; the workspace gets its own on first write"),
    ),
    // Legacy tables without a reader.
    col("cloud_tasks", "owner_id", LEGACY),
    col("cloud_computers", "owner_id", LEGACY),
    col("cloud_operations", "owner_id", LEGACY),
    col("cloud_messages", "owner_id", LEGACY),
    col("cloud_tool_results", "owner_id", LEGACY),
    col("cloud_events", "owner_id", LEGACY),
    col("cloud_outbox", "owner_id", LEGACY),
    col("api_model_connections", "account_id", LEGACY),
    col("api_model_connection_leases", "account_id", LEGACY),
    col("api_workspace_settings", "owner_id", LEGACY),
    col("api_slack_sessions", "owner_id", LEGACY),
    col("api_cloud_provider_connections", "account_id", LEGACY),
    col("api_cloud_workspace_api_messages", "account_id", LEGACY),
    col("api_machines", "account_id", LEGACY),
];

/// The owner string of organization `org`.
pub fn workspace_owner(org: &str) -> String {
    format!("organization:{org}")
}
/// The owner `value` becomes when `account` moves into `org`, or `None` if
/// `value` is not one of the account's legacy owners.
pub fn rewrite_owner(value: &str, account: &str, org: &str) -> Option<String> {
    (!account.is_empty() && (value == account || value.strip_prefix("personal:") == Some(account)))
        .then(|| workspace_owner(org))
}
/// The legacy owner `value` returns to when the move is reversed.
pub fn restore_owner(value: &str, form: Form, account: &str, org: &str) -> Option<String> {
    (value == workspace_owner(org)).then(|| form.legacy(account))
}
fn identifier(name: &str) -> Result<&str, ApiError> {
    if !name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase() || c == b'_') {
        Ok(name)
    } else {
        Err(ApiError::unavailable("personal_migration_schema_invalid"))
    }
}
fn key(column: &OwnerColumn) -> String {
    format!("{}.{}", column.table, column.column)
}

async fn present(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
    column: &str,
) -> Result<bool, ApiError> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name=$1 AND column_name=$2)")
        .bind(table)
        .bind(column)
        .fetch_one(&mut **tx)
        .await
        .map_err(Into::into)
}
async fn count(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
    column: &str,
    owner: &str,
) -> Result<i64, ApiError> {
    let sql = format!(
        "SELECT count(*) FROM {} WHERE {}=$1",
        identifier(table)?,
        identifier(column)?
    );
    sqlx::query_scalar(&sql)
        .bind(owner)
        .fetch_one(&mut **tx)
        .await
        .map_err(Into::into)
}
async fn rekey(
    tx: &mut Transaction<'_, Postgres>,
    table: &str,
    column: &str,
    from: &str,
    to: &str,
) -> Result<u64, ApiError> {
    let sql = format!(
        "UPDATE {table} SET {column}=$2 WHERE {column}=$1",
        table = identifier(table)?,
        column = identifier(column)?
    );
    Ok(sqlx::query(&sql)
        .bind(from)
        .bind(to)
        .execute(&mut **tx)
        .await?
        .rows_affected())
}

/// What a move of one account would change, and what stops it.
#[derive(Debug, Default)]
pub struct Survey {
    /// Rows per `table.column` that move.
    pub moving: BTreeMap<String, i64>,
    /// Rows per `table.column` that stay with the account.
    pub kept: BTreeMap<String, i64>,
    pub blockers: Vec<Value>,
    /// Billing or cloud computer rows exist, so the billing cutover runs.
    pub cutover: bool,
    pub github_installations: i64,
    pub plugin_servers: i64,
    pub plugin_connections: i64,
    /// Cloud computers that are not asleep, archived or deleted.
    pub running: i64,
}
/// Which services this process can move owner-bound rows with.
#[derive(Clone, Copy, Debug, Default)]
pub struct Movers {
    pub billing: bool,
    pub github: bool,
    pub plugins: bool,
}
impl Survey {
    pub fn retryable(&self) -> bool {
        !self.blockers.is_empty() && self.blockers.iter().all(|b| b["retryable"] == true)
    }
    fn error(&self) -> ApiError {
        if self.running > 0 {
            ApiError::conflict("personal_migration_computers_running")
        } else {
            ApiError::conflict("personal_migration_blocked")
        }
    }
    pub fn report(&self) -> Value {
        json!({
            "counts": self.moving,
            "kept": self.kept,
            "blockers": self.blockers,
            "billingCutover": self.cutover,
            "retryable": self.retryable(),
        })
    }
}

/// The account still owns rows under its legacy personal owner that a move
/// would carry, so its personal space is a workspace worth listing. A brand
/// new account, or one already moved, owns none and names a workspace instead.
pub async fn has_legacy_data(pool: &sqlx::PgPool, account: &str) -> Result<bool, ApiError> {
    let mut tx = pool.begin().await?;
    for column in OWNER_COLUMNS {
        if matches!(column.treatment, Stays(_))
            || !present(&mut tx, column.table, column.column).await?
        {
            continue;
        }
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM {} WHERE {}=$1)",
            identifier(column.table)?,
            identifier(column.column)?
        );
        let found: bool = sqlx::query_scalar(&sql)
            .bind(column.form.legacy(account))
            .fetch_one(&mut *tx)
            .await?;
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Count every legacy owner row of `account` and find what blocks its move.
pub async fn survey(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    movers: Movers,
) -> Result<Survey, ApiError> {
    let mut survey = Survey::default();
    for column in OWNER_COLUMNS {
        if !present(tx, column.table, column.column).await? {
            continue;
        }
        let rows = count(
            tx,
            column.table,
            column.column,
            &column.form.legacy(account),
        )
        .await?;
        if rows == 0 {
            continue;
        }
        match column.treatment {
            Rekey | Plugins | Github | Cutover => {
                survey.moving.insert(key(column), rows);
            }
            Stays(_) => {
                survey.kept.insert(key(column), rows);
            }
            Blocked(code) => survey
                .blockers
                .push(json!({"table":column.table,"column":column.column,"rows":rows,"code":code})),
        }
        match (column.treatment, column.table) {
            (Cutover, _) => survey.cutover = true,
            (_, "zuse_rust_github_installations") => survey.github_installations = rows,
            (_, "zuse_plugin_servers") => survey.plugin_servers = rows,
            (_, "zuse_plugin_connections") => survey.plugin_connections = rows,
            _ => {}
        }
    }
    let discovered: Vec<String> =
        sqlx::query_scalar(crate::billing::native::CUTOVER_ACCOUNT_TABLES)
            .fetch_all(&mut **tx)
            .await?;
    for table in discovered {
        let name = format!("{table}.account_id");
        if survey.moving.contains_key(&name) {
            continue;
        }
        let rows = count(tx, &table, "account_id", account).await?;
        if rows > 0 {
            survey.moving.insert(name, rows);
            survey.cutover = true;
        }
    }
    if present(tx, "api_cloud_workspaces", "account_id").await? {
        survey.running = sqlx::query_scalar("SELECT count(*) FROM api_cloud_workspaces WHERE account_id=$1 AND state NOT IN ('paused','archived','deleted')")
            .bind(account)
            .fetch_one(&mut **tx)
            .await?;
    }
    if survey.running > 0 {
        // Never interrupt a running computer: it sleeps on its own when idle,
        // and the client asks again later.
        survey.blockers.push(json!({"table":"api_cloud_workspaces","rows":survey.running,"code":"personal_migration_computers_running","retryable":true}));
    }
    if survey.cutover && !movers.billing {
        survey
            .blockers
            .push(json!({"code":"personal_migration_billing_cutover_unavailable"}));
    }
    if survey.github_installations > 0 && !survey.cutover && !movers.github {
        survey.blockers.push(json!({"table":"zuse_rust_github_installations","rows":survey.github_installations,"code":"personal_migration_github_unavailable"}));
    }
    if survey.plugin_servers > 0 && !movers.plugins {
        survey.blockers.push(json!({"table":"zuse_plugin_servers","rows":survey.plugin_servers,"code":"personal_migration_plugins_unavailable"}));
    }
    Ok(survey)
}

/// A migrated account's record.
#[derive(Debug, Clone)]
pub struct Record {
    pub organization_id: String,
    pub membership_id: String,
    pub name: String,
    pub state: String,
    pub row_counts: Value,
}
impl Record {
    fn response(&self, duplicate: bool) -> Value {
        json!({
            "workspace": {
                "id": self.organization_id,
                "name": self.name,
                "role": "owner",
                "membershipId": self.membership_id,
            },
            "migrated": true,
            "duplicate": duplicate,
            "counts": self.row_counts["counts"],
            "kept": self.row_counts["kept"],
        })
    }
}
async fn record(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    lock: bool,
) -> Result<Option<Record>, ApiError> {
    let sql = if lock {
        "SELECT organization_id,membership_id,name,state,row_counts FROM zuse_personal_workspace_migrations WHERE account_id=$1 FOR UPDATE"
    } else {
        "SELECT organization_id,membership_id,name,state,row_counts FROM zuse_personal_workspace_migrations WHERE account_id=$1"
    };
    let row: Option<(String, String, String, String, Value)> = sqlx::query_as(sql)
        .bind(account)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(row.map(
        |(organization_id, membership_id, name, state, row_counts)| Record {
            organization_id,
            membership_id,
            name,
            state,
            row_counts,
        },
    ))
}
async fn lock_account(tx: &mut Transaction<'_, Postgres>, account: &str) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("personal-migration:{account}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
/// The billing cutover idempotency key of `account`'s move.
fn cutover_key(account: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{REQUEST_KEY}:{:x}", Sha256::digest(account.as_bytes()))
}

/// The request body of `POST /v1/workspaces/migrate-personal`.
pub struct Request<'a> {
    pub name: &'a str,
    pub idempotency_key: &'a str,
    pub dry_run: bool,
}

/// Move the signed-in account's legacy personal space into its organization.
/// `actor` is the caller's personal access. Idempotent: a migrated account
/// gets its workspace back. A dry run only reports counts and blockers.
pub async fn migrate(
    state: &AppState,
    actor: &Access,
    request: Request<'_>,
) -> Result<Value, ApiError> {
    let account = actor.actor.account_id.as_str();
    let name = request.name.trim();
    if account.is_empty()
        || actor.scope != Scope::Personal
        || name.is_empty()
        || name.chars().count() > 64
        || request.idempotency_key.is_empty()
        || request.idempotency_key.len() > 128
    {
        return Err(ApiError::bad_request("invalid_personal_migration_request"));
    }
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let movers = Movers {
        billing: state.store.billing.is_some(),
        github: state.store.github_native.is_some(),
        plugins: state.store.plugins.is_some(),
    };
    if request.dry_run {
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await?;
        let existing = record(&mut tx, account, false).await?;
        let survey = survey(&mut tx, account, movers).await?;
        tx.rollback().await?;
        let mut report = survey.report();
        report["dryRun"] = json!(true);
        report["migrated"] = json!(existing.as_ref().is_some_and(|r| r.state == "migrated"));
        if let Some(existing) = existing {
            report["workspace"] = existing.response(true)["workspace"].clone();
        }
        return Ok(report);
    }
    if !state.organizations_enabled {
        return Err(ApiError::forbidden("organization_workspaces_disabled"));
    }
    let api = crate::routes::workspace_members::directory(state)?;
    let started = now();
    let mut tx = pool.begin().await?;
    // Concurrent calls queue here; the second one finds the first's record.
    lock_account(&mut tx, account).await?;
    if let Some(existing) = record(&mut tx, account, true).await? {
        tx.rollback().await?;
        if existing.state != "migrated" {
            return Err(ApiError::conflict("personal_migration_reversed"));
        }
        return Ok(existing.response(true));
    }
    let survey = survey(&mut tx, account, movers).await?;
    if !survey.blockers.is_empty() {
        return Err(survey.error());
    }
    // The external id depends only on the account, so retries with another
    // idempotency key still find the same organization.
    let external = crate::routes::workspace_members::organization_external_id(account, REQUEST_KEY);
    let org =
        crate::routes::workspace_members::owned_organization(api, account, &external, name).await?;
    let workspace = workspace_owner(&org.id);
    let membership = Membership {
        id: org.membership_id.clone(),
        user_id: account.to_owned(),
        organization_id: org.id.clone(),
        status: "active".into(),
        role: MembershipRole {
            slug: "owner".into(),
        },
    };
    let owner_access = Access {
        actor: actor.actor.clone(),
        scope: Scope::Organization {
            organization_id: org.id.clone(),
        },
        owner_id: workspace.clone(),
        membership: Some(membership),
    };
    let mut moved = Map::new();
    let mut billing_cutover = Value::Null;
    if survey.cutover {
        let billing = state.store.billing.as_ref().ok_or_else(|| {
            ApiError::unavailable("personal_migration_billing_cutover_unavailable")
        })?;
        let mut control = (**billing).clone();
        if survey.github_installations > 0 {
            if let Some(github) = &state.store.github_native {
                control =
                    control.with_workspace_cutover_github(github.clone(), owner_access.clone());
            }
        }
        // The destination's writer fence mirrors the account's, as the
        // cutover requires both to be Rust-owned.
        sqlx::query("INSERT INTO zuse_rust_control_owners(resource_kind,resource_id,backend,generation,updated_at) SELECT resource_kind,$2,backend,1,$3 FROM zuse_rust_control_owners WHERE resource_kind='billing' AND resource_id=$1 AND backend='rust' ON CONFLICT DO NOTHING")
            .bind(account)
            .bind(&workspace)
            .bind(started)
            .execute(&mut *tx)
            .await?;
        billing_cutover = control
            .cutover_workspace_billing_in(
                &mut tx,
                account,
                &workspace,
                &org.membership_id,
                &cutover_key(account),
                REASON,
                true,
                started,
            )
            .await?;
    } else if survey.github_installations > 0 {
        let github = state
            .store
            .github_native
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("personal_migration_github_unavailable"))?;
        let proof = github
            .prepare_workspace_cutover(account, &owner_access)
            .await?;
        proof.apply(&mut tx).await?;
        moved.insert(
            "zuse_rust_github_installations.owner_id".into(),
            json!(survey.github_installations),
        );
    }
    for column in OWNER_COLUMNS.iter().filter(|c| c.treatment == Rekey) {
        if !present(&mut tx, column.table, column.column).await? {
            continue;
        }
        let rows = rekey(
            &mut tx,
            column.table,
            column.column,
            &column.form.legacy(account),
            &workspace,
        )
        .await?;
        if rows > 0 {
            moved.insert(key(column), json!(rows));
        }
    }
    let personal = Form::Tenant.legacy(account);
    if survey.plugin_servers > 0 || survey.plugin_connections > 0 {
        let (servers, connections) = match &state.store.plugins {
            Some(plugins) => plugins.move_tenant(&mut *tx, &personal, &workspace).await?,
            None => (
                0,
                crate::plugins::move_tenant_connections(&mut *tx, &personal, &workspace).await?,
            ),
        };
        moved.insert("zuse_plugin_servers.tenant_id".into(), json!(servers));
        moved.insert(
            "zuse_plugin_connections.tenant_id".into(),
            json!(connections),
        );
    }
    if survey.cutover {
        for (name, rows) in &survey.moving {
            moved.entry(name.clone()).or_insert(json!(rows));
        }
    }
    let counts = json!({
        "counts": moved,
        "kept": survey.kept,
        "billingCutover": billing_cutover,
        "githubCutover": survey.github_installations > 0,
    });
    crate::routes::workspace_members::register_organization(
        &mut tx,
        account,
        REQUEST_KEY,
        name,
        &org.id,
    )
    .await?;
    sqlx::query("INSERT INTO zuse_personal_workspace_migrations(account_id,organization_id,membership_id,name,idempotency_key,state,started_at,finished_at,row_counts) VALUES($1,$2,$3,$4,$5,'migrated',$6,$7,$8)")
        .bind(account)
        .bind(&org.id)
        .bind(&org.membership_id)
        .bind(&org.name)
        .bind(request.idempotency_key)
        .bind(started)
        .bind(now())
        .bind(&counts)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if survey.cutover {
        if let Some(billing) = &state.store.billing {
            // The move committed; a stale cached view refreshes on its own.
            if let Err(error) = billing.refresh_cutover_owner(&workspace).await {
                tracing::warn!(
                    code = error.code,
                    "migrated workspace billing view not refreshed"
                );
            }
        }
    }
    if let Some(plugins) = &state.store.plugins {
        plugins.forget_tenants(&[&personal, &workspace]);
    }
    tracing::info!(
        organization = %org.id,
        tables = moved.len(),
        "legacy personal space moved into its workspace"
    );
    Ok(json!({
        "workspace": {"id": org.id, "name": org.name, "role": "owner", "membershipId": org.membership_id},
        "migrated": true,
        "duplicate": false,
        "counts": moved,
        "kept": survey.kept,
    }))
}

/// Operator rollback: move everything `organization:<id>` owns in the plain
/// and plugin tables back to `account`, and unregister the organization so
/// it is no longer listed. The WorkOS organization is left for the operator.
///
/// Moves made by the billing or GitHub cutover are not reversed here; those
/// accounts need the operator cutover procedure, so this refuses them. Run
/// it before anyone else joins the workspace: it cannot tell their rows apart.
/// Without `apply` it reports what would move and changes nothing.
pub async fn reverse(
    pool: &PgPool,
    plugins: Option<&crate::plugins::PluginControl>,
    account: &str,
    reason: &str,
    apply: bool,
) -> Result<Value, ApiError> {
    if account.is_empty() || reason.trim().is_empty() || reason.len() > 1024 {
        return Err(ApiError::bad_request("invalid_personal_migration_reverse"));
    }
    let mut tx = pool.begin().await?;
    lock_account(&mut tx, account).await?;
    let existing = record(&mut tx, account, true)
        .await?
        .filter(|r| r.state == "migrated")
        .ok_or_else(|| ApiError::not_found("personal_migration_not_found"))?;
    if !existing.row_counts["billingCutover"].is_null()
        || existing.row_counts["githubCutover"] == true
    {
        return Err(ApiError::conflict(
            "personal_migration_reverse_requires_operator_cutover",
        ));
    }
    let workspace = workspace_owner(&existing.organization_id);
    let personal = Form::Tenant.legacy(account);
    let mut restored = Map::new();
    for column in OWNER_COLUMNS
        .iter()
        .filter(|c| matches!(c.treatment, Rekey | Plugins))
    {
        if !present(&mut tx, column.table, column.column).await? {
            continue;
        }
        let rows = count(&mut tx, column.table, column.column, &workspace).await?;
        if rows > 0 {
            restored.insert(key(column), json!(rows));
        }
    }
    let servers = restored
        .get("zuse_plugin_servers.tenant_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if servers > 0 && plugins.is_none() {
        return Err(ApiError::unavailable(
            "personal_migration_plugins_unavailable",
        ));
    }
    if !apply {
        tx.rollback().await?;
        return Ok(
            json!({"preview":true,"organizationId":existing.organization_id,"counts":restored}),
        );
    }
    for column in OWNER_COLUMNS.iter().filter(|c| c.treatment == Rekey) {
        if present(&mut tx, column.table, column.column).await? {
            rekey(
                &mut tx,
                column.table,
                column.column,
                &workspace,
                &column.form.legacy(account),
            )
            .await?;
        }
    }
    if restored.contains_key("zuse_plugin_connections.tenant_id") || servers > 0 {
        match plugins {
            Some(plugins) => {
                plugins.move_tenant(&mut *tx, &workspace, &personal).await?;
            }
            None => {
                crate::plugins::move_tenant_connections(&mut *tx, &workspace, &personal).await?;
            }
        }
    }
    sqlx::query("DELETE FROM zuse_workspace_provisioning WHERE actor_id=$1 AND request_key=$2")
        .bind(account)
        .bind(REQUEST_KEY)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE zuse_personal_workspace_migrations SET state='reversed',reversed_at=$2,reverse_reason=$3 WHERE account_id=$1")
        .bind(account)
        .bind(now())
        .bind(reason)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if let Some(plugins) = plugins {
        plugins.forget_tenants(&[&personal, &workspace]);
    }
    Ok(
        json!({"preview":false,"organizationId":existing.organization_id,"counts":restored,"reversed":true}),
    )
}

#[cfg(test)]
pub(crate) mod tests;
