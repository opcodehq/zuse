//! Administrative state never grants access to another creator's content.
use super::*;
use crate::github::native::organizations::{Directory, WorkosDirectory};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    idempotency_key: String,
    reason: String,
    name: Option<String>,
    expected_name: Option<String>,
    confirm_workspace_id: Option<String>,
    #[serde(default)]
    preview_only: bool,
}
fn validate(body: &Change) -> Result<(), ApiError> {
    if body.idempotency_key.is_empty()
        || body.idempotency_key.len() > 128
        || body.reason.trim().is_empty()
        || body.reason.len() > 2000
    {
        return Err(ApiError::bad_request("workspace_change_invalid"));
    }
    Ok(())
}
fn organization(access: &Access) -> Result<&str, ApiError> {
    access
        .owner_id
        .strip_prefix("organization:")
        .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))
}
fn directory(state: &AppState) -> Result<&WorkosDirectory, ApiError> {
    state
        .store
        .workspace_directory
        .as_deref()
        .ok_or_else(|| ApiError::unavailable("organizations_not_configured"))
}
fn writer(state: &AppState) -> Result<&sqlx::PgPool, ApiError> {
    state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))
}
pub(super) async fn audit(
    state: &AppState,
    access: &Access,
    action: &str,
    target: &str,
    reason: &str,
) -> Result<(), ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_audit_events') IS NOT NULL")
            .fetch_one(writer(state)?)
            .await?;
    if !installed {
        return Ok(());
    }
    sqlx::query("INSERT INTO zuse_workspace_audit_events(organization_id,actor_id,actor_membership_id,action,target_id,reason,created_at) VALUES($1,$2,$3,$4,$5,$6,$7)").bind(organization(access)?).bind(&access.actor.account_id).bind(access.membership.as_ref().map(|m|m.id.as_str()).unwrap_or("")).bind(action).bind(target).bind(reason).bind(chrono::Utc::now().timestamp_millis()).execute(writer(state)?).await?;
    Ok(())
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspace/audit", get(audit_log))
        .route("/v1/workspace/rename", post(rename))
        .route(
            "/v1/workspace/deletion",
            get(deletion).post(request_deletion),
        )
        .layer(DefaultBodyLimit::max(8192))
}
#[derive(Deserialize)]
struct Cursor {
    before: Option<i64>,
    limit: Option<i64>,
}
async fn audit_log(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',event_id,'actorId',actor_id,'membershipId',actor_membership_id,'action',action,'targetId',target_id,'reason',reason,'createdAt',created_at) FROM zuse_workspace_audit_events WHERE organization_id=$1 AND ($2::bigint IS NULL OR event_id<$2) ORDER BY event_id DESC LIMIT $3").bind(organization(&access)?).bind(cursor.before).bind(cursor.limit.unwrap_or(50).clamp(1,100)).fetch_all(writer(&state)?).await?;
    Ok(Json(
        json!({"events":rows,"nextCursor":rows.last().map(|r|r["id"].clone())}),
    ))
}
async fn refresh_administrator(
    state: &AppState,
    access: &Access,
    owner_only: bool,
) -> Result<(), ApiError> {
    let org = organization(access)?;
    let fresh = state
        .identity
        .membership(&access.actor.account_id, org)
        .await?;
    if fresh.user_id != access.actor.account_id
        || fresh.organization_id != org
        || fresh.status != "active"
        || access
            .membership
            .as_ref()
            .is_none_or(|original| original.id != fresh.id)
        || if owner_only {
            fresh.role.slug != "owner"
        } else {
            !matches!(fresh.role.slug.as_str(), "owner" | "admin")
        }
    {
        return Err(ApiError::forbidden("workspace_access_denied"));
    }
    Ok(())
}
async fn rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Change>,
) -> Result<Json<Value>, ApiError> {
    validate(&body)?;
    let access = state.access(&headers, AccessKind::Administration).await?;
    let org = organization(&access)?;
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.chars().count() <= 64)
        .ok_or_else(|| ApiError::bad_request("workspace_name_invalid"))?;
    let pool = writer(&state)?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("organization:{org}"))
        .execute(&mut *tx)
        .await?;
    lock_open(&mut tx, org).await?;
    refresh_administrator(&state, &access, false).await?;
    let api = directory(&state)?;
    let current = api
        .request(Method::GET, api.endpoint(&["organizations", org]), None)
        .await?;
    let input = json!({"name":name,"expectedName":body.expected_name,"reason":body.reason});
    let prior:Option<(Value,String)>=sqlx::query_as("SELECT input,state FROM zuse_workspace_admin_operations WHERE organization_id=$1 AND request_key=$2").bind(org).bind(&body.idempotency_key).fetch_optional(&mut *tx).await?;
    if prior.as_ref().is_some_and(|(old, _)| old != &input) {
        return Err(ApiError::conflict("workspace_idempotency_conflict"));
    }
    if prior.as_ref().is_some_and(|(_, state)| state == "complete") {
        return Ok(Json(
            json!({"workspace":{"id":org,"name":current["name"]},"duplicate":true}),
        ));
    }
    if prior.is_none() && body.expected_name.as_deref() != current["name"].as_str() {
        return Err(ApiError::conflict("workspace_name_changed"));
    }
    sqlx::query("INSERT INTO zuse_workspace_admin_operations(organization_id,request_key,kind,input,created_by,created_at) VALUES($1,$2,'rename',$3,$4,$5) ON CONFLICT DO NOTHING").bind(org).bind(&body.idempotency_key).bind(input).bind(&access.actor.account_id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
    tx.commit().await?;
    let mut mutation = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("organization:{org}"))
        .execute(&mut *mutation)
        .await?;
    lock_open(&mut mutation, org).await?;
    refresh_administrator(&state, &access, false).await?;
    let current = api
        .request(Method::GET, api.endpoint(&["organizations", org]), None)
        .await?;
    if current["name"].as_str() != body.expected_name.as_deref() && current["name"] != name {
        return Err(ApiError::conflict("workspace_name_changed"));
    }
    let updated = api
        .request(
            Method::PUT,
            api.endpoint(&["organizations", org]),
            Some(json!({"name":name})),
        )
        .await?;
    audit(&state, &access, "workspace.rename", org, &body.reason).await?;
    mutation.commit().await?;
    sqlx::query("UPDATE zuse_workspace_admin_operations SET state='complete' WHERE organization_id=$1 AND request_key=$2").bind(org).bind(&body.idempotency_key).execute(pool).await?;
    Ok(Json(json!({"workspace":{"id":org,"name":updated["name"]}})))
}
async fn deletion(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(d) FROM zuse_workspace_deletions d WHERE organization_id=$1",
    )
    .bind(organization(&access)?)
    .fetch_optional(writer(&state)?)
    .await?;
    Ok(Json(json!({"deletion":row})))
}
async fn table_present(pool: &sqlx::PgPool, table: &str) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar::<_, bool>("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(pool)
            .await?,
    )
}

