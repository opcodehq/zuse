//! What a new computer's conversation is created with, and its first message.
//! The preparation is pure and sealed; the admission batch writes it. The
//! first message is accepted after it, in the same transaction.
use super::*;
use zuse_protocol::session_commands::SessionCommandPayload;

/// What a new computer's conversation starts with: its sealed policy and
/// session. Its first message is not here; [`RuntimeControl::accept_launch_tx`]
/// accepts it like any other.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::runtime) struct InitialPrepared {
    policy_ciphertext: String,
    session_ciphertext: String,
}
impl RuntimeControl {
    pub(crate) fn with_task_command_creation(mut self, enabled: bool) -> Self {
        self.command_admission_creation = enabled;
        self
    }
    /// The command admission version a new chat of `owner` may launch with:
    /// what the desktop reads as the launch context's
    /// `commandAdmissionVersion`.
    pub(crate) async fn launch_command_admission_version(
        &self,
        owner: &str,
    ) -> Result<Option<u32>, ApiError> {
        Ok(
            (self.creation_enabled_for(owner) && self.task_command_creation_available().await?)
                .then_some(zuse_protocol::cloud_task_commands::VERSION),
        )
    }
    /// Whether a new chat for `access` on `provider` takes its messages
    /// through the server ([`zuse_protocol::cloud_task_commands::MODE`]): the
    /// launch context allows it and the provider's computers run it, the same
    /// decision the desktop makes before it creates a chat.
    pub(crate) async fn launches_server_admitted(
        &self,
        store: &crate::store::Store,
        access: &Access,
        provider: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        if self
            .launch_command_admission_version(&access.owner_id)
            .await?
            .is_none()
        {
            return Ok(false);
        }
        let capabilities = store
            .computer_capabilities_for_actor(&access.owner_id, &access.actor.account_id, now)
            .await?;
        Ok(capabilities.providers.iter().any(|p| {
            p.id.as_str() == provider
                && p.command_admission_version == Some(zuse_protocol::cloud_task_commands::VERSION)
        }))
    }
    pub(crate) async fn task_command_creation_available(&self) -> Result<bool, ApiError> {
        if !self.command_admission_creation || !self.admission_batch_available().await? {
            return Ok(false);
        }
        self.task_command_delivery_available().await
    }
    /// Schema readiness is independent of allowing new version-two tasks.
    /// Cache the catalog probe: old deployments never parse optional-table SQL.
    pub(in crate::runtime) async fn task_command_delivery_available(
        &self,
    ) -> Result<bool, ApiError> {
        Ok(*self.task_command_schema_ready.get_or_try_init(||async {
            let ready:bool=sqlx::query_scalar("SELECT bool_and(to_regclass(name) IS NOT NULL AND coalesce(has_table_privilege(to_regclass(name),'SELECT'),false) AND coalesce(has_table_privilege(to_regclass(name),'INSERT'),false) AND coalesce(has_table_privilege(to_regclass(name),'UPDATE'),false) AND coalesce(has_table_privilege(to_regclass(name),'DELETE'),false)) AND NOT EXISTS(SELECT 1 FROM (VALUES('zuse_rust_task_command_execution','priority'),('zuse_rust_task_command_execution','wait_for_control_id'),('zuse_rust_task_command_drains','last_error'),('zuse_rust_task_command_queue','edit_lease_hash'),('zuse_rust_task_command_queue','held_reason'),('zuse_rust_task_command_execution','notice_open')) AS required_columns(relation,column_name) WHERE NOT EXISTS(SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass(required_columns.relation) AND attname=required_columns.column_name AND NOT attisdropped)) FROM unnest(ARRAY['zuse_rust_task_command_policies','zuse_rust_task_command_sessions','zuse_rust_task_command_actions','zuse_rust_task_command_execution','zuse_rust_task_command_queue','zuse_rust_task_command_drains','zuse_rust_mailboxes','zuse_rust_mailbox_commands']) AS names(name)").fetch_one(&self.pool).await?;
            Ok::<bool,ApiError>(ready)
        }).await?)
    }
    pub(in crate::runtime) fn prepare_initial_task_command(
        &self,
        row: &Value,
        access: &Access,
        intent: &Value,
        release: &Value,
    ) -> Result<InitialPrepared, ApiError> {
        if !command_mode(row) {
            return Err(error("server_command_admission_update_required"));
        }
        self.authorize_task_command_row(row, access, true)?;
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let session = required(row, "initial_session_id")?;
        let configured = required(&row["request_config"], "agent")?;
        let canonical = if configured == "claude-code" {
            "claude"
        } else {
            configured
        };
        let (catalog, catalogs) =
            agents::policy_catalogs(&row["request_config"], release, canonical)?;
        let mut policy = Policy {
            agent: configured.into(),
            connection_id: agents::policy_connection(
                &row["request_config"],
                configured,
                "agentConnectionId",
            )?,
            connection_owner_id: agents::policy_connection(
                &row["request_config"],
                configured,
                "agentConnectionOwnerId",
            )?,
            runtime_mode: serde_json::from_value(intent["runtimeMode"].clone())
                .map_err(|_| error("cloud_task_policy_invalid"))?,
            initial_model: required(intent, "model")?.into(),
            reasoning: serde_json::from_value(intent["reasoning"].clone())
                .map_err(|_| error("cloud_task_policy_invalid"))?,
            model_options: {
                let mut options = intent["modelOptions"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                super::drop_device_model_options(&mut options);
                options
            },
            catalog,
            catalogs,
        };
        agents::native_launch_catalogs(
            &mut policy.catalog,
            &mut policy.catalogs,
            &policy.agent,
            &policy.initial_model,
        )?;
        policy.seal_initial_model()?;

        let model = policy
            .catalog
            .resolve_model(&policy.initial_model)
            .ok_or_else(|| error("cloud_task_model_not_installed"))?;
        if policy
            .reasoning
            .is_some_and(|r| !model.reasoning_levels.contains(&r))
        {
            return Err(error("cloud_task_model_reasoning_invalid"));
        }
        if let Some(name) = invalid_model_option(model, &policy.model_options) {
            tracing::warn!(
                agent = %configured,
                model = %model.id,
                option = %name,
                "Launch refused a model option the cloud catalog does not offer"
            );
            return Err(error("cloud_task_model_option_invalid"));
        }
        let config = launch_config(&policy);
        let seal = |kind: &str, key: &str, value: &Value| {
            self.master
                .seal_api(&context(owner, id, session, kind, key), &value.to_string())
                .map_err(ApiError::unavailable_because(
                    "cloud_task_command_encryption_failed",
                ))
        };
        let policy_ciphertext = self
            .master
            .seal_api(
                &context(owner, id, "", "policy", "1"),
                &serde_json::to_string(&policy).map_err(|_| error("cloud_task_policy_invalid"))?,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_command_encryption_failed",
            ))?;
        let session_ciphertext = seal(
            "session",
            "metadata",
            &json!({"title":intent["title"],"config":config}),
        )?;
        Ok(InitialPrepared {
            policy_ciphertext,
            session_ciphertext,
        })
    }

