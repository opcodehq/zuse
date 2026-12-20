//! Fresh cloud threads inherit their source project and execution policy.
//! Creation still owns billing, authorization, image readiness and idempotency.
use super::*;
use crate::access::Access;
use zuse_protocol::{ChatConfig, SandboxLevel, cloud::CloudWorkspaceCreateRequest};

pub(super) struct SourceFence<'a> {
    pub snapshot: &'a Value,
    pub session: &'a str,
    pub config: &'a ChatConfig,
    pub credential: &'a str,
    pub policy: &'a task_commands::Policy,
    pub sharing_policy: Option<crate::access::ChatRevision>,
    /// The Intern the new computer runs a thread for. Stamped into the
    /// computer's row when it is created, so it is never listed as a chat.
    pub intern_thread: Option<&'a zuse_protocol::cloud_orchestration::InternThread>,
}

fn inherited_request(
    row: &Value,
    policy: &task_commands::Policy,
    source: &ChatConfig,
    request_id: &str,
    prompt: &str,
    branch: Option<String>,
) -> Result<CloudWorkspaceCreateRequest, ApiError> {
    if source.plan {
        return Err(ApiError::forbidden("cloud_orchestration_plan_mode"));
    }
    if request_id.is_empty()
        || request_id.len() > 200
        || prompt.trim().is_empty()
        || prompt.len() > 128 * 1024
    {
        return Err(ApiError::bad_request("cloud_orchestration_create_invalid"));
    }
    if config_permissions_unsupported(&row["request_config"]) {
        return Err(ApiError::conflict("runtime_permission_import_required"));
    }
    // A child cannot select another project, connection, resource size or access
    // mode. A subsequent explicit run can select another installed agent through
    // canonical command admission.
    let same_harness = policy.catalog.id == source.harness
        && (source.harness != zuse_protocol::HarnessId::Zuse
            || source
                .model
                .as_deref()
                .and_then(zuse_protocol::cloud_catalog::native_provider)
                == Some(policy.agent.as_str()));
    let config = &row["request_config"];
    let idempotency = format!(
        "agent-thread:{}",
        super::hash(&format!(
            "{}\n{}",
            required(row, "workspace_id")?,
            request_id
        ))
    );
    Ok(CloudWorkspaceCreateRequest {
        agent_connection_id: policy.connection_id.clone(),
        environment_revision: config["environmentRevision"].as_i64(),
        attachments: vec![],
        pending_attachments: vec![],
        project_id: required(row, "project_id")?.into(),
        provider_id: required(row, "provider")?.into(),
        base_ref: required(row, "base_ref")?.into(),
        agent: policy.agent.clone(),
        model: if same_harness {
            source
                .model
                .clone()
                .unwrap_or_else(|| policy.initial_model.clone())
        } else {
            policy.initial_model.clone()
        },
        reasoning: if same_harness {
            source.reasoning
        } else {
            policy.reasoning
        },
        model_options: if same_harness {
            source.model_options.clone().into_iter().collect()
        } else {
            policy.model_options.clone().into_iter().collect()
        },
        idempotency_key: idempotency.clone(),
        branch: Some(
            branch.unwrap_or_else(|| format!("zuse/agent-{}", &super::hash(&idempotency)[..12])),
        ),
        size_id: Some(
            config["computerSizeId"]
                .as_str()
                .unwrap_or("default")
                .into(),
        ),
        runtime_mode: Some(match source.sandbox {
            SandboxLevel::DangerFullAccess => zuse_protocol::cloud::CloudRuntimeMode::FullAccess,
            SandboxLevel::Auto => zuse_protocol::cloud::CloudRuntimeMode::Auto,
            _ => zuse_protocol::cloud::CloudRuntimeMode::ApprovalRequired,
        }),
        permissions: None,
        secret_bindings: Some(
            serde_json::from_value(
                config
                    .get("workloadSecretBindings")
                    .cloned()
                    .unwrap_or_else(|| json!([])),
            )
            .map_err(|_| ApiError::conflict("cloud_orchestration_source_policy_invalid"))?,
        ),
        local_device_id: None,
        first_message: Some(prompt.into()),
        initial_message_delivery: Some(zuse_protocol::cloud_task_commands::MODE.into()),
        fork_source: None,
        purpose: None,
        intern: None,
    })
}

