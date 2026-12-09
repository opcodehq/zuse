//! WorkOS remains membership authority. Workspace locks serialize last-owner changes.
use super::*;
use crate::access::Scope;
use crate::github::native::organizations::{Directory, WorkosDirectory};
use zuse_protocol::workspace_account::WorkspaceRole;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Mutation {
    membership_id: String,
    role: Option<WorkspaceRole>,
    #[serde(default)]
    preview_only: bool,
    #[serde(default)]
    expected_preview: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    email: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InvitationAction {
    invitation_id: String,
}
fn directory(state: &AppState) -> Result<&WorkosDirectory, ApiError> {
    state
        .store
        .workspace_directory
        .as_deref()
        .ok_or_else(|| ApiError::unavailable("organizations_not_configured"))
}
fn org(access: &Access) -> Result<&str, ApiError> {
    match &access.scope {
        Scope::Organization { organization_id } => Ok(organization_id),
        _ => Err(ApiError::bad_request("workspace_scope_required")),
    }
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/workspaces",
            get(list_workspaces).post(create_workspace),
        )
        .route("/v1/workspaces/default", post(default_workspace))
        .merge(incoming::routes())
        .route("/v1/workspace/team", get(team))
        .route("/v1/workspace/agreement", get(agreement))
        .route("/v1/workspace/admission", post(admission))
        .route("/v1/workspace/resources/{id}/cleanup", post(cleanup))
        .route("/v1/workspace/resources", get(resources))
        .route("/v1/workspace/members", get(members))
        .route("/v1/workspace/members/update", post(update))
        .route("/v1/workspace/invitations", get(invitations).post(invite))
        .route("/v1/workspace/invitations/resend", post(resend))
        .route("/v1/workspace/invitations/revoke", post(revoke))
        .layer(DefaultBodyLimit::max(8192))
}
async fn members(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let members = directory(&state)?.members(org(&access)?).await?;
    let mut rows = vec![];
    for member in members {
        let user = match directory(&state)?
            .request(
                reqwest::Method::GET,
                directory(&state)?.endpoint(&["user_management", "users", &member.user_id]),
                None,
            )
            .await
        {
            Ok(user) => user,
            Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => Value::Null,
            Err(error) => return Err(error),
        };
        let display_name = format!(
            "{} {}",
            user["first_name"].as_str().unwrap_or(""),
            user["last_name"].as_str().unwrap_or("")
        );
        rows.push(json!({"id":member.id,"userId":member.user_id,"displayName":if display_name.trim().is_empty(){"Member"}else{display_name.trim()},"email":user["email"],"status":member.status,"role":member.role.slug}));
    }
    Ok(Json(json!({"members":rows})))
}

