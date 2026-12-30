//! Runtime credentials delegate only the authenticated source actor's workspace access.
use super::*;
use crate::access::{Access, Scope};
use zuse_protocol::{
    ChatConfig,
    cloud_orchestration::{Action, Request},
};

fn target_owner(source: &Value, target: &Value) -> Result<(), ApiError> {
    target_owner_for(source, target, None, false)
}
fn target_owner_for(
    source: &Value,
    target: &Value,
    action: Option<&Action>,
    returns: bool,
) -> Result<(), ApiError> {
    if source["account_id"].as_str().is_none() || source["account_id"] != target["account_id"] {
        return Err(ApiError::not_found("cloud_workspace_not_found"));
    }
    let deleting = matches!(target["state"].as_str(), Some("deleting" | "deleted"))
        || target["desired_state"] == "deleted"
        || target["request_config"]["cloudMailboxLifecyclePending"]["action"] == "delete"
        || target["request_config"]["cloudMailboxLifecycleDelivered"]["action"] == "delete";
    let allow_archived = returns
        || matches!(
            action,
            Some(Action::ArchiveThread { .. } | Action::Transcript { .. })
        );
    if !task_commands::command_mode(target)
        || deleting
        || (!allow_archived && (blocked(target) || target["desired_state"] == "archived"))
    {
        return Err(ApiError::conflict("cloud_workspace_unavailable"));
    }
    Ok(())
}
fn sandbox_rank(sandbox: zuse_protocol::SandboxLevel) -> u8 {
    match sandbox {
        zuse_protocol::SandboxLevel::WorkspaceWrite => 0,
        zuse_protocol::SandboxLevel::Auto => 1,
        zuse_protocol::SandboxLevel::DangerFullAccess => 2,
    }
}
fn mutation_allowed(source: &ChatConfig, target: &ChatConfig) -> Result<(), ApiError> {
    if source.plan || sandbox_rank(target.sandbox) > sandbox_rank(source.sandbox) {
        return Err(ApiError::forbidden("cloud_orchestration_access_escalation"));
    }
    Ok(())
}

/// The runtime credential identifies the computer. A team operation also
/// needs the member from the current execution receipt.
pub(crate) async fn orchestration_sender(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
) -> Result<String, ApiError> {
    let sender = super::chat_sender(conn, workspace, session).await?;
    sender.ok_or_else(|| {
        tracing::warn!(
            workspace,
            session,
            code = "cloud_orchestration_source_actor_unavailable",
            "Orchestration refused: no person this chat's turn acts as"
        );
        ApiError::forbidden("cloud_orchestration_source_actor_unavailable")
    })
}