    /// Accept a new computer's first message, in the transaction that creates
    /// the computer: both are kept or neither. It enters through
    /// [`RuntimeControl::accept_labelled_tx`] as the run its launch asked for,
    /// under the launch's own command and turn ids, so asking again is the
    /// same message. `row` is the computer as just written; `source` is the
    /// chat app's label when one started it.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::runtime) async fn accept_launch_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        intent: &Value,
        origin: Origin,
        source: Option<&zuse_protocol::slack::MessageSource>,
        now: i64,
    ) -> Result<(), ApiError> {
        let assets: Vec<zuse_protocol::cloud_assets::Asset> =
            serde_json::from_value(intent.get("attachments").cloned().unwrap_or(json!([])))
                .map_err(|_| error("cloud_task_command_invalid"))?;
        let prompt = intent["firstMessage"].as_str().unwrap_or_default();
        if prompt.trim().is_empty() && assets.is_empty() {
            return Ok(());
        }
        self.authorize_task_command_row(row, access, true)?;
        let id = required(row, "workspace_id")?;
        let session = required(row, "initial_session_id")?;
        let command = required(intent, "commandId")?;
        let message = required(intent, "turnId")?;
        // Asked again: the launch already has its message.
        let known: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_actions WHERE workspace_id=$1 AND command_id=$2)")
            .bind(id).bind(command).fetch_one(&mut **tx).await?;
        if known {
            return Ok(());
        }
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        let config = launch_config(&policy);
        let (sandbox, auto) = launch_sandbox(&policy.runtime_mode);
        let payload:SessionCommandPayload=serde_json::from_value(json!({"kind":"run","messageId":message,"request":{"prompt":prompt,"harness":config["harness"],"model":policy.initial_model,"reasoning":policy.reasoning,"modelOptions":policy.model_options,"cwd":".","sandbox":sandbox,"autoApprove":auto,"resume":null,"worktree":null,"mcp":null,"attachments":[]}})).map_err(|_|error("cloud_task_command_invalid"))?;
        let request = wire::Request {
            command_id: command.into(),
            session_id: session.into(),
            action: wire::Action::Submit {
                message_id: message.into(),
                payload,
                attachments: assets,
                based_on: None,
            },
            wake: wire::WakePolicy::PreserveSleep,
        };
        validation::request(&request)?;
        let digest = self.master.digest_api(
            &context(&access.owner_id, id, session, "action", command),
            &zeroize::Zeroizing::new(
                serde_json::to_string(&request).map_err(|_| error("cloud_task_command_invalid"))?,
            ),
        );
        let accepted = self
            .accept_labelled_tx(tx, row, access, &request, origin, source, now)
            .await?;
        let held = accepted.queue_error();
        let mut acceptance = accepted.acceptance;
        acceptance["commandId"] = json!(command);
        acceptance["durablyAdmitted"] = json!(true);
        // One that waits leaves by the drain, as any waiting message does.
        self.enqueue_task_drain_tx(tx, row, session, now).await?;
        if let Some(reason) = held {
            tracing::info!(workspace = %id, message, reason, "First message waits for its computer");
            sqlx::query("UPDATE zuse_rust_task_command_drains SET last_error=$3 WHERE workspace_id=$1 AND session_id=$2")
                .bind(id).bind(session).bind(reason).execute(&mut **tx).await?;
        }
        self.save_task_action_tx(tx, id, access, &request, &digest, &acceptance, now)
            .await
    }
}
