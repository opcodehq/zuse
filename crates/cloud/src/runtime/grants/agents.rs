//! Pin a permitted connection on its first agent use; revocation never selects another identity.
//! Only a person's pick moves a chat to another connection ([`RuntimeControl::switch_account_tx`]).
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::runtime) struct ModelBinding {
    pub owner_id: String,
    pub connection_id: String,
}

impl ModelBinding {
    fn new(owner: &str, connection: &str) -> Self {
        Self {
            owner_id: owner.into(),
            connection_id: connection.into(),
        }
    }
}

impl RuntimeControl {
    /// The guest keeps credentials and provider sessions between turns. A
    /// shared editor's turn needs a workspace-backed session throughout.
    pub(in crate::runtime) async fn require_shared_model_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        binding: &ModelBinding,
    ) -> Result<(), ApiError> {
        let chat = crate::access::WorkspaceChat::from_row(row)?;
        if !chat
            .revision()
            .ok()
            .flatten()
            .is_some_and(|policy| policy.has_other_editors())
        {
            return Ok(());
        }
        let authorized: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM cloud_agent_connections
                WHERE owner_id=$1 AND connection_id=$2 AND method='api-key'
                  AND member_id IS NULL
                  AND state='connected' AND credential_ciphertext IS NOT NULL)",
        )
        .bind(chat.owner())
        .bind(&binding.connection_id)
        .fetch_one(&mut **tx)
        .await?;
        if binding.owner_id != chat.owner() || !authorized {
            return Err(ApiError::forbidden(
                "workspace_model_connection_required_for_shared_edit",
            ));
        }
        let config = &row["request_config"];
        if config["agentConnectionOwnerId"]
            .as_str()
            .is_some_and(|owner| owner != chat.owner())
            || config["agentConnectionBindings"]
                .as_object()
                .is_some_and(|bindings| {
                    bindings
                        .values()
                        .any(|binding| binding["ownerId"].as_str() != Some(chat.owner()))
                })
        {
            return Err(ApiError::forbidden(
                "workspace_model_personal_history_requires_new_chat",
            ));
        }
        // A member connection is held under the workspace's owner too: the
        // row, not the pin, says it is one member's own.
        let mut used: Vec<&str> = config["agentConnectionId"].as_str().into_iter().collect();
        if let Some(bindings) = config["agentConnectionBindings"].as_object() {
            used.extend(bindings.values().filter_map(|b| b["connectionId"].as_str()));
        }
        let member_history: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM cloud_agent_connections
                WHERE owner_id=$1 AND connection_id=ANY($2) AND member_id IS NOT NULL)",
        )
        .bind(chat.owner())
        .bind(&used)
        .fetch_one(&mut **tx)
        .await?;
        if member_history {
            return Err(ApiError::forbidden(
                "workspace_model_personal_history_requires_new_chat",
            ));
        }
        Ok(())
    }
}

fn initial_agent(config: &Value) -> Option<&str> {
    config["agent"].as_str().map(|agent| {
        if agent == "claude-code" {
            "claude"
        } else {
            agent
        }
    })
}
/// The connection `agent`'s turns use on this computer now: the pinned or
/// picked one, else the one the computer was launched with.
pub(in crate::runtime) fn in_use(
    config: &Value,
    agent: &str,
    account: &str,
) -> Result<Option<ModelBinding>, ApiError> {
    if initial_agent(config) == Some(agent) {
        return selected(config, agent, account);
    }
    binding(config, agent)
}
/// The connection pinned or picked for `agent` on this computer.
pub(in crate::runtime) fn binding(
    config: &Value,
    agent: &str,
) -> Result<Option<ModelBinding>, ApiError> {
    if config
        .get("agentConnectionBindings")
        .is_some_and(|map| !map.is_object())
    {
        return Err(ApiError::conflict("agent_connection_binding_invalid"));
    }
    if let Some(value) = config
        .get("agentConnectionBindings")
        .and_then(|map| map.get(agent))
    {
        let owner = value["ownerId"].as_str().filter(|s| !s.is_empty());
        let id = value["connectionId"].as_str().filter(|s| !s.is_empty());
        return owner
            .zip(id)
            .map(|(owner, id)| Some(ModelBinding::new(owner, id)))
            .ok_or_else(|| ApiError::conflict("agent_connection_binding_invalid"));
    }
    Ok(None)
}
pub(in crate::runtime) fn selected(
    config: &Value,
    agent: &str,
    account: &str,
) -> Result<Option<ModelBinding>, ApiError> {
    if let Some(value) = binding(config, agent)? {
        return Ok(Some(value));
    }
    Ok(config["agentConnectionId"].as_str().map(|id| {
        ModelBinding::new(
            config["agentConnectionOwnerId"].as_str().unwrap_or(account),
            id,
        )
    }))
}