fn config_permissions_unsupported(config: &Value) -> bool {
    config.get("permissions").is_some_and(|value| {
        !value.is_null() && value.as_array().is_none_or(|rules| !rules.is_empty())
    })
}

impl RuntimeControl {
    pub(super) async fn orchestration_creation_fence_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        fence: SourceFence<'_>,
    ) -> Result<(), ApiError> {
        let id = required(fence.snapshot, "workspace_id")?;
        let (source, _, _) = locked_workspace_with(tx, id, WorkspaceLock::Command).await?;
        mailbox::runtime_auth(
            &source,
            fence.credential,
            chrono::Utc::now().timestamp_millis(),
        )?;
        self.authorize_task_command_row(&source, access, true)?;
        if matches!(access.scope, crate::access::Scope::Organization { .. })
            && super::cloud_orchestration::orchestration_sender(&mut **tx, id, fence.session)
                .await?
                != access.actor.account_id
        {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        if !crate::access::WorkspaceChat::from_row(&fence.snapshot)?.same_revision(&source)?
            || source["request_config"]["rustActorId"]
                != fence.snapshot["request_config"]["rustActorId"]
            || fence
                .sharing_policy
                .as_ref()
                .is_some_and(|policy| !policy.matches(&source))
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        for key in ["project_id", "provider", "base_ref"] {
            if source[key] != fence.snapshot[key] {
                return Err(ApiError::conflict("cloud_orchestration_source_changed"));
            }
        }
        for key in [
            "computerSizeId",
            "environmentRevision",
            "workloadSecretBindings",
            "permissions",
        ] {
            if source["request_config"][key] != fence.snapshot["request_config"][key] {
                return Err(ApiError::conflict("cloud_orchestration_source_changed"));
            }
        }
        let registered: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND thread_id=$3 AND state='active')")
            .bind(id).bind(fence.session).bind(required(&source,"chat_id")?).fetch_one(&mut **tx).await?;
        let saved: Option<ChatConfig> = self
            .task_session_saved_config_tx(tx, &source, fence.session)
            .await?
            .map(|saved| serde_json::from_value(saved.config))
            .transpose()
            .map_err(|_| ApiError::forbidden("cloud_orchestration_source_config_missing"))?;
        if !registered || saved.as_ref() != Some(fence.config) || fence.config.plan {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        let (policy, _) = self.task_policy_tx(tx, &source).await?;
        if serde_json::to_value(policy).ok() != serde_json::to_value(fence.policy).ok() {
            return Err(ApiError::conflict("cloud_orchestration_source_changed"));
        }
        Ok(())
    }

    pub(crate) async fn orchestration_create_thread(
        &self,
        access: &Access,
        row: &Value,
        source: &ChatConfig,
        session: &str,
        credential: &str,
        request_id: &str,
        prompt: &str,
        branch: Option<String>,
        intern_thread: Option<&zuse_protocol::cloud_orchestration::InternThread>,
        now: i64,
    ) -> Result<(Value, bool), ApiError> {
        self.require_workspace_plan(&access.owner_id, now).await?;
        let fresh_access = self
            .scope_access(
                required(row, "workspace_id")?,
                Some(&access.actor.account_id),
                true,
            )
            .await?;
        let access = fresh_access.as_ref().map_or(access, |(access, _)| access);
        let mut tx = self.pool.begin().await?;
        let (policy, _) = self.task_policy_tx(&mut tx, row).await?;
        tx.commit().await?;
        if prompt.trim().is_empty() || prompt.len() > 128 * 1024 {
            return Err(ApiError::bad_request("cloud_orchestration_create_invalid"));
        }
        let attributed_prompt = format!(
            "[Delegated by cloud workspace {} session {}]\n{}",
            required(row, "workspace_id")?,
            session,
            prompt
        );
        let mut body =
            inherited_request(row, &policy, source, request_id, &attributed_prompt, branch)?;
        // An Intern's thread runs on its Intern's access ("Approve for me"),
        // also when the Intern's computer was created asking for everything.
        if intern_thread.is_some() {
            body.runtime_mode = Some(zuse_protocol::cloud::CloudRuntimeMode::Auto);
        }
        let fence = SourceFence {
            snapshot: row,
            session,
            config: source,
            credential,
            policy: &policy,
            sharing_policy: fresh_access.as_ref().map(|(_, policy)| policy.clone()),
            intern_thread,
        };
        self.create_workspace_for_orchestration(access, body, now, fence)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixtures() -> (Value, task_commands::Policy, ChatConfig) {
        let row = json!({"workspace_id":"source","project_id":"repository","provider":"boxd","base_ref":"main","request_config":{"computerSizeId":"small","environmentRevision":7,"workloadSecretBindings":["approved_secret"]}});
        let policy = serde_json::from_value(json!({"agent":"codex","connectionId":"account_connection","connectionOwnerId":"owner","runtimeMode":"full-access","initialModel":"model","reasoning":null,"modelOptions":{},"catalog":{"id":"codex","name":"Agent","defaultModel":"model","models":[{"id":"model","label":"Model","reasoningLevels":[]}]}})).unwrap();
        let source = serde_json::from_value(
            json!({"harness":"codex","model":"model","sandbox":"workspace-write","plan":false}),
        )
        .unwrap();
        (row, policy, source)
    }
    #[test]
    fn child_inherits_restricted_source_instead_of_workspace_full_access() {
        let (row, policy, source) = fixtures();
        let request = inherited_request(
            &row,
            &policy,
            &source,
            "stable-request",
            "Inspect code",
            None,
        )
        .unwrap();
        assert!(matches!(
            request.runtime_mode,
            Some(zuse_protocol::cloud::CloudRuntimeMode::ApprovalRequired)
        ));
        assert_eq!(request.project_id, "repository");
        assert_eq!(
            request.agent_connection_id.as_deref(),
            Some("account_connection")
        );
        assert_eq!(request.environment_revision, Some(7));
        assert_eq!(request.size_id.as_deref(), Some("small"));
        assert_eq!(
            request.secret_bindings,
            Some(vec!["approved_secret".into()])
        );
        assert!(
            request
                .branch
                .as_deref()
                .unwrap()
                .starts_with("zuse/agent-")
        );
        assert!(request.fork_source.is_none());
        assert!(request.purpose.is_none());
        let retry = inherited_request(
            &row,
            &policy,
            &source,
            "stable-request",
            "Inspect code",
            None,
        )
        .unwrap();
        assert_eq!(request.idempotency_key, retry.idempotency_key);
        let other = inherited_request(
            &row,
            &policy,
            &source,
            "another-request",
            "Inspect code",
            None,
        )
        .unwrap();
        assert_ne!(request.idempotency_key, other.idempotency_key);
        let mut other_row = row.clone();
        other_row["workspace_id"] = json!("another-workspace");
        assert_ne!(
            request.idempotency_key,
            inherited_request(
                &other_row,
                &policy,
                &source,
                "stable-request",
                "Inspect code",
                None
            )
            .unwrap()
            .idempotency_key
        );
    }
    #[test]
    fn planning_cannot_spawn_an_executing_child_and_bad_prompts_fail_before_creation() {
        let (row, policy, mut source) = fixtures();
        source.plan = true;
        assert!(inherited_request(&row, &policy, &source, "request", "Inspect", None).is_err());
        source.plan = false;
        for (request, prompt) in [("", "Inspect"), ("request", "  ")] {
            assert!(inherited_request(&row, &policy, &source, request, prompt, None).is_err());
        }
    }
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn creation_fence_rechecks_saved_source_and_credential_before_admission() {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("creation_fence_{}", uuid::Uuid::new_v4().simple());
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
        sqlx::raw_sql("CREATE TABLE api_cloud_workspaces(workspace_id text PRIMARY KEY,account_id text,chat_id text,state text,desired_state text,runtime_credential_hash text,request_config jsonb);CREATE TABLE zuse_rust_control_owners(resource_kind text,resource_id text,backend text,generation bigint);CREATE TABLE zuse_rust_task_command_sessions(workspace_id text,session_id text,thread_id text,state text,metadata_ciphertext text);CREATE TABLE zuse_rust_task_command_policies(workspace_id text,owner_id text,policy_revision bigint,ciphertext text)").execute(&pool).await.unwrap();
        let master = MasterKey::parse(&B64.encode([81; 32])).unwrap();
        let signing = ed25519_dalek::SigningKey::from_bytes(&[82; 32]);
        let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([82;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
        let control = RuntimeControl::from_pool(
            pool.clone(),
            master,
            TicketSigner::from_jwk(&jwk.to_string(), "https://fixture.invalid").unwrap(),
        );
        let (_, policy, source_config) = fixtures();
        let config = json!({"agent":"codex","agentConnectionId":policy.connection_id,"agentConnectionOwnerId":policy.connection_owner_id,"commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,"rustCommandAdmissionVersion":zuse_protocol::cloud_task_commands::VERSION,"rustCommandMailboxEnabled":true,"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"runtimeCredentialExpiresAtMs":chrono::Utc::now().timestamp_millis()+60000,"runtimeGeneration":1,"gatewayEpoch":1,"runtimeBootstrapReceipt":{"workspaceId":"source","generation":1,"gatewayEpoch":1}});
        sqlx::query("INSERT INTO api_cloud_workspaces VALUES('source','owner','thread','ready','ready',$1,$2)").bind(hash("credential")).bind(config).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace','source','rust',1)")
            .execute(&pool)
            .await
            .unwrap();
        let metadata = control
            .master
            .seal_api(
                "task-command-v2:owner:source:origin:session:metadata",
                &json!({"config":source_config}).to_string(),
            )
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_sessions VALUES('source','origin','thread','active',$1)").bind(metadata).execute(&pool).await.unwrap();
        let ciphertext = control
            .master
            .seal_api(
                "task-command-v2:owner:source::policy:1",
                &serde_json::to_string(&policy).unwrap(),
            )
            .unwrap();
        sqlx::query("INSERT INTO zuse_rust_task_command_policies VALUES('source','owner',1,$1)")
            .bind(ciphertext)
            .execute(&pool)
            .await
            .unwrap();
        let snapshot: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='source'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let access = Access {
            actor: crate::auth::Principal {
                account_id: "owner".into(),
            },
            scope: crate::access::Scope::Personal,
            owner_id: "owner".into(),
            membership: None,
        };
        let fence = |credential: &'static str| SourceFence {
            snapshot: &snapshot,
            session: "origin",
            config: &source_config,
            credential,
            policy: &policy,
            sharing_policy: None,
            intern_thread: None,
        };
        let mut tx = pool.begin().await.unwrap();
        control
            .orchestration_creation_fence_tx(&mut tx, &access, fence("credential"))
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        let mut planned = source_config.clone();
        planned.plan = true;
        let metadata = control
            .master
            .seal_api(
                "task-command-v2:owner:source:origin:session:metadata",
                &json!({"config":planned}).to_string(),
            )
            .unwrap();
        sqlx::query("UPDATE zuse_rust_task_command_sessions SET metadata_ciphertext=$1")
            .bind(metadata)
            .execute(&pool)
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let error = control
            .orchestration_creation_fence_tx(&mut tx, &access, fence("credential"))
            .await
            .unwrap_err();
        assert_eq!(error.code, "cloud_orchestration_source_changed");
        tx.rollback().await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        assert!(
            control
                .orchestration_creation_fence_tx(&mut tx, &access, fence("revoked"))
                .await
                .is_err()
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