pub(super) async fn team_usage(
    state: &AppState,
    access: &Access,
) -> Result<Vec<zuse_protocol::usage::TeamMinutes>, ApiError> {
    let usage = state.store.member_limits(&access.owner_id, chrono::Utc::now().timestamp_millis()).await?.usage;
    let directory = directory(state)?;
    let roster = directory.members(org(access)?).await.unwrap_or_default();
    let users: std::collections::HashMap<_, _> = roster.into_iter()
        .map(|member| (member.id, member.user_id)).collect();
    let names = super::chat_sharing::cached_profiles(
        directory, usage.iter().filter_map(|usage| users.get(&usage.membership_id).cloned()),
    ).await;
    Ok(usage.into_iter().map(|minutes| {
        let name = users.get(&minutes.membership_id)
            .and_then(|member| names.get(member))
            .map(|profile| profile.display_name().to_owned())
            .unwrap_or_else(|| {
                let mut chars = minutes.membership_id.char_indices().rev();
                let start = chars.nth(4).map_or(0, |(i, _)| i);
                format!("Member {}", &minutes.membership_id[start..])
            });
        zuse_protocol::usage::TeamMinutes { name, minutes }
    }).collect())
}
async fn invitations(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let invitations: Vec<Value> = directory(&state)?
        .list("invitations", org(&access)?)
        .await?;
    // Return an explicit projection, never invitation acceptance tokens.
    Ok(Json(
        json!({"invitations":invitations.iter().map(|i|json!({"id":i["id"],"email":i["email"],"state":i["state"],"expiresAt":i["expires_at"]})).collect::<Vec<_>>() }),
    ))
}
async fn invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Invite>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let organization = org(&access)?;
    if body.email.len() > 254
        || body.email.trim() != body.email
        || !body.email.contains('@')
        || body
            .email
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(ApiError::bad_request("invalid_invitation_email"));
    }
    let api = directory(&state)?;
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("organization:{organization}"))
        .execute(&mut *tx)
        .await?;
    super::workspace_administration::lock_open(&mut tx, organization).await?;
    let roster = api.members(organization).await?;
    if !roster.iter().any(|m| {
        m.user_id == access.actor.account_id
            && m.organization_id == organization
            && m.status == "active"
            && matches!(m.role.slug.as_str(), "owner" | "admin")
            && access
                .membership
                .as_ref()
                .is_some_and(|original| original.id == m.id)
    }) {
        return Err(ApiError::forbidden("workspace_access_denied"));
    }
    let invitations: Vec<Value> = api.list("invitations", organization).await?;
    if let Some(existing) = invitations.iter().find(|i| {
        i["organization_id"] == organization
            && i["state"] == "pending"
            && i["email"]
                .as_str()
                .is_some_and(|email| email.eq_ignore_ascii_case(&body.email))
    }) {
        return Ok(Json(
            json!({"invitation":{"id":existing["id"],"email":existing["email"],"state":existing["state"]},"duplicate":true}),
        ));
    }
    let value=api.request(reqwest::Method::POST,api.endpoint(&["user_management","invitations"]),Some(json!({"email":body.email,"organization_id":organization,"inviter_user_id":access.actor.account_id,"role_slug":"member"}))).await?;
    tx.commit().await?;
    super::workspace_administration::audit(
        &state,
        &access,
        "workspace.invitation.create",
        value["id"].as_str().unwrap_or(""),
        "Workspace invitation created",
    )
    .await?;
    Ok(Json(
        json!({"invitation":{"id":value["id"],"email":value["email"],"state":value["state"]}}),
    ))
}
async fn revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InvitationAction>,
) -> Result<Json<Value>, ApiError> {
    change_pending_invitation(&state, &headers, &body.invitation_id, "revoke").await?;
    Ok(Json(json!({"revoked":true})))
}

async fn resend(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InvitationAction>,
) -> Result<Json<Value>, ApiError> {
    change_pending_invitation(&state, &headers, &body.invitation_id, "resend").await?;
    Ok(Json(json!({"resent":true})))
}

async fn change_pending_invitation(
    state: &AppState,
    headers: &HeaderMap,
    invitation_id: &str,
    action: &'static str,
) -> Result<(), ApiError> {
    let access = state.access(headers, AccessKind::Administration).await?;
    let api = directory(state)?;
    let organization = org(&access)?;
    let rows: Vec<Value> = api.list("invitations", organization).await?;
    if !rows.iter().any(|i| {
        i["id"] == invitation_id
            && i["organization_id"] == organization
            && i["state"] == "pending"
    }) {
        return Err(ApiError::not_found("workspace_invitation_not_found"));
    }
    api.request(
        reqwest::Method::POST,
        api.endpoint(&[
            "user_management",
            "invitations",
            invitation_id,
            action,
        ]),
        Some(json!({})),
    )
    .await?;
    super::workspace_administration::audit(
        state,
        &access,
        &format!("workspace.invitation.{action}"),
        invitation_id,
        "Pending workspace invitation updated",
    )
    .await
}
mod incoming;
mod transition;
pub(crate) use transition::require_content_membership;

async fn update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Mutation>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    transition::submit(&state, &access, body).await.map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cleanup {
    action: String,
    idempotency_key: String,
}
async fn cleanup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Cleanup>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    access.require_workspace_administration()?;
    let runtime = state
        .runtime
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("cloud_runtime_writes_disabled"))?;
    let now = chrono::Utc::now().timestamp_millis();
    let value = match body.action.as_str() {
        "pause" => {
            runtime
                .administrative_lifecycle_action(
                    &id,
                    &access,
                    zuse_protocol::cloud_lifecycle::Action::Pause,
                    Some(&body.idempotency_key),
                    now,
                )
                .await?
        }
        "archive" => {
            runtime
                .administrative_lifecycle_action(
                    &id,
                    &access,
                    zuse_protocol::cloud_lifecycle::Action::Archive,
                    Some(&body.idempotency_key),
                    now,
                )
                .await?
        }
        "delete" => {
            runtime
                .administrative_delete_workspace(&id, &access, Some(&body.idempotency_key), now)
                .await?
        }
        _ => return Err(ApiError::bad_request("workspace_cleanup_only")),
    };
    Ok(Json(value))
}