impl RuntimeControl {
    pub(crate) async fn orchestration_authorize(
        &self,
        id: &str,
        credential: &str,
        chat: &str,
        request: &Request,
        now: i64,
    ) -> Result<(Access, Value, ChatConfig), ApiError> {
        let source: Value =
            crate::db::chat_row::optional(&self.pool, id, None, crate::db::chat_row::Lock::None)
                .await?
                .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        mailbox::runtime_auth(&source, credential, now)?;
        target_owner(&source, &source)?;
        let registered: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND thread_id=$3 AND state='active')")
            .bind(id).bind(chat).bind(required(&source,"chat_id")?).fetch_one(&self.pool).await?;
        if !registered {
            return Err(ApiError::forbidden("cloud_orchestration_source_invalid"));
        }
        let owner = required(&source, "account_id")?;
        let actor = if owner.starts_with("organization:") {
            orchestration_sender(&mut *self.pool.acquire().await?, id, chat).await?
        } else {
            owner.to_owned()
        };
        let source_access = self
            .scope_access(id, Some(&actor), request.is_mutation())
            .await?;
        let access = source_access
            .map(|(access, _)| access)
            .unwrap_or_else(|| Access {
                actor: crate::auth::Principal {
                    account_id: actor.clone(),
                },
                scope: Scope::Personal,
                owner_id: owner.to_owned(),
                membership: None,
            });
        let target: Value = crate::db::chat_row::optional(
            &self.pool,
            &request.workspace_id,
            Some(owner),
            crate::db::chat_row::Lock::None,
        )
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        // The server archived this finished thread to give its computer back:
        // a message from its own Intern brings it back.
        let message = match &request.action {
            Action::Submit { request } if messages::wake::needs_computer(&request.action) => {
                Some(&request.command_id)
            }
            _ => None,
        };
        let returns = message.is_some()
            && target["desired_state"] == "archived"
            && self
                .intern_thread_of(id, &request.workspace_id)
                .await?
                .is_some()
            && self.archived_as_finished(&target).await?;
        target_owner_for(&source, &target, Some(&request.action), returns)?;
        // Organization targets must recheck the originating actor against their own policy.
        let target_access = self
            .scope_access(&request.workspace_id, Some(&actor), request.is_mutation())
            .await?;
        let access = target_access.map(|(access, _)| access).unwrap_or(access);
        access.workspace_permission(owner, &target["request_config"])?;
        // A message without an agent choice may only go to this computer's
        // own Intern thread, which continues on what it was started with.
        let own_thread = match &request.action {
            Action::Submit { request: submit }
                if matches!(
                    &submit.action,
                    zuse_protocol::cloud_task_commands::Action::Queue { input, .. }
                        | zuse_protocol::cloud_task_commands::Action::Edit { input, .. }
                        if input.run_selection.is_none()
                ) =>
            {
                self.intern_thread_of(id, &request.workspace_id)
                    .await?
                    .is_some()
            }
            _ => false,
        };
        let mut tx = self.pool.begin().await?;
        let source_config = self
            .task_session_saved_config_tx(&mut tx, &source, chat)
            .await?
            .ok_or_else(|| ApiError::forbidden("cloud_orchestration_source_config_missing"))?;
        let config: ChatConfig = serde_json::from_value(source_config.config)
            .map_err(|_| ApiError::forbidden("cloud_orchestration_source_config_missing"))?;
        if request.is_mutation() && config.plan {
            return Err(ApiError::forbidden("cloud_orchestration_plan_read_only"));
        }
        if let Action::Submit { request } = &request.action {
            if !matches!(
                &request.action,
                zuse_protocol::cloud_task_commands::Action::CreateSession { .. }
                    | zuse_protocol::cloud_task_commands::Action::Queue { .. }
                    | zuse_protocol::cloud_task_commands::Action::Edit { .. }
                    | zuse_protocol::cloud_task_commands::Action::Submit {
                        payload: zuse_protocol::session_commands::SessionCommandPayload::Run { .. }
                            | zuse_protocol::session_commands::SessionCommandPayload::Steer { .. }
                            | zuse_protocol::session_commands::SessionCommandPayload::Interrupt { .. }
                            | zuse_protocol::session_commands::SessionCommandPayload::RespondInput { .. },
                        ..
                    }
            ) {
                return Err(ApiError::forbidden(
                    "cloud_orchestration_action_not_supported",
                ));
            }
            let payload = serde_json::to_value(&request.action)
                .map_err(|_| ApiError::bad_request("cloud_orchestration_invalid"))?;
            if let zuse_protocol::cloud_task_commands::Action::Queue { input, .. }
            | zuse_protocol::cloud_task_commands::Action::Edit { input, .. } = &request.action
            {
                match &input.run_selection {
                    Some(selection) => {
                        if sandbox_rank(selection.sandbox) > sandbox_rank(config.sandbox) {
                            return Err(ApiError::forbidden(
                                "cloud_orchestration_access_escalation",
                            ));
                        }
                    }
                    // An Intern's own thread continues on the agent it started
                    // with and the access its link fixed when it was created.
                    None if own_thread => {}
                    None => {
                        return Err(ApiError::forbidden(
                            "cloud_orchestration_selection_required",
                        ));
                    }
                }
            } else if let Some(run) = payload.get("payload").filter(|v| v["kind"] == "run") {
                let target_config: ChatConfig = serde_json::from_value(run["request"].clone())
                    .map_err(|_| ApiError::bad_request("cloud_orchestration_config_invalid"))?;
                mutation_allowed(&config, &target_config)?;
            } else if !matches!(
                request.action,
                zuse_protocol::cloud_task_commands::Action::CreateSession { .. }
            ) {
                // Queue controls may start previously saved work; retain its access ceiling too.
                if let Some(saved) = self
                    .task_session_saved_config_tx(&mut tx, &target, &request.session_id)
                    .await?
                {
                    let saved: ChatConfig = serde_json::from_value(saved.config)
                        .map_err(|_| ApiError::bad_request("cloud_orchestration_config_invalid"))?;
                    mutation_allowed(&config, &saved)?;
                } else {
                    return Err(ApiError::forbidden(
                        "cloud_orchestration_target_config_missing",
                    ));
                }
            }
        }
        tx.commit().await?;
        if let Some(command) = message.filter(|_| returns) {
            self.bring_back_finished_thread(&target, command, now)
                .await?;
            self.restore_archived_computer_for_task(&request.workspace_id, &access, command, now)
                .await?;
        }
        Ok((access, source, config))
    }
    pub(crate) async fn orchestration_submit(
        &self,
        target_id: &str,
        access: &Access,
        source_snapshot: &Value,
        chat: &str,
        config: &ChatConfig,
        credential: &str,
        request: zuse_protocol::cloud_task_commands::Request,
        now: i64,
    ) -> Result<Value, ApiError> {
        use zuse_protocol::{
            cloud_task_commands as wire, session_commands::SessionCommandPayload as Payload,
        };
        if !self.task_command_delivery_available().await? {
            return Err(ApiError::unavailable("cloud_task_command_schema_not_ready"));
        }
        let source_id = required(source_snapshot, "workspace_id")?;
        // Only an Intern may wake a computer it messages, and only its own
        // worker thread: a follow-up must reach a thread that went to sleep.
        // Any other agent's message waits for the computer's next wake.
        let origin = if self.intern_thread_of(source_id, target_id).await?.is_some() {
            super::messages::Origin::OwnThread
        } else {
            super::messages::Origin::Thread
        };
        let sends = matches!(
            &request.action,
            wire::Action::Queue { .. }
                | wire::Action::Edit { .. }
                | wire::Action::Submit {
                    payload: Payload::Run { .. } | Payload::Steer { .. },
                    ..
                }
        );
        if sends && source_id == target_id && request.session_id == chat {
            return Err(ApiError::forbidden("cloud_orchestration_self_message"));
        }
        let source_fresh = self
            .scope_access(source_id, Some(&access.actor.account_id), true)
            .await?;
        let target_fresh = self
            .scope_access(target_id, Some(&access.actor.account_id), true)
            .await?;
        let mut tx = self.pool.begin().await?;
        // Every agent admission takes the same order for two-workspace locks.
        let (source, target) = if source_id == target_id {
            let (row, _, _) =
                locked_workspace_with(&mut tx, source_id, WorkspaceLock::Command).await?;
            (row.clone(), row)
        } else if source_id < target_id {
            let (source, _, _) =
                locked_workspace_with(&mut tx, source_id, WorkspaceLock::Command).await?;
            let (target, _, _) =
                locked_workspace_with(&mut tx, target_id, WorkspaceLock::Command).await?;
            (source, target)
        } else {
            let (target, _, _) =
                locked_workspace_with(&mut tx, target_id, WorkspaceLock::Command).await?;
            let (source, _, _) =
                locked_workspace_with(&mut tx, source_id, WorkspaceLock::Command).await?;
            (source, target)
        };
        mailbox::runtime_auth(&source, credential, chrono::Utc::now().timestamp_millis())?;
        if matches!(access.scope, Scope::Organization { .. })
            && orchestration_sender(&mut *tx, source_id, chat).await? != access.actor.account_id
        {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        target_owner(&source, &source)?;
        target_owner(&source, &target)?;
        if !crate::access::WorkspaceChat::from_row(&source_snapshot)?.same_revision(&source)?
            || source["request_config"]["rustActorId"]
                != source_snapshot["request_config"]["rustActorId"]
            || source_fresh
                .as_ref()
                .is_some_and(|(_, policy)| !policy.matches(&source))
            || target_fresh
                .as_ref()
                .is_some_and(|(_, policy)| !policy.matches(&target))
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let registered:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND thread_id=$3 AND state='active')").bind(source_id).bind(chat).bind(required(&source,"chat_id")?).fetch_one(&mut *tx).await?;
        let current = self
            .task_session_saved_config_tx(&mut tx, &source, chat)
            .await?;
        let current: Option<ChatConfig> = current
            .map(|saved| serde_json::from_value(saved.config))
            .transpose()
            .map_err(|_| ApiError::forbidden("cloud_orchestration_source_config_missing"))?;
        if !registered || current.as_ref() != Some(config) {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        if config.plan {
            return Err(ApiError::forbidden("cloud_orchestration_plan_read_only"));
        }
        let affects_execution = sends
            || matches!(
                &request.action,
                wire::Action::Submit {
                    payload: Payload::RespondInput { .. },
                    ..
                }
            );
        if affects_execution {
            if let Some(active) = self
                .active_task_run_selection_tx(&mut tx, &target, &request.session_id)
                .await?
            {
                if sandbox_rank(active.sandbox) > sandbox_rank(config.sandbox) {
                    return Err(ApiError::forbidden("cloud_orchestration_access_escalation"));
                }
            }
        }
        let authorized = target_fresh.as_ref().map_or(access, |(access, _)| access);
        self.authorize_task_command_row(&target, authorized, true)?;
        if !matches!(
            &request.action,
            wire::Action::Submit {
                payload: Payload::Interrupt { .. } | Payload::StopBackgroundTask { .. },
                ..
            } | wire::Action::Delete { .. }
                | wire::Action::Dismiss { .. }
                | wire::Action::CancelEdit { .. }
                | wire::Action::PauseQueue { paused: true }
        ) {
            crate::billing::workspace_plan::require_plan(&mut *tx, &authorized.owner_id, now)
                .await?;
        }

        let result = self
            .task_command_submit_tx(
                &mut tx,
                &target,
                authorized,
                &request,
                origin,
                messages::Named::Judged,
                now,
            )
            .await?;
        tx.commit().await?;
        self.notify_task_drain();
        Ok(result)
    }
    pub(crate) async fn orchestration_discover(
        &self,
        access: &Access,
        after: Option<&str>,
    ) -> Result<Value, ApiError> {
        let cursor_context = format!(
            "cloud-agent-discovery:{}:{}",
            access.owner_id, access.actor.account_id
        );
        let after = after
            .map(|cursor| {
                let plain = self
                    .master
                    .open_api(&cursor_context, cursor)
                    .map_err(|_| ApiError::bad_request("cloud_orchestration_cursor_invalid"))?;
                serde_json::from_slice::<String>(&plain)
                    .map_err(|_| ApiError::bad_request("cloud_orchestration_cursor_invalid"))
            })
            .transpose()?;
        let rows: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE account_id=$1 AND desired_state='ready' AND ($2::text IS NULL OR workspace_id>$2) ORDER BY workspace_id LIMIT 101")
            .bind(&access.owner_id).bind(after).fetch_all(&self.pool).await?;
        let truncated = rows.len() > 100;
        let mut workspaces = Vec::new();
        for row in rows.iter().take(100) {
            if !task_commands::command_mode(row) || blocked(row) {
                continue;
            }
            let id = required(row, "workspace_id")?;
            let permitted = match self
                .scope_access(id, Some(&access.actor.account_id), false)
                .await
            {
                Ok(Some((fresh, policy))) => {
                    policy.matches(&row)
                        && fresh
                            .workspace_permission(&access.owner_id, &row["request_config"])
                            .is_ok()
                }
                Ok(None) => access
                    .workspace_permission(&access.owner_id, &row["request_config"])
                    .is_ok(),
                Err(_) => false,
            };
            if permitted {
                workspaces.push(json!({"workspaceId":id,"threadId":row["chat_id"],"branch":row["branch"],"state":row["state"]}));
            }
        }
        let next = if truncated {
            Some(
                self.master
                    .seal_api(
                        &cursor_context,
                        &serde_json::to_string(&rows[99]["workspace_id"]).map_err(|_| {
                            ApiError::unavailable("cloud_orchestration_cursor_invalid")
                        })?,
                    )
                    .map_err(|_| ApiError::unavailable("cloud_orchestration_cursor_invalid"))?,
            )
        } else {
            None
        };
        Ok(json!({"workspaces":workspaces,"truncated":truncated,"nextCursor":next}))
    }
    /// The latest Stops sent to a chat, newest first: command id and when it
    /// was accepted. An Intern finds its own among them by id. "Send now"
    /// stops a turn only to run a message, so its interrupt is left out.
    pub(crate) async fn chat_stops(
        &self,
        workspace: &str,
        session: &str,
    ) -> Result<Vec<Value>, ApiError> {
        let rows: Vec<(String, i64)> = sqlx::query_as("SELECT command_id,accepted_at FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND envelope->>'sessionId'=$2 AND envelope->>'kind'='zuse.session.interrupt' AND command_id NOT LIKE 'interrupt:%' ORDER BY workspace_sequence DESC LIMIT 16")
            .bind(workspace)
            .bind(session)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(id, at)| json!({"id": id, "at": at}))
            .collect())
    }
    pub(crate) async fn orchestration_context(
        &self,
        id: &str,
        access: &Access,
        source: &Value,
        config: &ChatConfig,
        thread_models: Option<&zuse_protocol::thread_launch::ThreadModels>,
    ) -> Result<Value, ApiError> {
        let mut tx = self.pool.begin().await?;
        let target = self.task_read_workspace_tx(&mut tx, id, access).await?;
        let (policy, _) = self.task_policy_tx(&mut tx, &target).await?;
        tx.commit().await?;
        let mutations_allowed = !config.plan
            && access.workspace_permission(&access.owner_id, &source["request_config"])?
                == crate::access::Permission::Edit
            && access.workspace_permission(&access.owner_id, &target["request_config"])?
                == crate::access::Permission::Edit;
        let mut capabilities = vec![
            "context", "discover", "sessions", "read", "status", "wait", "queue",
        ];
        if mutations_allowed {
            capabilities.extend(["create_session", "send", "interrupt", "respond"]);
            if source["workspace_id"] == id {
                capabilities.push("create_thread");
            }
        }
        Ok(
            json!({"orchestrationVersion":zuse_protocol::cloud_orchestration::VERSION,"capabilities":capabilities,"mutationsAllowed":mutations_allowed,"accessCeiling":config.sandbox,"workspaceId":id,"threadId":target["chat_id"],"accountId":access.owner_id,"actorId":access.actor.account_id,"sourceWorkspaceId":source["workspace_id"],"sourceConfig":config,"config": {"harness":policy.catalog.id,"model":policy.initial_model,"reasoning":policy.reasoning,"modelOptions":policy.model_options,"sandbox":config.sandbox,"plan":config.plan},"agent":policy.agent,"model":policy.initial_model,"reasoning":policy.reasoning,"modelOptions":policy.model_options,"runtimeMode":policy.runtime_mode,"catalog":policy.catalog,"catalogs":policy.catalogs,"threadModels":thread_models}),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn config(sandbox: zuse_protocol::SandboxLevel, plan: bool) -> ChatConfig {
        serde_json::from_value(
            json!({"harness":"codex","model":"fixture","sandbox":sandbox,"plan":plan}),
        )
        .unwrap()
    }
    #[test]
    fn delegation_cannot_raise_access_or_escape_plan() {
        use zuse_protocol::SandboxLevel::*;
        assert!(
            mutation_allowed(
                &config(WorkspaceWrite, false),
                &config(DangerFullAccess, false)
            )
            .is_err()
        );
        assert!(
            mutation_allowed(
                &config(DangerFullAccess, true),
                &config(WorkspaceWrite, false)
            )
            .is_err()
        );
        assert!(mutation_allowed(&config(Auto, false), &config(WorkspaceWrite, false)).is_ok());
    }
    #[test]
    fn target_is_same_owner_and_supports_canonical_commands() {
        let source = json!({"account_id":"a"});
        let target = json!({"account_id":"b"});
        assert!(target_owner(&source, &target).is_err());
        assert!(target_owner(&source, &source).is_err());
    }
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};

    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn source_fences_and_first_session_queue_use_real_encrypted_metadata() {
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("orchestration_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let search = schema.clone();
        let pool = PgPoolOptions::new()
            .max_connections(3)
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
        sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,chat_id text,state text,desired_state text,runtime_credential_hash text,request_config jsonb);CREATE TABLE zuse_rust_task_command_sessions(workspace_id text,session_id text,thread_id text,state text,metadata_ciphertext text)").execute(&pool).await.unwrap();
        let master = MasterKey::parse(&B64.encode([71; 32])).unwrap();
        let signing = ed25519_dalek::SigningKey::from_bytes(&[72; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([72;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
        let control = RuntimeControl::from_pool(
            pool.clone(),
            master,
            TicketSigner::from_jwk(&jwk.to_string(), "https://fixture.invalid").unwrap(),
        );
        let config = json!({"commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,"rustCommandAdmissionVersion":zuse_protocol::cloud_task_commands::VERSION,"rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"runtimeCredentialExpiresAtMs":2000,"runtimeGeneration":1,"gatewayEpoch":1,"runtimeBootstrapReceipt":{"workspaceId":"source","generation":1,"gatewayEpoch":1}});
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('source','owner','thread','ready','ready',$1,$2)").bind(hash("credential")).bind(config.clone()).execute(&pool).await.unwrap();
        let metadata=control.master.seal_api("task-command-v2:owner:source:origin:session:metadata",&json!({"config":{"harness":"codex","model":"fixture","sandbox":"workspace-write","plan":false}}).to_string()).unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_sessions VALUES('source','origin','thread','active',$1),('source','new-session','thread','active',NULL)").bind(metadata).execute(&pool).await.unwrap();
        let queue: Request=serde_json::from_value(json!({"workspaceId":"source","action":{"type":"submit","request":{"commandId":"send-once","sessionId":"new-session","action":{"type":"queue","queueId":"queue-once","messageId":"message-once","input":{"text":"Begin","runSelection":{"harness":"codex","model":"fixture","sandbox":"workspace-write"}}}}}})).unwrap();
        assert!(
            control
                .orchestration_authorize("source", "credential", "origin", &queue, 1000)
                .await
                .is_ok(),
            "new sessions have no saved target config; explicit bounded selection is sufficient"
        );
        assert!(
            control
                .orchestration_authorize("source", "wrong", "origin", &queue, 1000)
                .await
                .is_err()
        );
        assert!(
            control
                .orchestration_authorize("source", "credential", "origin", &queue, 2000)
                .await
                .is_err()
        );
        assert!(
            control
                .orchestration_authorize("source", "credential", "new-session", &queue, 1000)
                .await
                .is_err(),
            "an empty session cannot impersonate an executing agent"
        );
        // CONFIG-1: a launched Intern's coordinator, whose turns its computer
        // started (the introduction, then an answered question), acts on the
        // launch settings without any message having recorded them.
        sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_policies(workspace_id text,owner_id text,policy_revision bigint,ciphertext text)").execute(&pool).await.unwrap();
        let mut launched = config.clone();
        launched["agent"] = json!("codex");
        launched["computerPurpose"] = json!(zuse_protocol::interns::COMPUTER_PURPOSE);
        launched[zuse_protocol::interns::LAUNCH_KEY] = json!({"zapperId": "seo"});
        launched["runtimeBootstrapReceipt"]["workspaceId"] = json!("zapper-computer");
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('zapper-computer','owner','zapper-thread','ready','ready',$1,$2)").bind(hash("credential")).bind(launched).execute(&pool).await.unwrap();
        let policy = control.master.seal_api("task-command-v2:owner:zapper-computer::policy:1", &json!({"agent":"codex","runtimeMode":"auto","initialModel":"fixture","modelOptions":{},"catalog":{"id":"codex","name":"Codex","defaultModel":"fixture","models":[{"id":"fixture","label":"Fixture"}]}}).to_string()).unwrap();
        sqlx::query(
            "INSERT INTO zuse_rust_task_command_policies VALUES('zapper-computer','owner',1,$1)",
        )
        .bind(policy)
        .execute(&pool)
        .await
        .unwrap();
        let coordinator = zuse_protocol::interns::first_coordinator_chat("seo");
        sqlx::query("INSERT INTO zuse_rust_task_command_sessions VALUES('zapper-computer',$1,'zapper-thread','active',NULL),('zapper-computer','registered-only','zapper-thread','active',NULL)").bind(&coordinator).execute(&pool).await.unwrap();
        let (_, _, launch) = control
            .orchestration_authorize("zapper-computer", "credential", &coordinator, &queue, 1000)
            .await
            .expect("the coordinator runs on its launch settings");
        assert_eq!(
            (launch.model.as_deref(), launch.sandbox),
            (Some("fixture"), zuse_protocol::SandboxLevel::Auto)
        );
        assert!(
            control
                .orchestration_authorize(
                    "zapper-computer",
                    "credential",
                    "registered-only",
                    &queue,
                    1000
                )
                .await
                .is_err(),
            "another conversation the computer registered still can't act as an agent"
        );
        sqlx::query("DELETE FROM api_cloud_workspaces WHERE workspace_id='zapper-computer'")
            .execute(&pool)
            .await
            .unwrap();
        let mut elevated = serde_json::to_value(&queue).unwrap();
        elevated["action"]["request"]["action"]["input"]["runSelection"]["sandbox"] =
            json!("danger-full-access");
        assert!(
            control
                .orchestration_authorize(
                    "source",
                    "credential",
                    "origin",
                    &serde_json::from_value(elevated).unwrap(),
                    1000
                )
                .await
                .is_err()
        );
        // A follow-up without an agent choice: refused to an ordinary
        // computer, accepted to this computer's own Intern thread, which
        // continues on the agent and access it was started with.
        sqlx::query("INSERT INTO api_cloud_workspaces SELECT 'worker-computer',account_id,chat_id,state,desired_state,runtime_credential_hash,request_config FROM api_cloud_workspaces WHERE workspace_id='source'").execute(&pool).await.unwrap();
        let mut follow_up = serde_json::to_value(&queue).unwrap();
        follow_up["workspaceId"] = json!("worker-computer");
        follow_up["action"]["request"]["action"]["input"]
            .as_object_mut()
            .unwrap()
            .remove("runSelection");
        let follow_up: Request = serde_json::from_value(follow_up).unwrap();
        let refused = |result: Result<(Access, Value, ChatConfig), ApiError>| match result {
            Err(error) => error.code,
            Ok(_) => "accepted",
        };
        assert_eq!(
            refused(
                control
                    .orchestration_authorize("source", "credential", "origin", &follow_up, 1000)
                    .await
            ),
            "cloud_orchestration_selection_required",
            "no thread table yet"
        );
        sqlx::raw_sql(include_str!("../../migrations/0094_zapper_threads.sql"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql("ALTER TABLE zuse_rust_zapper_threads ADD COLUMN IF NOT EXISTS initial_delivery text NOT NULL DEFAULT ''")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refused(
                control
                    .orchestration_authorize("source", "credential", "origin", &follow_up, 1000)
                    .await
            ),
            "cloud_orchestration_selection_required",
            "an ordinary computer needs an explicit agent choice"
        );
        sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES('worker-computer','source','origin','seo','zapper-worker-1','Audit titles','delegate-1',0)").execute(&pool).await.unwrap();
        assert!(
            control
                .orchestration_authorize("source", "credential", "origin", &follow_up, 1000)
                .await
                .is_ok(),
            "a follow-up to the Intern's own thread needs no selection"
        );
        let link = control
            .intern_thread_of("source", "worker-computer")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (link.coordinator_chat.as_str(), link.worker_chat.as_str()),
            ("origin", "zapper-worker-1")
        );
        // Another computer's thread is not this one's to message.
        assert!(
            control
                .intern_thread_of("worker-computer", "source")
                .await
                .unwrap()
                .is_none()
        );
        sqlx::query("DELETE FROM api_cloud_workspaces WHERE workspace_id='worker-computer'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO api_cloud_workspaces SELECT 'foreign','other-owner',chat_id,state,desired_state,runtime_credential_hash,request_config FROM api_cloud_workspaces WHERE workspace_id='source'").execute(&pool).await.unwrap();
        let mut foreign = queue.clone();
        foreign.workspace_id = "foreign".into();
        assert!(
            control
                .orchestration_authorize("source", "credential", "origin", &foreign, 1000)
                .await
                .is_err()
        );
        let plan_metadata = control.master.seal_api("task-command-v2:owner:source:origin:session:metadata", &json!({"config":{"harness":"codex","model":"fixture","sandbox":"workspace-write","plan":true}}).to_string()).unwrap();
        sqlx::query("UPDATE zuse_rust_task_command_sessions SET metadata_ciphertext=$1 WHERE session_id='origin'").bind(plan_metadata).execute(&pool).await.unwrap();
        assert!(
            control
                .orchestration_authorize("source", "credential", "origin", &queue, 1000)
                .await
                .is_err()
        );
        assert!(
            control
                .orchestration_authorize(
                    "source",
                    "credential",
                    "origin",
                    &Request {
                        workspace_id: "source".into(),
                        action: Action::Context
                    },
                    1000
                )
                .await
                .is_ok(),
            "plan agents retain context access"
        );
        sqlx::query(
            "UPDATE zuse_rust_task_command_sessions SET state='archived' WHERE session_id='origin'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            control
                .orchestration_authorize("source", "credential", "origin", &queue, 1000)
                .await
                .is_err()
        );
        // Discovery must cross scan pages without exposing excluded row identities in its cursor.
        sqlx::query("INSERT INTO api_cloud_workspaces SELECT 'page-' || lpad(n::text,3,'0'),account_id,chat_id,state,desired_state,runtime_credential_hash,request_config FROM api_cloud_workspaces CROSS JOIN generate_series(1,205) n WHERE workspace_id='source'").execute(&pool).await.unwrap();
        let access = Access {
            actor: crate::auth::Principal {
                account_id: "owner".into(),
            },
            owner_id: "owner".into(),
            scope: Scope::Personal,
            membership: None,
        };
        let mut cursor = None;
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let page = control
                .orchestration_discover(&access, cursor.as_deref())
                .await
                .unwrap();
            for row in page["workspaces"].as_array().unwrap() {
                assert_ne!(row["workspaceId"], "foreign");
                assert!(seen.insert(row["workspaceId"].as_str().unwrap().to_owned()));
            }
            let next = page["nextCursor"].as_str().map(str::to_owned);
            if let Some(next) = &next {
                let other = Access {
                    actor: crate::auth::Principal {
                        account_id: "another-actor".into(),
                    },
                    owner_id: "owner".into(),
                    scope: Scope::Personal,
                    membership: None,
                };
                assert!(
                    control
                        .orchestration_discover(&other, Some(next))
                        .await
                        .is_err()
                );
            }
            if next.is_none() {
                break;
            }
            cursor = next;
        }
        assert_eq!(seen.len(), 206);
        assert!(
            control
                .orchestration_discover(&access, Some("invalid-cursor"))
                .await
                .is_err()
        );
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}

#[cfg(test)]
mod archive_retry_tests {
    use super::*;
    #[test]
    fn archive_retries_can_reach_the_canonical_lifecycle_receipt() {
        let source = json!({"account_id":"owner"});
        let mut target = json!({"account_id":"owner","state":"archived","desired_state":"archived","request_config":{"commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,"rustCommandAdmissionVersion":zuse_protocol::cloud_task_commands::VERSION,"rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC}});
        assert!(target_owner(&source, &target).is_err());
        let archive = Action::ArchiveThread {
            request_id: "retry".into(),
        };
        let transcript = Action::Transcript {
            session_id: "worker".into(),
            epoch: None,
            version: None,
            before_sequence: None,
        };
        assert!(target_owner_for(&source, &target, Some(&archive), false).is_ok());
        assert!(target_owner_for(&source, &target, Some(&transcript), false).is_ok());
        assert!(target_owner_for(&source, &target, Some(&Action::Context), false).is_err());
        assert!(
            target_owner_for(
                &json!({"account_id":"other"}),
                &target,
                Some(&transcript),
                true
            )
            .is_err()
        );
        assert!(
            target_owner_for(&source, &target, Some(&Action::Context), true).is_ok(),
            "a finished thread its Intern brings back"
        );
        target["state"] = json!("ready");
        assert!(target_owner_for(&source, &target, Some(&transcript), false).is_ok());
        assert!(target_owner(&source, &target).is_err());
        target["desired_state"] = json!("deleted");
        assert!(target_owner_for(&source, &target, Some(&archive), true).is_err());
        assert!(target_owner_for(&source, &target, Some(&transcript), false).is_err());
    }
}
