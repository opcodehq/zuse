//! Sharing a cloud chat inside its organization workspace. Only the creator
//! changes sharing. A change rewrites the durable `sharingPolicy` and bumps its
//! revision, so in-flight operations that captured the previous policy fence.
use super::*;
use crate::access::{Audience, ChatOperation, Grant, Permission, SharingPolicy, WorkspaceChat};
use crate::github::native::organizations::{Directory, Member, WorkosDirectory};
use futures::StreamExt;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use zuse_protocol::workspace_account::WorkspaceRole;

const MAX_GRANTS: usize = 256;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/cloud/workspaces/{id}/sharing", get(read).post(update))
        .layer(DefaultBodyLimit::max(64 * 1024))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Update {
    audience: Audience,
    permission: Permission,
    #[serde(default)]
    grants: Vec<Grant>,
    expected_revision: u64,
    idempotency_key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Profile {
    display_name: String,
    email: Option<String>,
    image_url: Option<String>,
}
impl Profile {
    pub(crate) fn display_name(&self) -> &str {
        &self.display_name
    }

    fn from_user(user: &Value) -> Self {
        let name = format!(
            "{} {}",
            user["first_name"].as_str().unwrap_or(""),
            user["last_name"].as_str().unwrap_or("")
        );
        Self {
            display_name: if name.trim().is_empty() {
                "Member".into()
            } else {
                name.trim().into()
            },
            email: user["email"].as_str().map(str::to_owned),
            image_url: user["profile_picture_url"]
                .as_str()
                .filter(|url| url.starts_with("https://") && url.len() <= 2048)
                .map(str::to_owned),
        }
    }
    /// The member's display name (never their email).
    pub(crate) fn name(&self) -> &str {
        &self.display_name
    }
    /// The display-only author a computer stores with a member's message.
    pub(crate) fn author(&self) -> Value {
        json!({"name":self.display_name,"email":self.email,"imageUrl":self.image_url})
    }
    fn json(&self) -> (Value, Value) {
        (json!(self.display_name), json!(self.email))
    }
}

fn org(access: &Access) -> Result<&str, ApiError> {
    match &access.scope {
        access::Scope::Organization { organization_id } => Ok(organization_id),
        _ => Err(ApiError::bad_request("workspace_scope_required")),
    }
}
fn directory(state: &AppState) -> Result<&WorkosDirectory, ApiError> {
    state
        .store
        .workspace_directory
        .as_deref()
        .ok_or_else(|| ApiError::unavailable("organizations_not_configured"))
}
/// Members who may hold a chat share: active, in this organization, and a
/// chat-capable role. Billing members never receive chat access.
fn eligible(member: &Member, organization: &str) -> bool {
    member.organization_id == organization
        && member.status == "active"
        && WorkspaceRole::parse(&member.role.slug).is_some_and(|role| role.can_run())
}

/// Profiles are presentation only; a failed lookup falls back to "Member".
pub(crate) async fn profiles(
    directory: &WorkosDirectory,
    users: impl IntoIterator<Item = String>,
) -> HashMap<String, Profile> {
    let mut users: Vec<String> = users.into_iter().filter(|u| !u.is_empty()).collect();
    users.sort();
    users.dedup();
    futures::stream::iter(users)
        .map(|user| async move {
            let profile = directory
                .request(
                    reqwest::Method::GET,
                    directory.endpoint(&["user_management", "users", &user]),
                    None,
                )
                .await
                .ok()
                .map(|value| Profile::from_user(&value));
            (user, profile)
        })
        .buffer_unordered(8)
        .filter_map(|(user, profile)| async move { profile.map(|p| (user, p)) })
        .collect()
        .await
}

/// Profiles for message attribution, cached briefly so handing commands to a
/// computer rarely waits on the directory. A slow or failed lookup yields no
/// profile; the computer then labels the message from the account alone.
pub(crate) async fn cached_profiles(
    directory: &WorkosDirectory,
    users: impl IntoIterator<Item = String>,
) -> HashMap<String, Profile> {
    use std::sync::{Mutex, OnceLock};
    const TTL: std::time::Duration = std::time::Duration::from_secs(600);
    static CACHE: OnceLock<Mutex<HashMap<String, (Profile, std::time::Instant)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut found = HashMap::new();
    let mut missing = Vec::new();
    {
        let cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for user in users {
            match cache.get(&user) {
                Some((profile, at)) if at.elapsed() < TTL => {
                    found.insert(user, profile.clone());
                }
                _ => missing.push(user),
            }
        }
    }
    if missing.is_empty() {
        return found;
    }
    let fetched = tokio::time::timeout(
        std::time::Duration::from_millis(1500),
        profiles(directory, missing),
    )
    .await
    .unwrap_or_default();
    let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.len() > 4096 {
        cache.retain(|_, (_, at)| at.elapsed() < TTL);
    }
    for (user, profile) in fetched {
        cache.insert(user.clone(), (profile.clone(), std::time::Instant::now()));
        found.insert(user, profile);
    }
    found
}

/// The per-row badge carried by chat listings and single chat reads.
pub(crate) fn row_sharing(access: &Access, config: &Value) -> Option<(Value, Option<String>)> {
    let your = access.workspace_permission(&access.owner_id, config).ok()?;
    let can_manage = access.workspace_creator(&access.owner_id, config).ok()?;
    if access.membership.is_none() {
        return Some((
            json!({"audience":"private","yourPermission":"edit","creatorDisplayName":null,"shared":false,"canManage":true}),
            None,
        ));
    }
    let policy = SharingPolicy::parse(config).ok()?;
    Some((
        json!({"audience":policy.audience.as_str(),"yourPermission":your.as_str(),"creatorDisplayName":null,"shared":policy.shared(),"canManage":can_manage}),
        (!can_manage).then_some(policy.creator_subject),
    ))
}

/// Fill `creatorDisplayName` for chats someone else created. Best effort.
pub(crate) async fn name_creators(
    state_directory: Option<&WorkosDirectory>,
    rows: &mut [(Value, Option<String>)],
) {
    let Some(directory) = state_directory else {
        return;
    };
    let names = profiles(directory, rows.iter().filter_map(|(_, c)| c.clone())).await;
    for (sharing, creator) in rows {
        if let Some(profile) = creator.as_ref().and_then(|c| names.get(c)) {
            sharing["creatorDisplayName"] = json!(profile.display_name);
        }
    }
}

fn idempotency_key(key: &str) -> Result<(), ApiError> {
    if key.is_empty() || key.len() > 128 || key.chars().any(char::is_control) {
        return Err(ApiError::bad_request("invalid_chat_sharing"));
    }
    Ok(())
}

fn normalized_grants(grants: &[Grant]) -> Vec<Grant> {
    let mut merged = BTreeMap::<&str, Permission>::new();
    for grant in grants {
        let entry = merged
            .entry(grant.membership_id.as_str())
            .or_insert(grant.permission);
        *entry = (*entry).max(grant.permission);
    }
    merged
        .into_iter()
        .map(|(membership_id, permission)| Grant {
            membership_id: membership_id.into(),
            permission,
        })
        .collect()
}

fn fingerprint(audience: Audience, permission: Permission, grants: &[Grant]) -> String {
    let canonical = json!({"audience":audience,"permission":permission,"grants":grants});
    format!("{:x}", Sha256::digest(canonical.to_string().as_bytes()))
}

/// Validate a creator's change against the locked current policy. `Ok(None)`
/// is a replay of the change that already produced the current revision.
pub(crate) fn apply(
    current: &SharingPolicy,
    actor: &str,
    membership: &str,
    organization: &str,
    roster: &[Member],
    body: &Update,
) -> Result<Option<SharingPolicy>, ApiError> {
    if !current.is_creator(actor, membership) {
        return Err(ApiError::forbidden("chat_sharing_forbidden"));
    }
    idempotency_key(&body.idempotency_key)?;
    if body.grants.len() > MAX_GRANTS {
        return Err(ApiError::bad_request("invalid_chat_sharing"));
    }
    let grants = normalized_grants(&body.grants);
    let print = fingerprint(body.audience, body.permission, &grants);
    if let Some(last) = &current.last_change {
        if last["idempotencyKey"] == body.idempotency_key.as_str() {
            return if last["fingerprint"] == print.as_str() {
                Ok(None)
            } else {
                Err(ApiError::conflict("chat_sharing_idempotency_conflict"))
            };
        }
    }
    if current.revision != body.expected_revision {
        return Err(ApiError::conflict("chat_sharing_revision_conflict"));
    }
    for grant in &grants {
        if grant.membership_id == current.creator_membership_id
            || !roster
                .iter()
                .any(|m| m.id == grant.membership_id && eligible(m, organization))
        {
            return Err(ApiError::bad_request("chat_sharing_member_invalid"));
        }
    }
    Ok(Some(SharingPolicy {
        audience: body.audience,
        permission: body.permission,
        creator_subject: current.creator_subject.clone(),
        creator_membership_id: current.creator_membership_id.clone(),
        grants,
        revision: current.revision + 1,
        last_change: Some(json!({"idempotencyKey":body.idempotency_key,"fingerprint":print})),
    }))
}

/// The reply `data`. Grants whose membership is no longer eligible are void and
/// omitted, so a creator re-saving the list drops them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn view(
    workspace_id: &str,
    policy: &SharingPolicy,
    your: Permission,
    can_manage: bool,
    workspace_name: Value,
    organization: &str,
    roster: &[Member],
    profiles: &HashMap<String, Profile>,
) -> Value {
    let profile = |user: &str| {
        profiles.get(user).cloned().unwrap_or_else(|| Profile {
            display_name: "Member".into(),
            email: None,
            image_url: None,
        })
    };
    let creator_user = roster
        .iter()
        .find(|m| m.id == policy.creator_membership_id)
        .map_or(policy.creator_subject.as_str(), |m| m.user_id.as_str());
    let (name, email) = profile(creator_user).json();
    let creator =
        json!({"membershipId":policy.creator_membership_id,"displayName":name,"email":email});
    let grants: Vec<Value> = policy
        .grants
        .iter()
        .filter_map(|grant| {
            let member = roster
                .iter()
                .find(|m| m.id == grant.membership_id && eligible(m, organization))?;
            let (name, email) = profile(&member.user_id).json();
            Some(json!({"membershipId":grant.membership_id,"permission":grant.permission,"displayName":name,"email":email}))
        })
        .collect();
    let mut candidates: Vec<(String, Value)> = if can_manage {
        roster
            .iter()
            .filter(|m| {
                eligible(m, organization)
                    && m.id != policy.creator_membership_id
                    && !policy.grants.iter().any(|g| g.membership_id == m.id)
            })
            .map(|m| {
                let p = profile(&m.user_id);
                let (name, email) = p.json();
                (
                    p.display_name.to_lowercase(),
                    json!({"membershipId":m.id,"displayName":name,"email":email}),
                )
            })
            .collect()
    } else {
        vec![]
    };
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    json!({
        "workspaceId": workspace_id,
        "audience": policy.audience,
        "permission": policy.permission,
        "revision": policy.revision,
        "canManage": can_manage,
        "yourPermission": your,
        "workspaceName": workspace_name,
        "creator": creator,
        "grants": grants,
        "candidates": candidates.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
    })
}

