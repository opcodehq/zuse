//! Owner-only decisions about immutable device command previews.
use super::*;
use crate::access::{ChatOperation, ChatRevision, WorkspaceChat};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Decision {
    Once,
    Session,
    Always,
    Deny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    decision: Decision,
}

/// Who a bridge call acts for: `person` (the signed-in user, or the sender
/// of the message the agent is answering) and `account`, the chat's account
/// (the person themself for a personal chat, `organization:<id>` for a
/// workspace chat). Computers, grants and requests always belong to the
/// person; `account` scopes them to the chat. `name` is the person's display
/// name in a workspace chat, shown to teammates.
#[derive(Clone, Copy, Debug)]
pub(super) struct Who<'a> {
    pub person: &'a str,
    pub account: &'a str,
    pub name: Option<&'a str>,
    pub revision: Option<&'a ChatRevision>,
}
/// A personal chat: the person's own account.
impl<'a> From<&'a str> for Who<'a> {
    fn from(person: &'a str) -> Self {
        Self {
            person,
            account: person,
            name: None,
            revision: None,
        }
    }
}

/// [`Who`], owned.
#[derive(Clone, Debug)]
pub(super) struct Member {
    pub person: String,
    pub account: String,
    pub name: Option<String>,
    pub revision: Option<ChatRevision>,
}
impl Member {
    pub fn who(&self) -> Who<'_> {
        Who {
            person: &self.person,
            account: &self.account,
            name: self.name.as_deref(),
            revision: self.revision.as_ref(),
        }
    }
}

/// The signed-in person, from personal or workspace scope. Computers and
/// their "always" grants are theirs in every scope; `owner_id` is the
/// account whose chats a grant listed or revoked here covers.
pub(super) async fn person(state: &AppState, headers: &HeaderMap) -> Result<Access, ApiError> {
    state.access(headers, AccessKind::Membership).await
}

/// The signed-in person in chat `workspace`: their own personal chat, or a
/// workspace chat they can currently use (Edit when `edit`). Checked on
/// every call, so losing access to the chat applies at once.
pub(super) async fn chat_member(
    state: &AppState,
    headers: &HeaderMap,
    workspace: &str,
    edit: bool,
) -> Result<Member, ApiError> {
    let access = person(state, headers).await?;
    let person = access.actor.account_id.clone();
    let control = runtime(state)?;
    // Asked every few seconds while a chat is open (EGRESS-7).
    let row = crate::db::chat_row::optional(
        &control.shared_pool(),
        workspace,
        None,
        crate::db::chat_row::Lock::None,
    )
    .await?
    .ok_or_else(|| ApiError::not_found("bridge_chat_unavailable"))?;
    let account = row["account_id"]
        .as_str()
        .ok_or_else(|| ApiError::unavailable("cloud_workspace_invalid"))?
        .to_owned();
    let chat = WorkspaceChat::from_config(&account, &row["request_config"])?;
    if chat.scope() == &access::Scope::Personal {
        if account != person {
            return Err(ApiError::not_found("bridge_chat_unavailable"));
        }
        return Ok(Member {
            person,
            account,
            name: None,
            revision: None,
        });
    }
    // A call made in another workspace's scope never reaches this one.
    if matches!(access.scope, access::Scope::Organization { .. }) && access.owner_id != account {
        return Err(ApiError::forbidden("workspace_access_denied"));
    }
    // The current membership, whichever scope the call came from (a
    // computer's connector always calls from the personal one).
    let member = if access.owner_id == account {
        access
    } else {
        control.scope_actor(&account, &person).await?
    };
    let operation = if edit {
        ChatOperation::BridgeEdit
    } else {
        ChatOperation::BridgeRead
    };
    let revision = chat.authorize_at(&member, operation, None)?;
    let name = display_name(state, &person).await;
    Ok(Member {
        person,
        account,
        name,
        revision,
    })
}

/// Fence a connector write against the sharing revision verified at admission.
pub(super) async fn check_edit_revision(
    tx: &mut sqlx::PgConnection,
    who: Who<'_>,
    workspace: &str,
) -> Result<(), ApiError> {
    let Some(revision) = who.revision else {
        return Ok(());
    };
    let row: Value = sqlx::query_scalar(
        "SELECT to_jsonb(w) FROM api_cloud_workspaces w
         WHERE workspace_id=$1 AND account_id=$2 FOR SHARE",
    )
    .bind(workspace)
    .bind(who.account)
    .fetch_optional(tx)
    .await?
    .ok_or_else(|| ApiError::not_found("bridge_chat_unavailable"))?;
    if !revision.matches(&row) {
        return Err(ApiError::conflict("workspace_sharing_changed"));
    }
    Ok(())
}

