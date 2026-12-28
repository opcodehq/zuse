//! Pull requests owned by chats, and webhook routing of their events.
//!
//! A claim is checked with the actor's own repository grant, the same
//! authority Git pushes use. Webhook routing reads only the database: an
//! event reaches a chat only through an owner row whose installation and
//! repository match the delivery.
use super::*;
use events::{Classified, Draft, Target};
use futures::TryStreamExt;
use zuse_protocol::pull_request_links::{
    ClaimRequest, ClaimSource, EventAction, EventPolicy, InboxEvent, OwnedPullRequest,
    PullRequestEventKind, valid_chat_key, valid_repository,
};

pub(crate) mod events;
pub(crate) mod worker;
pub use worker::PullRequestWorker;

/// Events returned per inbox read.
const INBOX_PAGE: i64 = 50;
const ACK_LIMIT: usize = 200;
/// Undelivered events older than this are dropped.
const INBOX_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Owned pull requests listed per account member.
const LIST_LIMIT: i64 = 500;

/// What the inbox stores, sealed. The owner row supplies the chat.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sealed {
    kind: PullRequestEventKind,
    action: EventAction,
    url: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    location: Option<String>,
}

fn inbox_context(account: &str, event_id: &str) -> String {
    format!("pull-request-inbox:{account}:{event_id}")
}

const OWNER_COLUMNS: &str = "chat_key,repository,number,url,title,state,draft,head_ref,claimed_by,claimed_at,checks,policy,workspace_id";

/// A conflict check waits this long after a push, for GitHub to recompute
/// mergeability, and retries while GitHub is still computing it.
pub(crate) const CONFLICT_DELAY_MS: i64 = 30_000;

fn owned(row: &sqlx::postgres::PgRow) -> Result<OwnedPullRequest, ApiError> {
    Ok(OwnedPullRequest {
        chat_key: row.try_get("chat_key")?,
        repository: row.try_get("repository")?,
        number: row.try_get::<i64, _>("number")? as u64,
        url: row.try_get("url")?,
        title: row.try_get("title")?,
        state: row.try_get("state")?,
        draft: row.try_get("draft")?,
        head_ref: row.try_get("head_ref")?,
        claimed_by: ClaimSource::parse(&row.try_get::<String, _>("claimed_by")?)
            .ok_or_else(unavailable)?,
        claimed_at: row.try_get("claimed_at")?,
        checks: row.try_get("checks")?,
        policy: serde_json::from_value(row.try_get("policy")?).unwrap_or_default(),
        workspace_id: row.try_get("workspace_id")?,
    })
}

fn invalid() -> ApiError {
    ApiError::bad_request("invalid_pull_request_link")
}

fn not_found() -> ApiError {
    ApiError::not_found("pull_request_not_owned")
}

/// Decide what the owning chat does with an event.
///
/// Comments written by the Zuse GitHub App itself (`zuse[bot]`) are always
/// ignored so Zuse never loops on its own replies. Comments written by humans
/// — including the user's own GitHub account — follow the policy directly so
/// replying "fix this" on GitHub wakes the linked thread.
pub(crate) fn decide(
    policy: &EventPolicy,
    draft: &Draft,
    own_bot_login: Option<&str>,
) -> EventAction {
    if draft.bot
        && draft.kind.is_feedback()
        && let (Some(author), Some(bot)) = (draft.author.as_deref(), own_bot_login)
        && author.eq_ignore_ascii_case(bot)
    {
        return EventAction::Ignore;
    }
    policy.action(draft.kind, draft.bot)
}

impl NativeGithub {
    async fn pull_request_schema(&self) -> Result<bool, ApiError> {
        Ok(crate::db::schema::present(&self.pool, "SELECT to_regclass('zuse_rust_pull_request_owners') IS NOT NULL AND to_regclass('zuse_rust_pull_request_inbox') IS NOT NULL").await?)
    }

    async fn require_pull_requests(&self, access: &Access) -> Result<(), ApiError> {
        self.require(access)?;
        if !self.pull_request_schema().await? {
            return Err(ApiError::unavailable("pull_request_links_unavailable"));
        }
        Ok(())
    }

    async fn authorize_chat(
        connection: &mut sqlx::PgConnection,
        access: &Access,
        workspace: &str,
        op: crate::access::ChatOperation,
    ) -> Result<(), ApiError> {
        let config: Value = sqlx::query_scalar(
            "SELECT COALESCE(to_jsonb(w)->'request_config', 'null'::jsonb) FROM api_cloud_workspaces w
             WHERE workspace_id=$1 AND account_id=$2 AND desired_state<>'deleted' FOR SHARE",
        )
        .bind(workspace)
        .bind(&access.owner_id)
        .fetch_optional(connection)
        .await?
        .ok_or_else(|| ApiError::forbidden("cloud_workspace_access_denied"))?;
        crate::access::WorkspaceChat::from_config(&access.owner_id, &config)?.authorize(access, op)
    }

