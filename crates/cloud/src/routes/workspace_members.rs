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
struct Revoke {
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
        .route("/v1/workspace/team", get(team))
        .route("/v1/workspace/agreement", get(agreement))
        .route("/v1/workspace/admission", post(admission))
        .route("/v1/workspace/resources/{id}/cleanup", post(cleanup))
        .route("/v1/workspace/resources", get(resources))
        .route("/v1/workspace/members", get(members))
        .route("/v1/workspace/members/update", post(update))
        .route("/v1/workspace/invitations", get(invitations).post(invite))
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
    Json(body): Json<Revoke>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let api = directory(&state)?;
    let rows: Vec<Value> = api.list("invitations", org(&access)?).await?;
    if !rows.iter().any(|i| {
        i["id"] == body.invitation_id
            && i["organization_id"].as_str() == Some(org(&access).unwrap_or(""))
    }) {
        return Err(ApiError::not_found("workspace_invitation_not_found"));
    }
    api.request(
        reqwest::Method::POST,
        api.endpoint(&[
            "user_management",
            "invitations",
            &body.invitation_id,
            "revoke",
        ]),
        Some(json!({})),
    )
    .await?;
    super::workspace_administration::audit(
        &state,
        &access,
        "workspace.invitation.revoke",
        &body.invitation_id,
        "Workspace invitation revoked",
    )
    .await?;
    Ok(Json(json!({"revoked":true})))
}
async fn update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Mutation>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Administration).await?;
    let billing_now = chrono::Utc::now().timestamp_millis();
    let organization = org(&access)?;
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
    if body.role.is_some_and(|role| role != WorkspaceRole::Billing) {
        super::workspace_administration::lock_open(&mut tx, organization).await?;
    }
    let members = api.members(organization).await?;
    let actor = members
        .iter()
        .find(|m| {
            m.user_id == access.actor.account_id
                && m.id == access.membership.as_ref().map_or("", |m| m.id.as_str())
                && m.organization_id == organization
                && m.status == "active"
        })
        .ok_or_else(|| ApiError::forbidden("organization_access_denied"))?;
    let actor_role = WorkspaceRole::parse(&actor.role.slug)
        .filter(|r| r.can_manage())
        .ok_or_else(|| ApiError::forbidden("workspace_access_denied"))?;
    if body.role.is_none()
        && !members.iter().any(|m| {
            m.id == body.membership_id && m.organization_id == organization && m.status == "active"
        })
    {
        let recorded:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_member_changes WHERE organization_id=$1 AND membership_id=$2 AND desired_role IS NULL)").bind(organization).bind(&body.membership_id).fetch_one(&mut *tx).await?;
        if recorded {
            return Ok(Json(
                json!({"updated":true,"duplicate":true,"cleanupPending":[],"cleanupRecoveryPending":true}),
            ));
        }
    }
    let target = members
        .iter()
        .find(|m| {
            m.id == body.membership_id && m.organization_id == organization && m.status == "active"
        })
        .ok_or_else(|| ApiError::not_found("workspace_member_not_found"))?;
    let mut seat_increase = None;
    let mut seat_preview = json!({"seatBilling":false,"seatChargeMicros":0});
    if let Some(billing) = &state.store.billing {
        let existing = members
            .iter()
            .filter(|m| {
                m.organization_id == organization
                    && m.status == "active"
                    && WorkspaceRole::parse(&m.role.slug).is_some_and(|r| r.billable_seat())
            })
            .count();
        let before = WorkspaceRole::parse(&target.role.slug).is_some_and(|r| r.billable_seat());
        let after = body.role.is_some_and(|r| r.billable_seat());
        let next = existing.saturating_sub(usize::from(before)) + usize::from(after);
        let preview = billing
            .preview_workspace_seats(
                &access.owner_id,
                u32::try_from(next).map_err(|_| ApiError::conflict("workspace_member_limit"))?,
                billing_now,
            )
            .await?;
        seat_preview = preview.clone();
        seat_preview["agreement"] = serde_json::to_value(
            billing
                .workspace_agreement(&access.owner_id, chrono::Utc::now().timestamp_millis())
                .await?,
        )
        .map_err(|_| ApiError::unavailable("workspace_agreement_invalid"))?;
        if next > existing && preview["seatBilling"] == true {
            seat_increase = Some(next as u32);
        }
    }
    let previous = WorkspaceRole::parse(&target.role.slug)
        .ok_or_else(|| ApiError::conflict("workspace_role_migration_required"))?;
    if target.directory_managed {
        return Err(ApiError::conflict("workspace_member_directory_managed"));
    }
    if (previous == WorkspaceRole::Owner || body.role == Some(WorkspaceRole::Owner))
        && actor_role != WorkspaceRole::Owner
    {
        return Err(ApiError::forbidden("workspace_owner_required"));
    }
    if previous == WorkspaceRole::Owner
        && body.role != Some(WorkspaceRole::Owner)
        && members
            .iter()
            .filter(|m| {
                m.organization_id == organization && m.status == "active" && m.role.slug == "owner"
            })
            .count()
            <= 1
    {
        return Err(ApiError::conflict("workspace_last_owner"));
    }
    use sha2::{Digest, Sha256};
    let preview_fingerprint=format!("{:x}",Sha256::digest(serde_json::to_vec(&json!({"actor":actor.id,"target":target.id,"role":body.role,"roster":membership_roster_hash(&members),"preview":seat_preview})).map_err(|_|ApiError::unavailable("workspace_preview_invalid"))?));
    if body.preview_only {
        return Ok(Json(
            json!({"preview":seat_preview,"previewFingerprint":preview_fingerprint,"membershipId":body.membership_id,"role":body.role}),
        ));
    }
    if seat_preview["seatBilling"] == true
        && body.expected_preview.as_deref() != Some(preview_fingerprint.as_str())
    {
        return Err(ApiError::conflict("workspace_membership_preview_changed"));
    }
    if body.role.is_some_and(|r| r != WorkspaceRole::Billing) {
        let installed: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL")
                .fetch_one(&mut *tx)
                .await?;
        if installed {
            sqlx::query("UPDATE zuse_workspace_member_changes SET state='complete' WHERE organization_id=$1 AND membership_id=$2").bind(organization).bind(&target.id).execute(&mut *tx).await?;
        }
    }
    if let Some(count) = seat_increase {
        let plan_id = state
            .store
            .billing
            .as_ref()
            .unwrap()
            .workspace_agreement(&access.owner_id, chrono::Utc::now().timestamp_millis())
            .await?
            .map(|terms| terms.plan_id)
            .unwrap_or_default();
        let roster_hash = membership_roster_hash(&members);
        let requested = body.role.map(|role| {
            serde_json::to_value(role)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        });
        let saved:Option<String>=sqlx::query_scalar("SELECT operation_key FROM zuse_workspace_seat_intents WHERE organization_id=$1 AND membership_id=$2 AND roster_hash=$3 AND requested_role=$4 AND plan_id=$5 AND state IN ('pending','paid') ORDER BY created_at DESC LIMIT 1").bind(organization).bind(&target.id).bind(&roster_hash).bind(&requested).bind(&plan_id).fetch_optional(&mut *tx).await?;
        let key = saved.unwrap_or_else(|| format!("member-seat:{}", uuid::Uuid::new_v4()));
        // This timestamp is also the reviewed billing quote. Recovery must
        // never substitute a newer proration window before first submission.
        let now = billing_now;
        sqlx::query("INSERT INTO zuse_workspace_seat_intents(operation_key,organization_id,membership_id,requested_role,desired_count,created_at,actor_id,actor_membership_id,actor_role,expected_role,roster_hash,expires_at,plan_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) ON CONFLICT DO NOTHING").bind(&key).bind(organization).bind(&target.id).bind(requested).bind(i64::from(count)).bind(now).bind(&actor.user_id).bind(&actor.id).bind(&actor.role.slug).bind(&target.role.slug).bind(&roster_hash).bind(now+86_400_000).bind(&plan_id).execute(&mut *tx).await?;
        let intent_state: String = sqlx::query_scalar(
            "SELECT state FROM zuse_workspace_seat_intents WHERE operation_key=$1",
        )
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?;
        if intent_state == "cancelled" {
            return Err(ApiError::conflict(
                "workspace_seat_intent_expired_or_changed",
            ));
        }
        tx.commit().await?;
        tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("organization:{organization}"))
            .execute(&mut *tx)
            .await?;
        super::workspace_administration::lock_open(&mut tx, organization).await?;
        let current = api.members(organization).await?;
        if membership_roster_hash(&current) != roster_hash
            || !current
                .iter()
                .any(|m| m.id == actor.id && m.status == "active" && m.role.slug == actor.role.slug)
            || !current.iter().any(|m| {
                m.id == target.id
                    && m.status == "active"
                    && m.role.slug == target.role.slug
                    && !m.directory_managed
            })
        {
            return Err(ApiError::conflict("workspace_membership_changed_retry"));
        }
        let result = state
            .store
            .billing
            .as_ref()
            .unwrap()
            .apply_workspace_seats(&access.owner_id, count, &key, billing_now)
            .await?;
        if result["status"] != "paid"
            || result["paidSeatQuantity"].as_u64().unwrap_or(0) < u64::from(count)
        {
            return Err(ApiError::conflict("workspace_seat_payment_pending"));
        }
        if state
            .store
            .billing
            .as_ref()
            .unwrap()
            .workspace_agreement(&access.owner_id, chrono::Utc::now().timestamp_millis())
            .await?
            .map(|terms| terms.plan_id)
            .unwrap_or_default()
            != plan_id
            || membership_roster_hash(&api.members(organization).await?) != roster_hash
        {
            return Err(ApiError::conflict("workspace_membership_changed_retry"));
        }
        sqlx::query("UPDATE zuse_workspace_seat_intents SET state='paid' WHERE operation_key=$1")
            .bind(&key)
            .execute(&mut *tx)
            .await?;
    }
    let (method, path, payload) = match body.role {
        Some(role) => (
            reqwest::Method::PUT,
            vec![
                "user_management",
                "organization_memberships",
                target.id.as_str(),
            ],
            json!({"role_slug":role}),
        ),
        None => (
            reqwest::Method::DELETE,
            vec![
                "user_management",
                "organization_memberships",
                target.id.as_str(),
            ],
            json!({}),
        ),
    };
    let revoking = body.role.is_none() || body.role == Some(WorkspaceRole::Billing);
    if revoking {
        sqlx::query("INSERT INTO zuse_workspace_member_changes(organization_id,membership_id,actor_id,target_user_id,desired_role,updated_at,actor_role) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(organization_id,membership_id) DO UPDATE SET desired_role=EXCLUDED.desired_role,actor_id=EXCLUDED.actor_id,actor_role=EXCLUDED.actor_role,state='pending',updated_at=EXCLUDED.updated_at")
            .bind(organization).bind(&target.id).bind(&access.actor.account_id).bind(&target.user_id).bind(body.role.map(|_|"billing")).bind(chrono::Utc::now().timestamp_millis()).bind(&actor.role.slug).execute(&mut *tx).await?;
        if body.role.is_none() {
            let installed: bool =
                sqlx::query_scalar("SELECT to_regclass('api_github_enrollments') IS NOT NULL")
                    .fetch_one(&mut *tx)
                    .await?;
            if installed {
                sqlx::query("UPDATE api_github_enrollments SET data=data || jsonb_build_object('blocked',true,'reservedUntil',0,'revision',$3::text) WHERE organization_id=$1 AND account_id=$2").bind(organization).bind(&target.user_id).bind(uuid::Uuid::new_v4().to_string()).execute(&mut *tx).await?;
            }
        }
        // Commit the intent before WorkOS; a lost acknowledgement is recoverable.
        tx.commit().await?;
        tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("organization:{organization}"))
            .execute(&mut *tx)
            .await?;
        // The committed-intent gap may have admitted an ownership change.
        // Never act on the previous roster after reacquiring the lock.
        let current = api.members(organization).await?;
        if current
            .iter()
            .any(|m| m.id == target.id && m.status == "active" && m.role.slug == "owner")
            && (actor_role != WorkspaceRole::Owner
                || current
                    .iter()
                    .filter(|m| {
                        m.organization_id == organization
                            && m.status == "active"
                            && m.role.slug == "owner"
                    })
                    .count()
                    <= 1)
        {
            return Err(ApiError::conflict("workspace_owner_change_requires_retry"));
        }
    }
    if let Err(error) = api
        .request(
            method,
            api.endpoint(&path),
            if body.role.is_none() {
                None
            } else {
                Some(payload)
            },
        )
        .await
    {
        if body.role.is_some() || error.status != axum::http::StatusCode::NOT_FOUND {
            return Err(error);
        }
    }
    if seat_increase.is_some() {
        sqlx::query("UPDATE zuse_workspace_seat_intents SET state='applied' WHERE organization_id=$1 AND membership_id=$2 AND state='paid'").bind(organization).bind(&target.id).execute(&mut *tx).await?;
    }
    if let Some(runtime) = &state.runtime {
        runtime
            .invalidate_organization_access(organization, &target.user_id)
            .await;
    }
    tx.commit().await?;
    let mut cleanup_pending = Vec::new();
    if body.role.is_none() || body.role == Some(WorkspaceRole::Billing) {
        // Chats shared with this membership stop being shared with it.
        super::chat_sharing::revoke_member_grants(
            pool,
            &access.owner_id,
            &target.id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
        // Shared plugins signed in with this member's account need a new sign-in.
        crate::plugins::member_departed(
            &mut *pool.acquire().await?,
            &access.owner_id,
            &target.id,
            &target.user_id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await?;
        // Their computers stop serving this workspace's chats.
        super::bridge_approvals::member_departed(
            &mut *pool.acquire().await?,
            &access.owner_id,
            &target.user_id,
        )
        .await?;
        if let Some(runtime) = &state.runtime {
            runtime.bridge_changed();
        }
        if let Some(runtime) = &state.runtime {
            let ids:Vec<String> = sqlx::query_scalar("SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND request_config#>>'{sharingPolicy,creatorMembershipId}'=$2 AND state NOT IN ('deleted','deleting','archived','paused') ORDER BY workspace_id")
                .bind(&access.owner_id).bind(&target.id).fetch_all(&state.store.pool).await?;
            for id in ids {
                let command = format!("member-revoked:{}", target.id);
                if runtime
                    .administrative_lifecycle_action(
                        &id,
                        &access,
                        zuse_protocol::cloud_lifecycle::Action::Pause,
                        Some(&command),
                        chrono::Utc::now().timestamp_millis(),
                    )
                    .await
                    .is_err()
                {
                    cleanup_pending.push(id);
                }
            }
        }
    }
    super::workspace_administration::audit(
        &state,
        &access,
        if body.role.is_none() {
            "workspace.member.remove"
        } else {
            "workspace.member.role"
        },
        &target.id,
        "Workspace membership administration",
    )
    .await?;
    Ok(Json(
        json!({"updated":true,"cleanupPending":cleanup_pending}),
    ))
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
mod tests {
    use super::*;
    use crate::auth::{Identity, Membership, MembershipRole, Principal};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};
    type Roster = Arc<Mutex<Vec<Value>>>;
    struct FixtureIdentity(Roster);
    #[async_trait]
    impl Identity for FixtureIdentity {
        async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
            Ok(Principal {
                account_id: token.into(),
            })
        }
        async fn membership(&self, user: &str, organization: &str) -> Result<Membership, ApiError> {
            let rows = self.0.lock().unwrap();
            let row = rows
                .iter()
                .find(|m| {
                    m["user_id"] == user
                        && m["organization_id"] == organization
                        && m["status"] == "active"
                })
                .ok_or_else(|| ApiError::forbidden("organization_access_denied"))?;
            Ok(Membership {
                id: row["id"].as_str().unwrap().into(),
                user_id: user.into(),
                organization_id: organization.into(),
                status: "active".into(),
                role: MembershipRole {
                    slug: row["role"]["slug"].as_str().unwrap().into(),
                },
            })
        }
    }
    fn headers(user: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {user}")).unwrap(),
        );
        headers.insert(
            "x-zuse-workspace",
            HeaderValue::from_static("organization:team"),
        );
        headers
    }
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn default_workspace_recovers_registration_after_lost_local_commit() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1")
        ));
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        let schema = format!("workspace_recovery_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
        sqlx::raw_sql(include_str!(
            "../../migrations/0067_workspace_memberships.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let roster: Roster = Arc::new(Mutex::new(vec![
            json!({"id":"owner-membership","user_id":"alice","organization_id":"org-recovered","status":"active","role":{"slug":"owner"}}),
        ]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let app = Router::new()
            .route(
                "/user_management/organization_memberships",
                get(|State(rows): State<Roster>| async move {
                    Json(json!({"data":*rows.lock().unwrap(),"list_metadata":{"after":null}}))
                }),
            )
            .route(
                "/organizations/org-recovered",
                get(|| async { Json(json!({"id":"org-recovered","name":"My workspace"})) }),
            )
            .route(
                "/organizations/external_id/{external}",
                get(|Path(external): Path<String>| async move {
                    use sha2::{Digest, Sha256};
                    assert_eq!(
                        external,
                        format!("zuse-{:x}", Sha256::digest(b"alice:default-workspace-v1"))
                    );
                    Json(json!({"id":"org-recovered","name":"My workspace"}))
                }),
            )
            .with_state(roster.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut store = crate::store::Store::from_pool(pool.clone());
        store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));
        let state = AppState {
            store,
            identity: Arc::new(FixtureIdentity(roster)),
            organizations_enabled: true,
            organization_ids: Arc::new(vec![]),
            runtime: None,
            gateway: Arc::new(crate::gateway::Hub::default()),
        };
        assert!(
            !state
                .store
                .registered_workspace_organization("org-recovered")
                .await
                .unwrap()
        );
        let Json(result) = default_workspace(
            State(state.clone()),
            headers("alice"),
            Json(Create {
                name: None,
                idempotency_key: "client-retry".into(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(result["recovered"], true);
        assert_eq!(result["workspace"]["id"], "org-recovered");
        assert_eq!(result["nativeDefault"], true);
        let Json(list) = list_workspaces(State(state.clone()), headers("alice"))
            .await
            .unwrap();
        assert_eq!(list["workspaces"].as_array().unwrap().len(), 1);
        default_workspace(
            State(state.clone()),
            headers("alice"),
            Json(Create {
                name: None,
                idempotency_key: "different-client-retry".into(),
            }),
        )
        .await
        .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_workspace_provisioning")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
        task.abort();
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn owner_changes_are_serialized_and_cross_workspace_targets_are_rejected() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1")
        ));
        let roster: Roster = Arc::new(Mutex::new(vec![
            json!({"id":"one","user_id":"alice","organization_id":"team","status":"active","role":{"slug":"owner"}}),
            json!({"id":"two","user_id":"bob","organization_id":"team","status":"active","role":{"slug":"owner"}}),
            json!({"id":"outside","user_id":"carol","organization_id":"other","status":"active","role":{"slug":"owner"}}),
        ]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            reqwest::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let service = Router::new()
            .route(
                "/user_management/organization_memberships",
                get(|State(rows): State<Roster>| async move {
                    Json(json!({"data":*rows.lock().unwrap(),"list_metadata":{"after":null}}))
                }),
            )
            .route(
                "/user_management/organization_memberships/{id}",
                axum::routing::put(
                    |State(rows): State<Roster>,
                     Path(id): Path<String>,
                     Json(body): Json<Value>| async move {
                        let mut rows = rows.lock().unwrap();
                        let row = rows.iter_mut().find(|r| r["id"] == id).unwrap();
                        row["role"]["slug"] = body["role_slug"].clone();
                        Json(row.clone())
                    },
                ),
            )
            .with_state(roster.clone());
        let task = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        let schema = format!("workspace_members_{}", uuid::Uuid::new_v4().simple());
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let mut scoped = reqwest::Url::parse(&url).unwrap();
        scoped
            .query_pairs_mut()
            .append_pair("options", &format!("-csearch_path={schema}"));
        let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
        sqlx::raw_sql(include_str!(
            "../../migrations/0066_workspace_agreements.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        sqlx::raw_sql(include_str!(
            "../../migrations/0067_workspace_memberships.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let mut store = crate::store::Store::from_pool(pool.clone());
        store.workspace_directory = Some(Arc::new(WorkosDirectory::fixture(origin)));
        let state = AppState {
            store,
            identity: Arc::new(FixtureIdentity(roster.clone())),
            organizations_enabled: true,
            organization_ids: Arc::new(vec!["team".into()]),
            runtime: None,
            gateway: Arc::new(crate::gateway::Hub::default()),
        };
        let cross = update(
            State(state.clone()),
            headers("alice"),
            Json(Mutation {
                membership_id: "outside".into(),
                role: Some(WorkspaceRole::Member),
                preview_only: false,
                expected_preview: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(cross.code, "workspace_member_not_found");
        let Json(preview) = update(
            State(state.clone()),
            headers("alice"),
            Json(Mutation {
                membership_id: "one".into(),
                role: Some(WorkspaceRole::Member),
                preview_only: true,
                expected_preview: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(preview["preview"]["seatBilling"], false);
        assert_eq!(
            roster
                .lock()
                .unwrap()
                .iter()
                .find(|m| m["id"] == "one")
                .unwrap()["role"]["slug"],
            "owner"
        );
        let changes: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_workspace_member_changes")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(changes, 0);
        let (first, second) = tokio::join!(
            update(
                State(state.clone()),
                headers("alice"),
                Json(Mutation {
                    membership_id: "one".into(),
                    role: Some(WorkspaceRole::Member),
                    preview_only: false,
                    expected_preview: None,
                })
            ),
            update(
                State(state.clone()),
                headers("bob"),
                Json(Mutation {
                    membership_id: "two".into(),
                    role: Some(WorkspaceRole::Member),
                    preview_only: false,
                    expected_preview: None,
                })
            )
        );
        assert_ne!(first.is_ok(), second.is_ok());
        assert_eq!(
            roster
                .lock()
                .unwrap()
                .iter()
                .filter(|m| m["organization_id"] == "team" && m["role"]["slug"] == "owner")
                .count(),
            1
        );
        for member in roster
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|m| m["organization_id"] == "team")
        {
            member["role"]["slug"] = json!("admin");
        }
        let first = state
            .store
            .bootstrap_workspace_owner("team", "one", "admin", "Explicit owner migration fixture")
            .await
            .unwrap();
        assert_eq!(first["bootstrapped"], true);
        let replay = state
            .store
            .bootstrap_workspace_owner("team", "one", "admin", "Explicit owner migration fixture")
            .await
            .unwrap();
        assert_eq!(replay["duplicate"], true);
        assert_eq!(
            state
                .store
                .bootstrap_workspace_owner("team", "two", "admin", "Different migration")
                .await
                .unwrap_err()
                .code,
            "workspace_owner_bootstrap_conflict"
        );
        sqlx::query("INSERT INTO zuse_brokeboy_agreement_terms(plan_id,terms,created_at) VALUES('seat-test',$1,0)").bind(json!({"seatPriceMicros":1000000})).execute(&pool).await.unwrap();
        sqlx::raw_sql("INSERT INTO zuse_brokeboy_workspace_agreements(account_id,revision,plan_id,effective_at,idempotency_key,request,reason,created_at) VALUES('organization:team',1,'seat-test',0,'fixture','{}','fixture',0)").execute(&pool).await.unwrap();
        assert_eq!(
            require_workspace_seat(&pool, "team", "one", 1)
                .await
                .unwrap_err()
                .code,
            "workspace_seat_payment_pending"
        );
        sqlx::raw_sql("INSERT INTO zuse_workspace_seat_grants VALUES('team','one','seat-test',0)")
            .execute(&pool)
            .await
            .unwrap();
        require_workspace_seat(&pool, "team", "one", 1)
            .await
            .unwrap();
        assert!(
            require_workspace_seat(&pool, "team", "new-membership", 1)
                .await
                .is_err()
        );
        assert!(
            require_workspace_seat(&pool, "team", "two", 1)
                .await
                .is_err()
        );
        require_workspace_seat(&pool, "other-team", "one", 1)
            .await
            .unwrap(); // flat/unassigned retains legacy policy
        task.abort();
        pool.close().await;
        sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}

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

impl AppState {
    pub(crate) async fn record_account_workspace_departures(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        account: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        if !self.organizations_enabled {
            return Ok(());
        }
        let api = directory(self)?;
        let mut memberships: Vec<crate::github::native::organizations::Member> = api
            .list_filtered("organization_memberships", "user_id", account)
            .await?;
        memberships.retain(|member| member.user_id == account);
        memberships.sort_by(|a, b| a.organization_id.cmp(&b.organization_id));
        for member in memberships {
            let org = &member.organization_id;
            if !self.organization_ids.contains(org)
                && !self.store.registered_workspace_organization(org).await?
            {
                continue;
            }
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("organization:{org}"))
                .execute(&mut **tx)
                .await?;
            let roster = api.members(org).await?;
            if roster.iter().any(|current| {
                current.id == member.id && current.status == "active" && current.role.slug == "owner"
            }) {
                let departing: Vec<String> = sqlx::query_scalar("SELECT target_user_id FROM zuse_workspace_member_changes WHERE organization_id=$1 AND desired_role IS NULL AND state<>'complete'")
                    .bind(org).fetch_all(&mut **tx).await?;
                if !roster.iter().any(|other| {
                    other.organization_id == *org && other.user_id != account
                        && other.status == "active" && other.role.slug == "owner"
                        && !departing.contains(&other.user_id)
                }) {
                    return Err(ApiError::conflict("workspace_transfer_ownership_required"));
                }
            }
            sqlx::query("INSERT INTO zuse_workspace_member_changes(organization_id,membership_id,actor_id,target_user_id,actor_role,desired_role,updated_at) VALUES($1,$2,$3,$3,'owner',NULL,$4) ON CONFLICT(organization_id,membership_id) DO UPDATE SET actor_id=EXCLUDED.actor_id,actor_role='owner',desired_role=NULL,state='pending',updated_at=EXCLUDED.updated_at")
                .bind(org).bind(&member.id).bind(account).bind(now).execute(&mut **tx).await?;
        }
        Ok(())
    }

    pub(crate) async fn finish_account_workspace_departures(&self, account: &str) -> Result<bool, ApiError> {
        let pending: bool = sqlx::query_scalar("SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL")
            .fetch_one(&self.store.pool).await?;
        if !pending {
            return Ok(true);
        }
        let pending: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_member_changes WHERE target_user_id=$1 AND state<>'complete')")
            .bind(account).fetch_one(&self.store.pool).await?;
        Ok(!pending)
    }
}

impl crate::store::Store {
    /// Recovery scans durable server-authorized intents, never a caller-supplied actor.
    pub async fn reconcile_workspace_memberships(
        &self,
        runtime: Option<&crate::runtime::RuntimeControl>,
    ) -> Result<usize, ApiError> {
        let (Some(pool), Some(api)) = (&self.workspace_writer, &self.workspace_directory) else {
            return Ok(0);
        };
        let installed: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL")
                .fetch_one(pool)
                .await?;
        if !installed {
            return Ok(0);
        };
        let rows:Vec<(String,String,String,String,Option<String>,String)>=sqlx::query_as("SELECT organization_id,membership_id,actor_id,target_user_id,desired_role,actor_role FROM zuse_workspace_member_changes WHERE state<>'complete' ORDER BY updated_at LIMIT 25").fetch_all(pool).await?;
        let mut completed = 0;
        for (org, id, _, _, _, _) in rows {
            let mut tx = pool.begin().await?;
            let acquired: bool =
                sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1,0))")
                    .bind(format!("organization:{org}"))
                    .fetch_one(&mut *tx)
                    .await?;
            if !acquired {
                continue;
            }
            let current:Option<(String,String,Option<String>,String)>=sqlx::query_as("SELECT actor_id,target_user_id,desired_role,actor_role FROM zuse_workspace_member_changes WHERE organization_id=$1 AND membership_id=$2 AND state<>'complete'").bind(&org).bind(&id).fetch_optional(&mut *tx).await?;
            let Some((actor, user, desired, actor_role)) = current else {
                continue;
            };
            let roster = api.members(&org).await?;
            if let Some(member) = roster.iter().find(|m| {
                m.id == id
                    && m.organization_id == org
                    && (desired.is_none() || m.status == "active")
            }) {
                if member.role.slug == "owner"
                    && (actor_role != "owner"
                        || roster
                            .iter()
                            .filter(|m| {
                                m.organization_id == org
                                    && m.status == "active"
                                    && m.role.slug == "owner"
                            })
                            .count()
                            <= 1)
                {
                    continue;
                } // never remove a later owner promotion
                let (method, path, payload) = if desired.is_some() {
                    (
                        reqwest::Method::PUT,
                        vec!["user_management", "organization_memberships", id.as_str()],
                        Some(json!({"role_slug":"billing"})),
                    )
                } else {
                    (
                        reqwest::Method::DELETE,
                        vec!["user_management", "organization_memberships", id.as_str()],
                        None,
                    )
                };
                if let Err(error) = api.request(method, api.endpoint(&path), payload).await {
                    if desired.is_some() || error.status != axum::http::StatusCode::NOT_FOUND {
                        return Err(error);
                    }
                }
            }
            let owner = format!("organization:{org}");
            super::chat_sharing::revoke_member_grants(
                &mut *tx,
                &owner,
                &id,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?;
            crate::plugins::member_departed(
                &mut *tx,
                &owner,
                &id,
                &user,
                chrono::Utc::now().timestamp_millis(),
            )
            .await?;
            super::bridge_approvals::member_departed(&mut *tx, &owner, &user).await?;
            let resources:Vec<String>=sqlx::query_scalar("SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND request_config#>>'{sharingPolicy,creatorMembershipId}'=$2 AND state NOT IN ('deleted','deleting','archived','paused')").bind(&owner).bind(&id).fetch_all(&mut *tx).await?;
            let mut remaining = !resources.is_empty();
            if let Some(runtime) = runtime {
                runtime.invalidate_organization_access(&org, &user).await;
                let access = Access {
                    actor: crate::auth::Principal {
                        account_id: actor.clone(),
                    },
                    scope: Scope::Organization {
                        organization_id: org.clone(),
                    },
                    owner_id: owner,
                    membership: Some(crate::auth::Membership {
                        id: format!("intent:{id}"),
                        user_id: actor.clone(),
                        organization_id: org.clone(),
                        status: "active".into(),
                        role: crate::auth::MembershipRole {
                            slug: "admin".into(),
                        },
                    }),
                };
                for resource in resources {
                    remaining = true;
                    let _ = runtime
                        .administrative_lifecycle_action(
                            &resource,
                            &access,
                            zuse_protocol::cloud_lifecycle::Action::Pause,
                            Some(&format!("member-revoked:{id}")),
                            chrono::Utc::now().timestamp_millis(),
                        )
                        .await;
                }
            }
            if !remaining {
                sqlx::query("UPDATE zuse_workspace_member_changes SET state='complete',updated_at=$3 WHERE organization_id=$1 AND membership_id=$2").bind(&org).bind(&id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
                completed += 1;
            }
            tx.commit().await?;
        }
        self.reconcile_workspace_seats().await?;
        Ok(completed)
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

impl crate::store::Store {
    /// Operator-only, explicit migration of an existing ownerless organization.
    /// This is never called automatically on sign-in or by an HTTP member mutation.
    pub async fn bootstrap_workspace_owner(
        &self,
        organization: &str,
        membership: &str,
        expected_role: &str,
        reason: &str,
    ) -> Result<Value, ApiError> {
        if expected_role != "admin" || reason.trim().is_empty() || reason.len() > 1024 {
            return Err(ApiError::bad_request("invalid_workspace_owner_bootstrap"));
        }
        let api = self
            .workspace_directory
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("organizations_not_configured"))?;
        let pool = self
            .workspace_writer
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("organization:{organization}"))
            .execute(&mut *tx)
            .await?;
        let prior:Option<(String,String,String)>=sqlx::query_as("SELECT membership_id,expected_role,reason FROM zuse_workspace_owner_bootstraps WHERE organization_id=$1").bind(organization).fetch_optional(&mut *tx).await?;
        if prior
            .as_ref()
            .is_some_and(|(m, r, why)| m != membership || r != expected_role || why != reason)
        {
            return Err(ApiError::conflict("workspace_owner_bootstrap_conflict"));
        }
        let roster = api.members(organization).await?;
        let target = roster
            .iter()
            .find(|m| {
                m.id == membership
                    && m.organization_id == organization
                    && m.status == "active"
                    && !m.directory_managed
            })
            .ok_or_else(|| ApiError::not_found("workspace_member_not_found"))?;
        if target.role.slug == "owner" && prior.is_some() {
            sqlx::query("UPDATE zuse_workspace_owner_bootstraps SET state='complete' WHERE organization_id=$1").bind(organization).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(json!({"bootstrapped":true,"duplicate":true,"membershipId":membership}));
        }
        if target.role.slug != expected_role
            || roster.iter().any(|m| {
                m.organization_id == organization && m.status == "active" && m.role.slug == "owner"
            })
        {
            return Err(ApiError::conflict("workspace_owner_bootstrap_precondition"));
        }
        sqlx::query("INSERT INTO zuse_workspace_owner_bootstraps(organization_id,membership_id,expected_role,reason,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(organization).bind(membership).bind(expected_role).bind(reason).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
        tx.commit().await?;
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("organization:{organization}"))
            .execute(&mut *tx)
            .await?;
        let roster = api.members(organization).await?;
        if roster.iter().any(|m| {
            m.organization_id == organization
                && m.status == "active"
                && m.role.slug == "owner"
                && m.id != membership
        }) {
            return Err(ApiError::conflict("workspace_owner_bootstrap_precondition"));
        }
        let current = roster
            .iter()
            .find(|m| {
                m.id == membership && m.status == "active" && m.organization_id == organization
            })
            .ok_or_else(|| ApiError::conflict("workspace_owner_bootstrap_precondition"))?;
        if current.directory_managed || !matches!(current.role.slug.as_str(), "admin" | "owner") {
            return Err(ApiError::conflict("workspace_owner_bootstrap_precondition"));
        }
        if current.role.slug != "owner" {
            api.request(
                reqwest::Method::PUT,
                api.endpoint(&["user_management", "organization_memberships", membership]),
                Some(json!({"role_slug":"owner"})),
            )
            .await?;
        }
        sqlx::query(
            "UPDATE zuse_workspace_owner_bootstraps SET state='complete' WHERE organization_id=$1",
        )
        .bind(organization)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(json!({"bootstrapped":true,"membershipId":membership}))
    }
}

/// Runtime and HTTP content gates share membership-specific paid seat grants.
pub(crate) async fn require_workspace_seat(
    pool: &sqlx::PgPool,
    organization: &str,
    membership: &str,
    now: i64,
) -> Result<(), ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !installed {
        return Ok(());
    }
    let plan:Option<(String,Value)>=sqlx::query_as("SELECT a.plan_id,t.terms FROM zuse_brokeboy_workspace_agreements a JOIN zuse_brokeboy_agreement_terms t USING(plan_id) WHERE a.account_id=$1 AND a.effective_at<=$2 ORDER BY a.effective_at DESC LIMIT 1").bind(format!("organization:{organization}")).bind(now).fetch_optional(pool).await?;
    let Some((plan, terms)) = plan else {
        return Ok(());
    };
    if terms["seatPriceMicros"].is_null() {
        return Ok(());
    }
    let paid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_seat_grants WHERE organization_id=$1 AND membership_id=$2 AND plan_id=$3)").bind(organization).bind(membership).bind(plan).fetch_one(pool).await?;
    if paid {
        Ok(())
    } else {
        Err(ApiError::forbidden("workspace_seat_payment_pending"))
    }
}
impl crate::store::Store {
    pub async fn reconcile_workspace_seats(&self) -> Result<usize, ApiError> {
        use sha2::{Digest, Sha256};
        let (Some(pool), Some(api), Some(billing)) = (
            &self.workspace_writer,
            &self.workspace_directory,
            &self.billing,
        ) else {
            return Ok(0);
        };
        let installed:bool=sqlx::query_scalar("SELECT to_regclass('zuse_brokeboy_workspace_agreements') IS NOT NULL AND to_regclass('zuse_workspace_seat_grants') IS NOT NULL").fetch_one(pool).await?;
        if !installed {
            return Ok(0);
        }
        let organizations:Vec<String>=sqlx::query_scalar("SELECT DISTINCT substring(a.account_id from 14) FROM zuse_brokeboy_workspace_agreements a JOIN zuse_brokeboy_agreement_terms t USING(plan_id) WHERE a.account_id LIKE 'organization:%' AND t.terms->>'seatPriceMicros' IS NOT NULL").fetch_all(pool).await?;
        let mut reconciled = 0;
        for organization in organizations {
            let billing_now = chrono::Utc::now().timestamp_millis();
            let result:Result<bool,ApiError>=async {
            let owner = format!("organization:{organization}");
            let Some(terms) = billing
                .workspace_agreement(&owner, billing_now)
                .await?
                .filter(|terms| terms.seat_price_micros.is_some())
            else {
                return Ok(false);
            };
            let mut tx = pool.begin().await?;
            let acquired: bool =
                sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1,0))")
                    .bind(&owner)
                    .fetch_one(&mut *tx)
                    .await?;
            if !acquired {
                return Ok(false);
            }
            // Closing cancels the subscription through its own durable recovery;
            // this worker must never introduce another seat charge or admission.
            if let Err(error) = super::workspace_administration::lock_open(&mut tx, &organization).await {
                if error.code == "workspace_closing" { return Ok(false); }
                return Err(error);
            }
            let roster = api.members(&organization).await?;
            let mut members: Vec<String> = roster
                .iter()
                .filter(|m| {
                    m.organization_id == organization
                        && m.status == "active"
                        && WorkspaceRole::parse(&m.role.slug).is_some_and(|r| r.billable_seat())
                })
                .map(|m| m.id.clone())
                .collect();
            members.sort();
            members.dedup();
            let intents:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(i) FROM zuse_workspace_seat_intents i WHERE organization_id=$1 AND state IN ('pending','paid') ORDER BY created_at,operation_key").bind(&organization).fetch_all(&mut *tx).await?;
            let mut pending = None;
            for intent in intents {
                let target = intent["membership_id"].as_str().unwrap_or("");
                let already_applied = roster.iter().any(|m| {
                    m.organization_id == organization
                        && m.id == target
                        && m.status == "active"
                        && Some(m.role.slug.as_str()) == intent["requested_role"].as_str()
                });
                let quote_at=intent["created_at"].as_i64().unwrap_or(0);
                let quote_expired=quote_at.div_euclid(300_000)!=billing_now.div_euclid(300_000);
                let submitted:bool=if quote_expired {sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_brokeboy_checkout_requests WHERE account_id=$1 AND idempotency_key=$2 AND method='subscriptions.update')").bind(&owner).bind(intent["operation_key"].as_str()).fetch_one(&mut *tx).await?}else{false};
                let state = if already_applied {
                    Some("applied")
                } else if intent["plan_id"] != terms.plan_id
                    || !seat_intent_current(&intent, &roster, billing_now)
                    || (quote_expired && !submitted)
                {
                    Some("cancelled")
                } else {
                    None
                };
                if let Some(state) = state {
                    sqlx::query(
                        "UPDATE zuse_workspace_seat_intents SET state=$2 WHERE operation_key=$1",
                    )
                    .bind(intent["operation_key"].as_str())
                    .bind(state)
                    .execute(&mut *tx)
                    .await?;
                } else if pending.is_none() {
                    pending = Some(intent);
                }
            }
            sqlx::query("DELETE FROM zuse_workspace_seat_grants WHERE organization_id=$1 AND (NOT membership_id=ANY($2) OR plan_id<>$3)").bind(&organization).bind(&members).bind(&terms.plan_id).execute(&mut *tx).await?;
            let roster_hash = membership_roster_hash(&roster);
            let revision:i64=sqlx::query_scalar("INSERT INTO zuse_workspace_seat_revisions(organization_id,revision,roster_hash) VALUES($1,1,$2) ON CONFLICT(organization_id) DO UPDATE SET revision=CASE WHEN zuse_workspace_seat_revisions.roster_hash=EXCLUDED.roster_hash THEN zuse_workspace_seat_revisions.revision ELSE zuse_workspace_seat_revisions.revision+1 END,roster_hash=EXCLUDED.roster_hash RETURNING revision").bind(&organization).bind(&roster_hash).fetch_one(&mut *tx).await?;
            let desired = seat_reconciliation_target(members.len(), pending.is_some())?;
            let key = pending
                .as_ref()
                .and_then(|intent| intent["operation_key"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "seat-roster:{:x}",
                        Sha256::digest(
                            format!("{owner}:{revision}:{}:{}", terms.plan_id, members.join(","))
                                .as_bytes()
                        )
                    )
                });
            let result = billing
                .apply_workspace_seats(
                    &owner,
                    u32::try_from(desired)
                        .map_err(|_| ApiError::conflict("workspace_member_limit"))?,
                    &key,
                    pending.as_ref().and_then(|intent|intent["created_at"].as_i64()).unwrap_or(billing_now),
                )
                .await?;
            if let Some(intent) = pending.as_ref().filter(|_| {
                result["status"] == "paid"
                    && result["paidSeatQuantity"].as_u64().unwrap_or(0) >= desired as u64
            }) {
                let fresh = api.members(&organization).await?;
                let admission_now=chrono::Utc::now().timestamp_millis();
                if billing
                    .workspace_agreement(&owner, admission_now)
                    .await?
                    .is_some_and(|current| current.plan_id == terms.plan_id)
                    && seat_intent_current(intent, &fresh, admission_now)
                {
                    let target = intent["membership_id"].as_str().unwrap();
                    api.request(
                        reqwest::Method::PUT,
                        api.endpoint(&["user_management", "organization_memberships", target]),
                        Some(json!({"role_slug":intent["requested_role"]})),
                    )
                    .await?;
                    sqlx::query("UPDATE zuse_workspace_seat_intents SET state='applied' WHERE operation_key=$1").bind(&key).execute(&mut *tx).await?;
                    members.push(target.to_owned());
                    members.sort();
                    members.dedup();
                } else {
                    sqlx::query("UPDATE zuse_workspace_seat_intents SET state='cancelled' WHERE operation_key=$1").bind(&key).execute(&mut *tx).await?;
                }
            }
            let paid = result["paidSeatQuantity"].as_u64().unwrap_or(0) as usize;
            if result["paidSeatQuantity"].is_u64() {
                let existing:Vec<String>=sqlx::query_scalar("SELECT membership_id FROM zuse_workspace_seat_grants WHERE organization_id=$1 ORDER BY ordinal").bind(&organization).fetch_all(&mut *tx).await?;
                let mut eligible = existing;
                for member in &members {
                    if !eligible.contains(member) {
                        eligible.push(member.clone())
                    }
                }
                let allowed: Vec<String> = eligible.into_iter().take(paid).collect();
                sqlx::query("DELETE FROM zuse_workspace_seat_grants WHERE organization_id=$1 AND NOT membership_id=ANY($2)").bind(&organization).bind(&allowed).execute(&mut *tx).await?;
                let mut ordinal:i64=sqlx::query_scalar("SELECT COALESCE(MAX(ordinal),-1) FROM zuse_workspace_seat_grants WHERE organization_id=$1").bind(&organization).fetch_one(&mut *tx).await?;
                for member in allowed {
                    ordinal += 1;
                    sqlx::query("INSERT INTO zuse_workspace_seat_grants(organization_id,membership_id,plan_id,ordinal) VALUES($1,$2,$3,$4) ON CONFLICT(organization_id,membership_id) DO NOTHING").bind(&organization).bind(member).bind(&terms.plan_id).bind(ordinal).execute(&mut *tx).await?;
                }
            }
            tx.commit().await?;
            Ok(true)
            }.await;
            match result {
                Ok(true) => reconciled += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(code = error.code, "Workspace seat reconciliation deferred")
                }
            }
        }
        Ok(reconciled)
    }
}

fn membership_roster_hash(members: &[crate::github::native::organizations::Member]) -> String {
    use sha2::{Digest, Sha256};
    let mut rows: Vec<String> = members
        .iter()
        .map(|m| {
            format!(
                "{}:{}:{}:{}:{}:{}",
                m.organization_id, m.id, m.user_id, m.status, m.role.slug, m.directory_managed
            )
        })
        .collect();
    rows.sort();
    format!("{:x}", Sha256::digest(rows.join("\n").as_bytes()))
}
fn seat_intent_current(
    intent: &Value,
    members: &[crate::github::native::organizations::Member],
    now: i64,
) -> bool {
    let Some(role) = intent["requested_role"]
        .as_str()
        .and_then(WorkspaceRole::parse)
    else {
        return false;
    };
    let org = intent["organization_id"].as_str().unwrap_or("");
    intent["expires_at"].as_i64().is_some_and(|end| end > now)
        && intent["roster_hash"] == membership_roster_hash(members)
        && members.iter().any(|m| {
            m.organization_id == org
                && m.user_id == intent["actor_id"].as_str().unwrap_or("")
                && m.id == intent["actor_membership_id"].as_str().unwrap_or("")
                && m.status == "active"
                && m.role.slug == intent["actor_role"].as_str().unwrap_or("")
                && WorkspaceRole::parse(&m.role.slug).is_some_and(|r| r.can_manage())
                && (role != WorkspaceRole::Owner || m.role.slug == "owner")
        })
        && members.iter().any(|m| {
            m.organization_id == org
                && m.id == intent["membership_id"].as_str().unwrap_or("")
                && m.status == "active"
                && m.role.slug == intent["expected_role"].as_str().unwrap_or("")
                && !m.directory_managed
        })
}

fn seat_reconciliation_target(active: usize, pending_promotion: bool) -> Result<usize, ApiError> {
    active
        .checked_add(usize::from(pending_promotion))
        .ok_or_else(|| ApiError::conflict("workspace_member_limit"))
}
#[cfg(test)]
mod seat_intent_regressions {
    use super::*;
    use crate::github::native::organizations::Member;
    fn member(id: &str, user: &str, role: &str) -> Member {
        serde_json::from_value(json!({"id":id,"user_id":user,"organization_id":"team","status":"active","role":{"slug":role}})).unwrap()
    }
    #[test]
    fn pending_promotion_does_not_downgrade_its_funded_capacity() {
        assert_eq!(seat_reconciliation_target(2, true).unwrap(), 3);
        assert_eq!(seat_reconciliation_target(3, false).unwrap(), 3);
        assert_eq!(seat_reconciliation_target(2, false).unwrap(), 2);
    }
    #[test]
    fn changed_roster_and_expired_or_changed_authority_cancel_promotion() {
        let mut members = vec![
            member("owner", "alice", "owner"),
            member("target", "bob", "billing"),
        ];
        let intent = json!({"organization_id":"team","membership_id":"target","actor_id":"alice","actor_membership_id":"owner","actor_role":"owner","expected_role":"billing","requested_role":"member","expires_at":100,"roster_hash":membership_roster_hash(&members)});
        assert!(seat_intent_current(&intent, &members, 1));
        assert!(!seat_intent_current(&intent, &members, 100));
        members.push(member("new", "carol", "member"));
        assert!(!seat_intent_current(&intent, &members, 1));
        members.pop();
        members[0].role.slug = "member".into();
        assert!(!seat_intent_current(&intent, &members, 1));
        members[0].role.slug = "owner".into();
        members[1].id = "rejoined-target".into();
        assert!(!seat_intent_current(&intent, &members, 1));
    }
}
