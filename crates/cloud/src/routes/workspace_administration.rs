//! Administrative state never grants access to another creator's content.
use super::*;
use crate::github::native::organizations::WorkosDirectory;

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
    let mut resources:Value=sqlx::query_scalar("SELECT jsonb_build_object('retainedResources',count(*),'hostedMachines',count(*) FILTER(WHERE provider_sandbox_id IS NOT NULL)) FROM api_cloud_workspaces WHERE account_id=$1 AND state<>'deleted'").bind(&access.owner_id).fetch_one(writer(&state)?).await?;
    if body.preview_only {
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
    let mut close_tx = writer(&state)?.begin().await?;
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
        let result:Result<bool,ApiError>=async {
        let membership = state.identity.membership(&actor, &org).await?;
        if membership.id != membership_id
            || membership.status != "active"
            || membership.role.slug != "owner"
        {
            return Ok(false);
        }
        let access = Access {
            actor: crate::auth::Principal { account_id: actor },
            scope: access::Scope::Organization {
                organization_id: org.clone(),
            },
            owner_id: format!("organization:{org}"),
            membership: Some(membership),
        };
        let now = chrono::Utc::now().timestamp_millis();
        let Some(billing) = &state.store.billing else {
            return Ok(false);
        };
        billing
            .cancel_workspace_subscription(&access.owner_id, &format!("workspace-close:{key}"), now)
            .await?;
        sqlx::query("UPDATE zuse_workspace_deletions SET state='cleaning',updated_at=$2 WHERE organization_id=$1").bind(&org).bind(now).execute(pool).await?;
        let resources:Vec<String>=sqlx::query_scalar("SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND state<>'deleted'").bind(&access.owner_id).fetch_all(pool).await?;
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
        let financial = billing
            .workspace_financial_liabilities(&access.owner_id)
            .await?;
        sqlx::query("UPDATE zuse_workspace_deletions SET detail=$2,updated_at=$3 WHERE organization_id=$1").bind(&org).bind(&financial).bind(now).execute(pool).await?;
        let remaining:i64=sqlx::query_scalar("SELECT count(*) FROM api_cloud_workspaces WHERE account_id=$1 AND (state<>'deleted' OR provider_sandbox_id IS NOT NULL)").bind(&access.owner_id).fetch_one(pool).await?;
        if remaining == 0 && financial["readyToClose"] == true {
            sqlx::query("UPDATE zuse_workspace_deletions SET state='closed',detail=$2,updated_at=$3 WHERE organization_id=$1").bind(&org).bind(&financial).bind(now).execute(pool).await?;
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
      }.await;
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