#[allow(clippy::too_many_arguments)]
async fn render(
    directory: &WorkosDirectory,
    workspace_id: &str,
    policy: &SharingPolicy,
    your: Permission,
    can_manage: bool,
    organization: &str,
    roster: &[Member],
) -> Value {
    let mut users = vec![policy.creator_subject.clone()];
    for member in roster.iter().filter(|m| eligible(m, organization)) {
        if can_manage
            || member.id == policy.creator_membership_id
            || policy.grants.iter().any(|g| g.membership_id == member.id)
        {
            users.push(member.user_id.clone());
        }
    }
    let profiles = profiles(directory, users).await;
    let name = directory
        .request(
            reqwest::Method::GET,
            directory.endpoint(&["organizations", organization]),
            None,
        )
        .await
        .map(|org| org["name"].clone())
        .unwrap_or(Value::Null);
    view(
        workspace_id,
        policy,
        your,
        can_manage,
        name,
        organization,
        roster,
        &profiles,
    )
}

async fn read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let organization = org(&access)?;
    let workspace = state.store.workspace(&access, &id).await?;
    let config = &workspace.row["request_config"];
    let your = access.workspace_permission(&access.owner_id, config)?;
    let can_manage = access.workspace_creator(&access.owner_id, config)?;
    let policy = SharingPolicy::parse(config)?;
    let directory = directory(&state)?;
    let roster = directory.members(organization).await?;
    Ok(Json(
        render(
            directory,
            &id,
            &policy,
            your,
            can_manage,
            organization,
            &roster,
        )
        .await,
    ))
}