    /// Make `chat_key` the owner of a pull request. A branch claim never takes
    /// a pull request another chat owns; it returns the current owner instead.
    pub async fn claim_pull_request(
        &self,
        access: &Access,
        request: &ClaimRequest,
    ) -> Result<OwnedPullRequest, ApiError> {
        self.require_pull_requests(access).await?;
        if !valid_chat_key(&request.chat_key)
            || !valid_repository(&request.repository)
            || request.number.is_some() == request.branch.is_some()
            || request.number == Some(0)
            || request
                .branch
                .as_deref()
                .is_some_and(|b| !crate::runtime::creation::valid_git_ref(b))
            || request
                .workspace_id
                .as_deref()
                .is_some_and(|w| w.is_empty() || w.len() > 200)
        {
            return Err(invalid());
        }
        if let Some(workspace) = &request.workspace_id {
            let mut connection = self.pool.acquire().await?;
            Self::authorize_chat(
                &mut connection,
                access,
                workspace,
                crate::access::ChatOperation::Write,
            )
            .await?;
        }
        let grant = self
            .scoped_git(
                &access.owner_id,
                &access.actor.account_id,
                &request.repository,
            )
            .await?;
        let pr = match (request.number, &request.branch) {
            (Some(number), _) => {
                self.get(
                    &format!("/repos/{}/pulls/{number}", request.repository),
                    &grant.token,
                )
                .await?
            }
            (None, Some(branch)) => {
                let owner = request
                    .repository
                    .split_once('/')
                    .map(|(o, _)| o)
                    .unwrap_or("");
                let mut url = self.api(&format!("/repos/{}/pulls", request.repository));
                url.query_pairs_mut()
                    .append_pair("head", &format!("{owner}:{branch}"))
                    .append_pair("state", "open")
                    .append_pair("per_page", "1");
                let (status, value) = self
                    .response(self.http.get(url).bearer_auth(grant.token.as_str()))
                    .await?;
                if status != 200 {
                    return Err(ApiError::forbidden("github_repository_access_denied"));
                }
                value
                    .as_array()
                    .and_then(|list| list.first())
                    .cloned()
                    .ok_or_else(|| ApiError::not_found("pull_request_not_found"))?
            }
            (None, None) => return Err(invalid()),
        };
        let owner = self
            .store_claim(access, request, &pr, grant.installation_id)
            .await?;
        if let Some(workspace) = &owner.workspace_id {
            let mut connection = self.pool.acquire().await?;
            Self::authorize_chat(
                &mut connection,
                access,
                workspace,
                crate::access::ChatOperation::Read,
            )
            .await?;
        }
        Ok(owner)
    }