/// The person's display name for teammates (never an email); `None` when
/// the directory can't say.
pub(super) async fn display_name(state: &AppState, person: &str) -> Option<String> {
    let directory = state.store.workspace_directory.as_deref()?;
    super::chat_sharing::cached_profiles(directory, [person.to_owned()])
        .await
        .remove(person)
        .map(|profile| profile.name().to_owned())
}

/// End a person's commands and session grants when sharing removes Edit.
pub(super) async fn revoke_chat_edit(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    person: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE api_bridge_runs b
         SET result=jsonb_build_object('status','Cancelled','output',coalesce(b.progress,''))
         FROM api_bridge_requests r WHERE r.request_id=b.request_id
           AND r.workspace_id=$1 AND r.owner_id=$2 AND b.result IS NULL",
    )
    .bind(workspace)
    .bind(person)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM api_bridge_session_grants WHERE workspace_id=$1 AND owner_id=$2")
        .bind(workspace)
        .bind(person)
        .execute(conn)
        .await?;
    Ok(())
}

/// A member left workspace `account` (removed, or now billing only): their
/// computers stop serving its chats. Their requests there are removed (an
/// unstarted one never runs; a running one stops at its next check), along
/// with their default computers, chat grants and the workspace's "always"
/// grants. Their computers and personal grants stay theirs.
pub(crate) async fn member_departed(
    conn: &mut sqlx::PgConnection,
    account: &str,
    person: &str,
) -> Result<(), ApiError> {
    let installed: bool =
        sqlx::query_scalar("SELECT to_regclass('api_bridge_attachments') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;
    if !installed || !account.starts_with("organization:") {
        return Ok(());
    }
    sqlx::query(
        "DELETE FROM api_bridge_attachments a USING api_cloud_workspaces w
         WHERE w.workspace_id=a.workspace_id AND w.account_id=$1 AND a.owner_id=$2",
    )
    .bind(account)
    .bind(person)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM api_bridge_always_grants WHERE account_id=$1 AND owner_id=$2")
        .bind(account)
        .bind(person)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The chat ($2, $3) is open and belongs to account $4.
const OPEN_WORKSPACE: &str = "EXISTS (SELECT FROM api_cloud_workspaces w WHERE w.workspace_id=$2 AND w.account_id=$4
    AND w.desired_state IN ('ready','paused') AND w.state NOT IN ('archived','archiving','deleting','deleted'))";

pub(super) async fn pending(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, chat)): Path<(String, String)>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let member = chat_member(&state, &headers, &workspace, false).await?;
    Ok(Json(
        pending_for(
            &runtime(&state)?.shared_pool(),
            member.who(),
            &workspace,
            &chat,
        )
        .await?,
    ))
}

/// Requests waiting for the person's decision, oldest first. Only their
/// own: in a shared chat each member approves commands for their computers.
pub(super) async fn pending_for<'a>(
    pool: &sqlx::PgPool,
    who: impl Into<Who<'a>>,
    workspace: &str,
    chat: &str,
) -> Result<Vec<Value>, ApiError> {
    let who = who.into();
    Ok(sqlx::query_scalar(&format!(
        "SELECT jsonb_build_object('id',r.request_id,'deviceId',r.enrollment_id,
            'computerName',r.computer_name,'osUser',r.os_user,'shell',r.shell,'cwd',r.cwd,
            'command',r.command,'timeoutMs',r.timeout_ms,'role',r.role,
            'createdAt',(extract(epoch FROM r.created_at)*1000)::bigint)
         FROM api_bridge_requests r JOIN api_bridge_runs b USING(request_id)
         WHERE r.owner_id=$1 AND r.workspace_id=$2 AND r.chat_id=$3 AND r.decision IS NULL
           AND NOT b.claimed AND b.result IS NULL AND {OPEN_WORKSPACE}
         ORDER BY r.created_at, r.request_id"
    ))
    .bind(who.person)
    .bind(workspace)
    .bind(chat)
    .bind(who.account)
    .fetch_all(pool)
    .await?)
}