async fn delete_scoped_rows(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    table: &str,
    column: &str,
    value: &str,
) -> Result<(), ApiError> {
    let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(&mut **tx)
        .await?;
    if !exists {
        return Ok(());
    }
    sqlx::query(&format!("DELETE FROM {table} WHERE {column}=$1"))
        .bind(value)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn request_deletion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Change>,
) -> Result<Json<Value>, ApiError> {
    validate(&body)?;
    let access = state.access(&headers, AccessKind::Administration).await?;
    let org = organization(&access)?;
    if access.membership.as_ref().map(|m| m.role.slug.as_str()) != Some("owner") {
        return Err(ApiError::forbidden("workspace_owner_required"));
    }
    let pool = writer(&state)?;
    let mut resources: Value = sqlx::query_scalar("SELECT jsonb_build_object('retainedResources',count(*),'hostedMachines',count(*) FILTER(WHERE provider_sandbox_id IS NOT NULL)) FROM api_cloud_workspaces WHERE account_id=$1 AND state<>'deleted'")
        .bind(&access.owner_id)
        .fetch_one(pool)
        .await?;
    if body.preview_only {
        let native_chats: i64 = if table_present(pool, "zuse_workspace_native_chats").await? {
            sqlx::query_scalar(
                "SELECT count(*) FROM zuse_workspace_native_chats WHERE organization_id=$1",
            )
            .bind(org)
            .fetch_one(pool)
            .await?
        } else {
            0
        };
        let mut teammates: usize = 0;
        let mut pending_invitations: usize = 0;
        if let Some(api) = state.store.workspace_directory.as_deref() {
            if let Ok(roster) = api.members(org).await {
                teammates = roster
                    .iter()
                    .filter(|m| {
                        m.organization_id == org
                            && m.status == "active"
                            && m.user_id != access.actor.account_id
                    })
                    .count();
            }
            if let Ok(invitations) = api.invitations(org).await {
                pending_invitations = invitations
                    .iter()
                    .filter(|inv| inv.state == "pending")
                    .count();
            }
        }
        let active_subscription = (table_present(pool, "api_entitlements").await?
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND provider_subscription_id IS NOT NULL AND status<>'ended')",
            )
            .bind(&access.owner_id)
            .fetch_one(pool)
            .await?)
            || (table_present(pool, "zuse_brokeboy_workspace_agreements").await?
                && sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM zuse_brokeboy_workspace_agreements WHERE account_id=$1 AND status='active')",
                )
                .bind(&access.owner_id)
                .fetch_one(pool)
                .await?);
        let already_requested = table_present(pool, "zuse_workspace_deletions").await?
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM zuse_workspace_deletions WHERE organization_id=$1)",
            )
            .bind(org)
            .fetch_one(pool)
            .await?;
        if let Some(obj) = resources.as_object_mut() {
            obj.insert("nativeChats".into(), json!(native_chats));
            obj.insert("teammates".into(), json!(teammates));
            obj.insert("pendingInvitations".into(), json!(pending_invitations));
            obj.insert("activeSubscription".into(), json!(active_subscription));
            obj.insert("alreadyRequested".into(), json!(already_requested));
        }
        return Ok(Json(
            json!({"preview":resources,"retainsFinancialHistory":true,"requiresConfirmation":org}),
        ));
    }
    if body.confirm_workspace_id.as_deref() != Some(org) {
        return Err(ApiError::bad_request(
            "workspace_delete_confirmation_required",
        ));
    }
    let now = chrono::Utc::now().timestamp_millis();
    let mut close_tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68149))")
        .bind(&access.owner_id)
        .execute(&mut *close_tx)
        .await?;
    refresh_administrator(&state, &access, true).await?;
    sqlx::query("INSERT INTO zuse_workspace_deletions(organization_id,request_key,actor_id,actor_membership_id,reason,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$6) ON CONFLICT DO NOTHING").bind(org).bind(&body.idempotency_key).bind(&access.actor.account_id).bind(&access.membership.as_ref().unwrap().id).bind(&body.reason).bind(now).execute(&mut *close_tx).await?;
    let saved: (String, String) = sqlx::query_as(
        "SELECT request_key,reason FROM zuse_workspace_deletions WHERE organization_id=$1",
    )
    .bind(org)
    .fetch_one(&mut *close_tx)
    .await?;
    if saved != (body.idempotency_key.clone(), body.reason.clone()) {
        return Err(ApiError::conflict("workspace_deletion_already_requested"));
    }
    sqlx::query("UPDATE zuse_workspace_deletions SET actor_id=$2,actor_membership_id=$3,updated_at=$4 WHERE organization_id=$1").bind(org).bind(&access.actor.account_id).bind(&access.membership.as_ref().unwrap().id).bind(now).execute(&mut *close_tx).await?;
    close_tx.commit().await?;
    audit(
        &state,
        &access,
        "workspace.deletion.request",
        org,
        &body.reason,
    )
    .await?;
    // Kick off cleanup right away instead of waiting for the next background tick.
    let bg = state.clone();
    tokio::spawn(async move {
        if let Err(error) = reconcile(&bg).await {
            tracing::warn!(
                code = error.code,
                "Immediate workspace deletion reconcile deferred"
            );
        }
    });
    Ok(Json(
        json!({"accepted":true,"state":"requested","resources":resources}),
    ))
}

