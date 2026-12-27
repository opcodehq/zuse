//! The membership journal records the directory operation, then the local cleanup.
use super::*;
use crate::github::native::organizations::Member;
use sqlx::{Acquire, PgConnection, PgPool, Postgres, Row, pool::PoolConnection, postgres::PgRow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Remove,
    Role(WorkspaceRole),
}

impl From<Option<WorkspaceRole>> for Change {
    fn from(role: Option<WorkspaceRole>) -> Self {
        role.map_or(Self::Remove, Self::Role)
    }
}

impl Change {
    fn revokes_content(self) -> bool {
        matches!(self, Self::Remove | Self::Role(WorkspaceRole::Billing))
    }

    fn role_slug(self) -> Option<String> {
        match self {
            Self::Remove => None,
            Self::Role(role) => Some(role.as_str().to_owned()),
        }
    }
}

pub(super) async fn locked(
    pool: &PgPool,
    organization: &str,
) -> Result<PoolConnection<Postgres>, ApiError> {
    let mut conn = pool.acquire().await?;
    conn.close_on_drop();
    sqlx::query("SELECT pg_advisory_lock(hashtextextended($1,0))")
        .bind(format!("organization:{organization}"))
        .execute(&mut *conn)
        .await?;
    Ok(conn)
}

/// The directory atomically consumes an invitation and activates its membership.
pub(super) async fn accept_invitation(
    conn: &mut PgConnection,
    directory: &WorkosDirectory,
    organization: &str,
    user: &str,
    invitation: &str,
    pending: bool,
) -> Result<Member, ApiError> {
    let mut tx = conn.begin().await?;
    super::super::workspace_administration::lock_open(&mut tx, organization).await?;
    if pending {
        let accepted = directory.invitation_action(invitation, "accept").await?;
        if accepted["id"] != invitation
            || accepted["state"] != "accepted"
            || accepted["accepted_user_id"] != user
            || accepted["organization_id"] != organization
        {
            return Err(ApiError::unavailable("organizations_invalid_response"));
        }
    }
    let member = directory
        .members(organization)
        .await?
        .into_iter()
        .find(|member| {
            member.organization_id == organization
                && member.user_id == user
                && member.status == "active"
        })
        .ok_or_else(|| ApiError::not_found("workspace_member_not_found"))?;
    tx.commit().await?;
    Ok(member)
}
async fn preserve_owner(
    conn: &mut PgConnection,
    organization: &str,
    roster: &[Member],
    target: &Member,
    change: Change,
) -> Result<(), ApiError> {
    if target.status != "active"
        || target.role.slug != "owner"
        || change == Change::Role(WorkspaceRole::Owner)
    {
        return Ok(());
    }
    let departing: Vec<String> = sqlx::query_scalar(
        "SELECT membership_id FROM zuse_workspace_member_changes WHERE organization_id=$1
           AND state='pending' AND desired_role IS DISTINCT FROM 'owner'",
    )
    .bind(organization)
    .fetch_all(conn)
    .await?;
    if roster.iter().any(|m| {
        m.id != target.id
            && m.organization_id == organization
            && m.status == "active"
            && m.role.slug == "owner"
            && !departing.contains(&m.id)
    }) {
        return Ok(());
    }
    Err(ApiError::conflict("workspace_last_owner"))
}

struct Intent {
    organization_id: String,
    membership_id: String,
    actor_id: String,
    target_user_id: String,
    actor_role: String,
    desired_role: Option<String>,
    state: String,
    updated_at: i64,
}

impl sqlx::FromRow<'_, PgRow> for Intent {
    fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            organization_id: row.try_get("organization_id")?,
            membership_id: row.try_get("membership_id")?,
            actor_id: row.try_get("actor_id")?,
            target_user_id: row.try_get("target_user_id")?,
            actor_role: row.try_get("actor_role")?,
            desired_role: row.try_get("desired_role")?,
            state: row.try_get("state")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

async fn record(
    conn: &mut PgConnection,
    organization: &str,
    target: &Member,
    actor: &str,
    actor_role: WorkspaceRole,
    change: Change,
    now: i64,
) -> Result<Intent, ApiError> {
    record_with(
        conn,
        organization,
        target,
        actor,
        actor_role,
        change,
        now,
        true,
    )
    .await
}

