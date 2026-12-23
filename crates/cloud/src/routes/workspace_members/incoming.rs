//! Account-scoped invitation inbox. Directory credentials and tokens stay server side.
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspaces/invitations", get(list))
        .route("/v1/workspaces/invitations/accept", post(accept))
        .route("/v1/workspaces/invitations/decline", post(decline))
}

async fn actor(state: &AppState, headers: &HeaderMap) -> Result<Access, ApiError> {
    let access = personal_actor(state, headers).await?;
    if !state.organizations_enabled {
        return Err(ApiError::forbidden("organization_workspaces_disabled"));
    }
    Ok(access)
}

async fn verified_email(api: &WorkosDirectory, user_id: &str) -> Result<Option<String>, ApiError> {
    let user = api.user(user_id).await?;
    Ok(user["email"]
        .as_str()
        .filter(|email| {
            !email.is_empty() && user["id"] == user_id && user["email_verified"] == true
        })
        .map(str::to_owned))
}

fn addressed_to(invitation: &Value, email: &str) -> bool {
    invitation["email"]
        .as_str()
        .is_some_and(|address| address.eq_ignore_ascii_case(email))
}

pub(super) fn pending(invitation: &Value) -> bool {
    invitation["state"] == "pending"
        && invitation["expires_at"]
            .as_str()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .is_some_and(|expiry| expiry > chrono::Utc::now())
}

async fn list(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let access = personal_actor(&state, &headers).await?;
    if !state.organizations_enabled {
        return Ok(Json(json!({"invitations":[]})));
    }
    let api = directory(&state)?;
    let Some(email) = verified_email(api, &access.actor.account_id).await? else {
        return Ok(Json(json!({"invitations":[]})));
    };
    let rows: Vec<Value> = api.list_filtered("invitations", "email", &email).await?;
    let candidates: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let organization = row["organization_id"].as_str()?;
            let id = row["id"].as_str()?;
            (addressed_to(row, &email) && pending(row)).then_some((row, organization, id))
        })
        .collect();
    let profiles = super::super::chat_sharing::cached_profiles(
        api,
        candidates
            .iter()
            .filter_map(|(row, _, _)| row["inviter_user_id"].as_str().map(str::to_owned)),
    )
    .await;
    let mut invitations = Vec::new();
    let mut names = std::collections::HashMap::new();
    for (row, organization, id) in candidates {
        if super::super::workspace_administration::is_closing(&state.store.pool, organization)
            .await?
        {
            continue;
        }
        if !names.contains_key(organization) {
            match workspace_name(api, organization).await {
                Ok(name) => {
                    names.insert(organization, name);
                }
                Err(error) if error.status == StatusCode::NOT_FOUND => continue,
                Err(error) => return Err(error),
            }
        }
        let inviter = row["inviter_user_id"]
            .as_str()
            .and_then(|id| profiles.get(id));
        invitations.push(json!({
            "id": id,
            "workspaceId": organization,
            "workspaceName": names[organization],
            "inviterName": inviter.map(|profile| profile.display_name()).unwrap_or("a workspace admin"),
            "role": row["role_slug"].as_str().unwrap_or("member"),
            "expiresAt": row["expires_at"],
        }));
    }
    Ok(Json(json!({"invitations":invitations})))
}

async fn workspace_name(api: &WorkosDirectory, organization: &str) -> Result<String, ApiError> {
    let workspace = api
        .request(
            reqwest::Method::GET,
            api.endpoint(&["organizations", organization]),
            None,
        )
        .await?;
    workspace["name"]
        .as_str()
        .filter(|_| workspace["id"] == organization)
        .map(str::to_owned)
        .ok_or_else(|| ApiError::unavailable("organizations_invalid_response"))
}

async fn accept(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InvitationAction>,
) -> Result<Json<Value>, ApiError> {
    respond(&state, &headers, &body.invitation_id, true)
        .await
        .map(Json)
}

async fn decline(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<InvitationAction>,
) -> Result<Json<Value>, ApiError> {
    respond(&state, &headers, &body.invitation_id, false)
        .await
        .map(Json)
}

async fn respond(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    accept: bool,
) -> Result<Value, ApiError> {
    let access = actor(state, headers).await?;
    let user = &access.actor.account_id;
    let api = directory(state)?;
    let not_found = || ApiError::not_found("workspace_invitation_not_found");
    if id.is_empty() || id.len() > 256 {
        return Err(not_found());
    }
    let email = verified_email(api, user).await?.ok_or_else(not_found)?;
    let invitation = api.invitation(id).await?;
    let organization = invitation["organization_id"]
        .as_str()
        .filter(|_| invitation["id"] == id && addressed_to(&invitation, &email))
        .ok_or_else(not_found)?;
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut connection = transition::locked(pool, organization).await?;
    let invitation = api.invitation(id).await?;
    let current_email = verified_email(api, user).await?.ok_or_else(not_found)?;
    if invitation["id"] != id
        || invitation["organization_id"] != organization
        || !addressed_to(&invitation, &current_email)
    {
        return Err(not_found());
    }
    if !accept {
        if invitation["state"] != "revoked" {
            if !pending(&invitation) {
                return Err(not_found());
            }
            api.invitation_action(id, "revoke").await?;
        }
        return Ok(json!({"invitationId":id,"declined":true}));
    }
    let is_pending = pending(&invitation);
    if !is_pending
        && (invitation["state"] != "accepted" || invitation["accepted_user_id"] != user.as_str())
    {
        return Err(not_found());
    }
    let name = workspace_name(api, organization).await?;
    let member =
        transition::accept_invitation(&mut connection, api, organization, user, id, is_pending)
            .await?;
    // Use the same registration read by workspace discovery and scoped access.
    // The invitation ID makes a lost response safe to retry.
    let now = chrono::Utc::now().timestamp_millis();
    sqlx::query("INSERT INTO zuse_workspace_provisioning(actor_id,request_key,name,organization_id,created_at)
                 VALUES($1,$2,$3,$4,$5) ON CONFLICT(actor_id,request_key) DO NOTHING")
        .bind(user).bind(format!("accepted-invitation:{id}")).bind(&name).bind(organization).bind(now)
        .execute(&mut *connection).await?;
    // As with hosted acceptance, the seat reconciler charges the agreement and
    // grants access to this immutable membership ID. Until then access is gated.
    drop(connection);
    if is_pending {
        let event = Event::new("workspace.member.join")
            .target(&member.id)
            .named(&current_email)
            .detail(json!({"role": member.role.slug, "via": "invitation"}));
        audit::record_by(state, organization, user, &member.id, event).await;
    }
    if WorkspaceRole::parse(&member.role.slug).is_some_and(|role| role.billable_seat()) {
        require_workspace_seat(&state.store.pool, organization, &member.id, now).await?;
    }
    Ok(
        json!({"invitationId":id,"workspace":{"id":organization,"name":name,"role":member.role.slug,"membershipId":member.id}}),
    )
}