async fn update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<Update>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::bad_request("invalid_chat_sharing"))?;
    idempotency_key(&body.idempotency_key)?;
    let access = state.access(&headers, AccessKind::Content).await?;
    let organization = org(&access)?;
    let membership = access
        .membership
        .as_ref()
        .ok_or_else(|| ApiError::forbidden("chat_sharing_forbidden"))?;
    // Viewers and editors may read the chat but never change who else can.
    let workspace = state.store.workspace(&access, &id).await?;
    WorkspaceChat::from_row(&workspace.row)?.authorize(&access, ChatOperation::Share)
        .map_err(|_| ApiError::forbidden("chat_sharing_forbidden"))?;
    // External roster I/O completes before the workspace row lock.
    let directory = directory(&state)?;
    let roster = directory.members(organization).await?;
    let pool = state
        .store
        .workspace_writer
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("workspace_writes_disabled"))?;
    let mut tx = pool.begin().await?;
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 AND account_id=$2 AND state<>'deleted' AND desired_state IS DISTINCT FROM 'deleted' FOR UPDATE")
        .bind(&id)
        .bind(&access.owner_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
    let config = &row["request_config"];
    WorkspaceChat::from_row(&row)?.authorize(&access, ChatOperation::Share)
        .map_err(|_| ApiError::forbidden("chat_sharing_forbidden"))?;
    let current = SharingPolicy::parse(config)?;
    let policy = match apply(
        &current,
        &access.actor.account_id,
        &membership.id,
        organization,
        &roster,
        &body,
    )? {
        Some(next) => {
            let now = chrono::Utc::now().timestamp_millis();
            if next.shared() && crate::runtime::handoff::incoming_pending(&mut tx, &id, now).await? {
                return Err(ApiError::conflict("workspace_handoff_requires_private_chat"));
            }
            let value = serde_json::to_value(&next)
                .map_err(|_| ApiError::unavailable("chat_sharing_unavailable"))?;
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{sharingPolicy}',$2),revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
                .bind(&id)
                .bind(value)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            for member in &roster {
                if member.id != current.creator_membership_id
                    && current.member_permission(&member.id) == Some(Permission::Edit)
                    && (!eligible(member, organization)
                        || next.member_permission(&member.id) != Some(Permission::Edit))
                {
                    super::bridge_approvals::revoke_chat_edit(&mut tx, &id, &member.user_id)
                        .await?;
                }
            }
            tx.commit().await?;
            if let Some(runtime) = &state.runtime {
                runtime.bridge_changed();
            }
            super::workspace_administration::audit(
                &state,
                &access,
                "workspace.chat.sharing",
                &id,
                "Cloud chat sharing changed by its creator",
            )
            .await?;
            next
        }
        None => {
            tx.rollback().await?;
            current
        }
    };
    Ok(Json(
        render(
            directory,
            &id,
            &policy,
            Permission::Edit,
            true,
            organization,
            &roster,
        )
        .await,
    ))
}

