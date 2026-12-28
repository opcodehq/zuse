//! Cloud-backed Git commit identity and pull request settings, plus Zuse
//! GitHub App bot identity and repository-scoped App grants.
use super::*;
use std::collections::HashMap;
use std::sync::OnceLock;
use zuse_protocol::pull_request_links::EventPolicy;
use zuse_protocol::pull_request_settings::{
    BotIdentity, EffectiveGitPrSettings, GitIdentitySettings, GitPrSettingsBundle,
    PullRequestPolicyOverrides, PullRequestPolicySettings, bot_login_matches,
};

static BOT_IDENTITY_CACHE: OnceLock<tokio::sync::Mutex<HashMap<(String, String), BotIdentity>>> =
    OnceLock::new();

fn bot_cache() -> &'static tokio::sync::Mutex<HashMap<(String, String), BotIdentity>> {
    BOT_IDENTITY_CACHE.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
}

/// Repository-scoped GitHub App installation token authorized for a member.
pub struct ScopedAppGitCredential {
    pub github_user_id: i64,
    pub installation_id: i64,
    pub token: Zeroizing<String>,
    pub authority_expires_at: i64,
    pub provider_expires_at: i64,
    pub bot: BotIdentity,
}

const SETTINGS_SCHEMA: &str = "SELECT to_regclass('zuse_rust_github_pr_settings') IS NOT NULL";

fn user_scope(actor_id: &str) -> String {
    format!("user:{actor_id}")
}

impl NativeGithub {
    /// The GitHub App's bot login, e.g. `zuse[bot]`.
    pub(crate) fn bot_login(&self) -> String {
        format!("{}[bot]", self.config.slug)
    }