pub(super) async fn decide(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, chat, request)): Path<(String, String, uuid::Uuid)>,
    Json(choice): Json<Choice>,
) -> Result<StatusCode, ApiError> {
    let member = chat_member(&state, &headers, &workspace, true).await?;
    let control = runtime(&state)?;
    decide_for(
        &control.shared_pool(),
        member.who(),
        &workspace,
        &chat,
        request,
        choice.decision,
    )
    .await?;
    // A waiting connector claims it now; a waiting tool call hears a denial.
    super::bridge_tasks::changed(&control, request).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Record the person's decision once, for a request on their own computer.
/// "This session" and "always" also grant their later requests from this
/// chat, or from any chat of the same account (their personal chats, or
/// this workspace's), on the same enrolled computer.
pub(super) async fn decide_for<'a>(
    pool: &sqlx::PgPool,
    who: impl Into<Who<'a>>,
    workspace: &str,
    chat: &str,
    request: uuid::Uuid,
    decision: Decision,
) -> Result<(), ApiError> {
    let who = who.into();
    let text = match decision {
        Decision::Once => "once",
        Decision::Session => "session",
        Decision::Always => "always",
        Decision::Deny => "deny",
    };
    let mut tx = pool.begin().await?;
    check_edit_revision(&mut tx, who, workspace).await?;
    let device: String = sqlx::query_scalar(&format!(
        "UPDATE api_bridge_requests r SET decision=$5
         WHERE r.owner_id=$1 AND r.workspace_id=$2 AND r.chat_id=$3 AND r.request_id=$6::text::uuid
           AND {OPEN_WORKSPACE} AND r.decision IS NULL
           AND EXISTS (SELECT FROM api_bridge_runs b WHERE b.request_id=r.request_id AND NOT b.claimed AND b.result IS NULL)
         RETURNING r.enrollment_id"
    ))
    .bind(who.person)
    .bind(workspace)
    .bind(chat)
    .bind(who.account)
    .bind(text)
    .bind(request.to_string())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::conflict("bridge_request_unavailable"))?;
    match decision {
        Decision::Session => {
            sqlx::query(
                "INSERT INTO api_bridge_session_grants(owner_id,workspace_id,chat_id,enrollment_id)
                 VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING",
            )
            .bind(who.person)
            .bind(workspace)
            .bind(chat)
            .bind(device)
            .execute(&mut *tx)
            .await?;
        }
        Decision::Always => {
            sqlx::query(
                "INSERT INTO api_bridge_always_grants(owner_id,enrollment_id,account_id) VALUES ($1,$2,$3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(who.person)
            .bind(device)
            .bind(who.account)
            .execute(&mut *tx)
            .await?;
        }
        Decision::Once | Decision::Deny => {}
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn detach(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((workspace, chat, enrollment)): Path<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    let member = chat_member(&state, &headers, &workspace, false).await?;
    sqlx::query(
        "DELETE FROM api_bridge_attachments WHERE owner_id=$1 AND workspace_id=$2 AND chat_id=$3 AND enrollment_id=$4",
    )
    .bind(&member.person)
    .bind(workspace)
    .bind(chat)
    .bind(enrollment)
    .execute(&runtime(&state)?.shared_pool())
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Revoke "always" for this computer in the caller's current account: their
/// personal chats from personal scope, that workspace's chats from its scope.
pub(super) async fn revoke_always(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(enrollment): Path<String>,
) -> Result<StatusCode, ApiError> {
    let access = person(&state, &headers).await?;
    let control = runtime(&state)?;
    let who = Who {
        person: &access.actor.account_id,
        account: &access.owner_id,
        name: None,
        revision: None,
    };
    revoke_always_for(&control.shared_pool(), who, &enrollment).await?;
    control.bridge_changed();
    Ok(StatusCode::NO_CONTENT)
}

/// End an "always" grant in one account. Requests it approved there that
/// haven't started go back to waiting for a decision; running ones stop at
/// their next check.
pub(super) async fn revoke_always_for<'a>(
    pool: &sqlx::PgPool,
    who: impl Into<Who<'a>>,
    enrollment: &str,
) -> Result<(), ApiError> {
    let who = who.into();
    let mut tx = pool.begin().await?;
    super::bridge_tasks::grant_lock(&mut tx, who.person, enrollment).await?;
    sqlx::query(
        "DELETE FROM api_bridge_always_grants WHERE owner_id=$1 AND enrollment_id=$2 AND account_id=$3",
    )
    .bind(who.person)
    .bind(enrollment)
    .bind(who.account)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE api_bridge_requests r SET decision=NULL
         WHERE r.owner_id=$1 AND r.enrollment_id=$2 AND r.decision='always'
           AND EXISTS (SELECT FROM api_cloud_workspaces w WHERE w.workspace_id=r.workspace_id AND w.account_id=$3)
           AND EXISTS (SELECT FROM api_bridge_runs b WHERE b.request_id=r.request_id AND NOT b.claimed AND b.result IS NULL)",
    )
    .bind(who.person)
    .bind(enrollment)
    .bind(who.account)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