/// A removed (or billing-only) member's grants are void by membership ID; this
/// also drops them from durable policies and bumps each revision to fence work
/// that captured the old policy.
pub(crate) async fn revoke_member_grants<'e, E: sqlx::PgExecutor<'e>>(
    executor: E,
    owner: &str,
    membership: &str,
    now: i64,
) -> Result<u64, ApiError> {
    Ok(sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(jsonb_set(request_config #- '{sharingPolicy,lastChange}','{sharingPolicy,grants}',COALESCE((SELECT jsonb_agg(g) FROM jsonb_array_elements(CASE WHEN jsonb_typeof(request_config#>'{sharingPolicy,grants}')='array' THEN request_config#>'{sharingPolicy,grants}' ELSE '[]'::jsonb END) g WHERE g->>'membershipId' IS DISTINCT FROM $2),'[]'::jsonb)),'{sharingPolicy,revision}',to_jsonb(CASE WHEN jsonb_typeof(request_config#>'{sharingPolicy,revision}')='number' THEN (request_config#>>'{sharingPolicy,revision}')::bigint ELSE 0 END+1)),revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE account_id=$1 AND (
            request_config#>'{sharingPolicy,grants}' @> jsonb_build_array(jsonb_build_object('membershipId',$2::text))
            OR request_config#>>'{sharingPolicy,creatorMembershipId}'=$2
            OR (request_config#>>'{sharingPolicy,audience}'='organization'
                AND request_config#>>'{sharingPolicy,permission}'='edit'))")
        .bind(owner)
        .bind(membership)
        .bind(now)
        .execute(executor)
        .await?
        .rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::MembershipRole;

    fn member(id: &str, user: &str, role: &str, status: &str) -> Member {
        Member {
            id: id.into(),
            user_id: user.into(),
            organization_id: "team".into(),
            status: status.into(),
            directory_managed: false,
            role: MembershipRole { slug: role.into() },
        }
    }
    fn roster() -> Vec<Member> {
        vec![
            member("alice-member", "alice", "member", "active"),
            member("bob-member", "bob", "member", "active"),
            member("carol-member", "carol", "admin", "active"),
            member("billy-member", "billy", "billing", "active"),
            member("gone-member", "gone", "member", "inactive"),
        ]
    }
    fn current(revision: u64) -> SharingPolicy {
        SharingPolicy::parse(&json!({"sharingPolicy":{"audience":"private","permission":"view","creatorSubject":"alice","creatorMembershipId":"alice-member","grants":[],"revision":revision}})).unwrap()
    }
    fn body(grants: Value, expected: u64, key: &str) -> Update {
        serde_json::from_value(json!({"audience":"organization","permission":"view","grants":grants,"expectedRevision":expected,"idempotencyKey":key})).unwrap()
    }
    fn update(
        policy: &SharingPolicy,
        actor: &str,
        membership: &str,
        body: &Update,
    ) -> Result<Option<SharingPolicy>, ApiError> {
        apply(policy, actor, membership, "team", &roster(), body)
    }

    #[test]
    fn only_the_creator_changes_sharing() {
        let policy = current(1);
        let change = body(json!([]), 1, "k1");
        for (actor, membership) in [
            ("bob", "bob-member"),
            ("carol", "carol-member"),
            ("alice", "alice-rejoined"),
        ] {
            assert_eq!(
                update(&policy, actor, membership, &change)
                    .unwrap_err()
                    .code,
                "chat_sharing_forbidden"
            );
        }
        assert!(
            update(&policy, "alice", "alice-member", &change)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_stale_revision_conflicts() {
        let err = update(
            &current(3),
            "alice",
            "alice-member",
            &body(json!([]), 2, "k1"),
        )
        .unwrap_err();
        assert_eq!(err.code, "chat_sharing_revision_conflict");
        assert_eq!(err.status, axum::http::StatusCode::CONFLICT);
    }

    #[test]
    fn grants_must_name_active_chat_capable_members() {
        let policy = current(1);
        for target in [
            "billy-member",
            "gone-member",
            "stranger",
            "alice-member",
            "",
        ] {
            let change = body(
                json!([{"membershipId":target,"permission":"view"}]),
                1,
                "k1",
            );
            assert_eq!(
                update(&policy, "alice", "alice-member", &change)
                    .unwrap_err()
                    .code,
                "chat_sharing_member_invalid",
                "{target}"
            );
        }
        let mut foreign = roster();
        foreign[1].organization_id = "other".into();
        let change = body(
            json!([{"membershipId":"bob-member","permission":"view"}]),
            1,
            "k1",
        );
        assert_eq!(
            apply(&policy, "alice", "alice-member", "team", &foreign, &change)
                .unwrap_err()
                .code,
            "chat_sharing_member_invalid"
        );
    }

    #[test]
    fn a_change_bumps_the_revision_and_keeps_the_creator() {
        let policy = current(4);
        let change = body(
            json!([{"membershipId":"bob-member","permission":"view"},{"membershipId":"carol-member","permission":"edit"},{"membershipId":"bob-member","permission":"edit"}]),
            4,
            "k1",
        );
        let next = update(&policy, "alice", "alice-member", &change)
            .unwrap()
            .unwrap();
        assert_eq!(next.revision, 5);
        assert_eq!(next.audience, Audience::Organization);
        assert_eq!(next.creator_subject, "alice");
        assert_eq!(next.creator_membership_id, "alice-member");
        assert_eq!(
            next.grants,
            vec![
                Grant {
                    membership_id: "bob-member".into(),
                    permission: Permission::Edit
                },
                Grant {
                    membership_id: "carol-member".into(),
                    permission: Permission::Edit
                },
            ]
        );
        // The stored policy round-trips through the access evaluator.
        let config = json!({"sharingPolicy":serde_json::to_value(&next).unwrap()});
        assert_eq!(SharingPolicy::parse(&config).unwrap(), next);
        // Retrying the same request replays; reusing the key for another change conflicts.
        assert!(
            update(&next, "alice", "alice-member", &change)
                .unwrap()
                .is_none()
        );
        let other = body(json!([]), 4, "k1");
        assert_eq!(
            update(&next, "alice", "alice-member", &other)
                .unwrap_err()
                .code,
            "chat_sharing_idempotency_conflict"
        );
        assert_eq!(
            update(&next, "alice", "alice-member", &body(json!([]), 4, "k2"))
                .unwrap_err()
                .code,
            "chat_sharing_revision_conflict"
        );
    }

    #[test]
    fn the_view_lists_names_void_grants_and_candidates_only_for_the_creator() {
        let policy = SharingPolicy::parse(&json!({"sharingPolicy":{"audience":"private","permission":"view","creatorSubject":"alice","creatorMembershipId":"alice-member","grants":[{"membershipId":"bob-member","permission":"edit"},{"membershipId":"gone-member","permission":"view"}],"revision":7}})).unwrap();
        let profiles = HashMap::from([
            (
                "alice".to_owned(),
                Profile {
                    display_name: "Alice A".into(),
                    email: Some("a@example.com".into()),
                    image_url: None,
                },
            ),
            (
                "bob".to_owned(),
                Profile {
                    display_name: "Bob B".into(),
                    email: None,
                    image_url: None,
                },
            ),
        ]);
        let manage = view(
            "chat",
            &policy,
            Permission::Edit,
            true,
            json!("Acme"),
            "team",
            &roster(),
            &profiles,
        );
        assert_eq!(manage["revision"], 7);
        assert_eq!(manage["workspaceName"], "Acme");
        assert_eq!(manage["creator"]["displayName"], "Alice A");
        assert_eq!(manage["grants"].as_array().unwrap().len(), 1);
        assert_eq!(manage["grants"][0]["displayName"], "Bob B");
        let candidates: Vec<&str> = manage["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["membershipId"].as_str().unwrap())
            .collect();
        assert_eq!(candidates, vec!["carol-member"]);
        let viewer = view(
            "chat",
            &policy,
            Permission::Edit,
            false,
            json!("Acme"),
            "team",
            &roster(),
            &profiles,
        );
        assert_eq!(viewer["canManage"], false);
        assert_eq!(viewer["yourPermission"], "edit");
        assert!(viewer["candidates"].as_array().unwrap().is_empty());
    }

    #[test]
    fn invalid_update_bodies_are_rejected() {
        for value in [
            json!({"audience":"everyone","permission":"view","grants":[],"expectedRevision":1,"idempotencyKey":"k"}),
            json!({"audience":"private","permission":"owner","grants":[],"expectedRevision":1,"idempotencyKey":"k"}),
            json!({"audience":"private","permission":"view","grants":[],"idempotencyKey":"k"}),
            json!({"audience":"private","permission":"view","grants":[],"expectedRevision":1,"idempotencyKey":"k","creatorSubject":"bob"}),
        ] {
            assert!(serde_json::from_value::<Update>(value).is_err());
        }
        let empty = body(json!([]), 1, "");
        assert_eq!(
            update(&current(1), "alice", "alice-member", &empty)
                .unwrap_err()
                .code,
            "invalid_chat_sharing"
        );
    }
}
