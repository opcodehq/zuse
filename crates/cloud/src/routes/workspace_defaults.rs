//! Workspace-wide defaults. Owners and admins choose how new cloud chats
//! start; everyone in the workspace can read the choice.
use super::*;

pub(super) const PRIVATE: &str = "private";
pub(super) const WORKSPACE_VIEW: &str = "workspace-view";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    /// `private` or `workspace-view`.
    new_chat_sharing: String,
    /// The revision the caller read; `0` when nothing was saved yet.
    expected_revision: i64,
}

fn organization(access: &Access) -> Result<&str, ApiError> {
    access
        .owner_id
        .strip_prefix("organization:")
        .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspace/defaults", get(read).put(update))
        .layer(DefaultBodyLimit::max(4096))
}

/// `{newChatSharing, revision}` for a workspace; private with revision 0 when
/// nothing was saved or the optional table is absent.
pub(super) async fn defaults(pool: &sqlx::PgPool, organization: &str) -> Result<Value, ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_settings') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    let row: Option<(String, i64)> = if installed {
        sqlx::query_as(
            "SELECT new_chat_sharing,revision FROM zuse_workspace_settings WHERE organization_id=$1",
        )
        .bind(organization)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };
    let (sharing, revision) = row.unwrap_or((PRIVATE.into(), 0));
    Ok(json!({"newChatSharing":sharing,"revision":revision,"available":installed}))
}

async fn read(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    let org = organization(&access)?;
    Ok(Json(defaults(&state.store.pool, org).await?))
}

async fn update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Update>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    access.require_workspace_administration()?;
    let org = organization(&access)?.to_owned();
    if ![PRIVATE, WORKSPACE_VIEW].contains(&body.new_chat_sharing.as_str())
        || body.expected_revision < 0
        || body.expected_revision == i64::MAX
    {
        return Err(ApiError::bad_request("workspace_defaults_invalid"));
    }
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut tx = pool.begin().await?;
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_workspace_settings') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await?;
    if !installed {
        return Err(ApiError::unavailable("workspace_defaults_unavailable"));
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("workspace-settings:{org}"))
        .execute(&mut *tx)
        .await?;
    super::workspace_administration::lock_open(&mut tx, &org).await?;
    let current: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM zuse_workspace_settings WHERE organization_id=$1")
            .bind(&org)
            .fetch_optional(&mut *tx)
            .await?;
    if current.unwrap_or(0) != body.expected_revision {
        return Err(ApiError::conflict("workspace_defaults_changed"));
    }
    let revision = body.expected_revision + 1;
    sqlx::query("INSERT INTO zuse_workspace_settings(organization_id,revision,new_chat_sharing,updated_by,updated_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT(organization_id) DO UPDATE SET revision=EXCLUDED.revision,new_chat_sharing=EXCLUDED.new_chat_sharing,updated_by=EXCLUDED.updated_by,updated_at=EXCLUDED.updated_at")
        .bind(&org)
        .bind(revision)
        .bind(&body.new_chat_sharing)
        .bind(&access.actor.account_id)
        .bind(chrono::Utc::now().timestamp_millis())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    super::workspace_administration::audit(
        &state,
        &access,
        "workspace.defaults.update",
        &body.new_chat_sharing,
        "New chat sharing default changed",
    )
    .await?;
    Ok(Json(
        json!({"newChatSharing":body.new_chat_sharing,"revision":revision,"available":true}),
    ))
}