/// `block_enrollment`: a removal also stops GitHub auto-enrollment from
/// re-admitting the person. Roster sync passes false so a person re-added to
/// the GitHub organization can join again.
#[allow(clippy::too_many_arguments)]
async fn record_with(
    conn: &mut PgConnection,
    organization: &str,
    target: &Member,
    actor: &str,
    actor_role: WorkspaceRole,
    change: Change,
    now: i64,
    block_enrollment: bool,
) -> Result<Intent, ApiError> {
    let mut tx = conn.begin().await?;
    let intent = sqlx::query_as("INSERT INTO zuse_workspace_member_changes AS j(organization_id,membership_id,actor_id,target_user_id,desired_role,updated_at,actor_role) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(organization_id,membership_id) DO UPDATE SET desired_role=EXCLUDED.desired_role,actor_id=EXCLUDED.actor_id,actor_role=EXCLUDED.actor_role,state='pending',updated_at=GREATEST(j.updated_at+1,EXCLUDED.updated_at) RETURNING *")
        .bind(organization).bind(&target.id).bind(actor).bind(&target.user_id)
        .bind(change.role_slug()).bind(now)
        .bind(if actor_role == WorkspaceRole::Owner { "owner" } else { "admin" })
        .fetch_one(&mut *tx).await?;
    if change == Change::Remove
        && block_enrollment
        && sqlx::query_scalar::<_, bool>("SELECT to_regclass('api_github_enrollments') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await?
    {
        sqlx::query("UPDATE api_github_enrollments SET data=data || jsonb_build_object('blocked',true,'reservedUntil',0,'revision',$3::text) WHERE organization_id=$1 AND account_id=$2")
            .bind(organization).bind(&target.user_id).bind(uuid::Uuid::new_v4().to_string())
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(intent)
}

/// Record a member's removal in the journal so the recovery loop revokes their
/// chat grants, plugin sign-ins, bridge state and limits and pauses their
/// computers. GitHub roster sync, block and restore call this in the same
/// transaction as their directory removal. A no-op without the journal table.
pub(crate) async fn queue_removal(
    conn: &mut PgConnection,
    organization: &str,
    member: &Member,
    actor: &str,
    block_enrollment: bool,
) -> Result<(), ApiError> {
    if !sqlx::query_scalar::<_, bool>(
        "SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL",
    )
    .fetch_one(&mut *conn)
    .await?
    {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp_millis();
    record_with(
        conn,
        organization,
        member,
        actor,
        WorkspaceRole::Admin,
        Change::Remove,
        now,
        block_enrollment,
    )
    .await
    .map(drop)
}

pub(super) async fn submit(
    state: &AppState,
    access: &Access,
    body: Mutation,
) -> Result<Value, ApiError> {
    let billing_now = chrono::Utc::now().timestamp_millis();
    let organization = org(access)?;
    let api = directory(state)?;
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut connection = locked(pool, organization).await?;
    let conn = &mut *connection;
    let change = Change::from(body.role);
    if !change.revokes_content() {
        sqlx::query("SELECT pg_advisory_lock(hashtextextended($1,68149))")
            .bind(&access.owner_id)
            .execute(&mut *conn)
            .await?;
        super::super::workspace_administration::require_open_on(&mut *conn, organization).await?;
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
        .filter(|r| r.can_manage() || (change == Change::Remove && body.membership_id == actor.id))
        .ok_or_else(|| ApiError::forbidden("workspace_access_denied"))?;
    if body.role.is_none()
        && !members.iter().any(|m| {
            m.id == body.membership_id && m.organization_id == organization && m.status == "active"
        })
    {
        let recorded:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_member_changes WHERE organization_id=$1 AND membership_id=$2 AND desired_role IS NULL)").bind(organization).bind(&body.membership_id).fetch_one(&mut *conn).await?;
        if recorded {
            return Ok(
                json!({"updated":true,"duplicate":true,"cleanupPending":[],"cleanupRecoveryPending":true}),
            );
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
    preserve_owner(conn, organization, &members, target, change).await?;
    use sha2::{Digest, Sha256};
    let preview_fingerprint=format!("{:x}",Sha256::digest(serde_json::to_vec(&json!({"actor":actor.id,"target":target.id,"role":body.role,"roster":membership_roster_hash(&members),"preview":seat_preview})).map_err(|_|ApiError::unavailable("workspace_preview_invalid"))?));
    if body.preview_only {
        return Ok(
            json!({"preview":seat_preview,"previewFingerprint":preview_fingerprint,"membershipId":body.membership_id,"role":body.role}),
        );
    }
    if seat_preview["seatBilling"] == true
        && body.expected_preview.as_deref() != Some(preview_fingerprint.as_str())
    {
        return Err(ApiError::conflict("workspace_membership_preview_changed"));
    }
    let mut seat_key = None;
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
        let saved:Option<String>=sqlx::query_scalar("SELECT operation_key FROM zuse_workspace_seat_intents WHERE organization_id=$1 AND membership_id=$2 AND roster_hash=$3 AND requested_role=$4 AND plan_id=$5 AND state IN ('pending','paid') ORDER BY created_at DESC LIMIT 1").bind(organization).bind(&target.id).bind(&roster_hash).bind(&requested).bind(&plan_id).fetch_optional(&mut *conn).await?;
        let key = saved.unwrap_or_else(|| format!("member-seat:{}", uuid::Uuid::new_v4()));
        // This timestamp is also the reviewed billing quote. Recovery must
        // never substitute a newer proration window before first submission.
        let now = billing_now;
        sqlx::query("INSERT INTO zuse_workspace_seat_intents(operation_key,organization_id,membership_id,requested_role,desired_count,created_at,actor_id,actor_membership_id,actor_role,expected_role,roster_hash,expires_at,plan_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) ON CONFLICT DO NOTHING").bind(&key).bind(organization).bind(&target.id).bind(requested).bind(i64::from(count)).bind(now).bind(&actor.user_id).bind(&actor.id).bind(&actor.role.slug).bind(&target.role.slug).bind(&roster_hash).bind(now+86_400_000).bind(&plan_id).execute(&mut *conn).await?;
        let intent_state: String = sqlx::query_scalar(
            "SELECT state FROM zuse_workspace_seat_intents WHERE operation_key=$1",
        )
        .bind(&key)
        .fetch_one(&mut *conn)
        .await?;
        if intent_state == "cancelled" {
            return Err(ApiError::conflict(
                "workspace_seat_intent_expired_or_changed",
            ));
        }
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
            .execute(&mut *conn)
            .await?;
        seat_key = Some(key);
    }

    let intent = record(
        conn,
        organization,
        target,
        &access.actor.account_id,
        actor_role,
        change,
        billing_now,
    )
    .await?;
    let pending = advance(conn, api, state.runtime.as_deref(), intent).await?;
    if let Some(key) = seat_key {
        sqlx::query("UPDATE zuse_workspace_seat_intents SET state='applied' WHERE operation_key=$1 AND state='paid'")
            .bind(key).execute(conn).await?;
    }
    drop(connection);
    super::super::workspace_administration::audit(
        state,
        access,
        if change == Change::Remove {
            "workspace.member.remove"
        } else {
            "workspace.member.role"
        },
        &target.id,
        "Workspace membership administration",
    )
    .await?;
    Ok(json!({"updated":true,"cleanupPending":pending}))
}

async fn advance(
    conn: &mut PgConnection,
    api: &WorkosDirectory,
    runtime: Option<&crate::runtime::RuntimeControl>,
    intent: Intent,
) -> Result<Vec<String>, ApiError> {
    let org = &intent.organization_id;
    let id = &intent.membership_id;
    let version = intent.updated_at;
    let owner = format!("organization:{org}");
    let change = match intent.desired_role.as_deref() {
        None => Change::Remove,
        Some(role) => Change::Role(
            WorkspaceRole::parse(role)
                .ok_or_else(|| ApiError::conflict("workspace_role_migration_required"))?,
        ),
    };
    if intent.state == "pending" {
        let roster = api.members(org).await?;
        let target = roster
            .iter()
            .find(|member| member.organization_id == *org && member.id == *id);
        if let Some(member) = target
            && (change == Change::Remove
                || intent.desired_role.as_deref() != Some(&member.role.slug))
        {
            if member.role.slug == "owner" && intent.actor_role != "owner" {
                return Err(ApiError::forbidden("workspace_owner_required"));
            }
            preserve_owner(conn, org, &roster, member, change).await?;
            let endpoint = api.endpoint(&["user_management", "organization_memberships", id]);
            let result = match change {
                Change::Remove => api.request(reqwest::Method::DELETE, endpoint, None).await,
                Change::Role(role) => {
                    api.request(
                        reqwest::Method::PUT,
                        endpoint,
                        Some(json!({"role_slug":role})),
                    )
                    .await
                }
            };
            if let Err(error) = result
                && !(change == Change::Remove && error.status == StatusCode::NOT_FOUND)
            {
                return Err(error);
            }
        }
        let mut tx = conn.begin().await?;
        if change.revokes_content() {
            revoke(&mut tx, &owner, &intent).await?;
        }
        let state = if change.revokes_content() {
            "applied"
        } else {
            "complete"
        };
        set_state(&mut tx, &intent, state).await?;
        tx.commit().await?;
        if let Some(runtime) = runtime {
            runtime
                .invalidate_organization_access(org, &intent.target_user_id)
                .await;
            runtime.bridge_changed();
        }
        if state == "complete" {
            return Ok(vec![]);
        }
    }
    let resources: Vec<String> = sqlx::query_scalar("SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND request_config#>>'{sharingPolicy,creatorMembershipId}'=$2 AND state NOT IN ('deleted','deleting','archived','paused') ORDER BY workspace_id")
        .bind(&owner).bind(id).fetch_all(&mut *conn).await?;
    if resources.is_empty() {
        set_state(conn, &intent, "complete").await?;
    } else if let Some(runtime) = runtime {
        let access = Access {
            actor: crate::auth::Principal {
                account_id: intent.actor_id.clone(),
            },
            owner_id: owner,
            scope: Scope::Organization {
                organization_id: org.clone(),
            },
            membership: Some(crate::auth::Membership {
                id: format!("intent:{id}"),
                user_id: intent.actor_id.clone(),
                organization_id: org.clone(),
                status: "active".into(),
                role: crate::auth::MembershipRole {
                    slug: "admin".into(),
                },
            }),
        };
        for resource in &resources {
            if let Err(error) = runtime
                .administrative_lifecycle_action(
                    resource,
                    &access,
                    zuse_protocol::cloud_lifecycle::Action::Pause,
                    Some(&format!("member-revoked:{id}:{version}")),
                    chrono::Utc::now().timestamp_millis(),
                )
                .await
            {
                tracing::warn!(
                    code = error.code,
                    resource,
                    "Pausing a departed member's computer will retry"
                );
            }
        }
    }
    Ok(resources)
}

async fn set_state(conn: &mut PgConnection, intent: &Intent, state: &str) -> Result<(), ApiError> {
    let changed = sqlx::query("UPDATE zuse_workspace_member_changes SET state=$4 WHERE organization_id=$1 AND membership_id=$2 AND updated_at=$3")
        .bind(&intent.organization_id).bind(&intent.membership_id).bind(intent.updated_at).bind(state)
        .execute(conn).await?.rows_affected();
    if changed != 1 {
        return Err(ApiError::conflict("workspace_membership_changed_retry"));
    }
    Ok(())
}

async fn revoke(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    owner: &str,
    intent: &Intent,
) -> Result<(), ApiError> {
    let conn: &mut PgConnection = tx;
    let id = &intent.membership_id;
    let person = &intent.target_user_id;
    let now = chrono::Utc::now().timestamp_millis();
    super::super::chat_sharing::revoke_member_grants(&mut *conn, owner, id, now).await?;
    crate::plugins::member_departed(conn, owner, id, person, now).await?;
    super::super::bridge_approvals::member_departed(conn, owner, person).await?;
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('api_cloud_member_limits') IS NOT NULL")
        .fetch_one(&mut *conn)
        .await?
    {
        sqlx::query("WITH removed AS(
                DELETE FROM api_cloud_member_limits WHERE account_id=$1 AND membership_id=$2 RETURNING account_id)
            UPDATE api_cloud_member_limit_policies p SET revision=revision+1,updated_at=$3
            FROM removed WHERE p.account_id=removed.account_id")
            .bind(owner).bind(id).bind(now).execute(&mut *conn).await?;
        sqlx::query("UPDATE api_cloud_member_usage SET held=false,updated_at=$3 WHERE account_id=$1 AND membership_id=$2 AND held")
            .bind(owner).bind(id).bind(now).execute(&mut *conn).await?;
    }
    // Their automations run as them, so they stop with the membership.
    if sqlx::query_scalar::<_, bool>("SELECT to_regclass('zuse_workspace_automations') IS NOT NULL")
        .fetch_one(&mut *conn)
        .await?
    {
        let disabled: Vec<(String, i64)> = sqlx::query_as(
            "UPDATE zuse_workspace_automations SET enabled=false,revision=revision+1,updated_at=$3
             WHERE organization_id=$1 AND creator_membership_id=$2 AND enabled
             RETURNING automation_id,revision",
        )
        .bind(&intent.organization_id)
        .bind(id)
        .bind(now)
        .fetch_all(&mut *conn)
        .await?;
        for (automation, revision) in disabled {
            crate::runtime::automations::workspace::register(
                tx,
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
    Ok(())
}

/// Advance a paid seat promotion through the same membership journal.
pub(super) async fn apply_paid_role(
    conn: &mut PgConnection,
    api: &WorkosDirectory,
    intent: &Value,
    roster: &[Member],
    now: i64,
) -> Result<(), ApiError> {
    let changed = || ApiError::conflict("workspace_membership_changed_retry");
    let org = intent["organization_id"].as_str().ok_or_else(changed)?;
    let role = intent["requested_role"]
        .as_str()
        .and_then(WorkspaceRole::parse)
        .ok_or_else(changed)?;
    let actor = intent["actor_id"].as_str().ok_or_else(changed)?;
    let actor_role = intent["actor_role"]
        .as_str()
        .and_then(WorkspaceRole::parse)
        .ok_or_else(changed)?;
    let membership = intent["membership_id"].as_str().ok_or_else(changed)?;
    let member = roster
        .iter()
        .find(|member| member.id == membership && member.organization_id == org)
        .ok_or_else(changed)?;
    let change = Change::Role(role);
    preserve_owner(conn, org, roster, member, change).await?;
    let intent = record(conn, org, member, actor, actor_role, change, now).await?;
    advance(conn, api, None, intent).await?;
    Ok(())
}

impl crate::store::Store {
    /// Whether a member change or a workspace deletion waits to be finished.
    /// Requests do their own work; what waits here is what one left behind.
    pub async fn workspace_recovery_waits(&self) -> Result<bool, ApiError> {
        let Some(pool) = &self.workspace_writer else {
            return Ok(false);
        };
        if !crate::db::schema::present(pool, "SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL AND to_regclass('zuse_workspace_deletions') IS NOT NULL").await? {
            return Ok(false);
        }
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_member_changes WHERE state<>'complete') OR EXISTS(SELECT 1 FROM zuse_workspace_deletions WHERE state<>'closed')")
            .fetch_one(pool).await?)
    }
    pub async fn reconcile_workspace_memberships(
        &self,
        runtime: Option<&crate::runtime::RuntimeControl>,
    ) -> Result<usize, ApiError> {
        let (Some(pool), Some(api)) = (&self.workspace_writer, &self.workspace_directory) else {
            return Ok(0);
        };
        if !crate::db::schema::present(
            pool,
            "SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL",
        )
        .await?
        {
            return Ok(0);
        }
        let rows: Vec<(String,String,i64)> = sqlx::query_as("SELECT organization_id,membership_id,updated_at FROM zuse_workspace_member_changes WHERE state<>'complete' ORDER BY updated_at LIMIT 25")
            .fetch_all(pool).await?;
        let mut completed = 0;
        for (org, id, version) in rows {
            let mut conn = locked(pool, &org).await?;
            let intent: Option<Intent> = sqlx::query_as("SELECT * FROM zuse_workspace_member_changes WHERE organization_id=$1 AND membership_id=$2 AND updated_at=$3 AND state<>'complete'")
                .bind(&org).bind(&id).bind(version).fetch_optional(&mut *conn).await?;
            if let Some(intent) = intent {
                match advance(&mut conn, api, runtime, intent).await {
                    Ok(pending) if pending.is_empty() => completed += 1,
                    Ok(_) => {}
                    Err(error) => tracing::warn!(
                        code = error.code,
                        "Workspace membership recovery will retry"
                    ),
                }
            }
        }
        self.reconcile_workspace_seats().await?;
        Ok(completed)
    }
}

impl AppState {
    pub(crate) async fn account_workspace_departures(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        account: &str,
        now: i64,
        record_departures: bool,
    ) -> Result<Vec<serde_json::Value>, ApiError> {
        let mut impacts = Vec::new();
        if !self.organizations_enabled {
            return Ok(impacts);
        }
        let api = directory(self)?;
        let mut memberships: Vec<crate::github::native::organizations::Member> = api
            .list_filtered("organization_memberships", "user_id", account)
            .await?;
        memberships.retain(|member| member.user_id == account);
        memberships.sort_by(|a, b| a.organization_id.cmp(&b.organization_id));
        for member in memberships {
            let org = &member.organization_id;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("organization:{org}"))
                .execute(&mut **tx)
                .await?;
            let roster = api.members(org).await?;
            if let Some(current) = roster
                .iter()
                .find(|m| m.id == member.id && m.organization_id == *org)
            {
                let closure_installed: bool = sqlx::query_scalar(
                    "SELECT to_regclass('zuse_workspace_deletions') IS NOT NULL",
                )
                .fetch_one(&mut **tx)
                .await?;
                let closing = closure_installed && sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT FROM zuse_workspace_deletions WHERE organization_id=$1)",
                ).bind(org).fetch_one(&mut **tx).await?;
                if closing {
                    continue;
                }
                if let Err(error) = preserve_owner(tx, org, &roster, current, Change::Remove).await
                {
                    if error.code != "workspace_last_owner" {
                        return Err(error);
                    }
                    let has_teammates = roster.iter().any(|other| {
                        other.organization_id == *org
                            && other.user_id != account
                            && other.status == "active"
                    });
                    if !record_departures {
                        impacts.push(serde_json::json!({
                            "id": org,
                            "blocksDeletion": has_teammates || !closure_installed,
                            "canDeleteWorkspace": closure_installed && self.store.workspace_writer.is_some(),
                        }));
                        continue;
                    }
                    if has_teammates || !closure_installed {
                        return Err(ApiError::conflict("workspace_transfer_ownership_required"));
                    }
                    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,68149))")
                        .bind(format!("organization:{org}"))
                        .execute(&mut **tx)
                        .await?;
                    sqlx::query("INSERT INTO zuse_workspace_deletions(organization_id,request_key,actor_id,actor_membership_id,reason,created_at,updated_at)
                        VALUES($1,'account-deletion',$2,$3,'Sole member deleted their account',$4,$4)
                        ON CONFLICT DO NOTHING")
                        .bind(org).bind(account).bind(&current.id).bind(now).execute(&mut **tx).await?;
                    continue;
                }
            }
            if record_departures {
                record(
                    tx,
                    org,
                    &member,
                    account,
                    WorkspaceRole::Owner,
                    Change::Remove,
                    now,
                )
                .await?;
            }
        }
        Ok(impacts)
    }

    pub(crate) async fn finish_account_workspace_departures(
        &self,
        account: &str,
    ) -> Result<bool, ApiError> {
        let pending: bool = crate::db::schema::present(
            &self.store.pool,
            "SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL",
        )
        .await?;
        if !pending {
            return Ok(true);
        }
        let pending: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_workspace_member_changes WHERE target_user_id=$1 AND state<>'complete')")
            .bind(account).fetch_one(&self.store.pool).await?;
        let installed: bool = crate::db::schema::present(
            &self.store.pool,
            "SELECT to_regclass('zuse_workspace_deletions') IS NOT NULL",
        )
        .await?;
        let closing = installed && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM zuse_workspace_deletions WHERE actor_id=$1 AND state<>'closed')",
        ).bind(account).fetch_one(&self.store.pool).await?;
        Ok(!pending && !closing)
    }
}

pub(crate) async fn require_content_membership(
    pool: &PgPool,
    organization: &str,
    membership: &str,
) -> Result<(), ApiError> {
    if crate::db::schema::present(pool, "SELECT to_regclass('zuse_workspace_member_changes') IS NOT NULL").await?
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM zuse_workspace_member_changes
             WHERE organization_id=$1 AND membership_id=$2 AND (desired_role IS NULL OR desired_role='billing'))",
        ).bind(organization).bind(membership).fetch_one(pool).await?
    {
        return Err(ApiError::forbidden("organization_access_denied"));
    }
    Ok(())
}