    /// Resolve and cache the GitHub App's bot user identity (`id`, `login`,
    /// noreply email) so commits and `Co-authored-by:` trailers render with
    /// Zuse's GitHub App logo.
    pub async fn bot_identity(&self) -> Result<BotIdentity, ApiError> {
        let login = self.bot_login();
        if let Ok(raw) = std::env::var("GITHUB_APP_BOT_USER_ID")
            && let Ok(user_id) = raw.trim().parse::<i64>()
            && user_id > 0
        {
            return Ok(BotIdentity {
                name: "Zuse".into(),
                email: format!("{user_id}+{login}@users.noreply.github.com"),
                login,
                user_id,
            });
        }
        let key = (self.config.api_origin.to_string(), self.config.slug.clone());
        if let Some(cached) = bot_cache().lock().await.get(&key).cloned() {
            return Ok(cached);
        }
        let url = self.api(&format!("/users/{login}"));
        let request = match self.app_token() {
            Ok(jwt) => self.http.get(url).bearer_auth(jwt),
            Err(_) => self.http.get(url),
        };
        let (status, value) = self.response(request).await?;
        if status != 200 {
            return Err(unavailable());
        }
        let user_id = value["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(unavailable)?;
        let resolved_login = value["login"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&login)
            .to_owned();
        let identity = BotIdentity {
            name: "Zuse".into(),
            email: format!("{user_id}+{resolved_login}@users.noreply.github.com"),
            login: resolved_login,
            user_id,
        };
        bot_cache().lock().await.insert(key, identity.clone());
        Ok(identity)
    }

    pub(crate) async fn pr_settings_schema(&self) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar(SETTINGS_SCHEMA)
            .fetch_one(&self.pool)
            .await?)
    }

    async fn load_scope_row(
        conn: &mut sqlx::PgConnection,
        scope_id: &str,
    ) -> Result<Option<(Value, Value)>, ApiError> {
        if !crate::db::schema::present_in(&mut *conn, SETTINGS_SCHEMA).await? {
            return Ok(None);
        }
        let row = sqlx::query(
            "SELECT git_identity, pr_policy FROM zuse_rust_github_pr_settings WHERE scope_id=$1",
        )
        .bind(scope_id)
        .fetch_optional(conn)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some((
            row.try_get("git_identity")?,
            row.try_get("pr_policy")?,
        )))
    }

    /// Resolve effective Git & PR settings for `(owner_id, actor_id)`.
    pub async fn effective_pr_settings(
        &self,
        owner_id: &str,
        actor_id: &str,
    ) -> Result<EffectiveGitPrSettings, ApiError> {
        let mut conn = self.pool.acquire().await?;
        Self::effective_pr_settings_on(&mut conn, owner_id, actor_id).await
    }

    /// The same, read on the connection or transaction the caller holds: one
    /// that holds a connection never waits for a second (DB-6).
    pub(crate) async fn effective_pr_settings_on(
        conn: &mut sqlx::PgConnection,
        owner_id: &str,
        actor_id: &str,
    ) -> Result<EffectiveGitPrSettings, ApiError> {
        let personal = Self::load_scope_row(&mut *conn, &user_scope(actor_id)).await?;
        let (git, overrides) = match personal {
            Some((git_val, policy_val)) => (
                serde_json::from_value::<GitIdentitySettings>(git_val)
                    .unwrap_or_default()
                    .sanitized(),
                serde_json::from_value::<PullRequestPolicyOverrides>(policy_val)
                    .unwrap_or_default()
                    .sanitized(),
            ),
            None => (
                GitIdentitySettings::default(),
                PullRequestPolicyOverrides::default(),
            ),
        };
        let org = if owner_id.starts_with("organization:") {
            Self::load_scope_row(conn, owner_id)
                .await?
                .map(|(_, policy_val)| {
                    serde_json::from_value::<PullRequestPolicySettings>(policy_val)
                        .unwrap_or_default()
                        .sanitized()
                })
        } else {
            None
        };
        let policy = overrides.resolve(org.as_ref());
        Ok(EffectiveGitPrSettings { git, policy })
    }

    pub async fn get_git_pr_settings(
        &self,
        access: &Access,
    ) -> Result<GitPrSettingsBundle, ApiError> {
        let in_org = access.owner_id.starts_with("organization:");
        let mut conn = self.pool.acquire().await?;
        let personal =
            Self::load_scope_row(&mut conn, &user_scope(&access.actor.account_id)).await?;
        let (personal_git, personal_overrides) = match personal {
            Some((git_val, policy_val)) => (
                serde_json::from_value::<GitIdentitySettings>(git_val)
                    .unwrap_or_default()
                    .sanitized(),
                serde_json::from_value::<PullRequestPolicyOverrides>(policy_val)
                    .unwrap_or_default()
                    .sanitized(),
            ),
            None => (
                GitIdentitySettings::default(),
                PullRequestPolicyOverrides::default(),
            ),
        };
        let org_defaults = if in_org {
            Some(
                Self::load_scope_row(&mut conn, &access.owner_id)
                    .await?
                    .map(|(_, policy_val)| {
                        serde_json::from_value::<PullRequestPolicySettings>(policy_val)
                            .unwrap_or_default()
                            .sanitized()
                    })
                    .unwrap_or_default(),
            )
        } else {
            None
        };
        drop(conn);
        let effective = EffectiveGitPrSettings {
            git: personal_git.clone(),
            policy: personal_overrides.resolve(org_defaults.as_ref()),
        };
        let bot_identity = self.bot_identity().await.ok();
        Ok(GitPrSettingsBundle {
            personal_git,
            personal_overrides,
            org_defaults,
            effective,
            can_edit_org: in_org && can_manage(access),
            in_org,
            bot_identity,
        })
    }

    pub async fn save_personal_git_pr_settings(
        &self,
        access: &Access,
        git: GitIdentitySettings,
        overrides: PullRequestPolicyOverrides,
    ) -> Result<GitPrSettingsBundle, ApiError> {
        if !self.pr_settings_schema().await? {
            return Err(ApiError::unavailable("github_pr_settings_unavailable"));
        }
        let git = git.sanitized();
        let overrides = overrides.sanitized();
        let scope = user_scope(&access.actor.account_id);
        let mut tx = self.pool.begin().await?;
        let linked = Self::linked_defaults(&mut tx, "actor_id", &access.actor.account_id).await?;
        sqlx::query(
            "INSERT INTO zuse_rust_github_pr_settings(scope_id,git_identity,pr_policy,updated_by,updated_at)
             VALUES($1,$2,$3,$4,$5)
             ON CONFLICT(scope_id) DO UPDATE SET
               git_identity=EXCLUDED.git_identity,
               pr_policy=EXCLUDED.pr_policy,
               updated_by=EXCLUDED.updated_by,
               updated_at=EXCLUDED.updated_at",
        )
        .bind(&scope)
        .bind(serde_json::to_value(&git).map_err(|_| unavailable())?)
        .bind(serde_json::to_value(&overrides).map_err(|_| unavailable())?)
        .bind(&access.actor.account_id)
        .bind(now())
        .execute(&mut *tx)
        .await?;
        Self::follow_defaults(&mut tx, linked).await?;
        tx.commit().await?;
        self.get_git_pr_settings(access).await
    }

    pub async fn save_org_git_pr_settings(
        &self,
        access: &Access,
        policy: PullRequestPolicySettings,
    ) -> Result<GitPrSettingsBundle, ApiError> {
        if !access.owner_id.starts_with("organization:") {
            return Err(ApiError::bad_request("workspace_scope_required"));
        }
        if !can_manage(access) {
            return Err(ApiError::forbidden("workspace_administration_required"));
        }
        if !self.pr_settings_schema().await? {
            return Err(ApiError::unavailable("github_pr_settings_unavailable"));
        }
        let policy = policy.sanitized();
        let mut tx = self.pool.begin().await?;
        let linked = Self::linked_defaults(&mut tx, "account_id", &access.owner_id).await?;
        sqlx::query(
            "INSERT INTO zuse_rust_github_pr_settings(scope_id,git_identity,pr_policy,updated_by,updated_at)
             VALUES($1,'{}'::jsonb,$2,$3,$4)
             ON CONFLICT(scope_id) DO UPDATE SET
               pr_policy=EXCLUDED.pr_policy,
               updated_by=EXCLUDED.updated_by,
               updated_at=EXCLUDED.updated_at",
        )
        .bind(&access.owner_id)
        .bind(serde_json::to_value(&policy).map_err(|_| unavailable())?)
        .bind(&access.actor.account_id)
        .bind(now())
        .execute(&mut *tx)
        .await?;
        Self::follow_defaults(&mut tx, linked).await?;
        tx.commit().await?;
        self.get_git_pr_settings(access).await
    }

    /// The event policy each member's open linked pull requests start from,
    /// read before their settings change. `column` is `actor_id` or
    /// `account_id`.
    async fn linked_defaults(
        conn: &mut sqlx::PgConnection,
        column: &'static str,
        value: &str,
    ) -> Result<Vec<(String, String, EventPolicy)>, ApiError> {
        if !crate::db::schema::present_in(
            &mut *conn,
            "SELECT to_regclass('zuse_rust_pull_request_owners') IS NOT NULL",
        )
        .await?
        {
            return Ok(Vec::new());
        }
        let members: Vec<(String, String)> = sqlx::query_as(&format!(
            "SELECT DISTINCT account_id,actor_id FROM zuse_rust_pull_request_owners WHERE {column}=$1 AND state='open'"
        ))
        .bind(value)
        .fetch_all(&mut *conn)
        .await?;
        let mut defaults = Vec::with_capacity(members.len());
        for (account, actor) in members {
            let settings = Self::effective_pr_settings_on(&mut *conn, &account, &actor).await?;
            defaults.push((account, actor, settings.policy.to_event_policy()));
        }
        Ok(defaults)
    }

    /// Move open linked pull requests still on their old defaults to the new
    /// ones. One with its own choices keeps them.
    async fn follow_defaults(
        conn: &mut sqlx::PgConnection,
        linked: Vec<(String, String, EventPolicy)>,
    ) -> Result<(), ApiError> {
        for (account, actor, before) in linked {
            let after = Self::effective_pr_settings_on(&mut *conn, &account, &actor)
                .await?
                .policy
                .to_event_policy();
            if after == before {
                continue;
            }
            sqlx::query("UPDATE zuse_rust_pull_request_owners SET policy=$4,updated_at=$5 WHERE account_id=$1 AND actor_id=$2 AND state='open' AND (policy=$3 OR policy='{}'::jsonb)")
                .bind(&account)
                .bind(&actor)
                .bind(serde_json::to_value(&before).map_err(|_| unavailable())?)
                .bind(serde_json::to_value(&after).map_err(|_| unavailable())?)
                .bind(now())
                .execute(&mut *conn)
                .await?;
        }
        Ok(())
    }

    /// Update `seenAt` for a listed review bot when we observe feedback from it.
    pub(crate) async fn touch_review_bot_seen(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        owner_id: &str,
        actor_id: &str,
        bot_login: &str,
    ) -> Result<(), ApiError> {
        if !crate::db::schema::present_in(&mut **tx, SETTINGS_SCHEMA).await? {
            return Ok(());
        }
        let seen_at = now();
        let scopes: Vec<String> = if owner_id.starts_with("organization:") {
            vec![owner_id.to_owned(), user_scope(actor_id)]
        } else {
            vec![user_scope(actor_id)]
        };
        for scope in scopes {
            let Some(policy_val) = sqlx::query_scalar::<_, Value>(
                "SELECT pr_policy FROM zuse_rust_github_pr_settings WHERE scope_id=$1 FOR UPDATE",
            )
            .bind(&scope)
            .fetch_optional(&mut **tx)
            .await?
            else {
                continue;
            };
            let mut changed = false;
            let mut next = policy_val.clone();
            if let Some(bots) = next.get_mut("reviewBots").and_then(Value::as_array_mut) {
                for entry in bots {
                    if entry
                        .get("login")
                        .and_then(Value::as_str)
                        .is_some_and(|l| bot_login_matches(l, bot_login))
                    {
                        entry["seenAt"] = json!(seen_at);
                        changed = true;
                    }
                }
            }
            if changed {
                sqlx::query(
                    "UPDATE zuse_rust_github_pr_settings SET pr_policy=$2 WHERE scope_id=$1",
                )
                .bind(&scope)
                .bind(next)
                .execute(&mut **tx)
                .await?;
            }
        }
        Ok(())
    }

    /// The part of `wanted` this installation has approved.
    async fn approved_permissions(
        &self,
        installation: i64,
        wanted: &Value,
    ) -> Result<Value, ApiError> {
        let (status, value) = self
            .response(
                self.http
                    .get(self.api(&format!("/app/installations/{installation}")))
                    .bearer_auth(self.app_token()?),
            )
            .await?;
        if status != 200 {
            return Err(unavailable());
        }
        let approved = &value["permissions"];
        Ok(wanted
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, level)| {
                approved[name.as_str()] == **level || approved[name.as_str()] == "write"
            })
            .map(|(name, level)| (name.clone(), level.clone()))
            .collect::<serde_json::Map<_, _>>()
            .into())
    }

    /// Mint a short-lived repository-scoped GitHub App installation token for
    /// a cloud computer after verifying the initiating member's own access to
    /// `repository`.
    pub async fn scoped_app_git(
        &self,
        owner: &str,
        actor: &str,
        repository: &str,
    ) -> Result<ScopedAppGitCredential, ApiError> {
        // Authorization always starts from the initiating user's own access to
        // the repository; the App never escalates privileges beyond the user.
        let grant = self.scoped_git(owner, actor, repository).await?;
        let permissions = json!({
            "contents": "write",
            "pull_requests": "write",
            "issues": "write",
            "checks": "read",
            "statuses": "read"
        });
        let token = match self
            .scoped_installation_token(grant.installation_id, repository, permissions.clone())
            .await
        {
            Ok(token) => token,
            // GitHub refuses the whole token when the installation has not
            // approved one of these. Ask again for those it has.
            Err(error) => {
                let granted = self
                    .approved_permissions(grant.installation_id, &permissions)
                    .await?;
                if granted == permissions
                    || ["contents", "pull_requests"]
                        .iter()
                        .any(|needed| granted[needed] != "write")
                {
                    return Err(error);
                }
                tracing::warn!(
                    repository,
                    %granted,
                    "GitHub App installation has not approved every permission; its token has fewer"
                );
                self.scoped_installation_token(grant.installation_id, repository, granted)
                    .await?
            }
        };
        let bot = match self.bot_identity().await {
            Ok(bot) => bot,
            Err(_) => {
                let login = self.bot_login();
                BotIdentity {
                    name: "Zuse".into(),
                    email: format!("{login}@users.noreply.github.com"),
                    login,
                    user_id: 0,
                }
            }
        };
        let at = now();
        let authority_expires_at = at + 15 * 60 * 1000;
        let provider_expires_at = at + 60 * 60 * 1000;
        Ok(ScopedAppGitCredential {
            github_user_id: grant.github_user_id,
            installation_id: grant.installation_id,
            token,
            authority_expires_at,
            provider_expires_at,
            bot,
        })
    }
}