#[cfg(test)]
mod tests;

async fn resources(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    access.require_workspace_administration()?;
    let billing: bool = sqlx::query_scalar("SELECT to_regclass('api_cloud_billing_usage') IS NOT NULL AND to_regclass('api_cloud_billing_periods') IS NOT NULL AND to_regclass('api_cloud_billing_reservations') IS NOT NULL").fetch_one(&state.store.pool).await?;
    let cost = if billing {
        ", 'providerCostMicros', (SELECT COALESCE(SUM(u.provider_cost_micros),0) FROM api_cloud_billing_usage u JOIN api_cloud_billing_periods p USING(period_id) WHERE p.account_id=$1 AND u.resource_kind='workspace' AND u.resource_id=w.workspace_id), 'costProvisional', EXISTS(SELECT 1 FROM api_cloud_billing_reservations r JOIN api_cloud_billing_periods p USING(period_id) WHERE p.account_id=$1 AND r.resource_kind='workspace' AND r.resource_id=w.workspace_id AND r.expires_at>$2)"
    } else {
        ", 'providerCostMicros', NULL, 'costProvisional', true"
    };
    let sql = format!(
        "SELECT jsonb_build_object('resourceId',workspace_id,'state',state,'desiredState',desired_state,'creatorUserId',request_config#>>'{{sharingPolicy,creatorSubject}}','createdAt',created_at{cost}) FROM api_cloud_workspaces w WHERE account_id=$1 AND state<>'deleted' AND $2::bigint>=0 ORDER BY created_at DESC,workspace_id LIMIT 200"
    );
    let rows: Vec<Value> = sqlx::query_scalar(&sql)
        .bind(&access.owner_id)
        .bind(chrono::Utc::now().timestamp_millis())
        .fetch_all(&state.store.pool)
        .await?;
    Ok(Json(json!({"resources":rows})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    name: Option<String>,
    idempotency_key: String,
}
async fn personal_actor(state: &AppState, headers: &HeaderMap) -> Result<Access, ApiError> {
    let mut headers = headers.clone();
    headers.remove("x-zuse-workspace");
    state.setup_access(&headers, AccessKind::Content).await
}
async fn list_workspaces(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = personal_actor(&state, &headers).await?;
    let mut workspaces = vec![];
    if state.organizations_enabled {
        for workspace in user_workspaces(directory(&state)?, &access.actor.account_id).await? {
            let id = workspace["id"].as_str().unwrap_or("");
            if state.organization_ids.iter().any(|p| p == id)
                || state.store.registered_workspace_organization(id).await?
            {
                workspaces.push(workspace);
            }
        }
    }
    Ok(Json(json!({"workspaces":workspaces})))
}
async fn user_workspaces(api: &WorkosDirectory, user: &str) -> Result<Vec<Value>, ApiError> {
    let rows: Vec<Value> = api
        .list_filtered("organization_memberships", "user_id", user)
        .await?;
    let mut result = vec![];
    for row in rows
        .into_iter()
        .filter(|r| r["user_id"] == user && r["status"] == "active")
    {
        let id = row["organization_id"]
            .as_str()
            .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))?;
        let org = api
            .request(
                reqwest::Method::GET,
                api.endpoint(&["organizations", id]),
                None,
            )
            .await?;
        result.push(
            json!({"id":id,"name":org["name"],"role":row["role"]["slug"],"membershipId":row["id"]}),
        );
    }
    Ok(result)
}
async fn create_workspace(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Create>,
) -> Result<Json<Value>, ApiError> {
    provision(&state, &headers, body, false).await
}
async fn default_workspace(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Create>,
) -> Result<Json<Value>, ApiError> {
    provision(&state, &headers, body, true).await
}
async fn provision(
    state: &AppState,
    headers: &HeaderMap,
    body: Create,
    default: bool,
) -> Result<Json<Value>, ApiError> {
    use sha2::{Digest, Sha256};
    if !state.organizations_enabled {
        return Err(ApiError::forbidden("organization_workspaces_disabled"));
    }
    let access = personal_actor(state, headers).await?;
    let actor = &access.actor.account_id;
    let api = directory(state)?;
    let name = body
        .name
        .unwrap_or_else(|| "My workspace".into())
        .trim()
        .to_owned();
    if name.is_empty()
        || name.chars().count() > 64
        || body.idempotency_key.is_empty()
        || body.idempotency_key.len() > 128
        || body.idempotency_key.starts_with("accepted-invitation:")
    {
        return Err(ApiError::bad_request("invalid_workspace_request"));
    }
    let key = if default {
        "default-workspace-v1"
    } else {
        body.idempotency_key.as_str()
    };
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68134))")
        .bind(actor)
        .execute(&mut *tx)
        .await?;
    let external = format!(
        "zuse-{:x}",
        Sha256::digest(format!("{actor}:{key}").as_bytes())
    );
    if default {
        let existing = user_workspaces(api, actor).await?;
        if let Some(workspace) = existing.first() {
            let existing_id = workspace["id"]
                .as_str()
                .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))?;
            if state.organization_ids.iter().any(|id| id == existing_id)
                || state
                    .store
                    .registered_workspace_organization(existing_id)
                    .await?
            {
                let native_default: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_provisioning WHERE actor_id=$1 AND request_key='default-workspace-v1' AND organization_id=$2)").bind(actor).bind(existing_id).fetch_one(&mut *tx).await?;
                return Ok(Json(
                    json!({"workspace":workspace,"nativeDefault":native_default && existing.len()==1}),
                ));
            }
            // A previous request may have created the organization and membership
            // before its local commit was lost. Recover only our deterministic
            // default organization; unrelated pre-existing memberships stay untouched.
            match api
                .request(
                    reqwest::Method::GET,
                    api.endpoint(&["organizations", "external_id", &external]),
                    None,
                )
                .await
            {
                Ok(org) => {
                    if let Some(recovered) = existing.iter().find(|row| row["id"] == org["id"]) {
                        let id = org["id"].as_str().ok_or_else(|| {
                            ApiError::unavailable("organizations_invalid_response")
                        })?;
                        sqlx::query("INSERT INTO zuse_workspace_provisioning(actor_id,request_key,name,organization_id,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT(actor_id,request_key) DO NOTHING").bind(actor).bind(key).bind(&name).bind(id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
                        tx.commit().await?;
                        return Ok(Json(
                            json!({"workspace":recovered,"recovered":true,"nativeDefault":existing.len()==1}),
                        ));
                    }
                }
                Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => {}
                Err(error) => return Err(error),
            }
            return Ok(Json(json!({"workspace":workspace,"nativeDefault":false})));
        }
    }
    let saved:Option<(String,Option<String>)>=sqlx::query_as("SELECT name,organization_id FROM zuse_workspace_provisioning WHERE actor_id=$1 AND request_key=$2").bind(actor).bind(key).fetch_optional(&mut *tx).await?;
    if saved.as_ref().is_some_and(|(prior, _)| prior != &name) {
        return Err(ApiError::conflict("workspace_idempotency_conflict"));
    }
    // External ID recovers an acknowledged or unacknowledged create without another org.
    let org = match api
        .request(
            reqwest::Method::GET,
            api.endpoint(&["organizations", "external_id", &external]),
            None,
        )
        .await
    {
        Ok(value) => value,
        Err(e) if e.status == axum::http::StatusCode::NOT_FOUND => {
            api.request(
                reqwest::Method::POST,
                api.endpoint(&["organizations"]),
                Some(json!({"name":name,"external_id":external})),
            )
            .await?
        }
        Err(e) => return Err(e),
    };
    if org["name"] != name {
        return Err(ApiError::conflict("workspace_idempotency_conflict"));
    }
    let id = org["id"]
        .as_str()
        .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))?;
    let members = api.members(id).await?;
    let member = if let Some(member) = members
        .iter()
        .find(|m| m.user_id == *actor && m.status == "active")
    {
        if member.role.slug != "owner" {
            return Err(ApiError::conflict("workspace_owner_bootstrap_required"));
        }
        json!({"id":member.id})
    } else {
        api.request(
            reqwest::Method::POST,
            api.endpoint(&["user_management", "organization_memberships"]),
            Some(json!({"organization_id":id,"user_id":actor,"role_slug":"owner"})),
        )
        .await?
    };
    sqlx::query("INSERT INTO zuse_workspace_provisioning(actor_id,request_key,name,organization_id,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT(actor_id,request_key) DO UPDATE SET organization_id=EXCLUDED.organization_id").bind(actor).bind(key).bind(name).bind(id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"workspace":{"id":id,"name":org["name"],"role":"owner","membershipId":member["id"]},"nativeDefault":default}),
    ))
}
async fn team(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Membership).await?;
    let role = access.membership.as_ref().map(|m| m.role.slug.clone());
    let membership_id = access.membership.as_ref().map(|m| m.id.clone());
    // Everyone sees how new chats start; owners and admins change it.
    let defaults = match access.owner_id.strip_prefix("organization:") {
        // Display only: an unreadable setting never hides the roster.
        Some(org) => super::workspace_defaults::defaults(&state.store.pool, org)
            .await
            .unwrap_or(Value::Null),
        None => Value::Null,
    };
    if role.as_deref() == Some("billing") {
        let directory = directory(&state)?;
        let organization = org(&access)?;
        let roster: Vec<_> = directory
            .members(organization)
            .await?
            .into_iter()
            .filter(|m| m.organization_id == organization && m.status == "active")
            .collect();
        let profiles = super::chat_sharing::cached_profiles(
            directory,
            roster.iter().map(|member| member.user_id.clone()),
        )
        .await;
        let billing_members: Vec<_> = roster
            .iter()
            .map(|member| {
                json!({
                    "id": member.id,
                    "displayName": profiles.get(&member.user_id).map(|profile| profile.display_name()),
                })
            })
            .collect();
        return Ok(Json(json!({
            "role": role, "membershipId": membership_id, "members": [],
            "invitations": [], "resources": [], "defaults": defaults,
            "billingMembers": billing_members,
        })));
    }
    if !role
        .as_deref()
        .is_some_and(|r| matches!(r, "owner" | "admin"))
    {
        return Ok(Json(
            json!({"role":role,"membershipId":membership_id,"members":[],"invitations":[],"resources":[],"defaults":defaults}),
        ));
    }
    let Json(m) = members(State(state.clone()), headers.clone()).await?;
    let Json(i) = invitations(State(state.clone()), headers.clone()).await?;
    let Json(r) = resources(State(state), headers).await?;
    Ok(Json(
        json!({"role":role,"membershipId":membership_id,"members":m["members"],"invitations":i["invitations"],"resources":r["resources"],"defaults":defaults}),
    ))
}

