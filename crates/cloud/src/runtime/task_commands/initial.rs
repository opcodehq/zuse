//! Pure encrypted preparation for the original creation transaction. No SQL or
//! provider call is performed here; the four-execution admission batch owns it.
use super::*;
use crate::runtime::messages;
use zuse_cloud_runtime::mailbox::CommandKey;
use zuse_protocol::{
    cloud_commands::{CloudSessionCommand, CommandEnvelope},
    session_commands::SessionCommandPayload,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::runtime) struct InitialPrepared {
    policy_ciphertext: String,
    session_ciphertext: String,
    actor_id: String,
    command: Option<InitialCommand>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InitialCommand {
    request_digest: String,
    envelope: CommandEnvelope,
    envelope_bytes: i64,
    presentation_ciphertext: String,
    /// The message itself, as its row keeps it, and who sent it.
    message_ciphertext: String,
    actor: Option<Value>,
    /// Who it came from, when not the app that made the computer.
    origin: Option<String>,
    acceptance: Value,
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
        now: i64,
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
        let (sandbox, auto) = launch_sandbox(&policy.runtime_mode);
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
        let assets: Vec<zuse_protocol::cloud_assets::Asset> =
            serde_json::from_value(intent.get("attachments").cloned().unwrap_or(json!([])))
                .map_err(|_| error("cloud_task_command_invalid"))?;
        let prompt = intent["firstMessage"].as_str().unwrap_or_default();
        let command = if prompt.trim().is_empty() && assets.is_empty() {
            None
        } else {
            let cid = required(intent, "commandId")?;
            let mid = required(intent, "turnId")?;
            let payload:SessionCommandPayload=serde_json::from_value(json!({"kind":"run","messageId":mid,"request":{"prompt":prompt,"harness":config["harness"],"model":policy.initial_model,"reasoning":policy.reasoning,"modelOptions":policy.model_options,"cwd":".","sandbox":sandbox,"autoApprove":auto,"resume":null,"worktree":null,"mcp":null,"attachments":[]}})).map_err(|_|error("cloud_task_command_invalid"))?;
            let request = wire::Request {
                command_id: cid.into(),
                session_id: session.into(),
                action: wire::Action::Submit {
                    message_id: mid.into(),
                    payload: payload.clone(),
                    attachments: assets.clone(),
                    based_on: None,
                },
                wake: wire::WakePolicy::PreserveSleep,
            };
            validation::request(&request)?;
            let request_text = zeroize::Zeroizing::new(
                serde_json::to_string(&request).map_err(|_| error("cloud_task_command_invalid"))?,
            );
            let request_digest = self
                .master
                .digest_api(&context(owner, id, session, "action", cid), &request_text);
            // Set only by creation, for a Slack request on a runtime that
            // reads Slack session commands.
            let slack: Option<zuse_protocol::slack::MessageSource> = intent
                .get(wire::LAUNCH_SLACK_SOURCE)
                .map(|source| serde_json::from_value(source.clone()))
                .transpose()
                .map_err(|_| error("cloud_task_command_invalid"))?;
            let native = CloudSessionCommand {
                command_id: cid.into(),
                session_id: session.into(),
                payload,
                based_on: None,
                expires_at: None,
                author: None,
                source: slack.clone(),
                runtime_binding: Some(wire::RuntimeBinding {
                    cut_off: false,
                    version: wire::VERSION,
                    policy_revision: 1,
                    model_catalog: None,
                    interrupt_command_id: None,
                    interrupt_message_id: None,
                    cwd_relative: ".".into(),
                    attachments: assets.clone(),
                    session: None,
                }),
            };
            let key = self
                .master
                .open_transcript_key(owner, id, required(row, "wrapped_transcript_key")?)
                .map_err(ApiError::unavailable_because(
                    "cloud_command_key_unavailable",
                ))?;
            let key = CommandKey::parse(&key).map_err(ApiError::unavailable_because(
                "cloud_command_key_unavailable",
            ))?;
            let bytes = zeroize::Zeroizing::new(
                serde_json::to_vec(&native).map_err(|_| error("cloud_task_command_invalid"))?,
            );
            if bytes.len() > 131_072 {
                return Err(ApiError::bad_request("cloud_task_command_too_large"));
            }
            let mut envelope = CommandEnvelope {
                protocol_version: zuse_protocol::cloud_commands::PROTOCOL_VERSION,
                workspace_id: id.into(),
                session_id: session.into(),
                command_id: cid.into(),
                kind: zuse_protocol::cloud_commands::session_command_kind(native.payload.kind())
                    .into(),
                fingerprint: key.fingerprint(&bytes),
                schema_version: 1,
                key_version: 1,
                destruction_fence: super::super::mailbox::destruction_fence(row),
                created_at: now,
                iv: String::new(),
                ciphertext: String::new(),
                dependencies: vec![],
                actor: match slack {
                    Some(_) => Some(
                        zuse_protocol::cloud_commands::CommandActor::Slack {
                            member: access.command_principal(),
                        }
                        .to_value(),
                    ),
                    None => authorized_actor(access),
                },
                author: row["request_config"]["automationAuthor"]
                    .as_str()
                    .map(|name| json!({"name":name})),
            };
            let (iv, ciphertext) =
                key.encrypt(&envelope, &bytes)
                    .map_err(ApiError::unavailable_because(
                        "cloud_command_encryption_failed",
                    ))?;
            envelope.iv = iv;
            envelope.ciphertext = ciphertext;
            if !envelope.eligible() {
                return Err(ApiError::bad_request("cloud_command_not_eligible"));
            }
            let envelope_bytes = serde_json::to_vec(&envelope)
                .map_err(|_| error("cloud_task_command_invalid"))?
                .len() as i64;
            if envelope_bytes > zuse_protocol::cloud_commands::MAX_MAILBOX_BYTES {
                return Err(error("cloud_mailbox_full"));
            }
            Some(InitialCommand {
                request_digest,
                envelope,
                envelope_bytes,
                presentation_ciphertext: seal(
                    "presentation",
                    cid,
                    &json!({"messageId":mid,"text":prompt,"attachments":assets,"runCatalog":policy.catalog}),
                )?,
                message_ciphertext: seal(
                    "queue",
                    mid,
                    &serde_json::to_value(messages::input_of(&request.action)?)
                        .map_err(|_| error("cloud_task_command_invalid"))?,
                )?,
                actor: authorized_actor(access),
                origin: intent["origin"].as_str().map(str::to_owned),
                acceptance: json!({"commandId":cid,"durablyAdmitted":true,"workspaceSequence":1,"revision":1,"acceptedAt":now,"state":"waiting-for-runtime","deliveryState":"waiting-for-runtime","executionState":"queued"}),
            })
        };
        Ok(InitialPrepared {
            policy_ciphertext,
            session_ciphertext,
            actor_id: access.actor.account_id.clone(),
            command,
        })
    }
}
