//! Run `@zusehq` and `/zuse` requests from GitHub in cloud chats.
//!
//! Each issue gets one cloud chat per Zuse account: the first mention starts
//! it on a new cloud computer, later mentions continue it. The commenter must
//! be able to write to the repository on GitHub, and be a connected Zuse
//! member who can run tasks in the workspace that owns a
//! cloud project for the repository; anyone else is ignored without a reply.
use super::*;
use crate::github::native::mentions::{Mention, Reply};
use crate::runtime::messages::{NewMessage, Origin};
use zuse_protocol::cloud::CloudRuntimeMode;
use zuse_protocol::pull_request_links::PullRequestMention;

/// Jobs not started within this long are dropped.
const JOB_RETENTION_MS: i64 = 24 * 60 * 60 * 1000;
/// How long a claimed job is held before another pass may retry it; longer
/// than resolving and starting a cloud chat can take.
const JOB_LEASE_MS: i64 = 10 * 60 * 1000;
/// A pull request mention waits this long for a desktop to start a chat for
/// it before a cloud computer takes it.
const DESKTOP_GRACE_MS: i64 = 10 * 60 * 1000;

/// Where cloud chats started from GitHub run.
const PROVIDER: &str = "boxd";

/// Why a request did not start, for the person who asked.
fn refusal_text(code: &str) -> String {
    use zuse_protocol::cloud_launch::{Purpose, Refusal};
    match Refusal::from_code(code) {
        Some(refusal) => format!(
            "I couldn't start on this. {} Then mention me again.",
            refusal.message(Purpose::NewChat)
        ),
        None => format!(
            "I couldn't start on this ({code}). Open Zuse to check your cloud setup, then mention me again."
        ),
    }
}

/// Who runs the request, and where.
struct Target {
    access: Access,
    project_id: String,
    base_ref: String,
}

enum Resolved {
    /// Not someone who can ask Zuse here: stay silent.
    Ignored,
    /// A member, but no workspace of theirs has a cloud project for the repository.
    NoProject,
    Run(Box<Target>),
}

impl PullRequestWorker {
    /// One pass over mention jobs and replies; true when more may be due.
    pub(super) async fn work_mentions(&self) -> Result<bool, ApiError> {
        if !self.github.mention_schema().await? {
            return Ok(false);
        }
        if self.runtime.is_some() {
            self.adopt_unclaimed_pull_request_mentions().await?;
        }
        let ran = self.run_mention_job().await?;
        let replied = self.github.deliver_replies().await?;
        Ok(ran || replied)
    }