    /// Record a claim for pull request `pr` (a REST pull request object).
    pub(super) async fn store_claim(
        &self,
        access: &Access,
        request: &ClaimRequest,
        pr: &Value,
        installation_id: i64,
    ) -> Result<OwnedPullRequest, ApiError> {
        let number = pr["number"]
            .as_i64()
            .filter(|n| *n > 0)
            .ok_or_else(unavailable)?;
        let repository_id = pr["base"]["repo"]["id"]
            .as_i64()
            .filter(|n| *n > 0)
            .ok_or_else(unavailable)?;
        let repository = pr["base"]["repo"]["full_name"]
            .as_str()
            .filter(|r| valid_repository(r))
            .unwrap_or(&request.repository)
            .to_owned();
        let url = pr["html_url"]
            .as_str()
            .filter(|u| u.starts_with("https://github.com/") && u.len() <= 512)
            .ok_or_else(unavailable)?;
        let title = events::clip(pr["title"].as_str().unwrap_or(""), 500);
        let head_ref = pr["head"]["ref"].as_str().filter(|r| r.len() <= 255);
        let head_sha = pr["head"]["sha"]
            .as_str()
            .filter(|s| s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        let base_ref = pr["base"]["ref"].as_str().filter(|r| r.len() <= 255);
        let at = now();
        let default_policy = self
            .effective_pr_settings(&access.owner_id, &access.actor.account_id)
            .await
            .map(|s| s.policy.to_event_policy())
            .unwrap_or_default();
        let policy_json = serde_json::to_value(&default_policy).unwrap_or_else(|_| json!({}));
        let mut tx = self.pool.begin().await?;
        if let Some(workspace) = &request.workspace_id {
            Self::authorize_chat(
                &mut tx,
                access,
                workspace,
                crate::access::ChatOperation::Write,
            )
            .await?;
        }
        // Ownership moves unless this is a branch claim on someone else's pull
        // request; the copy of the pull request is refreshed either way.
        let row = sqlx::query(&format!(
            "INSERT INTO zuse_rust_pull_request_owners(account_id,repository_id,number,installation_id,repository,actor_id,chat_key,claimed_by,claimed_at,url,title,state,draft,head_ref,head_sha,updated_at,base_ref,workspace_id,policy)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$9,$17,$18,$19)
             ON CONFLICT(account_id,repository_id,number) DO UPDATE SET
              installation_id=EXCLUDED.installation_id,repository=EXCLUDED.repository,url=EXCLUDED.url,title=EXCLUDED.title,
              state=EXCLUDED.state,draft=EXCLUDED.draft,head_ref=EXCLUDED.head_ref,head_sha=EXCLUDED.head_sha,updated_at=EXCLUDED.updated_at,
              base_ref=EXCLUDED.base_ref,
              workspace_id=CASE WHEN $16 THEN EXCLUDED.workspace_id ELSE zuse_rust_pull_request_owners.workspace_id END,
              actor_id=CASE WHEN $16 THEN EXCLUDED.actor_id ELSE zuse_rust_pull_request_owners.actor_id END,
              chat_key=CASE WHEN $16 THEN EXCLUDED.chat_key ELSE zuse_rust_pull_request_owners.chat_key END,
              claimed_by=CASE WHEN $16 THEN EXCLUDED.claimed_by ELSE zuse_rust_pull_request_owners.claimed_by END,
              claimed_at=CASE WHEN $16 THEN EXCLUDED.claimed_at ELSE zuse_rust_pull_request_owners.claimed_at END
             RETURNING {OWNER_COLUMNS}"
        ))
        .bind(&access.owner_id)
        .bind(repository_id)
        .bind(number)
        .bind(installation_id)
        .bind(&repository)
        .bind(&access.actor.account_id)
        .bind(&request.chat_key)
        .bind(request.source.as_str())
        .bind(at)
        .bind(url)
        .bind(&title)
        .bind(events::state(pr))
        .bind(pr["draft"] == true)
        .bind(head_ref)
        .bind(head_sha)
        .bind(request.source.takes_over())
        .bind(base_ref)
        .bind(&request.workspace_id)
        .bind(&policy_json)
        .fetch_one(&mut *tx)
        .await?;
        let owner = owned(&row)?;
        if let Some(workspace) = &owner.workspace_id {
            Self::authorize_chat(
                &mut tx,
                access,
                workspace,
                crate::access::ChatOperation::Read,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(owner)
    }

    pub async fn release_pull_request(
        &self,
        access: &Access,
        chat_key: &str,
        repository: &str,
        number: u64,
    ) -> Result<(), ApiError> {
        self.require_pull_requests(access).await?;
        if !valid_chat_key(chat_key) || !valid_repository(repository) || number == 0 {
            return Err(invalid());
        }
        // Pending events go with the row.
        let removed = sqlx::query("DELETE FROM zuse_rust_pull_request_owners WHERE account_id=$1 AND actor_id=$2 AND chat_key=$3 AND lower(repository)=lower($4) AND number=$5")
            .bind(&access.owner_id).bind(&access.actor.account_id).bind(chat_key).bind(repository).bind(number as i64)
            .execute(&self.pool).await?.rows_affected();
        if removed == 0 {
            return Err(not_found());
        }
        Ok(())
    }

    pub async fn set_pull_request_policy(
        &self,
        access: &Access,
        chat_key: &str,
        repository: &str,
        number: u64,
        policy: &EventPolicy,
    ) -> Result<OwnedPullRequest, ApiError> {
        self.require_pull_requests(access).await?;
        if !valid_chat_key(chat_key)
            || !valid_repository(repository)
            || number == 0
            || !policy.is_valid()
        {
            return Err(invalid());
        }
        let policy = serde_json::to_value(policy).map_err(|_| invalid())?;
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(&format!("UPDATE zuse_rust_pull_request_owners SET policy=$6,updated_at=$7 WHERE account_id=$1 AND actor_id=$2 AND chat_key=$3 AND lower(repository)=lower($4) AND number=$5 RETURNING {OWNER_COLUMNS}"))
            .bind(&access.owner_id).bind(&access.actor.account_id).bind(chat_key).bind(repository).bind(number as i64).bind(policy).bind(now())
            .fetch_optional(&mut *tx).await?.ok_or_else(not_found)?;
        let owner = owned(&row)?;
        if let Some(workspace) = &owner.workspace_id {
            Self::authorize_chat(
                &mut tx,
                access,
                workspace,
                crate::access::ChatOperation::Write,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(owner)
    }

    /// Pull requests owned by chats this member can see.
    pub async fn owned_pull_requests(
        &self,
        access: &Access,
    ) -> Result<Vec<OwnedPullRequest>, ApiError> {
        self.require_pull_requests(access).await?;
        if access.membership.is_none() {
            let rows = sqlx::query(&format!("SELECT {OWNER_COLUMNS} FROM zuse_rust_pull_request_owners WHERE account_id=$1 AND actor_id=$2 ORDER BY claimed_at DESC LIMIT $3"))
                .bind(&access.owner_id).bind(&access.actor.account_id).bind(LIST_LIMIT)
                .fetch_all(&self.pool).await?;
            return rows.iter().map(owned).collect();
        }
        let mut rows = sqlx::query(
            "SELECT o.*, w.request_config FROM zuse_rust_pull_request_owners o
             LEFT JOIN api_cloud_workspaces w ON w.account_id=o.account_id
                 AND w.workspace_id=o.workspace_id AND w.desired_state<>'deleted'
             WHERE o.account_id=$1 AND (
                 w.workspace_id IS NOT NULL OR (o.workspace_id IS NULL AND o.actor_id=$2)
             )
             ORDER BY o.claimed_at DESC",
        )
        .bind(&access.owner_id)
        .bind(&access.actor.account_id)
        .fetch(&self.pool);
        let mut owners = Vec::new();
        while let Some(row) = rows.try_next().await? {
            let config: Option<Value> = row.try_get("request_config")?;
            if row.try_get::<Option<String>, _>("workspace_id")?.is_some()
                && !config.is_some_and(|config| {
                    access
                        .workspace_permission(&access.owner_id, &config)
                        .is_ok()
                })
            {
                continue;
            }
            owners.push(owned(&row)?);
            if owners.len() == LIST_LIMIT as usize {
                break;
            }
        }
        Ok(owners)
    }

    /// Events waiting for this member's chats, oldest first.
    pub async fn pull_request_inbox(&self, access: &Access) -> Result<Vec<InboxEvent>, ApiError> {
        self.require_pull_requests(access).await?;
        let rows = sqlx::query("SELECT q.sequence,q.event_id,q.payload,q.created_at,o.chat_key,o.repository,o.number FROM zuse_rust_pull_request_inbox q JOIN zuse_rust_pull_request_owners o USING(account_id,repository_id,number) WHERE o.account_id=$1 AND o.actor_id=$2 AND o.workspace_id IS NULL ORDER BY q.sequence LIMIT $3")
            .bind(&access.owner_id).bind(&access.actor.account_id).bind(INBOX_PAGE)
            .fetch_all(&self.pool).await?;
        let mut events = Vec::with_capacity(rows.len());
        for row in rows {
            let event_id: String = row.try_get("event_id")?;
            let sealed: Sealed = self.open(
                &inbox_context(&access.owner_id, &event_id),
                &row.try_get::<String, _>("payload")?,
            )?;
            events.push(InboxEvent {
                sequence: row.try_get("sequence")?,
                chat_key: row.try_get("chat_key")?,
                event_id,
                repository: row.try_get("repository")?,
                number: row.try_get::<i64, _>("number")? as u64,
                kind: sealed.kind,
                action: sealed.action,
                url: sealed.url,
                author: sealed.author,
                body: sealed.body,
                location: sealed.location,
                created_at: row.try_get("created_at")?,
            });
        }
        Ok(events)
    }

    pub async fn ack_pull_request_inbox(
        &self,
        access: &Access,
        sequences: &[i64],
    ) -> Result<u64, ApiError> {
        self.require_pull_requests(access).await?;
        if sequences.len() > ACK_LIMIT {
            return Err(invalid());
        }
        let acked = if sequences.is_empty() {
            0
        } else {
            sqlx::query("DELETE FROM zuse_rust_pull_request_inbox q USING zuse_rust_pull_request_owners o WHERE q.sequence=ANY($1) AND o.account_id=q.account_id AND o.repository_id=q.repository_id AND o.number=q.number AND o.account_id=$2 AND o.actor_id=$3")
                .bind(sequences).bind(&access.owner_id).bind(&access.actor.account_id)
                .execute(&self.pool).await?.rows_affected()
        };
        sqlx::query(
            "DELETE FROM zuse_rust_pull_request_inbox WHERE account_id=$1 AND created_at<$2",
        )
        .bind(&access.owner_id)
        .bind(now() - INBOX_RETENTION_MS)
        .execute(&self.pool)
        .await?;
        Ok(acked)
    }

    /// Record a pull request webhook for the chats that own it. Runs inside
    /// the delivery's transaction, so a retried delivery records nothing twice.
    pub(super) async fn route_pull_request_event(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        event: &str,
        value: &Value,
    ) -> Result<bool, ApiError> {
        if !events::handles(event) || !self.pull_request_schema().await? {
            return Ok(false);
        }
        if event == "push" {
            self.route_push(tx, value).await?;
            return Ok(false);
        }
        let Some(classified) = events::classify(event, value) else {
            return Ok(false);
        };
        let Classified {
            installation_id,
            repository_id,
            target,
            update,
            draft,
        } = classified;
        let (numbers, head_sha) = match &target {
            Target::Number(n) => (vec![*n], None),
            Target::Checks { numbers, head_sha } => (numbers.clone(), Some(head_sha.as_str())),
        };
        let action = value["action"].as_str().unwrap_or("");
        let pushed = event == "pull_request"
            && matches!(action, "opened" | "reopened" | "synchronize" | "edited");
        if event == "pull_request" && matches!(action, "opened" | "reopened" | "synchronize") {
            self.claim_for_cloud_chat(tx, installation_id, repository_id, value)
                .await?;
        }
        // Owner rows of this pull request in every account.
        let rows = sqlx::query("SELECT o.account_id,o.actor_id,o.number,o.policy,o.head_sha,o.checks,o.checks_sha FROM zuse_rust_pull_request_owners o WHERE o.repository_id=$1 AND o.installation_id=$2 AND (o.number=ANY($3) OR ($4::text IS NOT NULL AND o.state='open' AND o.head_sha=$4)) FOR UPDATE OF o")
            .bind(repository_id).bind(installation_id).bind(&numbers).bind(head_sha)
            .fetch_all(&mut **tx).await?;
        let own_bot = self.bot_login();
        let owned_accounts: Vec<String> = rows
            .iter()
            .filter_map(|row| row.try_get("account_id").ok())
            .collect();
        let mut queued = false;
        for row in rows {
            let account: String = row.try_get("account_id")?;
            let number: i64 = row.try_get("number")?;
            sqlx::query("UPDATE zuse_rust_pull_request_owners SET title=COALESCE($4,title),state=COALESCE($5,state),draft=COALESCE($6,draft),head_ref=COALESCE($7,head_ref),head_sha=COALESCE($8,head_sha),base_ref=COALESCE($10,base_ref),updated_at=$9,conflict_due_at=CASE WHEN $11 THEN $9+$12 ELSE conflict_due_at END,conflict_attempts=CASE WHEN $11 THEN 0 ELSE conflict_attempts END WHERE account_id=$1 AND repository_id=$2 AND number=$3")
                .bind(&account).bind(repository_id).bind(number)
                .bind(&update.title).bind(update.state).bind(update.draft).bind(&update.head_ref).bind(&update.head_sha).bind(now())
                .bind(&update.base_ref).bind(pushed && update.state == Some("open")).bind(CONFLICT_DELAY_MS)
                .execute(&mut **tx).await?;
            let Some(draft) = &draft else { continue };
            let checks: Option<String> = row.try_get("checks")?;
            let checks_sha: Option<String> = row.try_get("checks_sha")?;
            let owner_head: Option<String> = row.try_get("head_sha")?;
            match draft.kind {
                PullRequestEventKind::ChecksFailed => {
                    sqlx::query("UPDATE zuse_rust_pull_request_owners SET checks='failed',checks_sha=$4 WHERE account_id=$1 AND repository_id=$2 AND number=$3")
                        .bind(&account).bind(repository_id).bind(number).bind(head_sha)
                        .execute(&mut **tx).await?;
                }
                // A pass is only news on the current commit, after a failure on
                // an earlier one.
                PullRequestEventKind::ChecksPassed => {
                    if checks.as_deref() != Some("failed")
                        || checks_sha.as_deref() == head_sha
                        || owner_head.as_deref() != head_sha
                    {
                        continue;
                    }
                    sqlx::query("UPDATE zuse_rust_pull_request_owners SET checks='passed',checks_sha=$4 WHERE account_id=$1 AND repository_id=$2 AND number=$3")
                        .bind(&account).bind(repository_id).bind(number).bind(head_sha)
                        .execute(&mut **tx).await?;
                }
                _ => {}
            }
            let policy: EventPolicy =
                serde_json::from_value(row.try_get("policy")?).unwrap_or_default();
            let action = decide(&policy, draft, Some(own_bot.as_str()));
            if action == EventAction::Ignore || events::status_comment(draft) {
                continue;
            }
            let actor_id: String = row.try_get("actor_id")?;
            if draft.bot && draft.kind.is_feedback() {
                let effective =
                    Self::effective_pr_settings_on(&mut **tx, &account, &actor_id).await?;
                // Only listed bots are heard; an empty list means none.
                let Some(bot_author) = draft
                    .author
                    .as_deref()
                    .filter(|login| effective.policy.bot_allowed(login))
                else {
                    continue;
                };
                self.touch_review_bot_seen(tx, &account, &actor_id, bot_author)
                    .await?;
            }
            let event_id = format!("{}:{number}:{}", repository_id, draft.event_id);
            // Anyone can comment on a public repository, and a turn may run
            // with full access: only people who can write reach the chat.
            if draft.kind.is_feedback() && !draft.bot {
                let own: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_github_users WHERE actor_id=$1 AND github_user_id=$2 AND state='connected')")
                    .bind(&actor_id).bind(draft.author_id)
                    .fetch_one(&mut **tx).await?;
                if !own {
                    queued |= self
                        .hold_feedback(
                            tx,
                            &account,
                            installation_id,
                            repository_id,
                            number,
                            &event_id,
                            draft,
                            action,
                            value,
                        )
                        .await?;
                    continue;
                }
            }
            self.record(
                tx,
                &account,
                repository_id,
                number,
                &event_id,
                draft,
                action,
            )
            .await?;
        }
        // What they wrote, without the verdict a review's draft starts with.
        let written = if event == "pull_request_review" {
            &value["review"]["body"]
        } else {
            &value["comment"]["body"]
        };
        if let Some(draft) = draft
            .as_ref()
            .filter(|d| d.kind.is_feedback() && !d.bot)
            .filter(|_| {
                written
                    .as_str()
                    .is_some_and(|text| events::mentions_zuse(&events::bounded(text)))
            })
            && let [number] = numbers.as_slice()
        {
            queued |= self
                .record_mention(
                    tx,
                    installation_id,
                    repository_id,
                    *number,
                    &owned_accounts,
                    draft,
                    value,
                )
                .await?;
        }
        Ok(queued)
    }

    /// Queue feedback for the worker to check who wrote it. Without the job
    /// table or a known author it can't be checked, so it is dropped. True
    /// when queued.
    #[allow(clippy::too_many_arguments)]
    async fn hold_feedback(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        account: &str,
        installation_id: i64,
        repository_id: i64,
        number: i64,
        event_id: &str,
        draft: &Draft,
        action: EventAction,
        value: &Value,
    ) -> Result<bool, ApiError> {
        let repository = value["repository"]["full_name"]
            .as_str()
            .filter(|r| valid_repository(r));
        let (Some(repository), Some(author_id), true) =
            (repository, draft.author_id, self.mention_schema().await?)
        else {
            tracing::warn!("pull request feedback dropped: its author can't be checked");
            return Ok(false);
        };
        let request = super::mentions::Mention {
            installation_id,
            repository_id,
            repository: repository.to_owned(),
            number,
            pull_request: true,
            title: String::new(),
            url: String::new(),
            comment_url: draft.url.clone(),
            comment_id: None,
            author: draft.author.clone(),
            author_id: Some(author_id),
            body: String::new(),
            context: String::new(),
            head_ref: None,
            account_id: Some(account.to_owned()),
            actor_id: None,
            desktop: None,
            feedback: Some(super::mentions::Feedback {
                event_id: event_id.to_owned(),
                draft: draft.clone(),
                action,
            }),
        };
        self.queue_mention(tx, &format!("feedback:{account}:{event_id}"), &request)
            .await
    }

    /// Record checked feedback for the chat that owns the pull request, if one
    /// still does. Feedback from anyone who can't write is dropped.
    pub(super) async fn record_feedback(
        &self,
        request: &super::mentions::Mention,
        account: &str,
        feedback: &super::mentions::Feedback,
        can_write: bool,
    ) -> Result<(), ApiError> {
        if !can_write {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let owned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_pull_request_owners WHERE account_id=$1 AND repository_id=$2 AND number=$3 AND installation_id=$4)")
            .bind(account).bind(request.repository_id).bind(request.number).bind(request.installation_id)
            .fetch_one(&mut *tx).await?;
        if owned {
            self.record(
                &mut tx,
                account,
                request.repository_id,
                request.number,
                &feedback.event_id,
                &feedback.draft,
                feedback.action,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Seal one event into an owner's inbox.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn record(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        account: &str,
        repository_id: i64,
        number: i64,
        event_id: &str,
        draft: &Draft,
        action: EventAction,
    ) -> Result<(), ApiError> {
        let payload = self.seal(
            &inbox_context(account, event_id),
            &Sealed {
                kind: draft.kind,
                action,
                url: draft.url.clone(),
                author: draft.author.clone(),
                body: draft.body.clone(),
                location: draft.location.clone(),
            },
        )?;
        sqlx::query("INSERT INTO zuse_rust_pull_request_inbox(account_id,repository_id,number,event_id,payload,created_at) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
            .bind(account).bind(repository_id).bind(number).bind(event_id).bind(payload).bind(now())
            .execute(&mut **tx).await?;
        Ok(())
    }

    /// A push to a branch can make the pull requests based on it conflict:
    /// check each owned one once GitHub has recomputed mergeability.
    async fn route_push(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        value: &Value,
    ) -> Result<(), ApiError> {
        let (Some(installation), Some(repository), Some(branch)) = (
            value["installation"]["id"].as_i64().filter(|n| *n > 0),
            value["repository"]["id"].as_i64().filter(|n| *n > 0),
            value["ref"]
                .as_str()
                .and_then(|r| r.strip_prefix("refs/heads/"))
                .filter(|b| b.len() <= 255),
        ) else {
            return Ok(());
        };
        sqlx::query("UPDATE zuse_rust_pull_request_owners SET conflict_due_at=$4,conflict_attempts=0 WHERE repository_id=$1 AND installation_id=$2 AND base_ref=$3 AND state='open'")
            .bind(repository).bind(installation).bind(branch).bind(now() + CONFLICT_DELAY_MS)
            .execute(&mut **tx).await?;
        Ok(())
    }

    /// A pull request opened from, or pushed to, a cloud chat's branch belongs
    /// to that chat unless another chat already owns it. GitHub does not say
    /// who pushed, so this never takes a pull request over.
    async fn claim_for_cloud_chat(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        installation_id: i64,
        repository_id: i64,
        value: &Value,
    ) -> Result<(), ApiError> {
        let pr = &value["pull_request"];
        let (Some(number), Some(head_ref), Some(repository), Some(url)) = (
            pr["number"].as_i64().filter(|n| *n > 0),
            pr["head"]["ref"].as_str().filter(|r| r.len() <= 255),
            value["repository"]["full_name"]
                .as_str()
                .filter(|r| valid_repository(r)),
            pr["html_url"]
                .as_str()
                .filter(|u| u.starts_with("https://github.com/") && u.len() <= 512),
        ) else {
            return Ok(());
        };
        // A fork's branch is never a cloud computer's checkout.
        if pr["head"]["repo"]["id"].as_i64() != Some(repository_id) {
            return Ok(());
        }
        let ready: bool = sqlx::query_scalar("SELECT to_regclass('api_cloud_workspaces') IS NOT NULL AND to_regclass('api_cloud_projects') IS NOT NULL")
            .fetch_one(&mut **tx).await?;
        if !ready {
            return Ok(());
        }
        let source = if value["action"] == "synchronize" {
            ClaimSource::Pushed
        } else {
            ClaimSource::Created
        };
        let at = now();
        let claimed = sqlx::query(r#"INSERT INTO zuse_rust_pull_request_owners(account_id,repository_id,number,installation_id,repository,actor_id,chat_key,claimed_by,claimed_at,url,title,state,draft,head_ref,head_sha,base_ref,workspace_id,updated_at)
            SELECT DISTINCT ON (w.account_id) w.account_id,$1,$2,$3,$4,COALESCE(w.request_config->>'rustActorId',w.account_id),'chat:'||w.initial_session_id,$5,$6,$7,$8,'open',$9,$10,$11,$12,w.workspace_id,$6
            FROM api_cloud_workspaces w
            JOIN api_cloud_projects p ON p.project_id=w.project_id AND p.account_id=w.account_id
            JOIN zuse_rust_github_installations i ON i.owner_id=w.account_id AND i.installation_id=$3 AND i.state='active'
            WHERE w.branch=$10 AND w.desired_state NOT IN ('archived','deleted')
              AND lower(regexp_replace(regexp_replace(p.repository_url,'\.git$',''),'^https://github\.com/',''))=lower($4)
            ORDER BY w.account_id, w.last_activity_at DESC
            ON CONFLICT(account_id,repository_id,number) DO NOTHING
            RETURNING workspace_id,account_id,actor_id"#)
            .bind(repository_id).bind(number).bind(installation_id).bind(repository)
            .bind(source.as_str()).bind(at).bind(url)
            .bind(events::clip(pr["title"].as_str().unwrap_or(""), 500))
            .bind(pr["draft"] == true).bind(head_ref)
            .bind(pr["head"]["sha"].as_str().filter(|s| s.len() <= 64))
            .bind(pr["base"]["ref"].as_str().filter(|r| r.len() <= 255))
            .fetch_all(&mut **tx).await?;
        for row in &claimed {
            let (account, actor): (String, String) =
                (row.try_get("account_id")?, row.try_get("actor_id")?);
            let policy = Self::effective_pr_settings_on(&mut **tx, &account, &actor)
                .await?
                .policy
                .to_event_policy();
            sqlx::query("UPDATE zuse_rust_pull_request_owners SET policy=$4 WHERE account_id=$1 AND repository_id=$2 AND number=$3")
                .bind(&account).bind(repository_id).bind(number)
                .bind(serde_json::to_value(&policy).map_err(|_| unavailable())?)
                .execute(&mut **tx).await?;
        }
        let workspaces: Vec<String> = claimed
            .iter()
            .filter_map(|row| row.try_get("workspace_id").ok())
            .collect();
        // A chat started from a mention on an issue reports its pull request there.
        if !workspaces.is_empty() && self.mention_schema().await? {
            sqlx::query("INSERT INTO zuse_rust_github_replies(reply_id,installation_id,repository,number,kind,body,next_at,created_at) SELECT 'comment:opened:'||t.repository_id||':'||t.number||':'||$4,$3,$5,t.number,'comment',$6,$7,$7 FROM zuse_rust_github_threads t WHERE t.workspace_id=ANY($1) AND t.repository_id=$2 AND t.number<>$4 ON CONFLICT DO NOTHING")
                .bind(&workspaces).bind(repository_id).bind(installation_id).bind(number)
                .bind(repository).bind(format!("Opened #{number} for this.")).bind(at)
                .execute(&mut **tx).await?;
        }
        Ok(())
    }

    /// Zuse mentioned by a connected user on a pull request none of their
    /// chats owns: queue it until the worker has checked with GitHub that they
    /// can write to the repository. Their engine then starts a chat for it.
    /// True when something was queued.
    #[allow(clippy::too_many_arguments)]
    async fn record_mention(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        installation_id: i64,
        repository_id: i64,
        number: i64,
        owned_accounts: &[String],
        draft: &Draft,
        value: &Value,
    ) -> Result<bool, ApiError> {
        let Some(author) = draft.author_id else {
            return Ok(false);
        };
        if !self.mention_schema().await? {
            return Ok(false);
        }
        let Some(repository) = value["repository"]["full_name"]
            .as_str()
            .filter(|r| valid_repository(r))
        else {
            return Ok(false);
        };
        let pr = if value["pull_request"].is_object() {
            &value["pull_request"]
        } else {
            &value["issue"]
        };
        // Personal accounts only: an organization's member list is not read
        // inside a webhook.
        let accounts: Vec<String> = sqlx::query_scalar("SELECT u.actor_id FROM zuse_rust_github_users u JOIN zuse_rust_github_installations i ON i.owner_id=u.actor_id AND i.installation_id=$1 AND i.state='active' WHERE u.github_user_id=$2 AND u.state='connected'")
            .bind(installation_id).bind(author)
            .fetch_all(&mut **tx).await?;
        let mut queued = false;
        for account in accounts.into_iter().filter(|a| !owned_accounts.contains(a)) {
            let event_id = format!("{repository_id}:{number}:{}", draft.event_id);
            let mention = zuse_protocol::pull_request_links::PullRequestMention {
                sequence: 0,
                event_id: event_id.clone(),
                repository: repository.to_owned(),
                number: number as u64,
                url: format!("https://github.com/{repository}/pull/{number}"),
                title: events::clip(pr["title"].as_str().unwrap_or(""), 500),
                head_ref: pr["head"]["ref"]
                    .as_str()
                    .filter(|r| r.len() <= 255)
                    .map(str::to_owned),
                kind: draft.kind,
                comment_url: draft.url.clone(),
                author: draft.author.clone(),
                body: draft.body.clone(),
                location: draft.location.clone(),
                created_at: 0,
            };
            let request = super::mentions::Mention {
                installation_id,
                repository_id,
                repository: repository.to_owned(),
                number,
                pull_request: true,
                title: mention.title.clone(),
                url: mention.url.clone(),
                comment_url: mention.comment_url.clone(),
                comment_id: None,
                author: draft.author.clone(),
                author_id: Some(author),
                body: String::new(),
                context: String::new(),
                head_ref: None,
                account_id: Some(account.clone()),
                actor_id: Some(account.clone()),
                desktop: Some(mention),
                feedback: None,
            };
            queued |= self
                .queue_mention(tx, &format!("pr-check:{account}:{event_id}"), &request)
                .await?;
        }
        Ok(queued)
    }

    /// Hand a confirmed pull request mention to the member's engine, unless
    /// they disconnected GitHub or removed the App in the meantime.
    pub(super) async fn offer_to_desktop(
        &self,
        request: &super::mentions::Mention,
        account: &str,
        mention: &zuse_protocol::pull_request_links::PullRequestMention,
    ) -> Result<(), ApiError> {
        let payload = self.seal(&mention_context(account, &mention.event_id), mention)?;
        sqlx::query("INSERT INTO zuse_rust_pull_request_mentions(account_id,actor_id,repository_id,number,installation_id,event_id,payload,created_at) SELECT u.actor_id,u.actor_id,$2,$3,$4,$5,$6,$7 FROM zuse_rust_github_users u JOIN zuse_rust_github_installations i ON i.owner_id=u.actor_id AND i.installation_id=$4 AND i.state='active' WHERE u.actor_id=$1 AND u.github_user_id=$8 AND u.state='connected' ON CONFLICT DO NOTHING")
            .bind(account).bind(request.repository_id).bind(request.number).bind(request.installation_id)
            .bind(&mention.event_id).bind(payload).bind(now()).bind(request.author_id)
            .execute(&self.pool).await?;
        Ok(())
    }

    /// Mentions waiting for this member's engine to start a chat.
    pub async fn pull_request_mentions(
        &self,
        access: &Access,
    ) -> Result<Vec<zuse_protocol::pull_request_links::PullRequestMention>, ApiError> {
        self.require_pull_requests(access).await?;
        let rows = sqlx::query("SELECT sequence,event_id,payload,created_at FROM zuse_rust_pull_request_mentions WHERE account_id=$1 AND actor_id=$2 ORDER BY sequence LIMIT $3")
            .bind(&access.owner_id).bind(&access.actor.account_id).bind(INBOX_PAGE)
            .fetch_all(&self.pool).await?;
        let mut mentions = Vec::with_capacity(rows.len());
        for row in rows {
            let event_id: String = row.try_get("event_id")?;
            let mut mention: zuse_protocol::pull_request_links::PullRequestMention = self.open(
                &mention_context(&access.owner_id, &event_id),
                &row.try_get::<String, _>("payload")?,
            )?;
            mention.sequence = row.try_get("sequence")?;
            mention.created_at = row.try_get("created_at")?;
            mentions.push(mention);
        }
        Ok(mentions)
    }

    pub async fn ack_pull_request_mentions(
        &self,
        access: &Access,
        sequences: &[i64],
    ) -> Result<u64, ApiError> {
        self.require_pull_requests(access).await?;
        if sequences.len() > ACK_LIMIT {
            return Err(invalid());
        }
        let acked = sqlx::query("DELETE FROM zuse_rust_pull_request_mentions WHERE sequence=ANY($1) AND account_id=$2 AND actor_id=$3")
            .bind(sequences).bind(&access.owner_id).bind(&access.actor.account_id)
            .execute(&self.pool).await?.rows_affected();
        sqlx::query(
            "DELETE FROM zuse_rust_pull_request_mentions WHERE account_id=$1 AND created_at<$2",
        )
        .bind(&access.owner_id)
        .bind(now() - INBOX_RETENTION_MS)
        .execute(&self.pool)
        .await?;
        Ok(acked)
    }
}

fn mention_context(account: &str, event_id: &str) -> String {
    format!("pull-request-mention:{account}:{event_id}")
}