/// Serialize new operations against the durable closing boundary. Callers keep
/// this transaction alive until their remote admission and local write finish.
pub(crate) async fn lock_open(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    organization: &str,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68149))")
        .bind(format!("organization:{organization}"))
        .execute(&mut **tx)
        .await?;
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_deletions') IS NOT NULL")
            .fetch_one(&mut **tx)
            .await?;
    if installed
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM zuse_workspace_deletions WHERE organization_id=$1)",
        )
        .bind(organization)
        .fetch_one(&mut **tx)
        .await?
    {
        return Err(ApiError::forbidden("workspace_closing"));
    }
    Ok(())
}

/// Whether deletion has been requested for `organization`.
pub(crate) async fn is_closing(pool: &sqlx::PgPool, organization: &str) -> Result<bool, ApiError> {
    if !table_present(pool, "zuse_workspace_deletions").await? {
        return Ok(false);
    }
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM zuse_workspace_deletions WHERE organization_id=$1)",
    )
    .bind(organization)
    .fetch_one(pool)
    .await?)
}

/// Financial recovery and retained content remain accessible after closure.
pub(crate) async fn require_open(pool: &sqlx::PgPool, organization: &str) -> Result<(), ApiError> {
    require_open_on(&mut *pool.acquire().await?, organization).await
}