impl crate::store::Store {
    pub async fn registered_workspace_organization(&self, org: &str) -> Result<bool, ApiError> {
        let installed: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_workspace_provisioning') IS NOT NULL")
                .fetch_one(&self.pool)
                .await?;
        if !installed {
            return Ok(false);
        }
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_workspace_provisioning WHERE organization_id=$1)",
        )
        .bind(org)
        .fetch_one(&self.pool)
        .await
        .map_err(Into::into)
    }
}


async fn agreement(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = match state.access(&headers, AccessKind::Billing).await {
        Ok(access) => access,
        Err(error) if error.status == axum::http::StatusCode::FORBIDDEN => {
            state.access(&headers, AccessKind::Content).await?
        }
        Err(error) => return Err(error),
    };
    Ok(Json(
        state
            .store
            .workspace_agreement_view(&access.owner_id, chrono::Utc::now().timestamp_millis())
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Admission {
    capability: String,
}
async fn admission(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Admission>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    super::workspace_administration::require_open(&state.store.pool, org(&access)?).await?;
    org(&access)?;
    if !matches!(body.capability.as_str(), "own-machines" | "byok") {
        return Err(ApiError::bad_request("invalid_workspace_capability"));
    }
    state
        .store
        .require_workspace_platform(
            &access.owner_id,
            &body.capability,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
    Ok(Json(
        json!({"allowed":true,"workspaceId":org(&access)?,"userId":access.actor.account_id,"membershipId":access.membership.as_ref().map(|m|&m.id),"capability":body.capability}),
    ))
}

mod seats;
pub(crate) use seats::require_workspace_seat;
use seats::membership_roster_hash;