// Match the native new-draft resolver only when no identity has been bound yet.
// Existing task bindings and the initial connection never pass through this chooser.
// Candidates are (owner, connection, member): the chat starter's own row in
// the workspace wins over a shared one.
fn unbound_connection(
    candidates: Vec<(String, String, Option<String>)>,
    agent: &str,
    account: &str,
    actor: &str,
) -> Option<(String, String)> {
    candidates
        .into_iter()
        .filter(|(owner, id, member)| {
            crate::connections::connection_usable(agent, owner, member.as_deref(), account, actor)
                && !id.is_empty()
                && id.trim() == id
        })
        .min_by(|left, right| {
            (left.2.as_deref() != Some(actor), &left.1)
                .cmp(&(right.2.as_deref() != Some(actor), &right.1))
        })
        .map(|(owner, id, _)| (owner, id))
}

impl RuntimeControl {
    pub(in crate::runtime) async fn bind_task_agent_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        agent: &str,
    ) -> Result<Option<ModelBinding>, ApiError> {
        self.bind_agent_tx(tx, row, agent, true).await
    }

    /// `picked` becomes the connection `agent`'s turns use on this computer
    /// from here on, in the row returned and in the database; the threads its
    /// Intern starts follow it. `None` when nothing changes: it is the one in
    /// use, or it is another agent's. One the chat may not use, or that is
    /// signed out, is refused; no other is taken in its place.
    pub(in crate::runtime) async fn switch_account_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        agent: &str,
        picked: &str,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        let account = required(row, "account_id")?;
        let config = &row["request_config"];
        let used = in_use(config, agent, account)?;
        if used
            .as_ref()
            .is_some_and(|used| used.connection_id == picked)
        {
            return Ok(None);
        }
        let of: Option<String> = sqlx::query_scalar(
            "SELECT agent FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2",
        )
        .bind(account)
        .bind(picked)
        .fetch_optional(&mut **tx)
        .await?;
        if of.is_some_and(|of| of != agent) {
            return Ok(None);
        }
        let actor = config["rustActorId"].as_str().unwrap_or(account);
        let usable = self
            .usable_connections_tx(tx, row, agent, Some(picked))
            .await?;
        let (owner, id) = unbound_connection(usable, agent, account, actor)
            .ok_or_else(|| ApiError::unavailable("agent_connection_reconnect_required"))?;
        // An agent that already ran here would keep its old login, or fail on
        // the new one.
        let capability = zuse_protocol::cloud_task_commands::CHAT_ACCOUNT_CAPABILITY;
        if used.is_some()
            && !crate::runtime::capabilities::RuntimeCapabilities::of(&mut **tx, row)
                .await?
                .has(capability)
        {
            return Err(self.demand_runtime_update(tx, row, capability, now).await);
        }
        let connection = ModelBinding::new(&owner, &id);
        self.require_shared_model_tx(tx, row, &connection).await?;
        self.pin_tx(tx, row, agent, &connection).await?;
        let mut row = row.clone();
        let bindings = &mut row["request_config"]["agentConnectionBindings"];
        if !bindings.is_object() {
            *bindings = json!({});
        }
        bindings[agent] = json!(connection);
        Ok(Some(row))
    }

    async fn pin_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        agent: &str,
        connection: &ModelBinding,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{agentConnectionBindings}',COALESCE(request_config->'agentConnectionBindings','{}'::jsonb)||jsonb_build_object($2::text,$3::jsonb)) WHERE workspace_id=$1")
            .bind(required(row,"workspace_id")?).bind(agent).bind(json!(connection)).execute(&mut **tx).await?;
        Ok(())
    }

    /// The connections a chat may run `agent` on: the chat starter's own in
    /// this workspace, and shared ones. With `only`, that one or none.
    async fn usable_connections_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        agent: &str,
        only: Option<&str>,
    ) -> Result<Vec<(String, String, Option<String>)>, ApiError> {
        let account = required(row, "account_id")?;
        let actor = row["request_config"]["rustActorId"]
            .as_str()
            .unwrap_or(account);
        let shared = crate::access::WorkspaceChat::from_row(row)?
            .revision()?
            .is_some_and(|policy| policy.has_other_editors());
        // Same rule as the model proxy: a workspace that turned off personal
        // API keys never pins one, or the proxy would refuse it later.
        let personal_keys_off = match account.strip_prefix("organization:") {
            Some(org)
                if sqlx::query_scalar::<_, bool>(
                    "SELECT to_regclass('zuse_workspace_model_policy') IS NOT NULL",
                )
                .fetch_one(&mut **tx)
                .await? =>
            {
                sqlx::query_scalar::<_, bool>("SELECT NOT allow_personal_keys FROM zuse_workspace_model_policy WHERE organization_id=$1")
                    .bind(org)
                    .fetch_optional(&mut **tx)
                    .await?
                    .unwrap_or(false)
            }
            _ => false,
        };
        // A member's own API key counts as a personal key for the policy.
        Ok(sqlx::query_as("SELECT owner_id,connection_id,member_id FROM cloud_agent_connections WHERE owner_id=$1 AND (member_id=$2 OR member_id IS NULL) AND agent=$3 AND state='connected' AND credential_ciphertext IS NOT NULL AND (member_id IS NOT NULL OR method='api-key') AND (NOT $4 OR (member_id IS NULL AND method='api-key')) AND NOT ($5 AND member_id IS NOT NULL AND method='api-key') AND ($6::text IS NULL OR connection_id=$6) ORDER BY CASE WHEN member_id=$2 THEN 1 ELSE 2 END,connection_id LIMIT 2")
            .bind(account).bind(actor).bind(agent).bind(shared).bind(personal_keys_off).bind(only).fetch_all(&mut **tx).await?)
    }

    /// The connection a new computer started from `row`'s chat uses for
    /// `agent`: the one the chat's own turns use, else the one they would
    /// use. The agent need not be installed on this computer, and nothing is
    /// pinned to it: only its own turns decide what it is bound to.
    pub(in crate::runtime) async fn thread_agent_connection_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        agent: &str,
    ) -> Result<Option<ModelBinding>, ApiError> {
        self.bind_agent_tx(tx, row, agent, false).await
    }

    /// `here`: the turn runs on this computer, so the agent must be installed
    /// on it and its first use pins the connection.
    async fn bind_agent_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        agent: &str,
        here: bool,
    ) -> Result<Option<ModelBinding>, ApiError> {
        let config = &row["request_config"];
        let initial_id = config["agentConnectionId"].as_str();
        if initial_id.is_none()
            && (config["agent"] != "zuse" || config["rustManagedInferenceVersion"] != 1)
        {
            return Ok(None);
        }
        let account = required(row, "account_id")?;
        let actor = config["rustActorId"].as_str().unwrap_or(account);
        let initial_owner = config["agentConnectionOwnerId"].as_str().unwrap_or(account);
        if initial_owner != account && initial_owner != actor {
            return Err(ApiError::forbidden("agent_connection_owner_mismatch"));
        }
        let known_agent = match initial_agent(config) {
            Some(agent) => Some(agent.to_owned()),
            None => sqlx::query_scalar::<_, String>(
                "SELECT agent FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2",
            )
            .bind(initial_owner)
            .bind(initial_id)
            .fetch_optional(&mut **tx)
            .await?,
        };
        let bound = binding(config, agent)?;
        if let Some(initial_id) = initial_id
            && bound.is_none()
            && known_agent.as_deref() == Some(agent)
        {
            // Creation already checked the launch connection; a member-only
            // login is checked again on every use.
            if zuse_protocol::cloud_computers::AgentId::member_only_id(agent) {
                let member =
                    crate::connections::connection_member(&mut **tx, initial_owner, initial_id)
                        .await?;
                if !crate::connections::connection_usable(
                    agent,
                    initial_owner,
                    member.as_deref(),
                    account,
                    actor,
                ) {
                    return Err(crate::connections::not_usable(agent));
                }
            }
            let connection = ModelBinding::new(initial_owner, initial_id);
            self.require_shared_model_tx(tx, row, &connection).await?;
            return Ok(Some(connection));
        }
        if !matches!(agent, "claude" | "codex" | "grok" | "antigravity") {
            return Err(ApiError::conflict("cloud_task_agent_not_installed"));
        }
        if here {
            let (policy, _) = self.task_policy_tx(tx, row).await?;
            let harness = match agent {
                "claude" => zuse_protocol::HarnessId::ClaudeCode,
                "codex" => zuse_protocol::HarnessId::Codex,
                "antigravity" => zuse_protocol::HarnessId::Antigravity,
                _ => zuse_protocol::HarnessId::Grok,
            };
            policy.catalog_for(&harness)?;
        }
        if let Some(connection) = bound {
            let ModelBinding {
                owner_id: owner,
                connection_id: id,
            } = &connection;
            if owner != account && owner != actor {
                return Err(ApiError::forbidden("agent_connection_owner_mismatch"));
            }
            // A pin names its row; the row says whose it is. Pins written
            // before member connections need no change.
            let found: Option<(Option<String>, bool)> = sqlx::query_as("SELECT member_id,(agent=$3 AND state='connected' AND credential_ciphertext IS NOT NULL) FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2")
                .bind(owner).bind(id).bind(agent).fetch_optional(&mut **tx).await?;
            let Some((member, valid)) = found else {
                return Err(ApiError::unavailable("agent_connection_reconnect_required"));
            };
            if !crate::connections::connection_usable(
                agent,
                owner,
                member.as_deref(),
                account,
                actor,
            ) {
                return Err(crate::connections::not_usable(agent));
            }
            if !valid {
                return Err(ApiError::unavailable("agent_connection_reconnect_required"));
            }
            self.require_shared_model_tx(tx, row, &connection).await?;
            return Ok(Some(connection));
        }
        let candidates = self.usable_connections_tx(tx, row, agent, None).await?;
        let (owner, id) =
            unbound_connection(candidates, agent, account, actor).ok_or_else(|| {
                let shared = crate::access::WorkspaceChat::from_row(row)
                    .and_then(|chat| chat.revision())
                    .is_ok_and(|policy| policy.is_some_and(|policy| policy.has_other_editors()));
                ApiError::conflict(if shared {
                    "workspace_model_connection_required_for_shared_edit"
                } else {
                    "agent_connection_required"
                })
            })?;
        let connection = ModelBinding::new(&owner, &id);
        self.require_shared_model_tx(tx, row, &connection).await?;
        if here {
            self.pin_tx(tx, row, agent, &connection).await?;
        }
        Ok(Some(connection))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{crypto::MasterKey, tickets::TicketSigner};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};

    #[test]
    fn an_organization_chat_never_picks_another_persons_antigravity() {
        let team = "organization:team".to_owned();
        let candidates = vec![
            (team.clone(), "agy-org".to_owned(), None),
            (team.clone(), "agy-b".to_owned(), Some("user-b".to_owned())),
        ];
        assert_eq!(
            unbound_connection(
                candidates.clone(),
                "antigravity",
                "organization:team",
                "user-a"
            ),
            None
        );
        // Other agents may still use the workspace's shared connection.
        assert_eq!(
            unbound_connection(candidates.clone(), "grok", "organization:team", "user-a"),
            Some((team.clone(), "agy-org".to_owned()))
        );
        let mut mine = candidates;
        mine.push((team.clone(), "agy-a".to_owned(), Some("user-a".to_owned())));
        assert_eq!(
            unbound_connection(mine, "antigravity", "organization:team", "user-a"),
            Some((team, "agy-a".to_owned()))
        );
    }

    #[test]
    fn each_chat_binds_its_starters_own_subscription() {
        let team = "organization:team".to_owned();
        // Two members of one workspace each connected their own Claude
        // subscription; the workspace also shares an API key.
        let candidates = vec![
            (
                team.clone(),
                "claude-a".to_owned(),
                Some("user-a".to_owned()),
            ),
            (
                team.clone(),
                "claude-b".to_owned(),
                Some("user-b".to_owned()),
            ),
            (team.clone(), "claude-key".to_owned(), None),
        ];
        for (actor, own) in [("user-a", "claude-a"), ("user-b", "claude-b")] {
            assert_eq!(
                unbound_connection(candidates.clone(), "claude", &team, actor),
                Some((team.clone(), own.to_owned()))
            );
        }
        // A member without their own falls back to the shared key, never to
        // another member's subscription.
        assert_eq!(
            unbound_connection(candidates, "claude", &team, "user-c"),
            Some((team.clone(), "claude-key".to_owned()))
        );
        assert_eq!(
            unbound_connection(
                vec![(
                    team.clone(),
                    "claude-b".to_owned(),
                    Some("user-b".to_owned())
                )],
                "claude",
                &team,
                "user-a"
            ),
            None
        );
    }

    #[test]
    fn malformed_bound_identity_never_falls_back_to_the_launch_connection() {
        let config = json!({"agent":"codex","agentConnectionId":"codex-a","agentConnectionBindings":{"claude":{"connectionId":"claude-a"}}});
        assert!(selected(&config, "claude", "owner").is_err());
        let config = json!({"agentConnectionId":"codex-a","agentConnectionBindings":null});
        assert!(selected(&config, "claude", "owner").is_err());
    }

    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn provider_binding_is_scoped_stable_and_revocation_does_not_switch_accounts() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("agent_binding_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let search = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |c, _| {
                let search = search.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={search}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,request_config jsonb);CREATE TABLE cloud_agent_connections(connection_id text PRIMARY KEY,owner_id text,agent text,state text,credential_ciphertext text,created_at bigint,method text DEFAULT 'api-key',member_id text);CREATE TABLE zuse_rust_task_command_policies(workspace_id text,owner_id text,policy_revision bigint,ciphertext text)").execute(&pool).await.unwrap();
        let encoded = B64.encode([63; 32]);
        let key = ed25519_dalek::SigningKey::from_bytes(&[64; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([64;32]),"x":B64.encode(key.verifying_key().as_bytes())});
        let control = RuntimeControl::from_pool(
            pool.clone(),
            MasterKey::parse(&encoded).unwrap(),
            TicketSigner::from_jwk(&jwk.to_string(), "https://api.fixture.test").unwrap(),
        );
        let config = json!({
            "agent":"codex","rustActorId":"member","agentConnectionId":"codex-a","agentConnectionOwnerId":"member",
            "sharingPolicy":{"creatorSubject":"member","creatorMembershipId":"m-member","audience":"private","permission":"view","revision":1}
        });
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('task','organization:team',$1)")
            .bind(config)
            .execute(&pool)
            .await
            .unwrap();
        // The launch connection is the member's row from their legacy
        // personal space (an old pin); the rest are member connections in
        // the workspace, shared keys, and another member's own rows.
        for (id, owner, member, agent) in [
            ("codex-a", "member", Some("member"), "codex"),
            ("claude-z", "member", Some("member"), "claude"),
            ("claude-a", "organization:team", Some("member"), "claude"),
            ("grok-a", "organization:team", Some("member"), "grok"),
            ("grok-org", "organization:team", None, "grok"),
            (
                "foreign",
                "organization:team",
                Some("administrator"),
                "claude",
            ),
            (
                "claude-0-foreign",
                "organization:team",
                Some("administrator"),
                "claude",
            ),
        ] {
            sqlx::query("INSERT INTO cloud_agent_connections VALUES($1,$2,$3,'connected','synthetic-never-opened',0,'api-key',$4)").bind(id).bind(owner).bind(agent).bind(member).execute(&pool).await.unwrap();
        }
        let catalog = |id: zuse_protocol::HarnessId| json!({"id":id,"name":"Fixture","defaultModel":"fixture","models":[{"id":"fixture","label":"Fixture"}]});
        let policy = json!({"agent":"codex","connectionId":"codex-a","connectionOwnerId":"member","runtimeMode":"auto","initialModel":"fixture","reasoning":null,"modelOptions":{},"catalog":catalog(zuse_protocol::HarnessId::Codex),"catalogs":{"codex":catalog(zuse_protocol::HarnessId::Codex),"claude":catalog(zuse_protocol::HarnessId::ClaudeCode),"grok":catalog(zuse_protocol::HarnessId::Grok)}});
        let cipher = control
            .master
            .seal_api(
                "task-command-v2:organization:team:task::policy:1",
                &policy.to_string(),
            )
            .unwrap();
        sqlx::query(
            "INSERT INTO zuse_rust_task_command_policies VALUES('task','organization:team',1,$1)",
        )
        .bind(cipher)
        .execute(&pool)
        .await
        .unwrap();
        // A second first-use request must observe the first committed binding,
        // even if a newly added connection would now win a fresh selection.
        let mut first = pool.begin().await.unwrap();
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='task' FOR UPDATE",
        )
        .fetch_one(&mut *first)
        .await
        .unwrap();
        assert_eq!(
            control
                .bind_task_agent_tx(&mut first, &row, "claude")
                .await
                .unwrap(),
            Some(ModelBinding::new("organization:team", "claude-a"))
        );
        let second_started = tokio::sync::Notify::new();
        let second = async {
            let mut tx = pool.begin().await.unwrap();
            second_started.notify_one();
            let row: Value = sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='task' FOR UPDATE")
                .fetch_one(&mut *tx).await.unwrap();
            let selected = control
                .bind_task_agent_tx(&mut tx, &row, "claude")
                .await
                .unwrap();
            tx.commit().await.unwrap();
            selected
        };
        let release = async {
            second_started.notified().await;
            sqlx::query("INSERT INTO cloud_agent_connections VALUES('claude-0','organization:team','claude','connected','synthetic-never-opened',1,'api-key','member')")
                .execute(&pool).await.unwrap();
            first.commit().await.unwrap();
        };
        let (second, ()) = tokio::join!(second, release);
        assert_eq!(
            second,
            Some(ModelBinding::new("organization:team", "claude-a"))
        );
        for (agent, expected_owner, expected) in [
            ("codex", "member", "codex-a"),
            ("claude", "organization:team", "claude-a"),
            ("grok", "organization:team", "grok-a"),
            ("codex", "member", "codex-a"),
        ] {
            let mut tx = pool.begin().await.unwrap();
            let row:Value=sqlx::query_scalar("SELECT to_jsonb(w)FROM api_cloud_workspaces w WHERE workspace_id='task' FOR UPDATE").fetch_one(&mut *tx).await.unwrap();
            assert_eq!(
                control
                    .bind_task_agent_tx(&mut tx, &row, agent)
                    .await
                    .unwrap(),
                Some(ModelBinding::new(expected_owner, expected))
            );
            tx.commit().await.unwrap();
        }
        sqlx::query(
            "UPDATE cloud_agent_connections SET state='revoked' WHERE connection_id='claude-a'",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO cloud_agent_connections VALUES('claude-b','organization:team','claude','connected','another-synthetic',1,'api-key','member')").execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w)FROM api_cloud_workspaces w WHERE workspace_id='task' FOR UPDATE",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let failure = control
            .bind_task_agent_tx(&mut tx, &row, "claude")
            .await
            .err()
            .unwrap();
        assert_eq!(failure.code, "agent_connection_reconnect_required");
        assert_eq!(
            control
                .bind_task_agent_tx(&mut tx, &row, "codex")
                .await
                .unwrap(),
            Some(ModelBinding::new("member", "codex-a"))
        );
        assert_eq!(
            row["request_config"]["agentConnectionBindings"]["claude"]["connectionId"],
            "claude-a"
        );
        let mut shared = row.clone();
        shared["request_config"]["sharingPolicy"] = json!({"creatorSubject":"member",
            "creatorMembershipId":"m-member","audience":"organization","permission":"edit","revision":2});
        let rejected = control
            .bind_task_agent_tx(&mut tx, &shared, "codex")
            .await
            .unwrap_err();
        assert_eq!(
            rejected.code,
            "workspace_model_connection_required_for_shared_edit"
        );
        sqlx::query("INSERT INTO cloud_agent_connections VALUES('team-codex','organization:team','codex','connected','synthetic',1,'api-key')")
            .execute(&mut *tx).await.unwrap();
        shared["request_config"]["agentConnectionId"] = json!("team-codex");
        shared["request_config"]["agentConnectionOwnerId"] = json!("organization:team");
        assert_eq!(
            control
                .bind_task_agent_tx(&mut tx, &shared, "codex")
                .await
                .unwrap_err()
                .code,
            "workspace_model_personal_history_requires_new_chat"
        );
        shared["request_config"]["agentConnectionBindings"] = json!({});
        assert_eq!(
            control
                .bind_task_agent_tx(&mut tx, &shared, "codex")
                .await
                .unwrap(),
            Some(ModelBinding::new("organization:team", "team-codex"))
        );
        let mut team_policy = policy;
        team_policy["connectionId"] = json!("team-codex");
        team_policy["connectionOwnerId"] = json!("organization:team");
        let team_cipher = control
            .master
            .seal_api(
                "task-command-v2:organization:team:task::policy:1",
                &team_policy.to_string(),
            )
            .unwrap();
        sqlx::query(
            "UPDATE zuse_rust_task_command_policies SET ciphertext=$1 WHERE workspace_id='task'",
        )
        .bind(team_cipher)
        .execute(&mut *tx)
        .await
        .unwrap();
        assert_eq!(
            control
                .bind_task_agent_tx(&mut tx, &shared, "grok")
                .await
                .unwrap(),
            Some(ModelBinding::new("organization:team", "grok-org"))
        );
        tx.rollback().await.unwrap();
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}