    /// Pull request mentions wait for a desktop with the repository; ones
    /// still waiting after the grace period run on a cloud computer.
    async fn adopt_unclaimed_pull_request_mentions(&self) -> Result<(), ApiError> {
        let mut tx = self.github.pool.begin().await?;
        // Only accounts in the native rollout: others keep waiting for a desktop.
        let rows = sqlx::query("SELECT sequence,account_id,actor_id,repository_id,installation_id,event_id,payload FROM zuse_rust_pull_request_mentions WHERE created_at<$1 AND ($2::text[] IS NULL OR account_id=ANY($2)) ORDER BY sequence LIMIT 20 FOR UPDATE SKIP LOCKED")
            .bind(now() - DESKTOP_GRACE_MS).bind(self.github.accounts.filter())
            .fetch_all(&mut *tx).await?;
        for row in rows {
            let account: String = row.try_get("account_id")?;
            let event_id: String = row.try_get("event_id")?;
            let sequence: i64 = row.try_get("sequence")?;
            let pending: PullRequestMention = self.github.open(
                &super::super::mention_context(&account, &event_id),
                &row.try_get::<String, _>("payload")?,
            )?;
            let mention = Mention {
                installation_id: row.try_get("installation_id")?,
                repository_id: row.try_get("repository_id")?,
                repository: pending.repository,
                number: pending.number as i64,
                pull_request: true,
                title: pending.title,
                url: pending.url,
                comment_url: pending.comment_url,
                comment_id: None,
                author: pending.author,
                author_id: None,
                body: pending.body,
                context: String::new(),
                head_ref: pending.head_ref,
                account_id: Some(account.clone()),
                actor_id: Some(row.try_get("actor_id")?),
                desktop: None,
                feedback: None,
            };
            self.github
                .queue_mention(&mut tx, &format!("pr:{account}:{event_id}"), &mention)
                .await?;
            sqlx::query("DELETE FROM zuse_rust_pull_request_mentions WHERE sequence=$1")
                .bind(sequence)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Run the next due job. True when one was handled.
    ///
    /// A short transaction claims the job by moving `next_at` to a lease;
    /// it runs with no connection held (starting a chat calls the runtime
    /// and the computer provider), and its outcome is written only while the
    /// job still carries this lease. Starting is idempotent (command ids and
    /// the workspace idempotency key), and each reply posts once per key.
    async fn run_mention_job(&self) -> Result<bool, ApiError> {
        let lease = now() + JOB_LEASE_MS;
        let mut tx = self.github.pool.begin().await?;
        let row = sqlx::query("SELECT job_id,payload,attempts,created_at FROM zuse_rust_github_mention_jobs WHERE next_at<=$1 ORDER BY next_at LIMIT 1 FOR UPDATE SKIP LOCKED")
            .bind(now())
            .fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let job: String = row.try_get("job_id")?;
        if now() - row.try_get::<i64, _>("created_at")? > JOB_RETENTION_MS {
            delete_job(&mut tx, &job).await?;
            tx.commit().await?;
            return Ok(true);
        }
        let attempts: i32 = row.try_get("attempts")?;
        let delay = (2i64.pow((attempts.min(8) + 1) as u32) * 1000).min(300_000);
        sqlx::query("UPDATE zuse_rust_github_mention_jobs SET attempts=attempts+1,next_at=$2 WHERE job_id=$1")
            .bind(&job).bind(lease)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        let mention = self
            .github
            .open_mention(&job, &row.try_get::<String, _>("payload")?)?;
        let outcome = self.handle_mention(&job, &mention).await;
        match outcome {
            Ok(()) => {
                sqlx::query(
                    "DELETE FROM zuse_rust_github_mention_jobs WHERE job_id=$1 AND next_at=$2",
                )
                .bind(&job)
                .bind(lease)
                .execute(&self.github.pool)
                .await?;
            }
            Err(error) => {
                tracing::debug!(code = error.code, "GitHub mention deferred");
                sqlx::query("UPDATE zuse_rust_github_mention_jobs SET next_at=$3 WHERE job_id=$1 AND next_at=$2")
                    .bind(&job).bind(lease).bind(now() + delay)
                    .execute(&self.github.pool).await?;
            }
        }
        Ok(true)
    }

    /// Check who asked, then start the work or say why not.
    async fn handle_mention(&self, job: &str, mention: &Mention) -> Result<(), ApiError> {
        if let (Some(feedback), Some(account)) = (&mention.feedback, &mention.account_id) {
            let can_write = self.github.author_can_write(mention).await?;
            return self
                .github
                .record_feedback(mention, account, feedback, can_write)
                .await;
        }
        // Mentions without an author were checked before a desktop was offered them.
        if mention.author_id.is_some() && !self.github.author_can_write(mention).await? {
            tracing::info!("GitHub mention ignored: the author cannot write to the repository");
            return Ok(());
        }
        if let (Some(desktop), Some(account)) = (&mention.desktop, &mention.account_id) {
            return self
                .github
                .offer_to_desktop(mention, account, desktop)
                .await;
        }
        match self.resolve(mention).await? {
            Resolved::Ignored => Ok(()),
            Resolved::NoProject => {
                let text = format!(
                    "{} I can't start on this: none of your Zuse workspaces has a cloud project for {}. Add it in Zuse, then mention me again.",
                    mention
                        .author
                        .as_deref()
                        .map(|a| format!("@{a}"))
                        .unwrap_or_default(),
                    mention.repository
                );
                self.github
                    .queue_reply(&self.github.pool, job, mention, Reply::Comment(text.trim()))
                    .await
            }
            Resolved::Run(target) => match self.dispatch(job, mention, &target).await {
                Err(error) if error.status.is_client_error() => {
                    tracing::warn!(code = error.code, "GitHub mention could not start");
                    let text = refusal_text(&error.code);
                    self.github
                        .queue_reply(&self.github.pool, job, mention, Reply::Comment(&text))
                        .await
                }
                other => other,
            },
        }
    }

    /// The Zuse member behind the mention, and the workspace and project to run in.
    async fn resolve(&self, mention: &Mention) -> Result<Resolved, ApiError> {
        let (actor, owners) = match (&mention.account_id, &mention.actor_id) {
            (Some(account), Some(actor)) => (actor.clone(), vec![account.clone()]),
            _ => {
                let Some(author) = mention.author_id else {
                    return Ok(Resolved::Ignored);
                };
                let actor: Option<String> = sqlx::query_scalar("SELECT actor_id FROM zuse_rust_github_users WHERE github_user_id=$1 AND state='connected'")
                    .bind(author)
                    .fetch_optional(&self.github.pool).await?;
                let Some(actor) = actor else {
                    return Ok(Resolved::Ignored);
                };
                // Their own workspace first, then teams that installed the App.
                let owners: Vec<String> = sqlx::query_scalar("SELECT owner_id FROM zuse_rust_github_installations WHERE installation_id=$1 AND state='active' AND (owner_id=$2 OR owner_id LIKE 'organization:%') ORDER BY owner_id=$2 DESC, owner_id")
                    .bind(mention.installation_id).bind(&actor)
                    .fetch_all(&self.github.pool).await?;
                (actor, owners)
            }
        };
        let mut member = false;
        for owner in owners {
            if !self.github.enabled(&owner) {
                continue;
            }
            let access = match self.access(&owner, &actor).await {
                Ok(access) => access,
                Err(error) if error.status.is_client_error() => continue,
                Err(error) => return Err(error),
            };
            member = true;
            let project: Option<(String, Option<String>)> = sqlx::query_as(r#"SELECT project_id,default_branch FROM api_cloud_projects WHERE account_id=$1 AND included=true AND lower(regexp_replace(regexp_replace(repository_url,'\.git$',''),'^https://github\.com/',''))=lower($2) ORDER BY project_id LIMIT 1"#)
                .bind(&owner).bind(&mention.repository)
                .fetch_optional(&self.github.pool).await?;
            if let Some((project_id, base_ref)) = project {
                return Ok(Resolved::Run(Box::new(Target {
                    access,
                    project_id,
                    base_ref: base_ref.unwrap_or_else(|| "main".into()),
                })));
            }
        }
        Ok(if member {
            Resolved::NoProject
        } else {
            Resolved::Ignored
        })
    }

    /// Continue the issue's chat, or start one on a new cloud computer.
    async fn dispatch(
        &self,
        job: &str,
        mention: &Mention,
        target: &Target,
    ) -> Result<(), ApiError> {
        let runtime = self.runtime.as_ref().ok_or_else(unavailable)?;
        let owner = &target.access.owner_id;
        let existing: Option<(String, String)> = sqlx::query_as("SELECT t.workspace_id,t.session_id FROM zuse_rust_github_threads t JOIN api_cloud_workspaces w ON w.workspace_id=t.workspace_id AND w.account_id=t.account_id WHERE t.repository_id=$1 AND t.number=$2 AND t.account_id=$3 AND w.desired_state NOT IN ('archived','deleted') AND w.state NOT IN ('deleting','deleted')")
            .bind(mention.repository_id).bind(mention.number).bind(owner)
            .fetch_optional(&self.github.pool).await?;
        if let Some((workspace, session)) = existing {
            let command = format!("github-mention-{}", hash(job));
            let message = NewMessage {
                session,
                id: format!("{command}-message"),
                command,
                input: wire::Input::text(mention.follow_up()),
                origin: Origin::PullRequest,
            };
            match runtime
                .accept_message(&workspace, &target.access, message, now())
                .await
            {
                Ok(_) => {
                    return self
                        .github
                        .queue_reply(&self.github.pool, job, mention, Reply::Seen)
                        .await;
                }
                // The chat is gone: start a new one below.
                Err(error) if error.status.as_u16() == 404 => {
                    sqlx::query("DELETE FROM zuse_rust_github_threads WHERE repository_id=$1 AND number=$2 AND account_id=$3")
                        .bind(mention.repository_id).bind(mention.number).bind(owner)
                        .execute(&self.github.pool).await?;
                }
                Err(error) => return Err(error),
            }
        }
        let mut request = json!({
            "projectId": target.project_id,
            "providerId": PROVIDER,
            "baseRef": target.base_ref,
            "runtimeMode": CloudRuntimeMode::Auto,
            "idempotencyKey": format!("github-mention:{}", hash(&format!("{owner}\n{job}"))),
            "firstMessage": mention.prompt(),
            "initialMessageDelivery": wire::MODE,
        });
        self.choose_launch(runtime, &target.access, &mut request)
            .await?;
        let body = serde_json::from_value(request).map_err(|_| unavailable())?;
        let (created, _) = runtime
            .create_workspace(&target.access, body, now())
            .await?;
        let workspace = created["workspace"]["workspaceId"]
            .as_str()
            .ok_or_else(unavailable)?;
        let session = created["initialSessionId"]
            .as_str()
            .ok_or_else(unavailable)?;
        sqlx::query("INSERT INTO zuse_rust_github_threads(repository_id,number,account_id,actor_id,workspace_id,session_id,created_at) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(repository_id,number,account_id) DO UPDATE SET actor_id=EXCLUDED.actor_id,workspace_id=EXCLUDED.workspace_id,session_id=EXCLUDED.session_id,created_at=EXCLUDED.created_at")
            .bind(mention.repository_id).bind(mention.number).bind(owner)
            .bind(&target.access.actor.account_id).bind(workspace).bind(session).bind(now())
            .execute(&self.github.pool).await?;
        self.github
            .queue_reply(&self.github.pool, job, mention, Reply::Seen)
            .await?;
        let text = if mention.pull_request {
            "On it. I'm working on this in a Zuse cloud chat."
        } else {
            "On it. I'm working on this in a Zuse cloud chat and will link the pull request here."
        };
        self.github
            .queue_reply(&self.github.pool, job, mention, Reply::Comment(text))
            .await
    }

    /// Put the agent, model and agent account into a creation request: the
    /// member's Slack task choice or the cloud default when they can run it,
    /// else whichever agent they have connected.
    async fn choose_launch(
        &self,
        runtime: &crate::runtime::RuntimeControl,
        access: &Access,
        request: &mut Value,
    ) -> Result<(), ApiError> {
        let (agent, model) = self.preferred_launch(access).await?;
        let (Some(store), Some(authority)) = (&self.store, runtime.credential_authority()) else {
            request["agent"] = json!(agent);
            request["model"] = json!(model);
            return Ok(());
        };
        let choice = store
            .as_ref()
            .clone()
            .with_shared_connections(authority)
            .member_launch_offers(access, PROVIDER)
            .await?
            .choose_default(&crate::slack::preference(&agent, &model))
            .map_err(|refusal| ApiError::conflict(refusal.code()))?;
        crate::managed_bases::set_launch_choice(request, &choice);
        Ok(())
    }

    /// The member's Slack task choice when they have one, else the cloud default.
    async fn preferred_launch(&self, access: &Access) -> Result<(String, String), ApiError> {
        let slack: bool = crate::db::schema::present(
            &self.github.pool,
            "SELECT to_regclass('zuse_rust_slack_members') IS NOT NULL",
        )
        .await?;
        if slack {
            let settings: Option<Value> = sqlx::query_scalar("SELECT settings FROM zuse_rust_slack_members WHERE account_id=$1 AND actor_id=$2 ORDER BY revision DESC LIMIT 1")
                .bind(&access.owner_id).bind(&access.actor.account_id)
                .fetch_optional(&self.github.pool).await?;
            if let Some((Some(agent), Some(model))) = settings
                .as_ref()
                .map(|s| (s["agent"].as_str(), s["model"].as_str()))
            {
                return Ok((agent.to_owned(), model.to_owned()));
            }
        }
        let default = crate::model_catalog::claude_code();
        Ok((String::from(default.id), default.default_model))
    }
}

async fn delete_job(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    job: &str,
) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM zuse_rust_github_mention_jobs WHERE job_id=$1")
        .bind(job)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::cloud_launch::{LaunchChoice, Payer, Refusal};

    #[test]
    fn a_launch_names_the_agent_account_it_runs_on() {
        let choice = LaunchChoice {
            agent: zuse_protocol::HarnessId::ClaudeCode,
            model: "opus".into(),
            payer: Payer::Connection {
                connection_id: "connection-1".into(),
            },
            reasoning: None,
            model_options: Default::default(),
        };
        let mut request = json!({});
        crate::managed_bases::set_launch_choice(&mut request, &choice);
        assert_eq!(request["agentConnectionId"], "connection-1");
        assert_eq!(request["agent"], "claude-code");
    }

    #[test]
    fn a_missing_agent_is_explained_without_a_code() {
        let text = refusal_text(Refusal::NothingConnected.code());
        assert!(text.contains("Connect Claude or Codex"), "{text}");
        assert!(!text.contains("launch_"), "{text}");
    }
}