/// `require_open` on a connection the caller already holds, for callers that
/// hold the workspace lock and must not wait for a second pool connection.
pub(crate) async fn require_open_on(
    conn: &mut sqlx::PgConnection,
    organization: &str,
) -> Result<(), ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_deletions') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;
    if installed
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM zuse_workspace_deletions WHERE organization_id=$1)",
        )
        .bind(organization)
        .fetch_one(&mut *conn)
        .await?
    {
        return Err(ApiError::forbidden("workspace_closing"));
    }
    Ok(())
}

async fn cleanup_workspace_data(
    state: &AppState,
    pool: &sqlx::PgPool,
    org: &str,
    owner: &str,
    now: i64,
) -> Result<(), ApiError> {
    if let Some(plugins) = &state.store.plugins {
        plugins.remove_workspace(owner).await?;
    }
    let mut tx = pool.begin().await?;
    // Disable workspace automations so no new runs start on a closing workspace.
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('zuse_workspace_automations') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        let disabled: Vec<(String, i64)> = sqlx::query_as(
            "UPDATE zuse_workspace_automations SET enabled=false,revision=revision+1,updated_at=$2
             WHERE organization_id=$1 AND enabled
             RETURNING automation_id,revision",
        )
        .bind(org)
        .bind(now)
        .fetch_all(&mut *tx)
        .await?;
        for (automation, revision) in disabled {
            crate::runtime::automations::workspace::register(
                &mut tx,
                owner,
                &automation,
                revision,
                false,
                None,
                now,
            )
            .await?;
        }
    }
    // Revoke workspace-scoped agent connections (teammates' personal-scope
    // connections live under their user id, not `organization:{org}`, so they
    // are untouched).
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('cloud_agent_connections') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query("UPDATE cloud_agent_connections SET state='revoked',credential_ciphertext=NULL,version=version+1,authority_epoch=authority_epoch+1,refresh_lease_id=NULL,refresh_lease_expires_at=NULL,updated_at=$2 WHERE owner_id=$1 AND (state<>'revoked' OR credential_ciphertext IS NOT NULL)")
            .bind(owner)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('cloud_auth_operations') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query("UPDATE cloud_auth_operations SET state='cancelled',operation_ciphertext=NULL,updated_at=$2 WHERE owner_id=$1 AND state IN ('queued','authorizing')")
            .bind(owner)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('api_cloud_projects') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query("UPDATE api_cloud_projects SET included=false,updated_at=$2 WHERE account_id=$1 AND included")
            .bind(owner)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('cloud_machine_images') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query("UPDATE cloud_machine_images SET state='superseded',updated_at=$2 WHERE owner_id=$1 AND state='queued'")
            .bind(owner)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('api_cloud_member_usage') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query("UPDATE api_cloud_member_usage SET held=false,updated_at=$2 WHERE account_id=$1 AND held")
            .bind(owner)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('api_bridge_session_grants') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query(
            "DELETE FROM api_bridge_session_grants g USING api_cloud_workspaces w
             WHERE w.workspace_id=g.workspace_id AND w.account_id=$1",
        )
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('api_bridge_attachments') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query(
            "DELETE FROM api_bridge_attachments a USING api_cloud_workspaces w
             WHERE w.workspace_id=a.workspace_id AND w.account_id=$1",
        )
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    }
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('zuse_rust_slack_members') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await?
        && sqlx::query_scalar::<_, bool>(
            "SELECT to_regclass('zuse_rust_slack_installs') IS NOT NULL",
        )
        .fetch_one(&mut *tx)
        .await?
    {
        sqlx::query(
            "DELETE FROM zuse_rust_slack_members m USING zuse_rust_slack_installs i
             WHERE m.team_id=i.team_id AND i.scope_owner=$1",
        )
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    }
    for (table, column) in [("zuse_workspace_native_chats", "organization_id")] {
        delete_scoped_rows(&mut tx, table, column, org).await?;
    }
    for (table, column) in [
        ("zuse_workspace_personal_secrets", "owner_id"),
        ("zuse_workspace_personal_machine", "owner_id"),
        ("zuse_rust_workload_secrets", "owner_id"),
        ("api_environment_credentials", "account_id"),
        ("api_model_connection_leases", "account_id"),
        ("api_model_connections", "account_id"),
        ("api_cloud_provider_connections", "account_id"),
        ("zuse_rust_provider_connections", "account_id"),
        ("zuse_rust_automation_outbox", "account_id"),
        ("zuse_rust_automation_events", "account_id"),
        ("zuse_rust_automation_ingress", "account_id"),
        ("zuse_rust_automation_registrations", "account_id"),
        ("zuse_rust_automation_launch_cancellations", "account_id"),
        ("api_bridge_always_grants", "account_id"),
        ("api_bridge_requests", "owner_id"),
        ("api_bridge_tasks", "owner_id"),
        ("api_bridge_computers", "owner_id"),
        ("api_bridge_primaries", "owner_id"),
        ("zuse_rust_slack_installs", "scope_owner"),
        ("zuse_rust_slack_zappers", "account_id"),
        ("zuse_rust_discord_jobs", "account_id"),
        ("zuse_rust_discord_servers", "account_id"),
        ("zuse_rust_discord_bots", "account_id"),
        ("zuse_rust_github_operations", "owner_id"),
        ("zuse_rust_github_installations", "owner_id"),
        ("zuse_rust_github_scopes", "owner_id"),
    ] {
        delete_scoped_rows(&mut tx, table, column, owner).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn remove_directory_members(
    state: &AppState,
    org: &str,
    keep_membership_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(api) = state.store.workspace_directory.as_deref() else {
        return Ok(());
    };
    // Revoke pending invitations first so nobody new can join during cleanup.
    match api.list::<Value>("invitations", org).await {
        Ok(invitations) => {
            for inv in invitations {
                if inv["state"] == "pending"
                    && let Some(id) = inv["id"].as_str().filter(|id| !id.is_empty())
                    && let Err(error) = api.invitation_action(id, "revoke").await
                    && !matches!(
                        error.status,
                        axum::http::StatusCode::NOT_FOUND | axum::http::StatusCode::CONFLICT
                    )
                {
                    return Err(error);
                }
            }
        }
        Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => return Ok(()),
        Err(error) => return Err(error),
    }
    // Remove teammates' memberships and invalidate their live access.
    let roster = match api.members(org).await {
        Ok(roster) => roster,
        Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut removed_any = false;
    for member in roster {
        if member.organization_id != org {
            continue;
        }
        if keep_membership_id.is_some_and(|keep| keep == member.id) {
            continue;
        }
        api.remove(&member.id).await?;
        removed_any = true;
        if let Some(runtime) = &state.runtime {
            runtime
                .invalidate_organization_access(org, &member.user_id)
                .await;
        }
    }
    if removed_any && let Some(runtime) = &state.runtime {
        runtime.bridge_changed();
    }
    Ok(())
}

async fn delete_directory_organization(state: &AppState, org: &str) -> Result<(), ApiError> {
    let Some(api) = state.store.workspace_directory.as_deref() else {
        return Ok(());
    };
    match api
        .request(Method::DELETE, api.endpoint(&["organizations", org]), None)
        .await
    {
        Ok(_) => Ok(()),
        Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) async fn reconcile(state: &AppState) -> Result<usize, ApiError> {
    let Some(pool) = &state.store.workspace_writer else {
        return Ok(0);
    };
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_deletions') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !installed {
        return Ok(0);
    }
    let rows:Vec<(String,String,String,String)>=sqlx::query_as("SELECT organization_id,request_key,actor_id,actor_membership_id FROM zuse_workspace_deletions WHERE state<>'closed' ORDER BY created_at LIMIT 10").fetch_all(pool).await?;
    let mut completed = 0;
    for (org, key, actor, membership_id) in rows {
        let result: Result<bool, ApiError> = async {
            // The owner's authority was verified and durably recorded when deletion
            // was requested. Construct administrative access from that record (using
            // the live membership when still present; if absent after an earlier
            // membership removal, confirm absence in the directory before resuming).
            let membership = match state.identity.membership(&actor, &org).await {
                Ok(m) if m.id == membership_id && m.status == "active" && m.role.slug == "owner" => m,
                Ok(_) => return Ok(false),
                Err(error)
                    if error.status == axum::http::StatusCode::NOT_FOUND
                        || error.code == "organization_access_denied" =>
                {
                    let absent = match state.store.workspace_directory.as_deref() {
                        Some(api) => match api.members(&org).await {
                            Ok(roster) => !roster.iter().any(|m| {
                                m.organization_id == org
                                    && m.id == membership_id
                                    && m.status == "active"
                            }),
                            Err(dir_err) if dir_err.status == axum::http::StatusCode::NOT_FOUND => {
                                true
                            }
                            Err(dir_err) => return Err(dir_err),
                        },
                        None => true,
                    };
                    if !absent {
                        return Ok(false);
                    }
                    crate::auth::Membership {
                        id: membership_id.clone(),
                        user_id: actor.clone(),
                        organization_id: org.clone(),
                        status: "active".into(),
                        role: crate::auth::MembershipRole { slug: "owner".into() },
                    }
                }
                Err(error) => return Err(error),
            };
            let access = Access {
                actor: crate::auth::Principal { account_id: actor },
                scope: access::Scope::Organization {
                    organization_id: org.clone(),
                },
                owner_id: format!("organization:{org}"),
                membership: Some(membership),
            };
            let now = chrono::Utc::now().timestamp_millis();
            // Cancel workspace Boundless add-on (if any) and workspace Stripe
            // subscriptions. Teammates' personal subscriptions are separate and
            // are not affected.
            crate::boundless::delete_or_guard(
                state.store.boundless.as_deref(),
                pool,
                &access.owner_id,
            )
            .await?;
            if let Some(billing) = &state.store.billing {
                billing
                    .cancel_workspace_subscription(
                        &access.owner_id,
                        &format!("workspace-close:{key}"),
                        now,
                    )
                    .await?;
            } else {
                let charged = (table_present(pool, "api_entitlements").await?
                    && sqlx::query_scalar::<_, bool>(
                        "SELECT EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND provider_subscription_id IS NOT NULL AND status<>'ended')",
                    )
                    .bind(&access.owner_id)
                    .fetch_one(pool)
                    .await?)
                    || (table_present(pool, "api_stripe_customers").await?
                        && sqlx::query_scalar::<_, bool>(
                            "SELECT EXISTS(SELECT 1 FROM api_stripe_customers WHERE account_id=$1 AND customer_id IS NOT NULL)",
                        )
                        .bind(&access.owner_id)
                        .fetch_one(pool)
                        .await?);
                if charged {
                    return Err(ApiError::unavailable("billing_provider_unavailable"));
                }
            }
            sqlx::query("UPDATE zuse_workspace_deletions SET state='cleaning',updated_at=$2 WHERE organization_id=$1")
                .bind(&org)
                .bind(now)
                .execute(pool)
                .await?;
            // Revoke workspace-scoped credentials, disable automations, clean up
            // native chats and workspace integrations.
            cleanup_workspace_data(state, pool, &org, &access.owner_id, now).await?;
            // Revoke pending invitations and remove teammates from WorkOS, keeping
            // the owner's membership until the final close step.
            remove_directory_members(state, &org, Some(&membership_id)).await?;
            // Delete every cloud computer / chat in the workspace.
            let resources: Vec<String> = sqlx::query_scalar(
                "SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND state<>'deleted'",
            )
            .bind(&access.owner_id)
            .fetch_all(pool)
            .await?;
            if let Some(runtime) = &state.runtime {
                for id in &resources {
                    runtime
                        .administrative_delete_workspace(
                            id,
                            &access,
                            Some(&format!("workspace-close:{key}:{id}")),
                            now,
                        )
                        .await?;
                }
            }
            let financial = if let Some(billing) = &state.store.billing {
                billing
                    .workspace_financial_liabilities(&access.owner_id)
                    .await?
            } else {
                json!({"readyToClose": true, "pending": {}, "invoiceStatusKnown": true})
            };
            sqlx::query("UPDATE zuse_workspace_deletions SET detail=$2,updated_at=$3 WHERE organization_id=$1")
                .bind(&org)
                .bind(&financial)
                .bind(now)
                .execute(pool)
                .await?;
            let remaining: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM api_cloud_workspaces WHERE account_id=$1 AND (state<>'deleted' OR provider_sandbox_id IS NOT NULL)",
            )
            .bind(&access.owner_id)
            .fetch_one(pool)
            .await?;
            if remaining == 0 && financial["readyToClose"] == true {
                // Remove any remaining directory memberships (including the owner)
                // and delete the WorkOS organization.
                remove_directory_members(state, &org, None).await?;
                delete_directory_organization(state, &org).await?;
                sqlx::query("UPDATE zuse_workspace_deletions SET state='closed',detail=$2,updated_at=$3 WHERE organization_id=$1")
                    .bind(&org)
                    .bind(&financial)
                    .bind(now)
                    .execute(pool)
                    .await?;
                audit(
                    state,
                    &access,
                    "workspace.deletion.closed",
                    &org,
                    "Durable financial and physical cleanup completed",
                )
                .await?;
                return Ok(true);
            }
            Ok(false)
        }
        .await;
        match result {
            Ok(true) => completed += 1,
            Ok(false) => {}
            Err(error) => tracing::warn!(code = error.code, "Workspace closure recovery deferred"),
        }
    }
    Ok(completed)
}

impl AppState {
    pub async fn reconcile_workspace_administration(&self) -> Result<usize, ApiError> {
        reconcile(self).await
    }
}

#[cfg(test)]
mod tests;