#[cfg(test)]
mod unbound_selection_tests {
    use super::unbound_connection;
    const TEAM: &str = "organization:team";
    fn own(id: &str) -> (String, String, Option<String>) {
        (TEAM.into(), id.into(), Some("member".into()))
    }
    fn shared(id: &str) -> (String, String, Option<String>) {
        (TEAM.into(), id.into(), None)
    }

    #[test]
    fn first_binding_is_stable_across_response_order_and_prefers_the_members_own() {
        let mine = vec![own("claude-z"), own("claude-a")];
        let expected = Some((TEAM.into(), "claude-a".into()));
        assert_eq!(
            unbound_connection(mine.clone(), "claude", TEAM, "member"),
            expected
        );
        assert_eq!(
            unbound_connection(mine.into_iter().rev().collect(), "claude", TEAM, "member"),
            expected
        );
        let both = vec![own("z-own"), shared("a-shared")];
        let expected = Some((TEAM.into(), "z-own".into()));
        assert_eq!(
            unbound_connection(both.clone(), "claude", TEAM, "member"),
            expected
        );
        assert_eq!(
            unbound_connection(both.into_iter().rev().collect(), "claude", TEAM, "member"),
            expected
        );
    }

    #[test]
    fn first_binding_never_selects_another_member_or_malformed_identity() {
        assert_eq!(
            unbound_connection(
                vec![
                    (TEAM.into(), "a".into(), Some("administrator".into())),
                    (
                        "administrator".into(),
                        "b".into(),
                        Some("administrator".into())
                    ),
                    own(" "),
                ],
                "claude",
                TEAM,
                "member"
            ),
            None
        );
        // A legacy personal space: every row is the account's own.
        assert_eq!(
            unbound_connection(
                vec![
                    ("member".into(), "z".into(), Some("member".into())),
                    ("member".into(), "a".into(), Some("member".into()))
                ],
                "claude",
                "member",
                "member"
            ),
            Some(("member".into(), "a".into()))
        );
    }
}
